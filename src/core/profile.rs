// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Files in the profile folder (settings, session) and import from other browsers.
use super::policy::Saver;
use super::store::{self, Bookmark, Visit};
use super::tabs::{SavedTab, Tab};
use super::url;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

const IMPORT_LIMIT: u32 = 5000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tracking {
    Off,
    #[default]
    Balanced,
    Strict,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub saver: Saver,
    pub theme: Theme,
    pub tracking: Tracking,
    pub search: String,
    /// "system", "en" or "tr".
    pub language: String,
    pub bookmark_bar: bool,
    pub restore_session: bool,
    pub ask_where_to_save: bool,
    pub placement: Option<Placement>,
    /// `kind|origin` -> allowed. Asked once per site, editable in settings.
    pub permissions: BTreeMap<String, bool>,
}

pub const DEFAULT_SEARCH: &str = "https://duckduckgo.com/?q={0}";

impl Default for Settings {
    fn default() -> Self {
        Self {
            saver: Saver::default(),
            theme: Theme::default(),
            tracking: Tracking::default(),
            search: DEFAULT_SEARCH.into(),
            language: "system".into(),
            bookmark_bar: false,
            restore_session: true,
            ask_where_to_save: false,
            placement: None,
            permissions: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Self {
        let s: Self = read_json(path).unwrap_or_default();
        if url::is_search_template(&s.search) {
            s
        } else {
            Self { search: DEFAULT_SEARCH.into(), ..s }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub tabs: Vec<SavedTab>,
    pub active: usize,
    pub clean_exit: bool,
}

impl Session {
    /// Private tabs are never written to disk.
    pub fn capture<'a>(tabs: impl Iterator<Item = &'a Tab>, active: Option<u32>, clean_exit: bool) -> Self {
        let kept: Vec<_> = tabs.filter(|t| !t.private).collect();
        let active = kept.iter().position(|t| Some(t.id) == active).unwrap_or(0);
        Self { tabs: kept.into_iter().map(SavedTab::from).collect(), active, clean_exit }
    }
}

/// Missing or damaged files read as `None`; they must never stop the browser from starting.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Writes to a temporary file first, so a crash never leaves half a file behind.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, serde_json::to_vec(value)?)?;
    fs::rename(tmp, path)
}

// --- import ---

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Source {
    pub browser: String,
    pub profile: String,
    #[serde(skip)]
    pub dir: PathBuf,
}

/// Chrome and Edge profiles of the current user that have something to import.
pub fn import_sources(local_app_data: &Path) -> Vec<Source> {
    [("Chrome", "Google/Chrome/User Data"), ("Edge", "Microsoft/Edge/User Data")]
        .into_iter()
        .flat_map(|(browser, rel)| {
            let root = local_app_data.join(rel);
            let mut found: Vec<_> = fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.join("Bookmarks").is_file() || p.join("History").is_file())
                .map(|dir| Source {
                    browser: browser.into(),
                    profile: dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                    dir,
                })
                .collect();
            found.sort_by(|a, b| a.profile.cmp(&b.profile));
            found
        })
        .collect()
}

pub fn read_bookmarks(source: &Source) -> Vec<Bookmark> {
    let Some(json) = read_json::<serde_json::Value>(&source.dir.join("Bookmarks")) else { return vec![] };
    parse_bookmarks(&json)
}

fn parse_bookmarks(json: &serde_json::Value) -> Vec<Bookmark> {
    let mut out = Vec::new();
    for root in json["roots"].as_object().into_iter().flat_map(|o| o.values()) {
        walk(root, "", true, &mut out);
    }
    out
}

fn walk(node: &serde_json::Value, folder: &str, top: bool, out: &mut Vec<Bookmark>) {
    let name = node["name"].as_str().unwrap_or("");
    if let (Some("url"), Some(link)) = (node["type"].as_str(), node["url"].as_str()) {
        // Bookmarklets (javascript:) and browser pages are left behind.
        if url::is_web(link) {
            out.push(Bookmark { url: link.into(), title: name.into(), folder: folder.into() });
        }
        return;
    }
    let path = match (top || name.is_empty(), folder.is_empty()) {
        (true, _) => folder.to_string(),
        (_, true) => name.to_string(),
        _ => format!("{folder}/{name}"),
    };
    for child in node["children"].as_array().into_iter().flatten() {
        walk(child, &path, false, out);
    }
}

/// The browser may be running and holding its file, so a temporary copy is read and then deleted.
pub fn read_history(source: &Source, temp_dir: &Path) -> io::Result<Vec<Visit>> {
    let from = source.dir.join("History");
    if !from.is_file() {
        return Ok(vec![]);
    }
    let copy = temp_dir.join(format!("import-{}.db", std::process::id()));
    fs::copy(from, &copy)?;
    let result = store::read_chromium_history(&copy, IMPORT_LIMIT).map_err(io::Error::other);
    fs::remove_file(copy)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let s = Settings { theme: Theme::Dark, saver: Saver::Maximum, ..Settings::default() };
        write_json(&path, &s).unwrap();
        assert_eq!(Settings::load(&path), s);
        fs::write(&path, "{\"theme\":").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        fs::write(&path, r#"{"theme":"dark","search":"http://evil/{0}"}"#).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!((loaded.theme, loaded.search.as_str()), (Theme::Dark, DEFAULT_SEARCH));
    }

    #[test]
    fn sessions_leave_private_tabs_out() {
        let tabs = [
            Tab::new(1, "https://a.com", false),
            Tab::new(2, "https://secret.com", true),
            Tab::new(3, "https://b.com", false),
        ];
        let s = Session::capture(tabs.iter(), Some(3), true);
        assert_eq!(s.tabs.iter().map(|t| t.url.as_str()).collect::<Vec<_>>(), ["https://a.com", "https://b.com"]);
        assert_eq!(s.active, 1);
        assert_eq!(Session::capture(tabs.iter(), Some(2), true).active, 0);
    }

    #[test]
    fn imports_bookmark_folders_without_bookmarklets() {
        let json = serde_json::json!({"roots": {"bookmark_bar": {"name": "Bar", "children": [
            {"type": "url", "name": "A", "url": "https://a.com"},
            {"type": "url", "name": "Bad", "url": "javascript:alert(1)"},
            {"type": "folder", "name": "Dev", "children": [
                {"type": "folder", "name": "Rust", "children": [{"type": "url", "name": "B", "url": "https://b.com"}]}]}
        ]}, "sync_transaction_version": "1"}});
        let got = parse_bookmarks(&json);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].folder.as_str(), got[1].folder.as_str()), ("", "Dev/Rust"));
    }

    #[test]
    fn finds_browser_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Google/Chrome/User Data/Default");
        fs::create_dir_all(&p).unwrap();
        fs::create_dir_all(dir.path().join("Google/Chrome/User Data/Crashpad")).unwrap();
        fs::write(p.join("Bookmarks"), "{}").unwrap();
        let found = import_sources(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].browser.as_str(), found[0].profile.as_str()), ("Chrome", "Default"));
        assert!(read_bookmarks(&found[0]).is_empty());
        assert!(read_history(&found[0], dir.path()).unwrap().is_empty());
    }
}
