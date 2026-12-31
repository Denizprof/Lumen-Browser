// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! The browser itself: owns the tabs, their views and the stores, and reacts to events.
//!
//! Everything runs on the UI thread. Window procedures and COM callbacks never touch [`App`]
//! directly; they queue an [`Event`], and [`drain`] handles the queue one event at a time.
mod answers;
mod messages;
mod requests;
mod tabs;

use crate::core::policy::{self, Action, Pressure};
use crate::core::profile::{self, Session, Settings, Theme};
use crate::core::store::{self, Bookmark, Download, Store};
use crate::core::suggest;
use crate::core::tabs::{SavedTab, Tab, TabId, TabList, TabState};
use crate::core::url;
use crate::ipc::{Ask, Change, Hole, Insets, LiveDownload, Msg, Out, Prompt, Range, SettingsView, TabView, UiAction, Zoom};
use crate::win::system;
use crate::win::webview::{DownloadHandle, DownloadRequest, Environment, NewWindow, PermissionRequest, Process, View};
use crate::win::window::{self, Window, TIMER_PUSH, TIMER_SAVE, TIMER_SLEEP, WM_DRAIN, WM_LOW_MEMORY};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PostMessageW, TranslateMessage, MSG, WINDOWPLACEMENT,
};

const SLEEP_CHECK_MS: u32 = 30_000;
const SAVE_DELAY_MS: u32 = 2_000;
const PUSH_INTERVAL: Duration = Duration::from_millis(40);
/// After this many interface crashes in one run something is wrong that a restart of it cannot fix.
const UI_CRASH_LIMIT: u32 = 3;
const ZOOM_STEP: f64 = 0.1;
const ENGINE_MISSING: &str = "The Microsoft Edge WebView2 runtime is missing or could not start. \
Install it from https://developer.microsoft.com/microsoft-edge/webview2/ and try again.";

pub enum Event {
    Environment(Result<Environment>),
    UiCreated(Result<View>),
    ViewCreated { id: TabId, serial: u32, view: Result<View> },
    Tab(TabId, u32, TabEvent),
    Message(Msg),
    DownloadChanged(String),
    Processes { ask: u32, list: Vec<Process> },
    FocusMoved { ui: bool },
    Resized,
    Moved,
    Focused,
    SystemThemeChanged,
    Timer(usize),
    OpenFromOutside(String),
    /// The process that draws the interface died; the pages are still alive.
    UiCrashed,
    /// The user closed the save dialog. No path means they cancelled.
    PathChosen { tab: TabId, request: DownloadRequest, path: Option<PathBuf> },
    EngineLost,
    Quit,
    SessionEnding,
}

pub enum TabEvent {
    Title(String),
    Source { url: String, new_document: bool },
    Loading,
    Loaded { ok: bool },
    Blocked(String),
    Refresh,
    Audio(bool),
    Icon(Option<String>),
    Zoom(f64),
    Fullscreen(bool),
    Found(i32, i32),
    NewWindow(NewWindow),
    Permission(PermissionRequest),
    Download(DownloadRequest),
    Probed { scroll: f64, unsaved: bool },
    Suspended(bool),
    CloseRequested,
    Crashed,
}

thread_local! {
    static QUEUE: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static WINDOW: Cell<Option<HWND>> = const { Cell::new(None) };
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

pub fn post(event: Event) {
    QUEUE.with_borrow_mut(|q| q.push_back(event));
    if let Some(hwnd) = WINDOW.get() {
        let _ = unsafe { PostMessageW(Some(hwnd), WM_DRAIN, WPARAM(0), LPARAM(0)) };
    }
}

/// Handles queued events, then shows a save dialog if a download needs one.
pub fn drain() {
    handle_queue();
    // One dialog at a time. It runs its own message loop, so the app must not be borrowed here:
    // that keeps the browser working, and lets Windows shut down, while the dialog is open.
    while !ASKING.get() {
        let next = APP.with(|cell| {
            let mut slot = cell.try_borrow_mut().ok()?;
            let app = slot.as_mut()?;
            app.asking.pop_front().map(|(tab, request)| (app.window.hwnd, tab, request))
        });
        let Some((owner, tab, request)) = next else { return };
        ASKING.set(true);
        let path = system::ask_save_path(owner, Path::new(&request.path));
        ASKING.set(false);
        post(Event::PathChosen { tab, request, path });
    }
}

/// A nested call does nothing; the outer call picks the events up afterwards.
fn handle_queue() {
    APP.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return };
        let Some(app) = slot.as_mut() else { return };
        while let Some(event) = QUEUE.with_borrow_mut(VecDeque::pop_front) {
            app.handle(event);
        }
        app.push(false);
    });
}

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    pub data_dir: Option<PathBuf>,
    pub url: Option<String>,
}

