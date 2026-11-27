//! Verification-link fallback: used only when no code was found. The app
//! never opens the link itself; it only offers an "Open link" button.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use tl::Node;

use crate::Confidence;
use crate::OwnedEmail;
use crate::parse::{capped, decode_entities};

const KEYWORDS: &[&str] = &[
    "verify",
    "verification",
    "confirm",
    "activate",
    "magic",
    "login",
    "signin",
    "sign-in",
    "auth",
    "تأكيد",
    "تفعيل",
];
const EXCLUDED: &[&str] = &[
    "unsubscribe",
    "preferences",
    "privacy",
    "help",
    "support",
    "terms",
];

static BARE_URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)https://[^\s<>"'\]\[]+"#).expect("url regex"));

struct Candidate {
    url: String,
    host: String,
    hits: usize,
}

/// The best verification link and its confidence, if the email qualifies
/// (`score` is the keyword score; below 2 it is not a verification email).
pub(crate) fn find(email: &OwnedEmail, score: u32) -> Option<(String, Confidence)> {
    if score < 2 {
        return None;
    }
    let mut found = email.html.as_deref().map(html_links).unwrap_or_default();
    if found.is_empty() {
        found = email.text.as_deref().map(text_links).unwrap_or_default();
    }
    let hosts: HashSet<&str> = found.iter().map(|c| c.host.as_str()).collect();
    let confidence = if hosts.len() == 1 {
        Confidence::High
    } else {
        Confidence::Medium
    };
    // `max_by_key` returns the last maximum, so rank earlier links higher.
    let best = found
        .iter()
        .enumerate()
        .max_by_key(|(i, c)| (c.hits, std::cmp::Reverse(*i)))?
        .1;
    Some((best.url.clone(), confidence))
}

fn html_links(html: &str) -> Vec<Candidate> {
    let Ok(dom) = tl::parse(capped(html), tl::ParserOptions::default()) else {
        return Vec::new();
    };
    let parser = dom.parser();
    let mut out = Vec::new();
    for node in dom.nodes() {
        let Node::Tag(tag) = node else { continue };
        if !tag.name().as_utf8_str().eq_ignore_ascii_case("a") {
            continue;
        }
        let href = tag
            .attributes()
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("href"))
            .and_then(|(_, v)| v);
        let Some(href) = href else { continue };
        let url = decode_entities(href.trim()).into_owned();
        let label = decode_entities(&tag.inner_text(parser)).into_owned();
        if let Some(c) = candidate(url, &label) {
            out.push(c);
        }
    }
    out
}

fn text_links(text: &str) -> Vec<Candidate> {
    BARE_URL_RE
        .find_iter(capped(text))
        .map(|m| {
            m.as_str()
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')'])
        })
        .filter_map(|url| candidate(url.to_string(), ""))
        .collect()
}

fn candidate(url: String, label: &str) -> Option<Candidate> {
    let host = https_host(&url)?;
    let haystack = format!("{} {}", url.to_lowercase(), label.to_lowercase());
    if EXCLUDED.iter().any(|w| haystack.contains(w)) {
        return None;
    }
    let hits = KEYWORDS.iter().filter(|w| haystack.contains(*w)).count();
    (hits > 0).then_some(Candidate { url, host, hits })
}

/// The lowercased host of an absolute `https://` URL; `None` for anything
/// else (other schemes, relative, no host, userinfo, whitespace).
fn https_host(url: &str) -> Option<String> {
    let rest = url
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))?;
    let rest = &url[rest.len()..];
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.split(':').next().unwrap_or_default();
    let valid = !host.is_empty()
        && !authority.contains('@')
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || c == '.' || c == '-');
    valid.then(|| host.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_extraction() {
        assert_eq!(
            https_host("https://Notion.so/x?y"),
            Some("notion.so".into())
        );
        assert_eq!(https_host("https://a.com:8443/x"), Some("a.com".into()));
        for bad in [
            "http://a.com/x",
            "https:///x",
            "https://u@a.com/x",
            "//a.com/x",
            "https://a.com/ x",
            "javascript:verify()",
            "data:text/html,verify",
        ] {
            assert_eq!(https_host(bad), None, "{bad}");
        }
    }

    #[test]
    fn low_score_means_no_link() {
        let e = OwnedEmail {
            text: Some("https://a.com/verify".into()),
            ..Default::default()
        };
        assert_eq!(find(&e, 1), None);
        assert!(find(&e, 2).is_some());
    }
}
