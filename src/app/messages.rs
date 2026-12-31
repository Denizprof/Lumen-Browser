// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! What the interface asks the browser to do.
use super::*;

impl App {
    // --- interface messages ---

    pub(super) fn on_message(&mut self, msg: Msg) {
        self.dirty = true;
        let active = self.tabs.active_id();
        match msg {
            Msg::Ready => self.on_ui_ready(),
            Msg::Layout { insets, holes } => {
                (self.insets, self.holes) = (insets, holes);
                self.layout();
            }
            Msg::Minimize => self.window.minimize(),
            Msg::Maximize => self.window.toggle_maximize(),
            Msg::CloseWindow => post(Event::Quit),
            Msg::Fullscreen => {
                let on = !self.fullscreen;
                if let (false, Some(view)) = (on, self.active_view()) {
                    view.leave_fullscreen();
                }
                self.set_fullscreen(on);
            }

            Msg::NewTab { private } => self.open_tab(url::NEW_TAB, private, None),
            Msg::Close { id } => {
                if let Some(id) = id.or(active) {
                    self.close_tab(id);
                }
            }
            Msg::CloseOthers { id } => {
                self.activate(id);
                let others: Vec<_> = self.tabs.iter().filter(|t| t.id != id && !t.pinned).map(|t| t.id).collect();
                others.into_iter().for_each(|o| self.close_tab(o));
            }
            Msg::Activate { id } => self.activate(id),
            Msg::Cycle { step } => {
                if let Some(id) = self.tabs.neighbour(step) {
                    self.activate(id);
                }
            }
            Msg::Nth { n } => {
                // Ctrl+9 is the last tab, as in other browsers.
                let all = self.tabs.as_slice();
                if let Some(id) = (if n == 9 { all.last() } else { all.get(n.wrapping_sub(1)) }).map(|t| t.id) {
                    self.activate(id);
                }
            }
            Msg::Move { id, target } => {
                self.tabs.move_to(id, target);
                self.touch_session();
            }
            Msg::Pin { id, on } => {
                self.tabs.set_pinned(id, on);
                self.touch_session();
            }
            Msg::Group { id, group } => {
                self.tabs.set_group(id, group);
                self.touch_session();
            }
            Msg::KeepAwake { id, on } => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.keep_awake = on;
                }
                self.touch_session();
            }
            Msg::Mute { id, on } => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.muted = on;
                }
                if let Some(view) = self.slot_view(id) {
                    view.set_muted(on);
                }
            }
            Msg::Duplicate { id } => {
                if let Some((address, private)) = self.tabs.get(id).map(|t| (t.url.clone(), t.private)) {
                    self.open_tab(&address, private, Some(id));
                }
            }
            Msg::Sleep { id } => self.sleep(id),
            Msg::SleepAll => {
                let all: Vec<_> = self.tabs.iter().map(|t| t.id).collect();
                all.into_iter().for_each(|id| self.sleep(id));
            }
            Msg::Reopen => {
                if let Some(saved) = self.tabs.pop_closed() {
                    let id = self.tabs.allocate_id();
                    self.tabs.insert(SavedTab::into_tab(saved, id), None);
                    self.activate(id);
                }
            }

            Msg::Go { text, new_tab, private } => {
                let target = self.resolve(&text);
                match active {
                    Some(id) if !new_tab => self.navigate(id, &target),
                    _ => {
                        // Whatever is opened from a private tab stays private.
                        let private = private || self.tabs.active().is_some_and(|t| t.private);
                        self.open_tab(&target, private, active);
                    }
                }
            }
            Msg::OpenPage { page } => self.open_page(&format!("{}{page}", url::INTERNAL)),
            Msg::Back => self.with_active(View::back),
            Msg::Forward => self.with_active(View::forward),
            Msg::Reload { hard } => match (self.active_view(), active) {
                (Some(view), _) => view.reload(hard),
                (None, Some(id)) => self.show(id), // a crashed page has no view left
                _ => {}
            },
            Msg::Stop => self.with_active(View::stop),
            Msg::Print => self.with_active(View::print),
            Msg::DevTools => self.with_active(View::dev_tools),
            Msg::Zoom { how } => {
                if let Some((zoom, view)) = active.and_then(|id| Some((self.tabs.get(id)?.zoom, self.slot_view(id)?))) {
                    let next = match how {
                        Zoom::In => zoom + ZOOM_STEP,
                        Zoom::Out => zoom - ZOOM_STEP,
                        Zoom::Reset => 1.0,
                    };
                    let next = (next.clamp(0.25, 5.0) * 100.0).round() / 100.0;
                    view.set_zoom(next);
                    // WebView2 reports only zooming done by the user, not this call.
                    if let Some(t) = active.and_then(|id| self.tabs.get_mut(id)) {
                        t.zoom = next;
                    }
                    self.touch_session();
                }
            }
            Msg::FocusPage => self.with_active(View::focus),
            Msg::FocusUi => {
                if let Some(ui) = &self.ui {
                    ui.focus();
                }
            }
            Msg::Ui { what: UiAction::OpenFind } if !self.shows_page() => {}
            Msg::Ui { what } => self.ui_action(what),

            Msg::Find { text } => {
                if text.is_empty() {
                    self.stop_find();
                } else if let (Some(view), Some(env)) = (self.active_view(), &self.env) {
                    let started = view.find(env, &text);
                    self.find = log("find", started).map(|()| (0, 0));
                }
            }
            Msg::FindStep { back } => self.with_active(|v| v.find_step(back)),
            Msg::FindStop => {
                self.stop_find();
                self.with_active(View::focus);
            }

            Msg::Bookmark => self.toggle_bookmark(),
            Msg::RemoveBookmark { url } => {
                log("bookmarks", self.store.remove_bookmark(&url));
                self.bookmarks_version += 1;
            }
            Msg::RemoveVisit { url } => drop(log("history", self.store.remove_visit(&url))),
            Msg::Clear { range, history, downloads, cookies, cache } => {
                self.clear(range, history, downloads, cookies, cache);
            }
            Msg::DownloadOpen { id } => self.open_download(&id),
            Msg::DownloadShow { id } => {
                let shown = self.download_path(&id).filter(|p| p.exists()).map(|p| system::show_in_folder(&p));
                if !matches!(shown, Some(Ok(()))) {
                    self.notice("file-missing", "");
                }
            }
            Msg::DownloadPause { id, on } => self.with_download(&id, |h| h.pause(on)),
            Msg::DownloadCancel { id } => self.with_download(&id, DownloadHandle::cancel),
            Msg::DownloadForget { id } => {
                self.downloads.retain(|d| d.row.id != id || matches!(d.handle.state(), "running" | "paused"));
                log("downloads", self.store.remove_download(&id));
            }
            Msg::Permission { id, allow } => self.answer_permission(id, allow),
            Msg::ForgetPermission { key } => {
                self.settings.permissions.remove(&key);
                self.save_settings();
            }
            Msg::Set { change } => self.change_setting(change),
            Msg::Ask { id, what } => self.answer(id, what),
        }
    }

    pub(super) fn with_active(&self, f: impl FnOnce(&View)) {
        if let Some(view) = self.active_view() {
            f(view);
        }
    }

    pub(super) fn on_ui_ready(&mut self) {
        self.ui_ready = true;
        self.push(true);
        let ids: Vec<_> = self.tabs.iter().filter(|t| t.favicon.is_some()).map(|t| t.id).collect();
        ids.into_iter().for_each(|id| self.send_icon(id));
        self.layout();
        if self.tabs.active().is_some_and(|t| t.url == url::NEW_TAB) {
            self.ui_action(UiAction::FocusAddress);
        }
    }

    /// Shows one of Lumen's own pages, reusing a tab that already has it or an empty tab.
    pub(super) fn open_page(&mut self, address: &str) {
        let existing = self.tabs.iter().find(|t| t.url == address && !t.private).map(|t| t.id);
        let empty = self.tabs.active().filter(|t| t.url == url::NEW_TAB && !t.private).map(|t| t.id);
        match (existing, empty) {
            (Some(id), _) => self.activate(id),
            (None, Some(id)) => self.navigate(id, address),
            _ => self.open_tab(address, false, None),
        }
    }

    pub(super) fn set_fullscreen(&mut self, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        if on {
            // Remember the normal position now; the window rectangle is about to change.
            self.settings.placement = self.window.placement();
        }
        let saved = self.before_fullscreen.take();
        self.before_fullscreen = self.window.set_fullscreen(on, saved);
        self.layout();
        self.dirty = true;
    }

    pub(super) fn stop_find(&mut self) {
        if self.find.take().is_some() {
            self.with_active(View::find_stop);
        }
    }

    pub(super) fn toggle_bookmark(&mut self) {
        let Some(tab) = self.tabs.active().filter(|t| url::is_web(&t.url)) else { return };
        let saved = log("bookmarks", self.store.is_bookmarked(&tab.url)).unwrap_or(false);
        let result = if saved {
            self.store.remove_bookmark(&tab.url)
        } else {
            self.store.add_bookmark(&Bookmark { url: tab.url.clone(), title: tab.title.clone(), folder: String::new() })
        };
        self.bookmarks_version += 1;
        if log("bookmarks", result).is_some() {
            self.notice(if saved { "bookmark-removed" } else { "bookmark-added" }, "");
        }
    }

    pub(super) fn clear(&mut self, range: Range, history: bool, downloads: bool, cookies: bool, cache: bool) {
        let hours = match range {
            Range::Hour => Some(1),
            Range::Day => Some(24),
            Range::Week => Some(24 * 7),
            Range::Month => Some(24 * 28),
            Range::All => None,
        };
        let since = hours.map(|h| chrono::Utc::now() - chrono::Duration::hours(h));
        let mut ok = true;
        if history {
            ok &= log("history", self.store.clear_history(since)).is_some();
            self.tabs.forget_closed();
        }
        if downloads {
            ok &= log("downloads", self.store.clear_downloads(since)).is_some();
            self.downloads.retain(|d| matches!(d.handle.state(), "running" | "paused"));
        }
        if let Some(ui) = &self.ui {
            ok &= log("site data", ui.clear_data(since.map(|t| t.timestamp() as f64), cookies, cache)).is_some();
        }
        self.notice(if ok { "cleared" } else { "clear-failed" }, "");
    }

    pub(super) fn change_setting(&mut self, change: Change) {
        match change {
            Change::Saver(v) => self.settings.saver = v,
            Change::Theme(v) => self.settings.theme = v,
            Change::Tracking(v) => self.settings.tracking = v,
            Change::Search(v) if url::is_search_template(&v) => self.settings.search = v,
            Change::Search(_) => return self.notice("bad-search", ""),
            Change::Language(v) => self.settings.language = v,
            Change::BookmarkBar(v) => self.settings.bookmark_bar = v,
            Change::RestoreSession(v) => self.settings.restore_session = v,
            Change::AskWhereToSave(v) => self.settings.ask_where_to_save = v,
        }
        self.save_settings();
        self.apply_theme();
    }

    /// The window frame is dark in the dark theme and around private tabs.
    pub(super) fn paint_frame(&self) {
        self.window.set_dark(is_dark(&self.settings) || self.tabs.active().is_some_and(|t| t.private));
    }

    pub(super) fn apply_theme(&mut self) {
        let dark = is_dark(&self.settings);
        self.paint_frame();
        let private = self.tabs.iter().filter(|t| t.private).filter_map(|t| self.slot_view(t.id));
        for view in self.ui.iter().chain(private) {
            log("theme", view.configure_profile(dark, self.settings.tracking));
        }
        self.dirty = true;
    }
}
