// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! WebView2 hosting. Every callback only reads its arguments and posts an [`Event`]; the
//! decisions are made in `app`, which keeps COM re-entrancy out of the application state.
use crate::app::{post, Event, TabEvent};
use crate::core::profile::Tracking;
use crate::core::tabs::TabId;
use crate::core::url;
use crate::ipc::{self, Msg};
use crate::win::system;
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, Result, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::IStream;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MBUTTON, VK_MENU, VK_SHIFT,
};

const PROFILE: &str = "Default";
const MAX_FAVICON_BYTES: usize = 256 * 1024;

/// Scroll position, and whether the page holds typed text that switching off would lose.
/// Looks into shadow roots and frames of the same site; other sites' frames cannot be read.
const PROBE: &str = "(()=>{const skip=['hidden','submit','button','checkbox','radio','range','color','file','image','reset'];\
const typed=e=>e.matches('input,textarea')?!skip.includes(e.type)&&e.value!==e.defaultValue&&e.value.trim()!=='':\
e.matches('[contenteditable=\"\"],[contenteditable=true]')&&e.innerText.trim()!=='';\
const frame=e=>{try{return e.contentDocument}catch{return null}};\
const dirty=r=>[...r.querySelectorAll('*')].some(e=>typed(e)||(e.shadowRoot&&dirty(e.shadowRoot))||\
(e.localName==='iframe'&&frame(e)&&dirty(frame(e))));return [window.scrollY||0,dirty(document)]})()";

const UI_PARTS: [(&str, &str); 5] = [
    ("/*STYLE*/", include_str!("../../ui/style.css")),
    ("/*I18N*/", include_str!("../../ui/i18n.js")),
    ("/*BASE*/", include_str!("../../ui/base.js")),
    ("/*PAGES*/", include_str!("../../ui/pages.js")),
    ("/*APP*/", include_str!("../../ui/app.js")),
];

fn ui_document() -> String {
    UI_PARTS.iter().fold(include_str!("../../ui/index.html").to_string(), |page, (slot, part)| page.replace(slot, part))
}

/// Reads a string property.
fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
    let mut raw = PWSTR::null();
    match get(&mut raw) {
        Ok(()) => take_pwstr(raw),
        Err(_) => String::new(),
    }
}

/// Reads any plain-value property, using its default when the call fails.
fn value<T: Default>(get: impl FnOnce(*mut T) -> Result<()>) -> T {
    let mut v = T::default();
    match get(&mut v) {
        Ok(()) => v,
        Err(_) => T::default(),
    }
}

fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
    value(get).as_bool()
}

fn read_all(stream: &IStream) -> Vec<u8> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    while out.len() <= MAX_FAVICON_BYTES {
        let mut read = 0u32;
        let result = unsafe { stream.Read(chunk.as_mut_ptr().cast(), chunk.len() as u32, Some(&mut read)) };
        if result.is_err() || read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read as usize]);
    }
    out
}

fn pressed(key: VIRTUAL_KEY) -> bool {
    (unsafe { GetKeyState(i32::from(key.0)) }) < 0
}

// --- environment ---

#[derive(Clone)]
pub struct Environment(ICoreWebView2Environment);

/// One process of the browser, with the main frames it renders.
#[derive(Debug)]
pub struct Process {
    pub pid: u32,
    pub kind: &'static str,
    pub frames: Vec<u32>,
}

