// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Tabs and the views behind them, including sleep.
use super::*;

impl App {
    // --- tabs and views ---

    /// Opens an address in a new tab and shows it.
    pub(super) fn open_tab(&mut self, address: &str, private: bool, opener: Option<TabId>) {
        let id = self.tabs.allocate_id();
        self.tabs.insert(Tab::new(id, address, private), opener);
        self.activate(id);
    }

    pub(super) fn activate(&mut self, id: TabId) {
        if self.tabs.get(id).is_none() {
            return;
        }
        if self.fullscreen && self.tabs.active_id() != Some(id) {
            self.set_fullscreen(false);
        }
        if self.tabs.active_id() != Some(id) {
            self.stop_find(); // while the page that was searched is still the active one
        }
        if let Some(previous) = self.tabs.activate(id) {
            if let Some(slot) = self.slots.get(&previous) {
                // Without a view it is still being created, and stays awake like any other tab.
                if let Some(view) = &slot.view {
                    view.set_visible(false);
                }
            } else if let Some(t) = self.tabs.get_mut(previous) {
                t.state = TabState::Off;
            }
        }
        self.paint_frame();
        self.show(id);
        self.touch_session();
    }

    /// Puts the active tab on screen, creating its view if it is off.
    pub(super) fn show(&mut self, id: TabId) {
        let Some(tab) = self.tabs.get_mut(id) else { return };
        tab.state = TabState::Active;
        let (address, scroll) = (tab.url.clone(), tab.scroll_y);
        if self.ui.is_none() {
            return; // shown once the interface exists
        }
        if let Some(view) = self.slot_view(id) {
            view.set_visible(!self.minimized);
            self.layout();
            view.focus();
        } else if url::is_internal(&address) {
            self.layout();
            if address == url::NEW_TAB && self.ui_ready {
                self.ui_action(UiAction::FocusAddress);
            } else if let Some(ui) = &self.ui {
                ui.focus();
            }
        } else if !self.slots.contains_key(&id) {
            self.create_view(id, Pending::Navigate(address), (scroll > 0.0).then_some(scroll));
            self.layout();
        }
        self.dirty = true;
    }

    pub(super) fn create_view(&mut self, id: TabId, pending: Pending, restore_scroll: Option<f64>) {
        let (Some(env), Some(tab)) = (&self.env, self.tabs.get(id)) else { return };
        self.next_serial += 1;
        let serial = self.next_serial;
        let created = env.create_view(self.window.host, tab.private, move |view| {
            post(Event::ViewCreated { id, serial, view });
        });
        let slot = Slot { serial, view: None, pending: Some(pending), restore_scroll, last_recorded: String::new() };
        if let Some(old) = self.slots.insert(id, slot).and_then(|s| s.view) {
            old.close();
        }
        if let Err(e) = created {
            post(Event::ViewCreated { id, serial, view: Err(e) });
        }
    }

    pub(super) fn on_view_created(&mut self, id: TabId, serial: u32, view: Result<View>) {
        let current = self.slots.get(&id).is_some_and(|s| s.serial == serial);
        let ready = view.and_then(|v| v.start_page(id, serial).map(|()| v));
        let view = match ready {
            Ok(v) if current => v,
            Ok(stale) => return stale.close(),
            Err(e) => {
                eprintln!("view: {e}");
                if current {
                    self.drop_view(id);
                    if let Some(t) = self.tabs.get_mut(id) {
                        t.state = TabState::Off;
                    }
                    self.notice("page-failed", "");
                }
                return;
            }
        };
        let (Some(slot), Some(tab)) = (self.slots.get_mut(&id), self.tabs.get(id)) else { return view.close() };
        if tab.private {
            // The normal profile is configured once through the interface view.
            log("theme", view.configure_profile(is_dark(&self.settings), self.settings.tracking));
        }
        if tab.zoom != 1.0 {
            view.set_zoom(tab.zoom);
        }
        view.set_muted(tab.muted);
        let pending = slot.pending.take();
        slot.view = Some(view.clone());
        let started = match pending {
            Some(Pending::Navigate(address)) => view.navigate(&address),
            Some(Pending::Popup(request)) => request.accept(&view),
            None => Ok(()),
        };
        if started.is_err() {
            self.notice("bad-address", self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default());
        }
        if self.tabs.active_id() == Some(id) {
            self.layout();
            view.set_visible(!self.minimized);
            view.focus();
        } else {
            view.set_visible(false);
        }
        self.dirty = true;
    }

