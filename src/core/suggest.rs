// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Address-bar suggestions from open tabs, bookmarks and history. Nothing is sent anywhere.
use super::store::{Bookmark, Visit};
use super::tabs::{Tab, TabId};
use super::url;
use serde::Serialize;
use std::collections::HashSet;

const LIMIT: usize = 8;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Suggestion {
    /// Press Enter: go to an address.
    Go { url: String },
    /// Press Enter: search the web.
    Search { text: String },
    /// Jump to a tab that is already open instead of opening the page twice.
    Tab { id: TabId, title: String, url: String },
    Bookmark { title: String, url: String },
    History { title: String, url: String },
}

fn matches(query: &str, title: &str, address: &str) -> bool {
    let haystack = format!("{title} {address}").to_lowercase();
    query.split_whitespace().all(|word| haystack.contains(word))
}

/// Prefix matches on the host rank first, because that is what people usually type.
fn starts_host(query: &str, address: &str) -> bool {
    url::host(address).starts_with(query)
}

pub fn suggest(input: &str, active: Option<&Tab>, tabs: &[Tab], marks: &[Bookmark], visits: &[Visit]) -> Vec<Suggestion> {
    let text = input.trim();
    if text.is_empty() {
        return vec![];
    }
    let query = text.to_lowercase();
    let target = url::resolve(text, "search:{0}");
    let first = if target.starts_with("search:") {
        Suggestion::Search { text: text.into() }
    } else {
        Suggestion::Go { url: target }
    };

    // A private tab must not surface in a normal one, or the other way round.
    let private = active.is_some_and(|t| t.private);
    let open = tabs
        .iter()
        .filter(|t| Some(t.id) != active.map(|a| a.id) && t.private == private && !url::is_internal(&t.url))
        .filter(|t| matches(&query, &t.title, &t.url))
        .map(|t| Suggestion::Tab { id: t.id, title: t.title.clone(), url: t.url.clone() });
    let saved = marks
        .iter()
        .filter(|b| matches(&query, &b.title, &b.url))
        .map(|b| Suggestion::Bookmark { title: b.title.clone(), url: b.url.clone() });
    let mut seen_before: Vec<_> = visits.iter().filter(|v| matches(&query, &v.title, &v.url)).collect();
    seen_before.sort_by_key(|v| (!starts_host(&query, &v.url), std::cmp::Reverse(v.visits)));
    let past = seen_before.into_iter().map(|v| Suggestion::History { title: v.title.clone(), url: v.url.clone() });

    let mut seen = HashSet::new();
    std::iter::once(first)
        .chain(open.take(3))
        .chain(saved.take(3))
        .chain(past)
        .filter(|s| match s {
            Suggestion::Tab { url, .. } | Suggestion::Bookmark { url, .. } | Suggestion::History { url, .. } => {
                seen.insert(url.trim_end_matches('/').to_string())
            }
            _ => true,
        })
        .take(LIMIT)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(url: &str, title: &str, visits: i64) -> Visit {
        Visit { url: url.into(), title: title.into(), visits, last: String::new() }
    }

    #[test]
    fn first_row_is_what_enter_does() {
        assert_eq!(suggest("rust lang", None, &[], &[], &[]), [Suggestion::Search { text: "rust lang".into() }]);
        assert_eq!(suggest("a.com", None, &[], &[], &[]), [Suggestion::Go { url: "https://a.com".into() }]);
        assert!(suggest("  ", None, &[], &[], &[]).is_empty());
    }

    #[test]
    fn deduplicates_and_prefers_open_tabs() {
        let tabs = [Tab { title: "GitHub".into(), ..Tab::new(7, "https://github.com/", false) }];
        let marks = [Bookmark { url: "https://github.com".into(), title: "GH".into(), folder: String::new() }];
        let got = suggest("github", None, &tabs, &marks, &[visit("https://github.com/", "GitHub", 9)]);
        assert_eq!(got.len(), 2);
        assert!(matches!(got[1], Suggestion::Tab { id: 7, .. }));
    }

    #[test]
    fn host_prefix_beats_visit_count() {
        let visits = [visit("https://news.com/git", "about git", 99), visit("https://git-scm.com/", "Git", 1)];
        let got = suggest("git", None, &[], &[], &visits);
        assert!(matches!(&got[1], Suggestion::History { url, .. } if url == "https://git-scm.com/"));
    }

    #[test]
    fn private_tabs_do_not_leak() {
        let tabs = [Tab { title: "secret".into(), ..Tab::new(1, "https://secret.com", true) }];
        assert_eq!(suggest("secret", None, &tabs, &[], &[]).len(), 1);
    }
}