impl Options {
    pub fn parse(args: impl Iterator<Item = String>) -> Self {
        let mut args = args;
        let mut options = Self::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--data-dir" => options.data_dir = args.next().map(PathBuf::from),
                a if a.starts_with("--") => {}
                _ => options.url = Some(arg),
            }
        }
        options
    }
}

pub fn run(options: Options) -> std::result::Result<(), String> {
    let explain = |e: windows::core::Error| e.message();
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(explain)?;
    let dir = options
        .data_dir
        .or_else(|| system::local_app_data().map(|d| d.join("Lumen")))
        .ok_or("The local application data folder could not be found.")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;

    let class = window_class(&dir);
    if window::forward_to_running(&class, options.url.as_deref().unwrap_or("")) {
        return Ok(());
    }

    let app = App::new(&dir, &class, options.url)?;
    let hwnd = app.window.hwnd;
    WINDOW.set(Some(hwnd));
    APP.set(Some(app));

    // A raw HWND is not Send; the number is, and posting to a window from any thread is allowed.
    let target = hwnd.0 as isize;
    system::watch_low_memory(move || {
        let _ = unsafe { PostMessageW(Some(HWND(target as _)), WM_LOW_MEMORY, WPARAM(0), LPARAM(0)) };
    });
    // `canonicalize` adds a \\?\ prefix that WebView2 does not accept.
    let plain = dir.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    Environment::create(&Path::new(&plain).join("WebView2")).map_err(|_| ENGINE_MISSING.to_string())?;

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.set(None);
    Ok(())
}

/// One window class per profile folder, so separate profiles can run side by side.
fn window_class(dir: &Path) -> HSTRING {
    let mut h = DefaultHasher::new();
    dir.to_string_lossy().to_lowercase().hash(&mut h);
    HSTRING::from(format!("Lumen-{:016x}", h.finish()))
}

/// What a view should do as soon as it exists.
enum Pending {
    Navigate(String),
    Popup(NewWindow),
}

/// The renderer side of a tab. Missing when the tab is off or shows an internal page.
struct Slot {
    serial: u32,
    view: Option<View>,
    pending: Option<Pending>,
    restore_scroll: Option<f64>,
    last_recorded: String,
}

struct LiveItem {
    row: Download,
    handle: DownloadHandle,
    tab: TabId,
    private: bool,
}

struct App {
    dir: PathBuf,
    window: Window,
    store: Store,
    settings: Settings,
    env: Option<Environment>,
    ui: Option<View>,
    ui_ready: bool,
    ui_crashes: u32,
    ui_focused: bool,
    tabs: TabList,
    slots: HashMap<TabId, Slot>,
    next_serial: u32,
    insets: Insets,
    holes: Vec<Hole>,
    fullscreen: bool,
    before_fullscreen: Option<WINDOWPLACEMENT>,
    find: Option<(i32, i32)>,
    prompts: Vec<Prompt>,
    waiting: HashMap<u32, PermissionRequest>,
    next_prompt: u32,
    downloads: Vec<LiveItem>,
    /// Downloads waiting for the save dialog.
    asking: VecDeque<(TabId, DownloadRequest)>,
    /// Changes whenever the bookmarks do, so the interface knows when to reload them.
    bookmarks_version: u32,
    sources: Vec<profile::Source>,
    pressure: Pressure,
    dirty: bool,
    save_pending: bool,
    last_push: Instant,
    minimized: bool,
    closing: bool,
}

/// Storage problems are reported and survived: losing a history row must not stop browsing.
fn log<T, E: std::fmt::Display>(what: &str, result: std::result::Result<T, E>) -> Option<T> {
    result.map_err(|e| eprintln!("{what}: {e}")).ok()
}

