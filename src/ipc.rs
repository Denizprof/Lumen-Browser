// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Messages between Lumen's own interface and the browser. Web pages have no access to this
//! channel: `IsWebMessageEnabled` is off for every tab.
use crate::core::policy::{Pressure, Saver};
use crate::core::profile::{Theme, Tracking};
use crate::core::tabs::{Group, Tab, TabId, TabState};
use crate::core::url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Distances from the window edges to the page, in CSS pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub struct Insets {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub radius: f64,
}

/// A part of the interface that lies over the page, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Hole {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub r: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Zoom {
    In,
    Out,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Range {
    Hour,
    Day,
    Week,
    Month,
    All,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Msg {
    Ready,
    Layout { insets: Insets, holes: Vec<Hole> },
    // window
    Minimize,
    Maximize,
    CloseWindow,
    Fullscreen,
    // tabs
    NewTab { #[serde(default)] private: bool },
    Close { id: Option<TabId> },
    CloseOthers { id: TabId },
    Activate { id: TabId },
    Cycle { step: isize },
    Nth { n: usize },
    Move { id: TabId, target: TabId },
    Pin { id: TabId, on: bool },
    KeepAwake { id: TabId, on: bool },
    Mute { id: TabId, on: bool },
    Group { id: TabId, group: Option<Group> },
    Duplicate { id: TabId },
    Sleep { id: TabId },
    SleepAll,
    Reopen,
    // navigation
    Go { text: String, #[serde(default)] new_tab: bool, #[serde(default)] private: bool },
    OpenPage { page: String },
    Back,
    Forward,
    Reload { #[serde(default)] hard: bool },
    Stop,
    Zoom { how: Zoom },
    Print,
    DevTools,
    FocusPage,
    FocusUi,
    // interface-only actions reached from the keyboard
    Ui { what: UiAction },
    // find
    Find { text: String },
    FindStep { back: bool },
    FindStop,
    // data
    Bookmark,
    RemoveBookmark { url: String },
    RemoveVisit { url: String },
    Clear { range: Range, history: bool, downloads: bool, cookies: bool, cache: bool },
    DownloadOpen { id: String },
    DownloadShow { id: String },
    DownloadPause { id: String, on: bool },
    DownloadCancel { id: String },
    DownloadForget { id: String },
    Permission { id: u32, allow: bool },
    ForgetPermission { key: String },
    Set { change: Change },
    /// Asks for data; answered with [`Out::Reply`] carrying the same `id`.
    Ask { id: u32, what: Ask },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiAction {
    FocusAddress,
    OpenFind,
    ToggleBookmarkBar,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "q", rename_all = "snake_case")]
pub enum Ask {
    Suggest { text: String },
    History { query: String },
    Bookmarks { query: String },
    Downloads,
    Energy,
    Icons,
    Sources,
    Import { index: usize, history: bool, bookmarks: bool },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Saver(Saver),
    Theme(Theme),
    Tracking(Tracking),
    Search(String),
    Language(String),
    BookmarkBar(bool),
    RestoreSession(bool),
    AskWhereToSave(bool),
}

#[derive(Serialize)]
pub struct TabView<'a> {
    pub id: TabId,
    pub title: &'a str,
    pub url: &'a str,
    pub host: String,
    pub state: TabState,
    pub private: bool,
    pub pinned: bool,
    pub keep_awake: bool,
    pub group: Option<Group>,
    pub audible: bool,
    pub muted: bool,
    pub loading: bool,
    /// Why the tab cannot sleep right now.
    pub blocker: Option<&'static str>,
}

impl<'a> From<&'a Tab> for TabView<'a> {
    fn from(t: &'a Tab) -> Self {
        Self {
            id: t.id,
            title: &t.title,
            url: &t.url,
            host: url::host(&t.url),
            state: t.state,
            private: t.private,
            pinned: t.pinned,
            keep_awake: t.keep_awake,
            group: t.group,
            audible: t.audible,
            muted: t.muted,
            loading: t.loading,
            blocker: t.sleep_blocker(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Prompt {
    pub id: u32,
    pub tab: TabId,
    pub kind: &'static str,
    pub origin: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct LiveDownload {
    pub id: String,
    pub name: String,
    pub state: &'static str,
    pub received: i64,
    pub total: i64,
    pub dangerous: bool,
    pub can_resume: bool,
}

#[derive(Serialize)]
pub struct SettingsView<'a> {
    pub saver: Saver,
    pub theme: Theme,
    pub tracking: Tracking,
    pub search: &'a str,
    pub language: &'a str,
    pub bookmark_bar: bool,
    pub restore_session: bool,
    pub ask_where_to_save: bool,
    pub permissions: &'a BTreeMap<String, bool>,
}

#[derive(Serialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Out<'a> {
    State {
        tabs: Vec<TabView<'a>>,
        active: Option<TabId>,
        can_back: bool,
        can_forward: bool,
        bookmarked: bool,
        bookmarks_version: u32,
        zoom: f64,
        find: Option<(i32, i32)>,
        fullscreen: bool,
        maximized: bool,
        pressure: Pressure,
        reopenable: bool,
        prompts: &'a [Prompt],
        downloads: Vec<LiveDownload>,
        settings: SettingsView<'a>,
        lang: &'static str,
        version: &'static str,
    },
    Icon { id: TabId, src: Option<&'a str> },
    Ui { what: UiAction },
    Notice { what: &'static str, detail: String, private: bool },
    Reply { id: u32, data: serde_json::Value },
}

/// Keyboard shortcuts, shared by pages and the interface. `None` leaves the key to the page.
pub fn shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<Msg> {
    const TAB: u32 = 0x09;
    const LEFT: u32 = 0x25;
    const RIGHT: u32 = 0x27;
    const PAGE_UP: u32 = 0x21;
    const PAGE_DOWN: u32 = 0x22;
    const F4: u32 = 0x73;
    const F5: u32 = 0x74;
    const F6: u32 = 0x75;
    const F11: u32 = 0x7A;
    const F12: u32 = 0x7B;
    const NUM_0: u32 = 0x60;
    const NUM_PLUS: u32 = 0x6B;
    const NUM_MINUS: u32 = 0x6D;
    const OEM_PLUS: u32 = 0xBB;
    const OEM_MINUS: u32 = 0xBD;
    let page = |name: &str| Some(Msg::OpenPage { page: name.into() });
    let ui = |what| Some(Msg::Ui { what });

    // AltGr arrives as Ctrl+Alt and types characters such as @ on many layouts.
    if ctrl && alt {
        return None;
    }
    if alt {
        return match vk {
            LEFT => Some(Msg::Back),
            RIGHT => Some(Msg::Forward),
            0x44 => ui(UiAction::FocusAddress), // Alt+D
            _ => None,
        };
    }
    if !ctrl {
        return match vk {
            F5 => Some(Msg::Reload { hard: shift }),
            F6 => ui(UiAction::FocusAddress),
            F11 => Some(Msg::Fullscreen),
            F12 => Some(Msg::DevTools),
            _ => None,
        };
    }
    let letter = char::from_u32(vk).filter(char::is_ascii_alphanumeric);
    match (letter, shift) {
        (Some('T'), false) => return Some(Msg::NewTab { private: false }),
        (Some('T'), true) => return Some(Msg::Reopen),
        (Some('N'), true) => return Some(Msg::NewTab { private: true }),
        (Some('W'), false) => return Some(Msg::Close { id: None }),
        (Some('W'), true) => return Some(Msg::CloseWindow),
        (Some('L'), false) => return ui(UiAction::FocusAddress),
        (Some('F'), false) => return ui(UiAction::OpenFind),
        (Some('B'), true) => return ui(UiAction::ToggleBookmarkBar),
        (Some('R'), hard) => return Some(Msg::Reload { hard }),
        (Some('D'), false) => return Some(Msg::Bookmark),
        (Some('H'), false) => return page("history"),
        (Some('J'), false) => return page("downloads"),
        (Some('O'), true) => return page("bookmarks"),
        (Some('E'), true) => return page("energy"),
        (Some('S'), true) => return Some(Msg::SleepAll),
        (Some('P'), false) => return Some(Msg::Print),
        (Some('I'), true) => return Some(Msg::DevTools),
        (Some('0'), false) => return Some(Msg::Zoom { how: Zoom::Reset }),
        (Some(d @ '1'..='9'), false) => return Some(Msg::Nth { n: d as usize - '0' as usize }),
        _ => {}
    }
    match vk {
        TAB => Some(Msg::Cycle { step: if shift { -1 } else { 1 } }),
        PAGE_UP => Some(Msg::Cycle { step: -1 }),
        PAGE_DOWN => Some(Msg::Cycle { step: 1 }),
        F4 => Some(Msg::Close { id: None }),
        F5 => Some(Msg::Reload { hard: true }),
        NUM_PLUS | OEM_PLUS => Some(Msg::Zoom { how: Zoom::In }),
        NUM_MINUS | OEM_MINUS => Some(Msg::Zoom { how: Zoom::Out }),
        NUM_0 => Some(Msg::Zoom { how: Zoom::Reset }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interface_messages() {
        let parse = |s: &str| serde_json::from_str::<Msg>(s).unwrap();
        assert_eq!(parse(r#"{"t":"go","text":"a.com"}"#), Msg::Go { text: "a.com".into(), new_tab: false, private: false });
        assert_eq!(parse(r#"{"t":"close","id":null}"#), Msg::Close { id: None });
        assert_eq!(parse(r#"{"t":"set","change":{"theme":"dark"}}"#), Msg::Set { change: Change::Theme(Theme::Dark) });
        assert_eq!(
            parse(r#"{"t":"ask","id":4,"what":{"q":"history","query":"x"}}"#),
            Msg::Ask { id: 4, what: Ask::History { query: "x".into() } }
        );
        assert!(serde_json::from_str::<Msg>(r#"{"t":"format_disk"}"#).is_err());
    }

    #[test]
    fn maps_shortcuts() {
        let key = |c: char| c as u32;
        assert_eq!(shortcut(key('T'), true, false, false), Some(Msg::NewTab { private: false }));
        assert_eq!(shortcut(key('T'), true, true, false), Some(Msg::Reopen));
        assert_eq!(shortcut(key('3'), true, false, false), Some(Msg::Nth { n: 3 }));
        assert_eq!(shortcut(0x25, false, false, true), Some(Msg::Back));
        assert_eq!(shortcut(key('T'), false, false, false), None, "plain typing belongs to the page");
        assert_eq!(shortcut(key('Q'), true, false, true), None, "AltGr+Q types @");
        assert_eq!(shortcut(key('C'), true, false, false), None);
    }
}
