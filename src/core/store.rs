// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! SQLite storage for bookmarks, history and downloads. The schema is the one the earlier
//! C# version of Lumen used, so an existing `lumen.db` opens unchanged.
use super::url;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OpenFlags, Row};
use serde::Serialize;
use std::path::Path;

pub type Result<T> = rusqlite::Result<T>;
/// Longest stored favicon, as a data URL.
const MAX_ICON: usize = 48 * 1024;
const SCHEMA_VERSION: i64 = 1;
/// Seconds between the Windows epoch (1601) and the Unix epoch.
const WINDOWS_TO_UNIX_SECONDS: i64 = 11_644_473_600;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Visit {
    pub url: String,
    pub title: String,
    pub visits: i64,
    pub last: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Download {
    pub id: String,
    pub url: String,
    pub path: String,
    pub state: String,
    pub total: i64,
    pub started: String,
}

pub struct Store {
    db: Connection,
}

/// Fixed-width UTC timestamp, so text comparison is time comparison.
pub fn stamp(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.6f0Z").to_string()
}

fn like(text: &str) -> String {
    let escaped = text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    format!("%{escaped}%")
}

fn visit(r: &Row) -> Result<Visit> {
    Ok(Visit { url: r.get(0)?, title: r.get(1)?, visits: r.get(2)?, last: r.get(3)? })
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::prepare(Connection::open(path)?)
    }

    pub fn in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(3))?;
        db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < SCHEMA_VERSION {
            db.execute_batch(&format!(
                "CREATE TABLE IF NOT EXISTS bookmarks(
                   id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL,
                   folder TEXT NOT NULL DEFAULT '', created_utc TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS history(
                   id INTEGER PRIMARY KEY, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL,
                   visit_count INTEGER NOT NULL DEFAULT 1, last_visit_utc TEXT NOT NULL);
                 CREATE INDEX IF NOT EXISTS ix_history_last ON history(last_visit_utc DESC);
                 CREATE TABLE IF NOT EXISTS downloads(
                   id TEXT PRIMARY KEY, url TEXT NOT NULL, path TEXT NOT NULL, state TEXT NOT NULL,
                   total_bytes INTEGER NOT NULL DEFAULT 0, started_utc TEXT NOT NULL);
                 PRAGMA user_version = {SCHEMA_VERSION};"
            ))?;
        }
        // Outside the versioned schema: other builds that share the file simply ignore it.
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS favicons(host TEXT PRIMARY KEY, src TEXT NOT NULL, updated_utc TEXT NOT NULL)",
        )?;
        Ok(Self { db })
    }

    fn rows<T>(&self, sql: &str, args: impl rusqlite::Params, map: impl FnMut(&Row) -> Result<T>) -> Result<Vec<T>> {
        self.db.prepare_cached(sql)?.query_map(args, map)?.collect()
    }

    // --- history ---

    pub fn record_visit(&self, url: &str, title: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO history(url,title,visit_count,last_visit_utc) VALUES(?1,?2,1,?3)
             ON CONFLICT(url) DO UPDATE SET visit_count=visit_count+1, last_visit_utc=?3,
             title=CASE WHEN ?2<>'' THEN ?2 ELSE title END",
            params![url, title, stamp(Utc::now())],
        )?;
        Ok(())
    }

    /// Titles often arrive after the visit was recorded.
    pub fn update_title(&self, url: &str, title: &str) -> Result<()> {
        self.db.execute("UPDATE history SET title=?2 WHERE url=?1 AND ?2<>''", params![url, title])?;
        Ok(())
    }

    pub fn history(&self, query: &str, limit: u32) -> Result<Vec<Visit>> {
        self.rows(
            "SELECT url,title,visit_count,last_visit_utc FROM history
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\' ORDER BY last_visit_utc DESC LIMIT ?2",
            params![like(query.trim()), limit],
            visit,
        )
    }

    pub fn remove_visit(&self, url: &str) -> Result<()> {
        self.db.execute("DELETE FROM history WHERE url=?1", [url]).map(drop)
    }

    /// Site pictures go with the history: they also tell where the user has been.
    pub fn clear_history(&self, since: Option<DateTime<Utc>>) -> Result<()> {
        let since = since.map(stamp).unwrap_or_default();
        self.db.execute("DELETE FROM favicons WHERE updated_utc>=?1", [&since])?;
        self.db.execute("DELETE FROM history WHERE last_visit_utc>=?1", [&since]).map(drop)
    }

    // --- site pictures ---

    pub fn save_icon(&self, host: &str, src: &str) -> Result<()> {
        if host.is_empty() || src.len() > MAX_ICON {
            return Ok(());
        }
        self.db
            .execute("INSERT OR REPLACE INTO favicons(host,src,updated_utc) VALUES(?1,?2,?3)", params![host, src, stamp(Utc::now())])
            .map(drop)
    }

    /// `(host, data URL)` of the most recently seen sites.
    pub fn icons(&self) -> Result<Vec<(String, String)>> {
        self.rows("SELECT host,src FROM favicons ORDER BY updated_utc DESC LIMIT 400", [], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    /// Merges history from another browser. Importing twice never inflates the counts.
    pub fn import_history(&mut self, visits: &[Visit]) -> Result<usize> {
        let tx = self.db.transaction()?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO history(url,title,visit_count,last_visit_utc) VALUES(?1,?2,?3,?4)
                 ON CONFLICT(url) DO UPDATE SET visit_count=MAX(visit_count,?3),
                 last_visit_utc=MAX(last_visit_utc,?4), title=CASE WHEN title='' THEN ?2 ELSE title END",
            )?;
            for v in visits {
                insert.execute(params![v.url, v.title, v.visits.max(1), v.last])?;
            }
        }
        tx.commit()?;
        Ok(visits.len())
    }

    // --- bookmarks ---

    pub fn add_bookmark(&self, b: &Bookmark) -> Result<()> {
        let title = if b.title.trim().is_empty() { &b.url } else { &b.title };
        self.db.execute(
            "INSERT INTO bookmarks(url,title,folder,created_utc) VALUES(?1,?2,?3,?4)
             ON CONFLICT(url) DO UPDATE SET title=?2, folder=?3",
            params![b.url, title, b.folder, stamp(Utc::now())],
        )?;
        Ok(())
    }

    pub fn import_bookmarks(&mut self, items: &[Bookmark]) -> Result<usize> {
        self.db.execute_batch("BEGIN")?;
        let outcome = items.iter().try_for_each(|b| self.add_bookmark(b));
        self.db.execute_batch(if outcome.is_ok() { "COMMIT" } else { "ROLLBACK" })?;
        outcome.map(|()| items.len())
    }

    pub fn remove_bookmark(&self, url: &str) -> Result<()> {
        self.db.execute("DELETE FROM bookmarks WHERE url=?1", [url]).map(drop)
    }

    pub fn is_bookmarked(&self, url: &str) -> Result<bool> {
        self.db.query_row("SELECT EXISTS(SELECT 1 FROM bookmarks WHERE url=?1)", [url], |r| r.get(0))
    }

    pub fn bookmarks(&self, query: &str) -> Result<Vec<Bookmark>> {
        self.rows(
            "SELECT url,title,folder FROM bookmarks WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY folder, title COLLATE NOCASE",
            [like(query.trim())],
            |r| Ok(Bookmark { url: r.get(0)?, title: r.get(1)?, folder: r.get(2)? }),
        )
    }

    // --- downloads ---

    pub fn save_download(&self, d: &Download) -> Result<()> {
        self.db.execute(
            "INSERT INTO downloads(id,url,path,state,total_bytes,started_utc) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(id) DO UPDATE SET state=?4, total_bytes=?5, path=?3",
            params![d.id, d.url, d.path, d.state, d.total, d.started],
        )?;
        Ok(())
    }

    pub fn downloads(&self, limit: u32) -> Result<Vec<Download>> {
        self.rows(
            "SELECT id,url,path,state,total_bytes,started_utc FROM downloads ORDER BY started_utc DESC LIMIT ?1",
            params![limit],
            |r| {
                Ok(Download {
                    id: r.get(0)?,
                    url: r.get(1)?,
                    path: r.get(2)?,
                    state: r.get(3)?,
                    total: r.get(4)?,
                    started: r.get(5)?,
                })
            },
        )
    }

    /// Looks a download up by id, so the interface never supplies a path to open.
    pub fn download_path(&self, id: &str) -> Result<String> {
        self.db.query_row("SELECT path FROM downloads WHERE id=?1", [id], |r| r.get(0))
    }

    pub fn remove_download(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM downloads WHERE id=?1", [id]).map(drop)
    }

    pub fn clear_downloads(&self, since: Option<DateTime<Utc>>) -> Result<()> {
        self.db.execute("DELETE FROM downloads WHERE started_utc>=?1", [since.map(stamp).unwrap_or_default()]).map(drop)
    }

    /// A download still marked as running at startup was cut off by a crash or a power loss.
    pub fn mark_interrupted(&self) -> Result<()> {
        self.db
            .execute("UPDATE downloads SET state='interrupted' WHERE state IN ('running','paused','InProgress')", [])
            .map(drop)
    }
}

