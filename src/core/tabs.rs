// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Tab model: state, ordering, grouping and recently closed tabs.
use super::url;
use serde::{Deserialize, Serialize};
use std::time::Instant;

pub type TabId = u32;
const RECENTLY_CLOSED_LIMIT: usize = 25;

/// How "lit" a tab is. The interface draws this as the tab's lamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TabState {
    /// On screen.
    Active,
    /// In the background with a running renderer.
    Awake,
    /// Renderer suspended: memory can be paged out, no CPU use.
    Asleep,
    /// Renderer closed. Only the address, scroll position and zoom are kept.
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Group {
    Work,
    Reading,
    Shopping,
    Research,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub private: bool,
    pub state: TabState,
    pub last_active: Instant,
    pub pinned: bool,
    /// The user asked that this tab never sleeps.
    pub keep_awake: bool,
    pub group: Option<Group>,
    pub audible: bool,
    pub muted: bool,
    pub downloads: u32,
    /// Camera or microphone was granted to the current page.
    pub capturing: bool,
    pub loading: bool,
    /// The page holds typed text, so it may sleep but never be switched off.
    pub unsaved: bool,
    pub scroll_y: f64,
    pub zoom: f64,
    pub favicon: Option<String>,
}

impl Tab {
    pub fn new(id: TabId, url: &str, private: bool) -> Self {
        Self {
            id,
            url: url.into(),
            title: String::new(),
            private,
            state: TabState::Off,
            last_active: Instant::now(),
            pinned: false,
            keep_awake: false,
            group: None,
            audible: false,
            muted: false,
            downloads: 0,
            capturing: false,
            loading: false,
            unsaved: false,
            scroll_y: 0.0,
            zoom: 1.0,
            favicon: None,
        }
    }

    /// Why this tab must stay awake, or `None` when it may sleep.
    pub fn sleep_blocker(&self) -> Option<&'static str> {
        [
            (self.state == TabState::Active, "active"),
            (self.keep_awake, "keep-awake"),
            (self.audible, "audio"),
            (self.capturing, "capture"),
            (self.downloads > 0, "download"),
            (self.loading, "loading"),
            (url::is_internal(&self.url), "internal"),
        ]
        .into_iter()
        .find_map(|(blocked, why)| blocked.then_some(why))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub keep_awake: bool,
    #[serde(default)]
    pub group: Option<Group>,
    #[serde(default)]
    pub scroll_y: f64,
    #[serde(default = "one")]
    pub zoom: f64,
}

fn one() -> f64 {
    1.0
}

impl From<&Tab> for SavedTab {
    fn from(t: &Tab) -> Self {
        Self {
            url: t.url.clone(),
            title: t.title.clone(),
            pinned: t.pinned,
            keep_awake: t.keep_awake,
            group: t.group,
            scroll_y: t.scroll_y,
            zoom: t.zoom,
        }
    }
}

impl SavedTab {
    pub fn into_tab(self, id: TabId) -> Tab {
        Tab {
            title: self.title,
            pinned: self.pinned,
            keep_awake: self.keep_awake,
            group: self.group,
            scroll_y: self.scroll_y,
            zoom: if self.zoom.is_finite() { self.zoom.clamp(0.25, 5.0) } else { 1.0 },
            ..Tab::new(id, &self.url, false)
        }
    }
}

/// The open tabs, in display order: pinned first, then groups kept together.
#[derive(Default)]
pub struct TabList {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    closed: Vec<SavedTab>,
    next_id: TabId,
}