impl Environment {
    pub fn create(user_data: &Path) -> Result<()> {
        let folder = HSTRING::from(user_data);
        let options: ICoreWebView2EnvironmentOptions = CoreWebView2EnvironmentOptions::default().into();
        let done = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(|result, env| {
            let env = result.and_then(|()| env.ok_or_else(windows::core::Error::empty)).map(Environment);
            post(Event::Environment(env));
            Ok(())
        }));
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &done) }
    }

    /// Creates a view inside `parent`; `done` runs once it exists or failed.
    pub fn create_view(&self, parent: HWND, private: bool, done: impl FnOnce(Result<View>) + 'static) -> Result<()> {
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
            done(result.and_then(|()| {
                let controller = controller.ok_or_else(windows::core::Error::empty)?;
                let core = unsafe { controller.CoreWebView2()? };
                Ok(View { controller, core, typed: Rc::default() })
            }));
            Ok(())
        }));
        unsafe {
            let env: ICoreWebView2Environment10 = self.0.cast()?;
            let options = env.CreateCoreWebView2ControllerOptions()?;
            options.SetProfileName(&HSTRING::from(PROFILE))?;
            options.SetIsInPrivateModeEnabled(private)?;
            env.CreateCoreWebView2ControllerWithOptions(parent, &options, &handler)
        }
    }

    pub fn version(&self) -> String {
        text(|p| unsafe { self.0.BrowserVersionString(p) })
    }

    pub fn processes(&self, done: impl FnOnce(Vec<Process>) + 'static) -> Result<()> {
        let env: ICoreWebView2Environment13 = self.0.cast()?;
        let handler = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |_, list| {
            done(list.map(|l| read_processes(&l)).unwrap_or_default());
            Ok(())
        }));
        unsafe { env.GetProcessExtendedInfos(&handler) }
    }
}

fn read_processes(list: &ICoreWebView2ProcessExtendedInfoCollection) -> Vec<Process> {
    let count: u32 = value(|p| unsafe { list.Count(p) });
    (0..count)
        .filter_map(|i| unsafe {
            let entry = list.GetValueAtIndex(i).ok()?;
            let info = entry.ProcessInfo().ok()?;
            let kind = match value(|p| info.Kind(p)) {
                COREWEBVIEW2_PROCESS_KIND_RENDERER => "page",
                COREWEBVIEW2_PROCESS_KIND_GPU => "gpu",
                COREWEBVIEW2_PROCESS_KIND_BROWSER => "browser",
                _ => "service",
            };
            let pid: i32 = value(|p| info.ProcessId(p));
            Some(Process { pid: pid as u32, kind, frames: main_frames(&entry).unwrap_or_default() })
        })
        .collect()
}

fn main_frames(entry: &ICoreWebView2ProcessExtendedInfo) -> Result<Vec<u32>> {
    let mut found = Vec::new();
    unsafe {
        let frames = entry.AssociatedFrameInfos()?.GetIterator()?;
        while flag(|p| frames.HasCurrent(p)) {
            // Embedded frames count towards the page that contains them.
            let mut frame: ICoreWebView2FrameInfo2 = frames.GetCurrent()?.cast()?;
            while let Ok(parent) = frame.ParentFrameInfo() {
                frame = parent.cast()?;
            }
            let id: u32 = value(|p| frame.FrameId(p));
            if !found.contains(&id) {
                found.push(id);
            }
            if !flag(|p| frames.MoveNext(p)) {
                break;
            }
        }
    }
    Ok(found)
}

// --- requests that wait for an answer ---

/// A page asked for a new window. Answering with a view keeps `window.opener` working, which
/// sign-in pop-ups depend on.
pub struct NewWindow {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    pub url: String,
    pub by_user: bool,
    pub background: bool,
}

impl NewWindow {
    pub fn accept(self, view: &View) -> Result<()> {
        unsafe {
            let set = self.args.SetNewWindow(&view.core).and_then(|()| self.args.SetHandled(true));
            // Always completed, or the page that asked would hang.
            self.deferral.Complete().and(set)
        }
    }
    pub fn refuse(self) {
        unsafe {
            let _ = self.args.SetHandled(true);
            let _ = self.deferral.Complete();
        }
    }
}

pub struct PermissionRequest {
    args: ICoreWebView2PermissionRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    pub kind: &'static str,
    pub origin: String,
}

impl PermissionRequest {
    pub fn answer(self, allow: bool) {
        let state = if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY };
        unsafe {
            // Lumen keeps the decisions itself so they can be reviewed in settings.
            if let Ok(a) = self.args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                let _ = a.SetSavesInProfile(false);
            }
            let _ = self.args.SetState(state);
            let _ = self.deferral.Complete();
        }
    }
}