/// Chromium stores time as microseconds since 1601. Nonsense values become "now".
fn from_chromium_time(micros: i64) -> DateTime<Utc> {
    let now = Utc::now();
    DateTime::from_timestamp(micros / 1_000_000 - WINDOWS_TO_UNIX_SECONDS, 0)
        .filter(|t| *t <= now && *t > now - Duration::days(365 * 40))
        .unwrap_or(now)
}

/// Reads a *copy* of a Chrome or Edge `History` file. The caller makes and deletes the copy.
pub fn read_chromium_history(copy: &Path, limit: u32) -> Result<Vec<Visit>> {
    let db = Connection::open_with_flags(copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut query = db.prepare(
        "SELECT url, COALESCE(title,''), visit_count, last_visit_time FROM urls
         WHERE hidden=0 ORDER BY last_visit_time DESC LIMIT ?1",
    )?;
    let rows = query.query_map([limit], |r| {
        Ok(Visit { url: r.get(0)?, title: r.get(1)?, visits: r.get(2)?, last: stamp(from_chromium_time(r.get(3)?)) })
    })?;
    rows.filter(|r| r.as_ref().map_or(true, |v| url::is_web(&v.url))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(url: &str, title: &str) -> Bookmark {
        Bookmark { url: url.into(), title: title.into(), folder: String::new() }
    }

    #[test]
    fn counts_visits_and_searches_literally() {
        let s = Store::in_memory().unwrap();
        s.record_visit("https://a.com/100%_done", "").unwrap();
        s.record_visit("https://a.com/100%_done", "Done").unwrap();
        s.record_visit("https://b.com/1000", "Other").unwrap();
        let hit = s.history("100%_", 10).unwrap();
        assert_eq!((hit.len(), hit[0].visits, hit[0].title.as_str()), (1, 2, "Done"));
        assert_eq!(s.history("", 10).unwrap().len(), 2);
    }

    #[test]
    fn hostile_text_is_only_data() {
        let s = Store::in_memory().unwrap();
        let evil = "'); DROP TABLE history;--";
        s.record_visit("https://a.com", evil).unwrap();
        assert_eq!(s.history(evil, 5).unwrap().len(), 1);
    }

    #[test]
    fn clears_only_the_requested_range() {
        let mut s = Store::in_memory().unwrap();
        let old = Visit {
            url: "https://old.com".into(),
            title: "Old".into(),
            visits: 1,
            last: stamp(Utc::now() - Duration::days(3)),
        };
        s.import_history(&[old]).unwrap();
        s.record_visit("https://new.com", "New").unwrap();
        s.clear_history(Some(Utc::now() - Duration::hours(1))).unwrap();
        assert_eq!(s.history("", 9).unwrap().iter().map(|v| v.url.as_str()).collect::<Vec<_>>(), ["https://old.com"]);
        s.clear_history(None).unwrap();
        assert!(s.history("", 9).unwrap().is_empty());
    }

    #[test]
    fn importing_twice_changes_nothing() {
        let mut s = Store::in_memory().unwrap();
        let v = [Visit { url: "https://a.com".into(), title: "A".into(), visits: 7, last: stamp(Utc::now()) }];
        s.import_history(&v).unwrap();
        s.import_history(&v).unwrap();
        assert_eq!(s.history("", 9).unwrap()[0].visits, 7);
        s.import_bookmarks(&[mark("https://a.com", "A"), mark("https://a.com", "B")]).unwrap();
        assert_eq!(s.bookmarks("").unwrap(), [mark("https://a.com", "B")]);
    }

    #[test]
    fn bookmarks_toggle() {
        let s = Store::in_memory().unwrap();
        s.add_bookmark(&mark("https://a.com", " ")).unwrap();
        assert!(s.is_bookmarked("https://a.com").unwrap());
        assert_eq!(s.bookmarks("a.com").unwrap()[0].title, "https://a.com");
        s.remove_bookmark("https://a.com").unwrap();
        assert!(!s.is_bookmarked("https://a.com").unwrap());
    }

    #[test]
    fn unfinished_downloads_become_interrupted() {
        let s = Store::in_memory().unwrap();
        let d = |id: &str, state: &str| Download {
            id: id.into(),
            url: "https://a.com/f".into(),
            path: "C:\\f".into(),
            state: state.into(),
            total: 1,
            started: stamp(Utc::now()),
        };
        s.save_download(&d("1", "running")).unwrap();
        s.save_download(&d("2", "done")).unwrap();
        s.mark_interrupted().unwrap();
        let mut states: Vec<_> = s.downloads(9).unwrap().into_iter().map(|d| (d.id, d.state)).collect();
        states.sort();
        assert_eq!(states, [("1".into(), "interrupted".into()), ("2".into(), "done".into())]);
        assert_eq!(s.download_path("2").unwrap(), "C:\\f");
        assert!(s.download_path("nope").is_err());
    }

    #[test]
    fn stamps_match_the_csharp_format() {
        let t = DateTime::from_timestamp(1_700_000_000, 123_456_000).unwrap();
        assert_eq!(stamp(t), "2023-11-14T22:13:20.1234560Z");
    }

    #[test]
    fn reads_chromium_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("History");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE urls(url TEXT, title TEXT, visit_count INTEGER, last_visit_time INTEGER, hidden INTEGER);
             INSERT INTO urls VALUES('https://a.com','A',3,13344473600000000,0),('chrome://flags','F',1,1,0),
                                    ('https://h.com','H',1,1,1),('https://b.com',NULL,0,-5,0);",
        )
        .unwrap();
        drop(db);
        let got = read_chromium_history(&path, 10).unwrap();
        assert_eq!(got.iter().map(|v| v.url.as_str()).collect::<Vec<_>>(), ["https://a.com", "https://b.com"]);
        assert!(got[0].last.starts_with("2023-11-"));
    }

    #[test]
    fn site_pictures_follow_the_history() {
        let s = Store::in_memory().unwrap();
        s.save_icon("a.com", "data:1").unwrap();
        s.save_icon("a.com", "data:2").unwrap();
        s.save_icon("", "data:x").unwrap();
        s.save_icon("big.com", &"x".repeat(MAX_ICON + 1)).unwrap();
        assert_eq!(s.icons().unwrap(), [("a.com".to_string(), "data:2".to_string())]);
        s.clear_history(None).unwrap();
        assert!(s.icons().unwrap().is_empty());
    }
}