    /// Closes a tab's renderer but keeps the tab.
    pub(super) fn drop_view(&mut self, id: TabId) {
        if let Some(slot) = self.slots.remove(&id) {
            if let Some(Pending::Popup(request)) = slot.pending {
                request.refuse();
            }
            if let Some(view) = slot.view {
                view.close();
            }
        }
        self.drop_prompts(id);
        if let Some(t) = self.tabs.get_mut(id) {
            (t.audible, t.loading, t.capturing) = (false, false, false);
        }
        self.dirty = true;
    }

    pub(super) fn drop_prompts(&mut self, id: TabId) {
        let (gone, kept) = std::mem::take(&mut self.prompts).into_iter().partition(|p| p.tab == id);
        self.prompts = kept;
        let gone: Vec<Prompt> = gone;
        for request in gone.iter().filter_map(|p| self.waiting.remove(&p.id)) {
            request.answer(false);
        }
    }

    pub(super) fn close_tab(&mut self, id: TabId) {
        if self.fullscreen && self.tabs.active_id() == Some(id) {
            self.set_fullscreen(false);
        }
        self.drop_view(id);
        let Some((_, next)) = self.tabs.remove(id) else { return };
        self.forget_private_downloads();
        if self.tabs.is_empty() {
            self.open_tab(url::NEW_TAB, false, None);
        } else if let Some(next) = next {
            self.find = None;
            self.activate(next);
        }
        self.touch_session();
    }

    pub(super) fn navigate(&mut self, id: TabId, address: &str) {
        let Some(tab) = self.tabs.get_mut(id) else { return };
        if url::is_internal(address) {
            let blank = Tab::new(id, address, tab.private);
            *tab = Tab { pinned: tab.pinned, group: tab.group, ..blank };
            self.drop_view(id);
            self.send_icon(id);
            self.show(id);
        } else if let Some(view) = self.slot_view(id) {
            if view.navigate(address).is_err() {
                return self.notice("bad-address", address);
            }
            view.focus();
        } else {
            if let Some(tab) = self.tabs.get_mut(id) {
                (tab.url, tab.scroll_y) = (address.into(), 0.0);
            }
            self.drop_view(id);
            self.show(id);
        }
        self.touch_session();
    }

