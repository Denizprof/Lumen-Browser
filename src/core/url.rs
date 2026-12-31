// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Denizprof. Additional terms: see NOTICE.
//! Turns address-bar text into a URL, vets navigations and checks download names.

/// Prefix of pages Lumen draws itself. They never get a renderer of their own.
pub const INTERNAL: &str = "lumen://";
pub const NEW_TAB: &str = "lumen://start";
pub const INTERNAL_PAGES: [&str; 6] = ["start", "history", "bookmarks", "downloads", "settings", "energy"];

const DANGEROUS_EXTENSIONS: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "vbe", "js", "jse", "wsf", "hta", "jar", "lnk", "reg",
    "dll", "msp", "cpl", "appx", "msix", "pif", "iso", "url", "msc", "chm",
    "application", "appref-ms", "settingcontent-ms", "wsh", "ws", "inf", "scf", "py", "pyw", "psm1", "gadget", "vhd",
    "vhdx", "img", "library-ms", "search-ms",
];

/// The lower-cased scheme of `scheme:rest`, or `None` when there is none.
pub fn scheme(url: &str) -> Option<String> {
    let (head, _) = url.split_once(':')?;
    let mut chars = head.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| head.to_ascii_lowercase())
}

pub fn is_web(url: &str) -> bool {
    matches!(scheme(url).as_deref(), Some("http" | "https"))
}

pub fn is_internal(url: &str) -> bool {
    url.to_ascii_lowercase().starts_with(INTERNAL)
}

/// The page name of an internal URL, falling back to the start page for unknown names.
pub fn internal_page(url: &str) -> Option<&'static str> {
    let lower = url.to_ascii_lowercase();
    let name = lower.strip_prefix(INTERNAL)?.trim_end_matches('/');
    Some(INTERNAL_PAGES.into_iter().find(|p| *p == name).unwrap_or("start"))
}

/// Host without `www.`, for display. Empty for anything that is not http(s).
pub fn host(url: &str) -> String {
    let full = origin(url).unwrap_or_default();
    let host = full.split_once("://").map_or("", |(_, h)| h);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// `scheme://host[:port]`, lower-cased, with any user info removed.
pub fn origin(url: &str) -> Option<String> {
    if !is_web(url) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| format!("{}://{}", scheme.to_ascii_lowercase(), host.to_ascii_lowercase()))
}

/// Resolves what the user typed: a URL, a host name, or a search.
pub fn resolve(input: &str, search_template: &str) -> String {
    let text = input.trim();
    if text.is_empty() {
        return NEW_TAB.into();
    }
    if !text.contains(char::is_whitespace) {
        if is_internal(text) {
            return format!("{INTERNAL}{}", internal_page(text).unwrap_or("start"));
        }
        let known = matches!(
            scheme(text).as_deref(),
            Some("http" | "https" | "file" | "about" | "edge" | "data" | "view-source")
        );
        if known {
            return text.into();
        }
        if looks_like_host(text) {
            let local = is_local(text);
            return format!("{}://{text}", if local { "http" } else { "https" });
        }
    }
    search_template.replace("{0}", &encode(text))
}

fn host_part(text: &str) -> &str {
    text.split(['/', '?', '#']).next().unwrap_or("")
}

fn split_port(host: &str) -> Option<&str> {
    if host.starts_with('[') {
        return Some(host);
    }
    match host.split_once(':') {
        None => Some(host),
        Some((name, port)) => (!port.is_empty() && port.chars().all(|c| c.is_ascii_digit())).then_some(name),
    }
}

fn is_local(text: &str) -> bool {
    split_port(host_part(text)).is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        name == "localhost" || name.ends_with(".localhost") || name == "[::1]" || name.starts_with("127.")
    })
}

fn looks_like_host(text: &str) -> bool {
    let Some(name) = split_port(host_part(text)) else { return false };
    if is_local(text) {
        return true;
    }
    if name.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let Some((_, tld)) = name.rsplit_once('.') else { return false };
    // "3.14" and "main.rs:12"-style text should search, so the last label must be alphabetic.
    tld.chars().count() >= 2
        && (tld.chars().all(char::is_alphabetic) || tld.starts_with("xn--"))
        && !name.starts_with('.')
        && !name.contains("..")
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '.' | '_'))
}