pub struct DownloadRequest {
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    pub url: String,
    pub path: String,
}

impl DownloadRequest {
    pub fn cancel(self) {
        unsafe {
            let _ = self.args.SetCancel(true);
            let _ = self.deferral.Complete();
        }
    }

    /// Starts the download at `path`; progress arrives as [`Event::DownloadChanged`].
    pub fn start(self, id: &str, path: &str) -> Result<DownloadHandle> {
        let started = self.watch(id, path);
        if started.is_err() {
            self.cancel();
            return started;
        }
        unsafe { self.deferral.Complete()? };
        started
    }

    fn watch(&self, id: &str, path: &str) -> Result<DownloadHandle> {
        unsafe {
            self.args.SetResultFilePath(&HSTRING::from(path))?;
            let op = self.args.DownloadOperation()?;
            let (a, b) = (id.to_string(), id.to_string());
            let mut token = 0;
            op.add_BytesReceivedChanged(
                &BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                    post(Event::DownloadChanged(a.clone()));
                    Ok(())
                })),
                &mut token,
            )?;
            op.add_StateChanged(
                &StateChangedEventHandler::create(Box::new(move |_, _| {
                    post(Event::DownloadChanged(b.clone()));
                    Ok(())
                })),
                &mut token,
            )?;
            Ok(DownloadHandle(op))
        }
    }
}

pub struct DownloadHandle(ICoreWebView2DownloadOperation);

impl DownloadHandle {
    pub fn received(&self) -> i64 {
        value(|p| unsafe { self.0.BytesReceived(p) })
    }
    pub fn total(&self) -> i64 {
        value(|p| unsafe { self.0.TotalBytesToReceive(p) })
    }
    pub fn can_resume(&self) -> bool {
        flag(|p| unsafe { self.0.CanResume(p) })
    }
    pub fn state(&self) -> &'static str {
        let state = value(|p| unsafe { self.0.State(p) });
        let reason = value(|p| unsafe { self.0.InterruptReason(p) });
        match state {
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => match reason {
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => "paused",
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED => "canceled",
                _ => "interrupted",
            },
            _ => "running",
        }
    }
    pub fn pause(&self, on: bool) {
        let _ = unsafe { if on { self.0.Pause() } else { self.0.Resume() } };
    }
    pub fn cancel(&self) {
        let _ = unsafe { self.0.Cancel() };
    }
}

// --- views ---

#[derive(Clone)]
pub struct View {
    controller: ICoreWebView2Controller,
    core: ICoreWebView2,
    /// Scheme of the address the user just typed. Only that navigation may use `file:` and similar.
    typed: Rc<Cell<Option<String>>>,
}

impl View {
    // --- shared ---

