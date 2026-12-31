// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! The main window: a normal resizable window whose title bar is drawn by the interface.
//!
//! Two layers fill it. The interface covers the whole client area; the page lives in a child
//! window above it (`host`). Menus and panels appear over a page by cutting holes into the
//! host's region, so pages never have to resize or repaint for them.
use crate::app::{self, Event};
use crate::core::profile::Placement;
use crate::ipc::{Hole, Insets};
use std::sync::atomic::{AtomicU32, Ordering};
use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, FillRect, GetMonitorInfoW, InvalidateRect,
    MonitorFromRect, MonitorFromWindow, ScreenToClient, SetWindowRgn, HDC, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTONULL, RGN_DIFF,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_DRAIN: u32 = WM_APP + 1;
pub const WM_LOW_MEMORY: u32 = WM_APP + 2;
pub const TIMER_SLEEP: usize = 1;
pub const TIMER_SAVE: usize = 2;
pub const TIMER_PUSH: usize = 3;
/// Longest address another copy of Lumen may hand over, in bytes.
const MAX_COPYDATA: u32 = 32 * 1024;
const COPYDATA_OPEN: usize = 0x4C55; // "LU"
const MIN_WIDTH: i32 = 520;
const MIN_HEIGHT: i32 = 360;
/// Strip above the interface where the window can be grabbed to resize it.
const TOP_GRIP: i32 = 4;

/// Window background (COLORREF), shown for a moment before the interface paints.
static BACKGROUND: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy)]
pub struct Window {
    pub hwnd: HWND,
    pub host: HWND,
}

fn instance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None) }.map(Into::into).unwrap_or_default()
}

/// Hands `url` to a running Lumen that uses the same profile. False when there is none.
pub fn forward_to_running(class: &HSTRING, url: &str) -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowW(class, None) else { return false };
        let data = COPYDATASTRUCT {
            dwData: COPYDATA_OPEN,
            cbData: url.len() as u32,
            lpData: url.as_ptr() as *mut _,
        };
        SendMessageW(hwnd, WM_COPYDATA, None, Some(LPARAM(&raw const data as isize)));
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

impl Window {
    pub fn create(class: &HSTRING, placement: Option<Placement>, dark: bool) -> Result<Self> {
        unsafe {
            let icon = LoadImageW(Some(instance()), PCWSTR(1 as _), IMAGE_ICON, 0, 0, LR_DEFAULTSIZE | LR_SHARED)?;
            let main = WNDCLASSW {
                lpfnWndProc: Some(main_proc),
                hInstance: instance(),
                hIcon: HICON(icon.0),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: PCWSTR(class.as_ptr()),
                ..Default::default()
            };
            RegisterClassW(&main);
            let host_class = w!("LumenPageHost");
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(host_proc), hInstance: instance(), lpszClassName: host_class, ..Default::default() });