impl TabList {
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Tab> {
        self.tabs.iter()
    }
    pub fn len(&self) -> usize {
        self.tabs.len()
    }
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }
    pub fn as_slice(&self) -> &[Tab] {
        &self.tabs
    }
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }
    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }
    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }
    pub fn active(&self) -> Option<&Tab> {
        self.get(self.active?)
    }
    fn index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn allocate_id(&mut self) -> TabId {
        self.next_id += 1;
        self.next_id
    }

    /// Adds a tab, right after `opener` when given, otherwise at the end of its section.
    pub fn insert(&mut self, tab: Tab, opener: Option<TabId>) {
        let at = opener.and_then(|o| self.index(o)).map_or(self.tabs.len(), |i| i + 1);
        self.tabs.insert(at, tab);
        self.normalize();
    }

    /// Marks a tab as the one on screen and returns the tab that was active before it.
    pub fn activate(&mut self, id: TabId) -> Option<TabId> {
        self.index(id)?;
        let previous = self.active.filter(|p| *p != id);
        if let Some(t) = previous.and_then(|p| self.get_mut(p)) {
            t.last_active = Instant::now();
            if t.state == TabState::Active {
                t.state = TabState::Awake;
            }
        }
        self.active = Some(id);
        previous
    }

    /// Removes a tab. Returns it together with the tab to show next, if it was active.
    pub fn remove(&mut self, id: TabId) -> Option<(Tab, Option<TabId>)> {
        let i = self.index(id)?;
        let tab = self.tabs.remove(i);
        if !tab.private && !url::is_internal(&tab.url) {
            self.closed.push(SavedTab::from(&tab));
            if self.closed.len() > RECENTLY_CLOSED_LIMIT {
                self.closed.remove(0);
            }
        }
        let next = (self.active == Some(id)).then(|| {
            self.active = None;
            self.tabs.get(i.min(self.tabs.len().saturating_sub(1))).map(|t| t.id)
        });
        Some((tab, next.flatten()))
    }

    pub fn pop_closed(&mut self) -> Option<SavedTab> {
        self.closed.pop()
    }
    pub fn closed(&self) -> &[SavedTab] {
        &self.closed
    }
    pub fn forget_closed(&mut self) {
        self.closed.clear();
    }

    /// Moves a tab to where `target` is. Pinned and unpinned tabs do not mix.
    pub fn move_to(&mut self, id: TabId, target: TabId) {
        let (Some(from), Some(to)) = (self.index(id), self.index(target)) else { return };
        if self.tabs[from].pinned != self.tabs[to].pinned {
            return;
        }
        let group = self.tabs[to].group;
        let tab = Tab { group, ..self.tabs.remove(from) };
        self.tabs.insert(to, tab);
        self.normalize();
    }

    pub fn set_pinned(&mut self, id: TabId, pinned: bool) {
        if let Some(t) = self.get_mut(id) {
            t.pinned = pinned;
            t.group = t.group.filter(|_| !pinned);
        }
        self.normalize();
    }

    pub fn set_group(&mut self, id: TabId, group: Option<Group>) {
        if let Some(t) = self.get_mut(id) {
            t.group = group;
            t.pinned = t.pinned && group.is_none();
        }
        self.normalize();
    }

    /// The neighbour `step` positions away, wrapping around.
    pub fn neighbour(&self, step: isize) -> Option<TabId> {
        let i = self.index(self.active?)? as isize;
        let n = self.tabs.len() as isize;
        self.tabs.get((i + step).rem_euclid(n) as usize).map(|t| t.id)
    }

    /// Pinned first; each group sits where its first tab is. Order is otherwise preserved.
    fn normalize(&mut self) {
        let rank = |i: usize, t: &Tab| match (t.pinned, t.group) {
            (true, _) => (0, i),
            (_, Some(g)) => (1, self.tabs.iter().position(|o| !o.pinned && o.group == Some(g)).unwrap_or(i)),
            _ => (1, i),
        };
        let mut keyed: Vec<_> = self.tabs.iter().enumerate().map(|(i, t)| (rank(i, t), t.clone())).collect();
        keyed.sort_by_key(|(key, _)| *key);
        self.tabs = keyed.into_iter().map(|(_, t)| t).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: u32) -> TabList {
        let mut l = TabList::default();
        for _ in 0..n {
            let id = l.allocate_id();
            l.insert(Tab::new(id, &format!("https://{id}.com"), false), None);
        }
        l
    }
    fn ids(l: &TabList) -> Vec<TabId> {
        l.iter().map(|t| t.id).collect()
    }

    #[test]
    fn opens_next_to_opener() {
        let mut l = list(3);
        let id = l.allocate_id();
        l.insert(Tab::new(id, "https://x.com", false), Some(1));
        assert_eq!(ids(&l), [1, 4, 2, 3]);
    }

    #[test]
    fn pinned_tabs_stay_in_front() {
        let mut l = list(4);
        l.set_pinned(3, true);
        assert_eq!(ids(&l), [3, 1, 2, 4]);
        l.move_to(4, 3);
        assert_eq!(ids(&l), [3, 1, 2, 4], "unpinned tab cannot enter the pinned block");
        l.set_pinned(3, false);
        assert_eq!(ids(&l), [3, 1, 2, 4]);
    }

    #[test]
    fn groups_stay_together_and_dragging_joins_them() {
        let mut l = list(5);
        l.set_group(2, Some(Group::Work));
        l.set_group(5, Some(Group::Work));
        assert_eq!(ids(&l), [1, 2, 5, 3, 4]);
        l.move_to(1, 5);
        assert_eq!(l.get(1).unwrap().group, Some(Group::Work));
        assert_eq!(ids(&l), [2, 5, 1, 3, 4]);
    }

    #[test]
    fn closing_active_tab_selects_a_neighbour() {
        let mut l = list(3);
        l.activate(3);
        assert_eq!(l.remove(3).unwrap().1, Some(2));
        l.activate(1);
        assert_eq!(l.remove(2).unwrap().1, None, "closing a background tab keeps the active one");
        assert_eq!(l.remove(1).unwrap().1, None);
        assert!(l.is_empty() && l.active_id().is_none());
    }

    #[test]
    fn private_and_internal_tabs_are_not_reopenable() {
        let mut l = list(1);
        let p = l.allocate_id();
        l.insert(Tab::new(p, "https://secret.com", true), None);
        let s = l.allocate_id();
        l.insert(Tab::new(s, url::NEW_TAB, false), None);
        l.remove(p);
        l.remove(s);
        assert!(l.pop_closed().is_none());
        l.remove(1);
        assert_eq!(l.pop_closed().unwrap().url, "https://1.com");
    }

    #[test]
    fn neighbours_wrap() {
        let mut l = list(3);
        l.activate(3);
        assert_eq!((l.neighbour(1), l.neighbour(-1)), (Some(1), Some(2)));
    }

    #[test]
    fn restored_zoom_is_sane() {
        let saved: SavedTab = serde_json::from_str(r#"{"url":"https://a.com","title":"","zoom":900}"#).unwrap();
        assert_eq!(saved.into_tab(1).zoom, 5.0);
    }
}