    pub(super) fn on_tab(&mut self, id: TabId, serial: u32, event: TabEvent) {
        self.dirty = true;
        let is_active = self.tabs.active_id() == Some(id);
        let Some(tab) = self.tabs.get_mut(id) else { return refuse(event) };
        match event {
            TabEvent::Refresh => {}
            TabEvent::Title(title) => {
                tab.title = title;
                if !tab.private && url::is_web(&tab.url) {
                    log("history", self.store.update_title(&tab.url, &tab.title));
                }
                self.touch_session();
            }
            TabEvent::Source { url: address, new_document } => {
                // A failed start or a pop-up that has not navigated yet reports about:blank.
                if address != "about:blank" || tab.url.is_empty() {
                    if new_document && address != tab.url {
                        // Both belonged to the page before.
                        tab.scroll_y = 0.0;
                        tab.title.clear();
                    }
                    tab.url = address;
                }
                if !new_document {
                    self.record_visit(id); // in-page navigation, as single-page sites do it
                }
                self.touch_session();
            }
            TabEvent::Loading => {
                (tab.loading, tab.capturing, tab.unsaved) = (true, false, false);
                self.drop_prompts(id);
                if is_active {
                    self.find = None;
                }
            }
            TabEvent::Loaded { ok } => {
                tab.loading = false;
                let scroll = self.slots.get_mut(&id).and_then(|s| s.restore_scroll.take());
                if let (Some(y), Some(view)) = (scroll, self.slot_view(id)) {
                    view.scroll_to(y);
                }
                if ok {
                    let title = self.slot_view(id).map(View::title);
                    if let (Some(title), Some(tab)) = (title, self.tabs.get_mut(id)) {
                        tab.title = title;
                    }
                    self.record_visit(id);
                }
            }
            TabEvent::Blocked(target) => self.notice("blocked", target),
            TabEvent::Audio(on) => tab.audible = on,
            TabEvent::Icon(src) => {
                if let (false, Some(src)) = (tab.private, &src) {
                    log("icons", self.store.save_icon(&url::host(&tab.url), src));
                }
                tab.favicon = src;
                self.send_icon(id);
            }
            TabEvent::Zoom(z) => {
                tab.zoom = z;
                self.touch_session();
            }
            TabEvent::Fullscreen(on) => {
                if is_active {
                    self.set_fullscreen(on);
                }
            }
            TabEvent::Found(index, count) => {
                if is_active && self.find.is_some() {
                    self.find = Some((index, count));
                }
            }
            TabEvent::NewWindow(request) => self.on_new_window(id, request),
            TabEvent::Permission(request) => self.on_permission(id, request),
            TabEvent::Download(request) => self.on_download(id, request),
            TabEvent::Probed { scroll, unsaved } => {
                (tab.scroll_y, tab.unsaved) = (scroll, unsaved);
                if tab.sleep_blocker().is_none() {
                    if let Some(view) = self.slot_view(id) {
                        view.suspend(id, serial);
                    }
                }
            }
            TabEvent::Suspended(ok) => {
                if ok && tab.state == TabState::Awake {
                    tab.state = TabState::Asleep;
                }
            }
            TabEvent::CloseRequested => self.close_tab(id),
            TabEvent::Crashed => {
                self.drop_view(id);
                if let Some(t) = self.tabs.get_mut(id) {
                    t.state = TabState::Off;
                }
                self.notice("crashed", "");
                self.layout();
            }
        }
    }

    pub(super) fn record_visit(&mut self, id: TabId) {
        let (Some(tab), Some(slot)) = (self.tabs.get(id), self.slots.get_mut(&id)) else { return };
        let page = tab.url.split('#').next().unwrap_or("");
        if tab.private || !url::is_web(page) || slot.last_recorded == page {
            return;
        }
        slot.last_recorded = page.into();
        log("history", self.store.record_visit(page, &tab.title));
    }

    pub(super) fn on_new_window(&mut self, opener: TabId, request: NewWindow) {
        if !request.by_user {
            let private = self.tabs.get(opener).is_some_and(|t| t.private);
            self.notice_from(private, "popup", request.url.clone());
            return request.refuse();
        }
        if !url::page_may_navigate(&request.url) && !request.url.is_empty() {
            return request.refuse();
        }
        let private = self.tabs.get(opener).is_some_and(|t| t.private);
        let id = self.tabs.allocate_id();
        let background = request.background;
        let mut tab = Tab::new(id, &request.url, private);
        tab.state = TabState::Awake;
        self.tabs.insert(tab, Some(opener));
        self.create_view(id, Pending::Popup(request), None);
        if !background {
            self.activate(id);
        }
        self.touch_session();
    }

    // --- sleeping ---

    pub(super) fn check_sleep(&mut self) {
        let (total, available) = system::memory();
        let pressure = Pressure::classify(total, available);
        self.dirty |= pressure != self.pressure;
        self.pressure = pressure;
        let rules = self.settings.saver.rules();
        for action in policy::evaluate(self.tabs.as_slice(), &rules, pressure, Instant::now()) {
            match action {
                Action::Sleep(id) => self.sleep(id),
                Action::SwitchOff(id) => {
                    self.drop_view(id);
                    if let Some(t) = self.tabs.get_mut(id) {
                        t.state = TabState::Off;
                    }
                }
            }
        }
    }

    pub(super) fn sleep(&mut self, id: TabId) {
        let awake = self.tabs.get(id).is_some_and(|t| t.state == TabState::Awake && t.sleep_blocker().is_none());
        if let (true, Some(slot)) = (awake, self.slots.get(&id)) {
            if let Some(view) = &slot.view {
                view.probe(id, slot.serial);
            }
        }
    }
}