impl App {
    fn new(dir: &Path, class: &HSTRING, open: Option<String>) -> std::result::Result<Self, String> {
        let store = Store::open(&dir.join("lumen.db")).map_err(|e| format!("lumen.db: {e}"))?;
        log("downloads", store.mark_interrupted());
        let settings = Settings::load(&dir.join("lumen-settings.json"));
        let dark = is_dark(&settings);
        let window = Window::create(class, settings.placement, dark).map_err(|e| e.message())?;
        window.set_timer(TIMER_SLEEP, SLEEP_CHECK_MS);
        let mut app = Self {
            dir: dir.into(),
            window,
            store,
            settings,
            env: None,
            ui: None,
            ui_ready: false,
            ui_crashes: 0,
            ui_focused: true,
            tabs: TabList::default(),
            slots: HashMap::new(),
            next_serial: 0,
            insets: Insets::default(),
            holes: vec![],
            fullscreen: false,
            before_fullscreen: None,
            find: None,
            prompts: vec![],
            waiting: HashMap::new(),
            next_prompt: 0,
            downloads: vec![],
            asking: VecDeque::new(),
            bookmarks_version: 0,
            sources: vec![],
            pressure: Pressure::Low,
            dirty: true,
            save_pending: false,
            last_push: Instant::now(),
            minimized: false,
            closing: false,
        };
        app.restore_session(open);
        Ok(app)
    }

    fn restore_session(&mut self, open: Option<String>) {
        let saved: Session = profile::read_json(&self.session_path()).unwrap_or_default();
        // After a crash the tabs come back even when restoring is switched off.
        if self.settings.restore_session || !saved.clean_exit {
            for tab in saved.tabs {
                let id = self.tabs.allocate_id();
                self.tabs.insert(tab.into_tab(id), None);
            }
        }
        let active = self.tabs.as_slice().get(saved.active).or(self.tabs.as_slice().first()).map(|t| t.id);
        if let Some(address) = open.filter(|o| !o.is_empty()) {
            let target = self.resolve(&address);
            self.open_tab(&target, false, None);
        } else if let Some(id) = active {
            self.activate(id);
        } else {
            self.open_tab(url::NEW_TAB, false, None);
        }
    }

    fn session_path(&self) -> PathBuf {
        self.dir.join("lumen-session.json")
    }

    fn resolve(&self, input: &str) -> String {
        url::resolve(input, &self.settings.search)
    }

    // --- events ---

    fn handle(&mut self, event: Event) {
        if self.closing {
            return;
        }
        match event {
            Event::Environment(Ok(env)) => self.on_environment(env),
            Event::Environment(Err(_)) | Event::UiCreated(Err(_)) => self.fail(ENGINE_MISSING),
            Event::UiCreated(Ok(view)) => self.on_ui_created(view),
            Event::ViewCreated { id, serial, view } => self.on_view_created(id, serial, view),
            Event::Tab(id, serial, e) => {
                if self.slots.get(&id).is_some_and(|s| s.serial == serial) {
                    self.on_tab(id, serial, e);
                } else {
                    refuse(e);
                }
            }
            Event::Message(msg) => self.on_message(msg),
            Event::DownloadChanged(id) => self.on_download_changed(&id),
            Event::Processes { ask, list } => self.reply_energy(ask, &list),
            Event::FocusMoved { ui } => self.ui_focused = ui,
            Event::Resized => self.on_resized(),
            Event::Moved => self.each_view(View::moved),
            Event::Focused => self.restore_focus(),
            Event::SystemThemeChanged => self.apply_theme(),
            Event::Timer(TIMER_SLEEP) => self.check_sleep(),
            Event::Timer(TIMER_SAVE) => {
                self.window.stop_timer(TIMER_SAVE);
                self.save_pending = false;
                self.save_session(false);
            }
            Event::Timer(TIMER_PUSH) => {
                self.window.stop_timer(TIMER_PUSH);
                self.push(true);
            }
            Event::Timer(_) => {}
            Event::OpenFromOutside(address) => {
                if !address.is_empty() {
                    let target = self.resolve(&address);
                    self.open_tab(&target, false, None);
                }
            }
            Event::UiCrashed => self.restart_ui(),
            Event::PathChosen { tab, request, path } => self.on_path_chosen(tab, request, path),
            Event::EngineLost => self.fail("The WebView2 engine stopped. Your tabs are saved; start Lumen again."),
            Event::Quit => self.quit(),
            Event::SessionEnding => self.save_all(true),
        }
    }

    fn fail(&mut self, message: &str) {
        self.save_all(false); // not a clean exit, so the tabs come back whatever the settings say
        self.closing = true;
        system::error_box(message);
        self.window.destroy();
    }