/// Percent-encodes everything outside RFC 3986 "unreserved".
pub fn encode(text: &str) -> String {
    text.bytes().fold(String::with_capacity(text.len()), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
        out
    })
}

/// Whether a navigation started by a page may proceed. Local files, `javascript:` and custom
/// protocol handlers are never reachable from web content.
pub fn page_may_navigate(target: &str) -> bool {
    match scheme(target).as_deref() {
        Some("http" | "https" | "blob") => true,
        Some("about") => {
            let lower = target.to_ascii_lowercase();
            lower.starts_with("about:blank") || lower.starts_with("about:srcdoc")
        }
        _ => false,
    }
}

/// A search template must be https and contain exactly one `{0}`.
pub fn is_search_template(template: &str) -> bool {
    template.starts_with("https://") && template.matches("{0}").count() == 1 && !template.contains(' ')
}

pub fn is_dangerous_download(file_name: &str) -> bool {
    file_name
        .trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .is_some_and(|(_, ext)| DANGEROUS_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    const DDG: &str = "https://duckduckgo.com/?q={0}";

    #[test]
    fn resolves_urls_hosts_and_searches() {
        for (typed, expected) in [
            ("https://a.com/x", "https://a.com/x"),
            ("example.com", "https://example.com"),
            ("example.com:8080/a?b=c", "https://example.com:8080/a?b=c"),
            ("localhost:3000", "http://localhost:3000"),
            ("127.0.0.1:80/x", "http://127.0.0.1:80/x"),
            ("192.168.1.1", "https://192.168.1.1"),
            ("türkiye.com.tr", "https://türkiye.com.tr"),
            ("rust book", "https://duckduckgo.com/?q=rust%20book"),
            ("3.14", "https://duckduckgo.com/?q=3.14"),
            ("what is c++?", "https://duckduckgo.com/?q=what%20is%20c%2B%2B%3F"),
            ("javascript:alert(1)", "https://duckduckgo.com/?q=javascript%3Aalert%281%29"),
            ("localhost.evil", "https://localhost.evil"),
            ("  ", NEW_TAB),
            ("LUMEN://History", "lumen://history"),
            ("lumen://nope", "lumen://start"),
        ] {
            assert_eq!(resolve(typed, DDG), expected, "typed {typed:?}");
        }
    }

    #[test]
    fn encodes_unicode_searches() {
        assert_eq!(resolve("güneş ışığı", DDG), "https://duckduckgo.com/?q=g%C3%BCne%C5%9F%20%C4%B1%C5%9F%C4%B1%C4%9F%C4%B1");
    }

    #[test]
    fn pages_cannot_reach_local_or_custom_schemes() {
        for ok in ["https://a.com", "HTTP://a.com", "blob:https://a.com/1", "about:blank"] {
            assert!(page_may_navigate(ok), "{ok}");
        }
        for bad in ["file:///C:/x", "javascript:alert(1)", "ms-settings:", "lumen://settings", "data:text/html,x", "about:flags", "edge://settings", "nonsense"] {
            assert!(!page_may_navigate(bad), "{bad}");
        }
    }

    #[test]
    fn origin_ignores_user_info_and_case() {
        assert_eq!(origin("https://google.com@Evil.com/x").as_deref(), Some("https://evil.com"));
        assert_eq!(origin("https://evil.com\\@google.com").as_deref(), Some("https://evil.com"));
        assert_eq!(origin("file:///c:/x"), None);
        assert_eq!(host("https://www.Example.com:8080/x"), "example.com:8080");
    }

    #[test]
    fn flags_executable_downloads() {
        for bad in ["setup.EXE", "invoice.pdf.exe", "run.ps1", "a.exe. "] {
            assert!(is_dangerous_download(bad), "{bad}");
        }
        for ok in ["photo.png", "exe", "notes.txt"] {
            assert!(!is_dangerous_download(ok), "{ok}");
        }
    }

    #[test]
    fn validates_search_templates() {
        assert!(is_search_template(DDG));
        for bad in ["http://a.com/{0}", "https://a.com", "https://a.com/{0}{0}", "https://a.com/ {0}"] {
            assert!(!is_search_template(bad), "{bad}");
        }
    }
}
