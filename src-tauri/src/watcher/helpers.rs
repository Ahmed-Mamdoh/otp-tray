//! Pure helpers for the IMAP watcher: new-message filtering, reconnect
//! backoff, junk-folder discovery and user-facing error text.

use std::time::Duration;

use super::ImapErr;

/// Messages older than this (by INTERNALDATE) are never delivered.
pub const MAX_AGE_SECS: i64 = 600;

/// Upper bound for the reconnect delay.
pub const MAX_BACKOFF_SECS: u64 = 300;

/// RFC 6154 special-use attribute for the junk folder.
const JUNK_ATTRIBUTE: &str = "\\Junk";

/// Well-known junk folder names, in preference order.
const JUNK_NAMES: [&str; 5] = ["[Gmail]/Spam", "Junk", "Spam", "Bulk", "Junk E-mail"];

/// Returns the uids (in input order) that are newer than `baseline_uid` and
/// whose INTERNALDATE is at most ten minutes before `now` (unix seconds).
pub fn select_new(msgs: &[(u32, i64)], baseline_uid: u32, now: i64) -> Vec<u32> {
    msgs.iter()
        .filter(|(uid, date)| *uid > baseline_uid && now - *date <= MAX_AGE_SECS)
        .map(|(uid, _)| *uid)
        .collect()
}

/// Reconnect delay: 1 s * 2^attempt, capped at 300 s.
pub fn backoff(attempt: u32) -> Duration {
    let secs = 1u64
        .checked_shl(attempt)
        .filter(|s| *s <= MAX_BACKOFF_SECS)
        .unwrap_or(MAX_BACKOFF_SECS);
    Duration::from_secs(secs)
}

/// Picks the junk/spam folder from a LIST result of `(name, attributes)`.
/// A folder carrying the RFC 6154 `\Junk` attribute wins; otherwise the
/// first folder whose name matches a well-known junk name (case-insensitive).
pub fn pick_junk_folder(list: &[(String, Vec<String>)]) -> Option<String> {
    let special = list
        .iter()
        .find(|(_, attrs)| attrs.iter().any(|a| a.eq_ignore_ascii_case(JUNK_ATTRIBUTE)));
    if let Some((name, _)) = special {
        return Some(name.clone());
    }
    JUNK_NAMES.iter().find_map(|wanted| {
        list.iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(name, _)| name.clone())
    })
}

/// Whether the PC slept between two wake-detector ticks, given how far the
/// monotonic clock (`mono`) and the wall clock (`wall`) moved. Linux and
/// macOS stop the monotonic clock during sleep, so the wall clock runs
/// ahead; Windows keeps counting it, so the tick itself fires late.
/// Either clock moving more than `jump` beyond what is expected counts.
pub fn slept_between_ticks(mono: Duration, wall: Duration, tick: Duration, jump: Duration) -> bool {
    wall > mono + jump || mono > tick + jump
}

/// User-facing text for a connection-test failure.
pub fn connect_error_message(e: &ImapErr) -> &'static str {
    match e {
        ImapErr::Auth => "Wrong email or app password",
        ImapErr::Network(_) => "Can't reach server",
        ImapErr::Protocol(_) => "IMAP is turned off for this account",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(items: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
        items
            .iter()
            .map(|(n, a)| (n.to_string(), a.iter().map(|s| s.to_string()).collect()))
            .collect()
    }

    #[test]
    fn select_new_filters_old_and_seen() {
        let now = 1_800_000_000;
        let msgs = [(5, now - 30), (6, now - 700), (7, now - 10)];
        assert_eq!(select_new(&msgs, 5, now), vec![7]);
    }

    #[test]
    fn select_new_keeps_exactly_ten_minutes_old() {
        let now = 1_800_000_000;
        let msgs = [(8, now - 600), (9, now - 601)];
        assert_eq!(select_new(&msgs, 0, now), vec![8]);
    }

    #[test]
    fn backoff_caps_at_300s() {
        assert_eq!(backoff(0), Duration::from_secs(1));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(20), Duration::from_secs(300));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(300));
    }

    #[test]
    fn pick_junk_prefers_special_use() {
        let list = folders(&[("Spam", &[]), ("[Gmail]/Spam", &["\\Junk"])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("[Gmail]/Spam"));
    }

    #[test]
    fn pick_junk_yahoo_bulk() {
        let list = folders(&[("Bulk", &[])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("Bulk"));
    }

    #[test]
    fn pick_junk_name_match_is_case_insensitive() {
        let list = folders(&[("INBOX", &[]), ("junk e-mail", &["\\HasNoChildren"])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("junk e-mail"));
        let list = folders(&[("[gmail]/spam", &[])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("[gmail]/spam"));
        let list = folders(&[("JUNK", &[])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("JUNK"));
    }

    #[test]
    fn pick_junk_special_use_attr_case_insensitive() {
        let list = folders(&[("Junk", &[]), ("Werbung", &["\\junk"])]);
        assert_eq!(pick_junk_folder(&list).as_deref(), Some("Werbung"));
    }

    #[test]
    fn pick_junk_none_when_absent() {
        let list = folders(&[("INBOX", &[]), ("Sent", &["\\Sent"]), ("Archive", &[])]);
        assert_eq!(pick_junk_folder(&list), None);
    }

    #[test]
    fn clock_gap_means_sleep() {
        let s = Duration::from_secs;
        let (tick, jump) = (s(15), s(30));
        // Normal tick, small drift either way.
        assert!(!slept_between_ticks(s(15), s(15), tick, jump));
        assert!(!slept_between_ticks(s(15), s(45), tick, jump));
        assert!(!slept_between_ticks(s(15), s(0), tick, jump));
        assert!(!slept_between_ticks(s(45), s(45), tick, jump));
        // Wall clock ran ahead of a paused monotonic clock.
        assert!(slept_between_ticks(s(15), s(46), tick, jump));
        // The tick fired late because the monotonic clock counted the sleep.
        assert!(slept_between_ticks(s(46), s(46), tick, jump));
    }

    #[test]
    fn connect_error_messages_map_exactly() {
        assert_eq!(
            connect_error_message(&ImapErr::Auth),
            "Wrong email or app password"
        );
        assert_eq!(
            connect_error_message(&ImapErr::Network("timed out".into())),
            "Can't reach server"
        );
        assert_eq!(
            connect_error_message(&ImapErr::Protocol("IMAP disabled".into())),
            "IMAP is turned off for this account"
        );
    }
}
