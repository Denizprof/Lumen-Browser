// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Requests from pages: permissions and downloads.
use super::*;

impl App {
    // --- permissions ---

    pub(super) fn on_permission(&mut self, id: TabId, request: PermissionRequest) {
        let private = self.tabs.get(id).is_some_and(|t| t.private);
        let key = format!("{}|{}", request.kind, request.origin);
        if request.origin.is_empty() {
            return request.answer(false);
        }
        if let Some(allow) = self.settings.permissions.get(&key).copied().filter(|_| !private) {
            return self.settle_permission(id, request, allow);
        }
        self.next_prompt += 1;
        let prompt = Prompt { id: self.next_prompt, tab: id, kind: request.kind, origin: request.origin.clone() };
        self.waiting.insert(prompt.id, request);
        self.prompts.push(prompt);
    }

    pub(super) fn settle_permission(&mut self, tab: TabId, request: PermissionRequest, allow: bool) {
        if allow && matches!(request.kind, "camera" | "microphone") {
            if let Some(t) = self.tabs.get_mut(tab) {
                t.capturing = true;
            }
        }
        request.answer(allow);
    }

    pub(super) fn answer_permission(&mut self, id: u32, allow: bool) {
        let Some(i) = self.prompts.iter().position(|p| p.id == id) else { return };
        let prompt = self.prompts.remove(i);
        let Some(request) = self.waiting.remove(&id) else { return };
        if self.tabs.get(prompt.tab).is_some_and(|t| !t.private) {
            self.settings.permissions.insert(format!("{}|{}", prompt.kind, prompt.origin), allow);
            self.save_settings();
        }
        self.settle_permission(prompt.tab, request, allow);
    }

    // --- downloads ---

    pub(super) fn on_download(&mut self, tab: TabId, request: DownloadRequest) {
        if self.settings.ask_where_to_save {
            self.asking.push_back((tab, request)); // `drain` shows the dialog
        } else {
            let path = request.path.clone();
            self.start_download(tab, request, path);
        }
    }

    pub(super) fn on_path_chosen(&mut self, tab: TabId, request: DownloadRequest, path: Option<PathBuf>) {
        match path {
            Some(p) if self.tabs.get(tab).is_some() => {
                self.start_download(tab, request, p.to_string_lossy().into_owned());
            }
            _ => request.cancel(),
        }
    }

    fn start_download(&mut self, tab: TabId, request: DownloadRequest, path: String) {
        let private = self.tabs.get(tab).is_some_and(|t| t.private);
        let now = store::stamp(chrono::Utc::now());
        let row = Download {
            id: format!("{now}-{}", self.downloads.len()),
            url: request.url.clone(),
            path: path.clone(),
            state: "running".into(),
            total: 0,
            started: now,
        };
        let Some(handle) = log("download", request.start(&row.id, &path)) else { return };
        if !private {
            log("downloads", self.store.save_download(&row));
        }
        if let Some(t) = self.tabs.get_mut(tab) {
            t.downloads += 1;
        }
        self.notice("download-started", file_name(&path));
        self.downloads.push(LiveItem { row, handle, tab, private });
    }

    pub(super) fn on_download_changed(&mut self, id: &str) {
        self.dirty = true;
        let Some(item) = self.downloads.iter_mut().find(|d| d.row.id == id) else { return };
        let state = item.handle.state();
        if state == item.row.state {
            return;
        }
        let is_live = |s: &str| matches!(s, "running" | "paused");
        let (was_live, live) = (is_live(&item.row.state), is_live(state));
        item.row = Download { state: state.into(), total: item.handle.received(), ..item.row.clone() };
        if !item.private {
            log("downloads", self.store.save_download(&item.row));
        }
        let (tab, name) = (item.tab, file_name(&item.row.path));
        if live && !was_live {
            if let Some(t) = self.tabs.get_mut(tab) {
                t.downloads += 1; // resumed after an interruption
            }
        }
        if was_live && !live {
            if let Some(t) = self.tabs.get_mut(tab) {
                t.downloads = t.downloads.saturating_sub(1);
            }
            match state {
                "done" => self.notice("download-done", name),
                "interrupted" => self.notice("download-failed", name),
                _ => {}
            }
            self.forget_private_downloads();
        }
    }

    /// Once the last private tab is closed, finished private downloads leave the list.
    pub(super) fn forget_private_downloads(&mut self) {
        if !self.tabs.iter().any(|t| t.private) {
            self.downloads.retain(|d| !d.private || matches!(d.handle.state(), "running" | "paused"));
        }
    }

    pub(super) fn with_download(&self, id: &str, f: impl FnOnce(&DownloadHandle)) {
        if let Some(d) = self.downloads.iter().find(|d| d.row.id == id) {
            f(&d.handle);
        }
    }

    pub(super) fn download_path(&self, id: &str) -> Option<PathBuf> {
        let live = self.downloads.iter().find(|d| d.row.id == id).map(|d| d.row.path.clone());
        live.or_else(|| self.store.download_path(id).ok()).map(PathBuf::from)
    }

    pub(super) fn open_download(&self, id: &str) {
        match self.download_path(id) {
            // Programs are only shown in their folder; starting one stays a deliberate act.
            Some(p) if p.exists() && url::is_dangerous_download(&file_name(&p.to_string_lossy())) => {
                log("show", system::show_in_folder(&p));
            }
            Some(p) if p.exists() => system::open_file(&p),
            _ => self.notice("file-missing", ""),
        }
    }
}