    fn save_all(&mut self, clean: bool) {
        let before = self.before_fullscreen.take();
        if before.is_none() {
            self.settings.placement = self.window.placement().or(self.settings.placement);
        }
        self.save_settings();
        self.save_session(clean);
    }

    fn quit(&mut self) {
        self.save_all(true);
        self.closing = true;
        for (_, request) in self.waiting.drain() {
            request.answer(false);
        }
        for item in &self.downloads {
            if matches!(item.handle.state(), "running" | "paused") {
                item.handle.cancel();
            }
        }
        self.each_view(View::close);
        self.window.destroy();
    }

    fn each_view(&self, f: impl Fn(&View)) {
        self.slots.values().filter_map(|s| s.view.as_ref()).chain(self.ui.as_ref()).for_each(f);
    }

    fn on_environment(&mut self, env: Environment) {
        self.env = Some(env);
        self.create_ui();
    }

    fn create_ui(&mut self) {
        let Some(env) = &self.env else { return };
        if env.create_view(self.window.hwnd, false, |v| post(Event::UiCreated(v))).is_err() {
            self.fail(ENGINE_MISSING);
        }
    }

    fn restart_ui(&mut self) {
        self.ui_crashes += 1;
        if self.ui_crashes > UI_CRASH_LIMIT {
            return self.fail("Lumen's window keeps failing. Your tabs are saved; start Lumen again.");
        }
        if let Some(ui) = self.ui.take() {
            ui.close();
        }
        self.ui_ready = false;
        self.holes.clear();
        self.create_ui();
    }

    fn on_ui_created(&mut self, view: View) {
        log("theme", view.configure_profile(is_dark(&self.settings), self.settings.tracking));
        view.set_bounds(self.window.ui_bounds(self.fullscreen));
        if view.start_ui().is_err() {
            return self.fail(ENGINE_MISSING);
        }
        self.ui = Some(view);
        if let Some(id) = self.tabs.active_id() {
            self.show(id);
        }
    }

    fn on_resized(&mut self) {
        let minimized = self.window.is_minimized();
        if minimized != self.minimized {
            self.minimized = minimized;
            // Nothing is on screen, so nothing needs to be drawn.
            for view in self.active_view().into_iter().chain(self.ui.as_ref()) {
                view.set_visible(!minimized);
            }
        }
        if !minimized {
            self.layout();
        }
        self.dirty = true;
    }

    /// Whether the active tab shows a web page rather than one of Lumen's own pages.
    fn shows_page(&self) -> bool {
        self.active_view().is_some()
    }

    fn layout(&self) {
        let Some(ui) = &self.ui else { return };
        ui.set_bounds(self.window.ui_bounds(self.fullscreen));
        let page = self.window.layout_page(self.insets, &self.holes, self.fullscreen, self.shows_page() && self.ui_ready);
        if let Some(view) = self.active_view() {
            view.set_bounds(page);
            view.moved();
        }
    }

    fn slot_view(&self, id: TabId) -> Option<&View> {
        self.slots.get(&id)?.view.as_ref()
    }
    fn active_view(&self) -> Option<&View> {
        self.slot_view(self.tabs.active_id()?)
    }

    fn restore_focus(&self) {
        match (self.ui_focused, self.active_view(), &self.ui) {
            (false, Some(page), _) => page.focus(),
            (_, _, Some(ui)) => ui.focus(),
            _ => {}
        }
    }

    fn ui_action(&mut self, what: UiAction) {
        let Some(ui) = &self.ui else { return };
        if what != UiAction::ToggleBookmarkBar {
            ui.focus();
        }
        ui.send(&Out::Ui { what });
    }

    fn notice(&self, what: &'static str, detail: impl Into<String>) {
        self.notice_from(false, what, detail);
    }

    fn notice_from(&self, private: bool, what: &'static str, detail: impl Into<String>) {
        if let Some(ui) = &self.ui {
            ui.send(&Out::Notice { what, detail: detail.into(), private });
        }
    }

    // --- saving and pushing state ---

    fn touch_session(&mut self) {
        self.dirty = true;
        // Setting a running timer would restart it, and a page that keeps changing its title
        // could then put off saving forever.
        if !std::mem::replace(&mut self.save_pending, true) {
            self.window.set_timer(TIMER_SAVE, SAVE_DELAY_MS);
        }
    }