            set_background(dark);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                w!("Lumen"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(instance()),
                None,
            )?;
            let host = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                host_class,
                None,
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(hwnd),
                None,
                Some(instance()),
                None,
            )?;
            let window = Self { hwnd, host };
            window.set_dark(dark);
            window.place(placement);
            Ok(window)
        }
    }

    /// Restores the last position if it is still on a connected monitor.
    fn place(&self, saved: Option<Placement>) {
        let scale = self.scale();
        let size = |v: i32| (f64::from(v) * scale) as i32;
        unsafe {
            let monitor = |m| {
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(m, &mut info);
                info.rcWork
            };
            let visible = saved.filter(|p| {
                let r = RECT { left: p.x, top: p.y, right: p.x + p.width, bottom: p.y + p.height };
                p.width >= MIN_WIDTH && p.height >= MIN_HEIGHT && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid()
            });
            let (x, y, w, h) = visible.map_or_else(
                || {
                    let area = monitor(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST));
                    let w = size(1320).min(area.right - area.left - size(48));
                    let h = size(860).min(area.bottom - area.top - size(48));
                    (area.left + (area.right - area.left - w) / 2, area.top + (area.bottom - area.top - h) / 2, w, h)
                },
                |p| (p.x, p.y, p.width, p.height),
            );
            let _ = SetWindowPos(self.hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE);
            let show = if saved.is_some_and(|p| p.maximized) { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
            let _ = ShowWindow(self.hwnd, show);
        }
    }

    pub fn placement(&self) -> Option<Placement> {
        let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
        unsafe { GetWindowPlacement(self.hwnd, &mut p) }.ok()?;
        let r = p.rcNormalPosition;
        // Workspace coordinates leave out a taskbar at the top or left; add it back.
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = unsafe { GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut info) };
        let (dx, dy) = (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top);
        Some(Placement {
            x: r.left + dx,
            y: r.top + dy,
            width: r.right - r.left,
            height: r.bottom - r.top,
            maximized: self.is_maximized(),
        })
    }

    pub fn scale(&self) -> f64 {
        f64::from(unsafe { GetDpiForWindow(self.hwnd) }.max(96)) / 96.0
    }

    pub fn client(&self) -> RECT {
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(self.hwnd, &mut r) };
        r
    }

    /// Where the interface goes: everything below the resize grip.
    pub fn ui_bounds(&self, fullscreen: bool) -> RECT {
        let c = self.client();
        let grip = if fullscreen || self.is_maximized() { 0 } else { TOP_GRIP };
        RECT { top: grip, ..c }
    }

    /// Moves the page area and cuts out the parts covered by menus. Returns the page size.
    pub fn layout_page(&self, insets: Insets, holes: &[Hole], fullscreen: bool, visible: bool) -> RECT {
        let scale = self.scale();
        let ui = self.ui_bounds(fullscreen);
        let px = |v: f64| (v * scale).round() as i32;
        let area = if fullscreen {
            ui
        } else {
            RECT {
                left: px(insets.left),
                top: ui.top + px(insets.top),
                right: (ui.right - px(insets.right)).max(px(insets.left)),
                bottom: (ui.bottom - px(insets.bottom)).max(ui.top + px(insets.top)),
            }
        };
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        unsafe {
            let radius = if fullscreen { 0 } else { px(insets.radius * 2.0) };
            // Round-rect regions exclude their last row and column.
            let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius, radius);
            for hole in holes.iter().filter(|_| !fullscreen) {
                let (x, y) = (px(hole.x) - area.left, px(hole.y) + ui.top - area.top);
                let r = px(hole.r * 2.0);
                let cut = CreateRoundRectRgn(x, y, x + px(hole.w) + 1, y + px(hole.h) + 1, r, r);
                CombineRgn(Some(region), Some(region), Some(cut), RGN_DIFF);
                let _ = DeleteObject(cut.into());
            }
            SetWindowRgn(self.host, Some(region), true); // the window owns the region now
            let show = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            let _ = SetWindowPos(self.host, Some(HWND_TOP), area.left, area.top, w, h, SWP_NOACTIVATE | show);
        }
        RECT { left: 0, top: 0, right: w, bottom: h }
    }

    pub fn set_title(&self, title: &str) {
        let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(title)) };
    }

    pub fn set_dark(&self, dark: bool) {
        set_background(dark);
        let flag = windows::core::BOOL::from(dark);
        unsafe {
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const flag).cast(), 4);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd) }.as_bool()
    }
    pub fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd) }.as_bool()
    }
    pub fn minimize(&self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_MINIMIZE) };
    }
    pub fn toggle_maximize(&self) {
        let _ = unsafe { ShowWindow(self.hwnd, if self.is_maximized() { SW_RESTORE } else { SW_MAXIMIZE }) };
    }
    pub fn set_timer(&self, id: usize, ms: u32) {
        unsafe { SetTimer(Some(self.hwnd), id, ms, None) };
    }
    pub fn stop_timer(&self, id: usize) {
        let _ = unsafe { KillTimer(Some(self.hwnd), id) };
    }
    pub fn destroy(&self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }

    /// Covers the monitor, or goes back to `restore`. Returns the placement to restore later.
    pub fn set_fullscreen(&self, on: bool, restore: Option<WINDOWPLACEMENT>) -> Option<WINDOWPLACEMENT> {
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32);
            if on {
                let mut saved = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(self.hwnd, &mut saved);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST), &mut info);
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (style & !WS_OVERLAPPEDWINDOW).0 as isize);
                let r = info.rcMonitor;
                let flags = SWP_FRAMECHANGED | SWP_NOOWNERZORDER;
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
                Some(saved)
            } else {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, (style | WS_OVERLAPPEDWINDOW).0 as isize);
                if let Some(p) = restore {
                    let _ = SetWindowPlacement(self.hwnd, &p);
                }
                let keep = SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
                let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, keep);
                None
            }
        }
    }
}

