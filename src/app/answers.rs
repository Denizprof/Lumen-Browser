// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Data for Lumen's own pages.
use super::*;

impl App {
    // --- answers to the interface ---

    pub(super) fn answer(&mut self, id: u32, what: Ask) {
        let data = match what {
            Ask::Suggest { text } => {
                let marks = log("bookmarks", self.store.bookmarks("")).unwrap_or_default();
                let visits = log("history", self.store.history("", 2000)).unwrap_or_default();
                json!(suggest::suggest(&text, self.tabs.active(), self.tabs.as_slice(), &marks, &visits))
            }
            Ask::History { query } => json!(log("history", self.store.history(&query, 500))),
            Ask::Bookmarks { query } => json!(log("bookmarks", self.store.bookmarks(&query))),
            Ask::Downloads => json!(log("downloads", self.store.downloads(300))),
            Ask::Icons => json!(log("icons", self.store.icons())),
            Ask::Sources => {
                self.sources = system::local_app_data().map(|d| profile::import_sources(&d)).unwrap_or_default();
                json!(self.sources)
            }
            Ask::Import { index, history, bookmarks } => self.import(index, history, bookmarks),
            Ask::Energy => {
                let asked = self.env.as_ref().map(|e| e.processes(move |list| post(Event::Processes { ask: id, list })));
                if matches!(asked, Some(Ok(()))) {
                    return;
                }
                serde_json::Value::Null
            }
        };
        self.reply(id, data);
    }

    pub(super) fn reply(&self, id: u32, data: serde_json::Value) {
        if let Some(ui) = &self.ui {
            ui.send(&Out::Reply { id, data });
        }
    }

    pub(super) fn import(&mut self, index: usize, history: bool, bookmarks: bool) -> serde_json::Value {
        let Some(source) = self.sources.get(index).cloned() else { return json!({ "ok": false }) };
        let marks = if bookmarks { profile::read_bookmarks(&source) } else { vec![] };
        self.bookmarks_version += 1;
        self.dirty = true;
        let marks = log("import", self.store.import_bookmarks(&marks));
        let visits = if history { log("import", profile::read_history(&source, &self.dir)) } else { Some(vec![]) };
        let visits = visits.and_then(|v| log("import", self.store.import_history(&v)));
        json!({ "ok": marks.is_some() && visits.is_some(), "bookmarks": marks.unwrap_or(0), "history": visits.unwrap_or(0) })
    }

    pub(super) fn reply_energy(&self, ask: u32, list: &[Process]) {
        let frames: HashMap<u32, TabId> = self
            .slots
            .iter()
            .filter_map(|(id, s)| Some((s.view.as_ref()?.main_frame()?, *id)))
            .collect();
        let ui_frame = self.ui.as_ref().and_then(View::main_frame);
        let own = system::process_memory(std::process::id()).unwrap_or(0);
        let mut total = own;
        let rows: Vec<_> = list
            .iter()
            .map(|p| {
                let bytes = system::process_memory(p.pid).unwrap_or(0);
                total += bytes;
                let tabs: Vec<_> = p.frames.iter().filter_map(|f| frames.get(f)).collect();
                let kind = if p.frames.iter().any(|f| Some(*f) == ui_frame) { "interface" } else { p.kind };
                json!({ "kind": kind, "tabs": tabs, "bytes": bytes })
            })
            .chain(std::iter::once(json!({ "kind": "lumen", "tabs": [], "bytes": own })))
            .collect();
        let (machine, available) = system::memory();
        let engine = self.env.as_ref().map(Environment::version);
        self.reply(
            ask,
            json!({ "total": total, "rows": rows, "machine": machine, "available": available, "engine": engine }),
        );
    }
}
