// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Small OS helpers: memory, theme, language, folders, shell and dialogs.
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL};
use windows::Win32::System::Memory::{CreateMemoryResourceNotification, LowMemoryResourceNotification};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, INFINITE, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_LocalAppData, FileSaveDialog, IFileSaveDialog, ILCreateFromPathW, ILFree,
    SHGetKnownFolderPath, SHOpenFolderAndSelectItems, ShellExecuteW, KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, SW_SHOWNORMAL};

/// Pause between two low-memory signals; the notification stays set while memory is low.
const LOW_MEMORY_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(20);

/// (total, available) physical memory in bytes; zeros when unknown.
pub fn memory() -> (u64, u64) {
    let mut s = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut s) } {
        Ok(()) => (s.ullTotalPhys, s.ullAvailPhys),
        Err(_) => (0, 0),
    }
}

/// Private working set of a process: the number Task Manager shows.
pub fn process_memory(pid: u32) -> Option<u64> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let read = GetProcessMemoryInfo(process, (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>(), size);
        let _ = CloseHandle(process);
        read.ok().map(|()| m.PrivateWorkingSetSize as u64)
    }
}

/// Calls `signal` from a background thread whenever Windows reports low memory.
pub fn watch_low_memory(signal: impl Fn() + Send + 'static) {
    std::thread::spawn(move || unsafe {
        // Without the notification the periodic check still covers memory pressure.
        let Ok(handle) = CreateMemoryResourceNotification(LowMemoryResourceNotification) else { return };
        loop {
            WaitForSingleObject(handle, INFINITE);
            signal();
            std::thread::sleep(LOW_MEMORY_COOLDOWN);
        }
    });
}

pub fn is_dark() -> bool {
    let (mut value, mut size) = (1u32, 4u32);
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast::<c_void>()),
            Some(&mut size),
        )
    };
    read.is_ok() && value == 0
}

/// Locale name such as "tr-TR".
pub fn locale() -> String {
    let mut buffer = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(&mut buffer) };
    String::from_utf16_lossy(&buffer[..(len.max(1) - 1) as usize])
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

pub fn local_app_data() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData)
}

pub fn downloads_folder() -> Option<PathBuf> {
    known_folder(&FOLDERID_Downloads)
}

pub fn open_file(path: &Path) {
    let file = HSTRING::from(path);
    unsafe { ShellExecuteW(None, w!("open"), &file, None, None, SW_SHOWNORMAL) };
}

pub fn show_in_folder(path: &Path) -> windows::core::Result<()> {
    unsafe {
        let item = ILCreateFromPathW(&HSTRING::from(path));
        if item.is_null() {
            return Err(windows::core::Error::from_thread());
        }
        let shown = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
        shown
    }
}

/// Asks where to save. `None` when the user cancels.
pub fn ask_save_path(owner: HWND, suggested: &Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
        let name = suggested.file_name().map(HSTRING::from).unwrap_or_default();
        dialog.SetFileName(&name).ok()?;
        dialog.Show(Some(owner)).ok()?;
        let raw: PWSTR = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

pub fn error_box(text: &str) {
    let text = HSTRING::from(text);
    unsafe { MessageBoxW(None, PCWSTR(text.as_ptr()), w!("Lumen"), MB_ICONERROR) };
}

pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            let digit = TABLE[(n >> (18 - 6 * i)) as usize & 63] as char;
            out.push(if i <= chunk.len() { digit } else { '=' });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_base64() {
        for (raw, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(base64(raw.as_bytes()), encoded);
        }
    }

    #[test]
    fn reads_the_machine() {
        let (total, available) = memory();
        assert!(total > 0 && available <= total);
        assert!(process_memory(std::process::id()).is_some_and(|m| m > 0));
        assert!(locale().len() >= 2);
    }
}