fn set_background(dark: bool) {
    // Same values as --frame in ui/style.css, as 0x00BBGGRR.
    BACKGROUND.store(if dark { 0x0020_201F } else { 0x00FD_E3D3 }, Ordering::Relaxed);
}

unsafe fn paint_background(hwnd: HWND, dc: HDC) {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    let brush = CreateSolidBrush(COLORREF(BACKGROUND.load(Ordering::Relaxed)));
    FillRect(dc, &r, brush);
    let _ = DeleteObject(brush.into());
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_ERASEBKGND {
        paint_background(hwnd, HDC(wp.0 as _));
        return LRESULT(1);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            // Keep the system borders (resizing, shadow, snapping) but drop the caption.
            let params = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
            let top = params.rgrc[0].top;
            let borderless = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0;
            if borderless {
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp);
            let dpi = GetDpiForWindow(hwnd);
            let frame = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
            // A maximized window hangs over the screen edge by the width of its frame.
            params.rgrc[0].top = top + if IsZoomed(hwnd).as_bool() { frame } else { 0 };
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let hit = DefWindowProcW(hwnd, msg, wp, lp);
            if hit.0 as u32 != HTCLIENT || IsZoomed(hwnd).as_bool() {
                return hit;
            }
            let mut p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
            let _ = ScreenToClient(hwnd, &mut p);
            LRESULT(if p.y < TOP_GRIP { HTTOP } else { HTCLIENT } as isize)
        }
        WM_GETMINMAXINFO => {
            let scale = f64::from(GetDpiForWindow(hwnd).max(96)) / 96.0;
            let info = &mut *(lp.0 as *mut MINMAXINFO);
            info.ptMinTrackSize =
                POINT { x: (f64::from(MIN_WIDTH) * scale) as i32, y: (f64::from(MIN_HEIGHT) * scale) as i32 };
            LRESULT(0)
        }
        WM_ERASEBKGND => {
            paint_background(hwnd, HDC(wp.0 as _));
            LRESULT(1)
        }
        WM_SIZE => {
            app::post(Event::Resized);
            LRESULT(0)
        }
        WM_MOVE => {
            app::post(Event::Moved);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            app::post(Event::Resized);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let result = DefWindowProcW(hwnd, msg, wp, lp);
            let (state, minimized) = (wp.0 & 0xFFFF, wp.0 >> 16 != 0);
            if state != 0 && !minimized {
                app::post(Event::Focused);
            }
            result
        }
        WM_SETFOCUS => {
            app::post(Event::Focused);
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            app::post(Event::SystemThemeChanged);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER => {
            app::post(Event::Timer(wp.0));
            LRESULT(0)
        }
        WM_LOW_MEMORY => {
            app::post(Event::Timer(TIMER_SLEEP));
            LRESULT(0)
        }
        WM_COPYDATA => {
            let data = &*(lp.0 as *const COPYDATASTRUCT);
            let sound = data.cbData == 0 || (!data.lpData.is_null() && data.cbData <= MAX_COPYDATA);
            if data.dwData == COPYDATA_OPEN && sound {
                let bytes = if data.cbData == 0 {
                    &[][..]
                } else {
                    std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)
                };
                app::post(Event::OpenFromOutside(String::from_utf8_lossy(bytes).into_owned()));
            }
            LRESULT(1)
        }
        WM_DRAIN => {
            app::drain();
            LRESULT(0)
        }
        WM_CLOSE => {
            app::post(Event::Quit);
            LRESULT(0)
        }
        WM_ENDSESSION if wp.0 != 0 => {
            // Windows is shutting down: there is no later, so handle it right now.
            app::post(Event::SessionEnding);
            app::drain();
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