    fn hook_keys(&self) -> Result<()> {
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(|_, args| {
            let Some(args) = args else { return Ok(()) };
            let kind = value(|p| unsafe { args.KeyEventKind(p) });
            if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                return Ok(());
            }
            let vk: u32 = value(|p| unsafe { args.VirtualKey(p) });
            if let Some(msg) = ipc::shortcut(vk, pressed(VK_CONTROL), pressed(VK_SHIFT), pressed(VK_MENU)) {
                unsafe { args.SetHandled(true)? };
                let repeat = value(|p| unsafe { args.PhysicalKeyStatus(p) }).WasKeyDown.as_bool();
                if !repeat || matches!(msg, Msg::Cycle { .. } | Msg::Zoom { .. }) {
                    post(Event::Message(msg));
                }
            }
            Ok(())
        }));
        unsafe { self.controller.add_AcceleratorKeyPressed(&handler, &mut 0) }
    }

    pub fn set_bounds(&self, bounds: RECT) {
        let _ = unsafe { self.controller.SetBounds(bounds) };
    }
    pub fn moved(&self) {
        let _ = unsafe { self.controller.NotifyParentWindowPositionChanged() };
    }
    pub fn focus(&self) {
        let _ = unsafe { self.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }
    pub fn close(&self) {
        let _ = unsafe { self.controller.Close() };
    }

    fn profile(&self) -> Result<ICoreWebView2Profile> {
        unsafe { self.core.cast::<ICoreWebView2_13>()?.Profile() }
    }

    /// Theme and tracking protection for this view's whole profile.
    pub fn configure_profile(&self, dark: bool, tracking: Tracking) -> Result<()> {
        let level = match tracking {
            Tracking::Off => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE,
            Tracking::Balanced => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
            Tracking::Strict => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
        };
        let scheme =
            if dark { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT };
        let profile = self.profile()?;
        unsafe {
            profile.SetPreferredColorScheme(scheme)?;
            profile.cast::<ICoreWebView2Profile3>()?.SetPreferredTrackingPreventionLevel(level)
        }
    }

    /// Clears cookies/site data and cache, for everything after `since` (Unix seconds).
    pub fn clear_data(&self, since: Option<f64>, cookies: bool, cache: bool) -> Result<()> {
        let mut kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(0);
        if cookies {
            kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE;
        }
        if cache {
            kinds |= COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE;
        }
        if kinds.0 == 0 {
            return Ok(());
        }
        let done = ClearBrowsingDataCompletedHandler::create(Box::new(|_| Ok(())));
        let now = chrono::Utc::now().timestamp() as f64 + 1.0;
        unsafe {
            let profile: ICoreWebView2Profile2 = self.profile()?.cast()?;
            profile.ClearBrowsingDataInTimeRange(kinds, since.unwrap_or(0.0), now, &done)
        }
    }

    // --- interface view ---

    pub fn start_ui(&self) -> Result<()> {
        self.hook_keys()?;
        let mut token = 0;
        unsafe {
            let s = self.core.Settings()?;
            // Text fields keep the system menu; app.js suppresses it everywhere else.
            s.SetAreDefaultContextMenusEnabled(true)?;
            s.SetAreDevToolsEnabled(cfg!(debug_assertions))?;
            s.SetIsStatusBarEnabled(false)?;
            s.SetIsZoomControlEnabled(false)?;
            s.SetAreHostObjectsAllowed(false)?;
            s.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(false)?;
            s.cast::<ICoreWebView2Settings9>()?.SetIsNonClientRegionSupportEnabled(true)?;
            self.controller.cast::<ICoreWebView2Controller4>()?.SetAllowExternalDrop(false)?;

            self.core.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(|_, args| {
                    let json = args.map(|a| text(|p| a.WebMessageAsJson(p))).unwrap_or_default();
                    match serde_json::from_str(&json) {
                        Ok(msg) => post(Event::Message(msg)),
                        Err(e) => eprintln!("ignored interface message: {e}"),
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.controller.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(|_, _| {
                    post(Event::FocusMoved { ui: true });
                    Ok(())
                })),
                &mut token,
            )?;
            self.core.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(|_, args| {
                    match args.map(|a| value(|p| a.ProcessFailedKind(p))) {
                        Some(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED) => post(Event::EngineLost),
                        Some(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED) => post(Event::UiCrashed),
                        _ => {}
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.core.NavigateToString(&HSTRING::from(ui_document()))?;
            // From here on the interface view shows Lumen's own document and nothing else.
            let loaded = Cell::new(false);
            self.core.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if loaded.replace(true) {
                        if let Some(a) = args {
                            a.SetCancel(true)?;
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            self.core.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |a| a.SetHandled(true)))),
                &mut token,
            )
        }
    }

    pub fn send(&self, message: &ipc::Out) {
        if let Ok(json) = serde_json::to_string(message) {
            let _ = unsafe { self.core.PostWebMessageAsJson(&HSTRING::from(json)) };
        }
    }

    // --- page view ---

    pub fn start_page(&self, id: TabId, serial: u32) -> Result<()> {
        self.hook_keys()?;
        let emit = move |e: TabEvent| {
            post(Event::Tab(id, serial, e));
            Ok(())
        };
        let mut token = 0;
        unsafe {
            let s = self.core.Settings()?;
            s.SetAreHostObjectsAllowed(false)?; // pages get no native bridge
            s.SetIsWebMessageEnabled(false)?;

            self.controller.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(|_, _| {
                    post(Event::FocusMoved { ui: false });
                    Ok(())
                })),
                &mut token,
            )?;
            self.controller.add_ZoomFactorChanged(
                &ZoomFactorChangedEventHandler::create(Box::new(move |c, _| {
                    c.map_or(Ok(()), |c| emit(TabEvent::Zoom(value(|p| c.ZoomFactor(p)))))
                })),
                &mut token,
            )?;
            self.core.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |c, _| {
                    let Some(c) = c else { return Ok(()) };
                    // The blank page every view starts with calls itself "New tab".
                    if text(|p| c.Source(p)) == "about:blank" {
                        return Ok(());
                    }
                    emit(TabEvent::Title(text(|p| c.DocumentTitle(p))))
                })),
                &mut token,
            )?;
            let typed = self.typed.clone();
            self.core.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |c, args| {
                    let new_document = args.is_some_and(|a| flag(|p| a.IsNewDocument(p)));
                    if !new_document {
                        typed.set(None); // a jump within the page uses the permission up too
                    }
                    c.map_or(Ok(()), |c| emit(TabEvent::Source { url: text(|p| c.Source(p)), new_document }))
                })),
                &mut token,
            )?;
            self.core.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |_, _| emit(TabEvent::Refresh))),
                &mut token,
            )?;
            let typed = self.typed.clone();
            self.core.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |core, args| {
                    let (Some(core), Some(args)) = (core, args) else { return Ok(()) };
                    let target = text(|p| args.Uri(p));
                    let typed = typed.take().is_some_and(|s| url::scheme(&target) == Some(s));
                    let kind = args
                        .cast::<ICoreWebView2NavigationStartingEventArgs3>()
                        .map(|a| value(|p| a.NavigationKind(p)))
                        .unwrap_or(COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT);
                    // Reload and back/forward only reach pages that were allowed before, and
                    // local pages may link to each other.
                    let revisit = kind != COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
                    let local = target.starts_with("file:") && text(|p| core.Source(p)).starts_with("file:");
                    if typed || revisit || local || url::page_may_navigate(&target) {
                        emit(TabEvent::Loading)
                    } else {
                        args.SetCancel(true)?;
                        emit(TabEvent::Blocked(target))
                    }
                })),
                &mut token,
            )?;
            self.core.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    emit(TabEvent::Loaded { ok: args.is_some_and(|a| flag(|p| a.IsSuccess(p))) })
                })),
                &mut token,
            )?;
            self.core.add_ContainsFullScreenElementChanged(
                &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |c, _| {
                    c.map_or(Ok(()), |c| emit(TabEvent::Fullscreen(flag(|p| c.ContainsFullScreenElement(p)))))
                })),
                &mut token,
            )?;
            self.core.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| emit(TabEvent::CloseRequested))),
                &mut token,
            )?;
            self.core.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let kind = args.map(|a| value(|p| a.ProcessFailedKind(p)));
                    let page = kind == Some(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED);
                    if kind == Some(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED) {
                        post(Event::EngineLost);
                    }
                    if page { emit(TabEvent::Crashed) } else { Ok(()) }
                })),
                &mut token,
            )?;
            self.core.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let deferral = args.GetDeferral()?;
                    // The low bit reports a middle click that has already been released.
                    let background = pressed(VK_CONTROL) || GetAsyncKeyState(i32::from(VK_MBUTTON.0)) != 0;
                    let (url, by_user) = (text(|p| args.Uri(p)), flag(|p| args.IsUserInitiated(p)));
                    emit(TabEvent::NewWindow(NewWindow { url, by_user, background, args, deferral }))
                })),
                &mut token,
            )?;
            self.core.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let Some(kind) = permission_name(value(|p| args.PermissionKind(p))) else { return Ok(()) };
                    let origin = url::origin(&text(|p| args.Uri(p))).unwrap_or_default();
                    let deferral = args.GetDeferral()?;
                    emit(TabEvent::Permission(PermissionRequest { kind, origin, args, deferral }))
                })),
                &mut token,
            )?;
            let core4: ICoreWebView2_4 = self.core.cast()?;
            core4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    args.SetHandled(true)?; // Lumen shows downloads itself
                    let deferral = args.GetDeferral()?;
                    let url = text(|p| args.DownloadOperation()?.Uri(p));
                    let path = text(|p| args.ResultFilePath(p));
                    emit(TabEvent::Download(DownloadRequest { url, path, args, deferral }))
                })),
                &mut token,
            )?;
            let core8: ICoreWebView2_8 = self.core.cast()?;
            core8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |c, _| {
                    let c: ICoreWebView2_8 = c.ok_or_else(windows::core::Error::empty)?.cast()?;
                    emit(TabEvent::Audio(flag(|p| c.IsDocumentPlayingAudio(p))))
                })),
                &mut token,
            )?;
            let core15: ICoreWebView2_15 = self.core.cast()?;
            core15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |c, _| {
                    let c: ICoreWebView2_15 = c.ok_or_else(windows::core::Error::empty)?.cast()?;
                    if text(|p| c.FaviconUri(p)).is_empty() {
                        return emit(TabEvent::Icon(None));
                    }
                    let done = GetFaviconCompletedHandler::create(Box::new(move |_, stream| {
                        let png = stream.map(|s| read_all(&s)).unwrap_or_default();
                        let usable = !png.is_empty() && png.len() <= MAX_FAVICON_BYTES;
                        emit(TabEvent::Icon(
                            usable.then(|| format!("data:image/png;base64,{}", system::base64(&png))),
                        ))
                    }));
                    c.GetFavicon(COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG, &done)
                })),
                &mut token,
            )?;
            if let Ok(find) = self.finder() {
                let report = move |f: Option<ICoreWebView2Find>| {
                    f.map_or(Ok(()), |f| {
                        emit(TabEvent::Found(value(|p| f.ActiveMatchIndex(p)), value(|p| f.MatchCount(p))))
                    })
                };
                find.add_MatchCountChanged(
                    &FindMatchCountChangedEventHandler::create(Box::new(move |f, _| report(f))),
                    &mut token,
                )?;
                find.add_ActiveMatchIndexChanged(
                    &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |f, _| report(f))),
                    &mut token,
                )?;
            }
        }
        Ok(())
    }

    /// Goes to an address the user chose.
    pub fn navigate(&self, address: &str) -> Result<()> {
        self.typed.set(url::scheme(address));
        let started = unsafe { self.core.Navigate(&HSTRING::from(address)) };
        if started.is_err() {
            self.typed.set(None);
        }
        started
    }

    pub fn title(&self) -> String {
        text(|p| unsafe { self.core.DocumentTitle(p) })
    }
    pub fn can_back(&self) -> bool {
        flag(|p| unsafe { self.core.CanGoBack(p) })
    }
    pub fn can_forward(&self) -> bool {
        flag(|p| unsafe { self.core.CanGoForward(p) })
    }
    pub fn back(&self) {
        let _ = unsafe { self.core.GoBack() };
    }
    pub fn forward(&self) {
        let _ = unsafe { self.core.GoForward() };
    }
    pub fn stop(&self) {
        let _ = unsafe { self.core.Stop() };
    }
    pub fn dev_tools(&self) {
        let _ = unsafe { self.core.OpenDevToolsWindow() };
    }

    pub fn reload(&self, hard: bool) {
        unsafe {
            if hard {
                let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let args = HSTRING::from(r#"{"ignoreCache":true}"#);
                let _ = self.core.CallDevToolsProtocolMethod(&HSTRING::from("Page.reload"), &args, &done);
            } else {
                let _ = self.core.Reload();
            }
        }
    }

    pub fn print(&self) {
        if let Ok(c) = self.core.cast::<ICoreWebView2_16>() {
            let _ = unsafe { c.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_BROWSER) };
        }
    }

    pub fn set_muted(&self, on: bool) {
        if let Ok(c) = self.core.cast::<ICoreWebView2_8>() {
            let _ = unsafe { c.SetIsMuted(on) };
        }
    }

    pub fn set_zoom(&self, zoom: f64) {
        let _ = unsafe { self.controller.SetZoomFactor(zoom) };
    }

    pub fn scroll_to(&self, y: f64) {
        self.run(&format!("window.scrollTo(0,{y})"), |_| {});
    }

    pub fn leave_fullscreen(&self) {
        self.run("document.exitFullscreen&&document.exitFullscreen()", |_| {});
    }

    fn run(&self, script: &str, done: impl FnOnce(String) + 'static) {
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |_, result| {
            done(result);
            Ok(())
        }));
        let _ = unsafe { self.core.ExecuteScript(&HSTRING::from(script), &handler) };
    }

    /// Reads what must be known before a page sleeps, then reports [`TabEvent::Probed`].
    pub fn probe(&self, id: TabId, serial: u32) {
        self.run(PROBE, move |json| {
            // A page that cannot be read counts as holding unsaved text: keep it.
            let (scroll, unsaved) = serde_json::from_str(&json).unwrap_or((0.0, true));
            post(Event::Tab(id, serial, TabEvent::Probed { scroll, unsaved }));
        });
    }

    pub fn suspend(&self, id: TabId, serial: u32) {
        let done = TrySuspendCompletedHandler::create(Box::new(move |_, ok| {
            post(Event::Tab(id, serial, TabEvent::Suspended(ok)));
            Ok(())
        }));
        self.set_visible(false); // only hidden views can be suspended
        if let Ok(c) = self.core.cast::<ICoreWebView2_3>() {
            let _ = unsafe { c.TrySuspend(&done) };
        }
    }

    /// Shows the page at normal memory priority, or hides it at low priority. Showing wakes it.
    pub fn set_visible(&self, on: bool) {
        unsafe {
            let _ = self.controller.SetIsVisible(on);
            if let Ok(c) = self.core.cast::<ICoreWebView2_19>() {
                let _ = c.SetMemoryUsageTargetLevel(if on {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                });
            }
        }
    }

    pub fn main_frame(&self) -> Option<u32> {
        let c: ICoreWebView2_20 = self.core.cast().ok()?;
        Some(value(|p| unsafe { c.FrameId(p) }))
    }

    fn finder(&self) -> Result<ICoreWebView2Find> {
        unsafe { self.core.cast::<ICoreWebView2_28>()?.Find() }
    }

    pub fn find(&self, env: &Environment, term: &str) -> Result<()> {
        let done = FindStartCompletedHandler::create(Box::new(|_| Ok(())));
        unsafe {
            let options = env.0.cast::<ICoreWebView2Environment15>()?.CreateFindOptions()?;
            options.SetFindTerm(&HSTRING::from(term))?;
            options.SetSuppressDefaultFindDialog(true)?;
            options.SetShouldHighlightAllMatches(true)?;
            self.finder()?.Start(&options, &done)
        }
    }
    pub fn find_step(&self, back: bool) {
        if let Ok(f) = self.finder() {
            let _ = unsafe { if back { f.FindPrevious() } else { f.FindNext() } };
        }
    }
    pub fn find_stop(&self) {
        if let Ok(f) = self.finder() {
            let _ = unsafe { f.Stop() };
        }
    }
}

/// Permissions Lumen asks about. Anything else keeps WebView2's default behaviour.
fn permission_name(kind: COREWEBVIEW2_PERMISSION_KIND) -> Option<&'static str> {
    Some(match kind {
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "location",
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "sensors",
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard",
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => "downloads",
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => "files",
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "fonts",
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => "midi",
        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => "windows",
        _ => return None,
    })
}