    fn save_session(&self, clean: bool) {
        let session = Session::capture(self.tabs.iter(), self.tabs.active_id(), clean);
        log("session", profile::write_json(&self.session_path(), &session));
    }

    fn save_settings(&self) {
        log("settings", profile::write_json(&self.dir.join("lumen-settings.json"), &self.settings));
    }

    fn send_icon(&self, id: TabId) {
        if let (Some(ui), Some(tab)) = (&self.ui, self.tabs.get(id)) {
            ui.send(&Out::Icon { id, src: tab.favicon.as_deref() });
        }
    }

    /// Sends the current state to the interface, at most once per [`PUSH_INTERVAL`].
    fn push(&mut self, now: bool) {
        if !self.dirty || !self.ui_ready || self.closing {
            return;
        }
        if !now && self.last_push.elapsed() < PUSH_INTERVAL {
            return self.window.set_timer(TIMER_PUSH, PUSH_INTERVAL.as_millis() as u32);
        }
        let Some(ui) = &self.ui else { return };
        self.dirty = false;
        self.last_push = Instant::now();
        let tab = self.tabs.active();
        let view = self.active_view();
        let s = &self.settings;
        ui.send(&Out::State {
            tabs: self.tabs.iter().map(TabView::from).collect(),
            active: self.tabs.active_id(),
            can_back: view.is_some_and(View::can_back),
            can_forward: view.is_some_and(View::can_forward),
            bookmarked: tab.is_some_and(|t| self.store.is_bookmarked(&t.url).unwrap_or(false)),
            bookmarks_version: self.bookmarks_version,
            zoom: tab.map_or(1.0, |t| t.zoom),
            find: self.find,
            fullscreen: self.fullscreen,
            maximized: self.window.is_maximized(),
            pressure: self.pressure,
            reopenable: !self.tabs.closed().is_empty(),
            prompts: &self.prompts,
            downloads: self.downloads.iter().rev().map(live_view).collect(),
            settings: SettingsView {
                saver: s.saver,
                theme: s.theme,
                tracking: s.tracking,
                search: &s.search,
                language: &s.language,
                bookmark_bar: s.bookmark_bar,
                restore_session: s.restore_session,
                ask_where_to_save: s.ask_where_to_save,
                permissions: &s.permissions,
            },
            lang: language(&s.language),
            version: env!("CARGO_PKG_VERSION"),
        });
        let title = tab.map(|t| t.title.as_str()).filter(|t| !t.is_empty());
        self.window.set_title(&title.map_or("Lumen".into(), |t| format!("{t} - Lumen")));
    }
}

/// Answers requests that arrive after their tab is gone, so no page is left waiting.
fn refuse(event: TabEvent) {
    match event {
        TabEvent::NewWindow(r) => r.refuse(),
        TabEvent::Permission(r) => r.answer(false),
        TabEvent::Download(r) => r.cancel(),
        _ => {}
    }
}

fn live_view(d: &LiveItem) -> LiveDownload {
    let name = file_name(&d.row.path);
    LiveDownload {
        id: d.row.id.clone(),
        state: d.handle.state(),
        received: d.handle.received(),
        total: d.handle.total(),
        dangerous: url::is_dangerous_download(&name),
        can_resume: d.handle.can_resume(),
        name,
    }
}

fn file_name(path: &str) -> String {
    Path::new(path).file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn is_dark(settings: &Settings) -> bool {
    match settings.theme {
        Theme::Dark => true,
        Theme::Light => false,
        Theme::System => system::is_dark(),
    }
}

fn language(setting: &str) -> &'static str {
    let wanted = if setting == "system" { system::locale() } else { setting.to_string() };
    if wanted.starts_with("tr") {
        "tr"
    } else {
        "en"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_command_line() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(ToString::to_string));
        assert_eq!(parse(&[]), Options::default());
        assert_eq!(
            parse(&["--data-dir", "C:\\x", "--unknown", "example.com"]),
            Options { data_dir: Some("C:\\x".into()), url: Some("example.com".into()) }
        );
    }

    #[test]
    fn profiles_get_their_own_window_class() {
        assert_eq!(window_class(Path::new("C:\\A")), window_class(Path::new("c:\\a")));
        assert_ne!(window_class(Path::new("C:\\A")), window_class(Path::new("C:\\B")));
    }
}
