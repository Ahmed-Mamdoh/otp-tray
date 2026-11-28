//! Detection pipeline: parse + detect, then copy / notify / record history.
//! Never logs codes, links or email content (ids and kinds only).

use crate::clipboard_win::Clipboard;
use crate::history::{History, HistoryItem};
use crate::settings::Settings;
use crate::watcher::FolderKind;
use otp_detector::{Confidence, Detection, DetectionKind, detect, parse_rfc822};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotifyKind {
    CodeCopied,
    CodePossible,
    Link,
}

pub trait Notifier: Send + Sync {
    fn show(&self, kind: NotifyKind, item: &HistoryItem);
}

pub struct Pipeline<C: Clipboard + 'static, N: Notifier> {
    clipboard: Arc<C>,
    notifier: Arc<N>,
    history: Arc<Mutex<History>>,
    settings: Arc<RwLock<Settings>>,
    paused_until: Arc<Mutex<Option<Instant>>>,
    next_id: AtomicU64,
    on_history: Arc<dyn Fn() + Send + Sync>,
}

/// Longest sender display name kept for notifications and the flyout.
const MAX_SENDER_CHARS: usize = 64;

/// Cuts an over-long display name to 64 characters, ending in an ellipsis.
pub fn truncate_sender(s: &str) -> String {
    if s.chars().count() <= MAX_SENDER_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_SENDER_CHARS - 1).collect();
    out.push('\u{2026}');
    out
}

/// Parse + detect on a blocking thread. A panic inside the detector drops
/// that one message (logged without any content) instead of the app.
async fn detect_blocking(raw: &[u8]) -> Option<Detection> {
    let raw = raw.to_vec();
    let joined = tokio::task::spawn_blocking(move || {
        catch_unwind(AssertUnwindSafe(|| {
            parse_rfc822(&raw).and_then(|email| detect(&email))
        }))
    })
    .await;
    match joined {
        Ok(Ok(det)) => det,
        _ => {
            tracing::error!("detector panicked");
            None
        }
    }
}

impl<C: Clipboard + 'static, N: Notifier> Pipeline<C, N> {
    pub fn new(
        clipboard: Arc<C>,
        notifier: Arc<N>,
        settings: Arc<RwLock<Settings>>,
        on_history: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            clipboard,
            notifier,
            history: Arc::new(Mutex::new(History::new())),
            settings,
            paused_until: Arc::new(Mutex::new(None)),
            next_id: AtomicU64::new(1),
            on_history,
        }
    }

    pub fn history(&self) -> Arc<Mutex<History>> {
        self.history.clone()
    }

    pub fn is_paused(&self) -> bool {
        let mut g = self.paused_until.lock().unwrap_or_else(|e| e.into_inner());
        match *g {
            Some(t) if Instant::now() < t => true,
            Some(_) => {
                *g = None;
                false
            }
            None => false,
        }
    }

    /// Unix time at which the current pause ends, `None` when not paused.
    pub fn paused_until_unix(&self) -> Option<i64> {
        if !self.is_paused() {
            return None;
        }
        let until = (*self.paused_until.lock().unwrap_or_else(|e| e.into_inner()))?;
        let remaining = until.saturating_duration_since(Instant::now()).as_secs();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        i64::try_from(now + remaining).ok()
    }

    pub fn set_paused(&self, minutes: Option<u32>) {
        *self.paused_until.lock().unwrap_or_else(|e| e.into_inner()) =
            minutes.map(|m| Instant::now() + Duration::from_secs(u64::from(m) * 60));
    }

    pub async fn handle(&self, folder: FolderKind, raw: &[u8]) {
        if self.is_paused() {
            return;
        }
        let Some(det) = detect_blocking(raw).await else {
            return;
        };
        let from_spam = folder == FolderKind::Junk;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (clear_after, allow_history) = {
            let s = self.settings.read().unwrap_or_else(|e| e.into_inner());
            (s.clear_clipboard_after_secs, s.allow_clipboard_history)
        };

        let (kind, value, notify, auto_copied) = match det.kind {
            DetectionKind::Code(code) if det.confidence == Confidence::High => {
                if self.set_secret_blocking(code.clone(), allow_history).await {
                    ("code", code, NotifyKind::CodeCopied, true)
                } else {
                    // Never log the value or the error string: Clipboard errors
                    // are API names + codes today, keep it that way.
                    tracing::warn!(id, "clipboard write failed");
                    ("code", code, NotifyKind::CodePossible, false)
                }
            }
            DetectionKind::Code(code) => ("code", code, NotifyKind::CodePossible, false),
            DetectionKind::Link(link) => ("link", link, NotifyKind::Link, false),
        };

        let item = HistoryItem {
            id,
            kind: kind.to_string(),
            value,
            sender: truncate_sender(&det.sender),
            at_unix,
            from_spam,
            auto_copied,
        };
        self.history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(item.clone());
        tracing::info!(id, kind, auto_copied, from_spam, "detection handled");
        if auto_copied && let Some(secs) = clear_after {
            self.schedule_clear(item.value.clone(), secs);
        }
        self.notifier.show(notify, &item);
        (self.on_history)();
    }

    async fn set_secret_blocking(&self, text: String, allow_history: bool) -> bool {
        let cb = self.clipboard.clone();
        tokio::task::spawn_blocking(move || cb.set_secret(&text, allow_history))
            .await
            .map(|r| r.is_ok())
            .unwrap_or(false)
    }

    fn schedule_clear(&self, code: String, secs: u64) {
        let cb = self.clipboard.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(secs)).await;
            let _ = tokio::task::spawn_blocking(move || cb.clear_if_equals(&code)).await;
        });
    }

    /// Re-copy any history item. Codes get the same auto-clear as a fresh
    /// auto-copy (when `clear_clipboard_after_secs` is set); links get none.
    pub async fn copy_item(&self, id: u64) -> bool {
        let Some(item) = self
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
        else {
            return false;
        };
        let (clear_after, allow_history) = {
            let s = self.settings.read().unwrap_or_else(|e| e.into_inner());
            (s.clear_clipboard_after_secs, s.allow_clipboard_history)
        };
        let copied = self
            .set_secret_blocking(item.value.clone(), allow_history)
            .await;
        if copied
            && item.kind == "code"
            && let Some(secs) = clear_after
        {
            self.schedule_clear(item.value, secs);
        }
        copied
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct FakeClipboard {
        content: Mutex<Option<String>>,
        sets: Mutex<Vec<(String, bool)>>,
        /// (expected, did_clear) for every clear_if_equals call.
        clear_calls: Mutex<Vec<(String, bool)>>,
        cleared: Arc<tokio::sync::Notify>,
    }
    impl Clipboard for FakeClipboard {
        fn set_secret(&self, text: &str, allow_history: bool) -> Result<(), String> {
            *self.content.lock().unwrap() = Some(text.to_string());
            self.sets
                .lock()
                .unwrap()
                .push((text.to_string(), allow_history));
            Ok(())
        }
        fn get_text(&self) -> Option<String> {
            self.content.lock().unwrap().clone()
        }
        fn clear_if_equals(&self, expected: &str) -> bool {
            let mut c = self.content.lock().unwrap();
            let did = c.as_deref() == Some(expected);
            if did {
                *c = None;
            }
            self.clear_calls
                .lock()
                .unwrap()
                .push((expected.to_string(), did));
            self.cleared.notify_one();
            did
        }
    }

    #[derive(Default)]
    struct FakeNotifier {
        shown: Mutex<Vec<(NotifyKind, HistoryItem)>>,
    }
    impl Notifier for FakeNotifier {
        fn show(&self, kind: NotifyKind, item: &HistoryItem) {
            self.shown.lock().unwrap().push((kind, item.clone()));
        }
    }

    type P = Pipeline<FakeClipboard, FakeNotifier>;

    fn setup() -> (P, Arc<FakeClipboard>, Arc<FakeNotifier>, Arc<AtomicUsize>) {
        let cb = Arc::new(FakeClipboard::default());
        let n = Arc::new(FakeNotifier::default());
        let count = Arc::new(AtomicUsize::new(0));
        let c2 = count.clone();
        let p = Pipeline::new(
            cb.clone(),
            n.clone(),
            Arc::new(RwLock::new(Settings::default())),
            Arc::new(move || {
                c2.fetch_add(1, Ordering::SeqCst);
            }),
        );
        (p, cb, n, count)
    }

    const HIGH: &[u8] =
        include_bytes!("../../crates/otp-detector/tests/fixtures/positive/google_code.eml");
    const HIGH2: &[u8] =
        include_bytes!("../../crates/otp-detector/tests/fixtures/positive/apple_code.eml");
    const MEDIUM: &[u8] =
        include_bytes!("../../crates/otp-detector/tests/fixtures/positive/bank_generic_otp.eml");
    const LINK: &[u8] =
        include_bytes!("../../crates/otp-detector/tests/fixtures/positive/notion_verify_link.eml");
    const NEG: &[u8] =
        include_bytes!("../../crates/otp-detector/tests/fixtures/negative/newsletter_1.eml");

    /// Wait until the auto-clear task has called clear_if_equals. A real-time
    /// watchdog thread releases the wait after 5 s so a missing call fails the
    /// test (assertions follow) instead of hanging; tokio's paused clock can't
    /// be used for this because it would auto-advance.
    async fn wait_for_clear(cb: &FakeClipboard) {
        let n = cb.cleared.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(5));
            n.notify_one();
        });
        if cb.clear_calls.lock().unwrap().is_empty() {
            cb.cleared.notified().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn high_code_copied_and_notified() {
        let (p, cb, n, count) = setup();
        p.handle(FolderKind::Inbox, HIGH).await;
        assert_eq!(cb.get_text().as_deref(), Some("482913"));
        assert_eq!(cb.sets.lock().unwrap()[0], ("482913".to_string(), false));
        let shown = n.shown.lock().unwrap();
        assert_eq!(shown[0].0, NotifyKind::CodeCopied);
        assert!(shown[0].1.auto_copied);
        assert_eq!(p.history().lock().unwrap().items().len(), 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn medium_code_not_copied() {
        let (p, cb, n, _) = setup();
        p.handle(FolderKind::Inbox, MEDIUM).await;
        assert!(cb.sets.lock().unwrap().is_empty());
        let shown = n.shown.lock().unwrap();
        assert_eq!(shown[0].0, NotifyKind::CodePossible);
        assert!(!shown[0].1.auto_copied);
        assert_eq!(p.history().lock().unwrap().items().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn link_never_opened_or_copied() {
        let (p, cb, n, _) = setup();
        p.handle(FolderKind::Inbox, LINK).await;
        assert!(cb.sets.lock().unwrap().is_empty());
        assert_eq!(n.shown.lock().unwrap()[0].0, NotifyKind::Link);
        assert_eq!(p.history().lock().unwrap().items()[0].kind, "link");
    }

    #[tokio::test(start_paused = true)]
    async fn negative_ignored() {
        let (p, cb, n, count) = setup();
        p.handle(FolderKind::Inbox, NEG).await;
        assert!(cb.sets.lock().unwrap().is_empty());
        assert!(n.shown.lock().unwrap().is_empty());
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn paused_ignores_everything() {
        let (p, cb, n, count) = setup();
        p.set_paused(Some(5));
        assert!(p.is_paused());
        p.handle(FolderKind::Inbox, HIGH).await;
        assert!(cb.sets.lock().unwrap().is_empty());
        assert!(n.shown.lock().unwrap().is_empty());
        assert!(p.history().lock().unwrap().items().is_empty());
        assert_eq!(count.load(Ordering::SeqCst), 0);
        tokio::time::advance(Duration::from_secs(301)).await;
        assert!(!p.is_paused());
        p.handle(FolderKind::Inbox, HIGH).await;
        assert_eq!(p.history().lock().unwrap().items().len(), 1);
        p.set_paused(Some(5));
        p.set_paused(None);
        assert!(!p.is_paused());
    }

    #[tokio::test(start_paused = true)]
    async fn two_codes_latest_wins() {
        let (p, cb, _, _) = setup();
        p.handle(FolderKind::Inbox, HIGH).await;
        tokio::time::advance(Duration::from_secs(1)).await;
        p.handle(FolderKind::Inbox, HIGH2).await;
        assert_eq!(cb.get_text().as_deref(), Some("715204"));
        let items = p.history().lock().unwrap().items();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].value, "715204");
        assert_eq!(items[1].value, "482913");
        assert!(items[0].id > items[1].id);
    }

    #[tokio::test(start_paused = true)]
    async fn auto_clear_after_120s() {
        let (p, cb, _, _) = setup();
        p.handle(FolderKind::Inbox, HIGH).await;
        tokio::time::sleep(Duration::from_secs(119)).await;
        assert_eq!(cb.get_text().as_deref(), Some("482913"));
        assert!(cb.clear_calls.lock().unwrap().is_empty());
        tokio::time::sleep(Duration::from_secs(2)).await;
        wait_for_clear(&cb).await;
        assert_eq!(
            *cb.clear_calls.lock().unwrap(),
            vec![("482913".to_string(), true)]
        );
        assert_eq!(cb.get_text(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn auto_clear_skips_when_clipboard_changed() {
        let (p, cb, _, _) = setup();
        p.handle(FolderKind::Inbox, HIGH).await;
        tokio::time::sleep(Duration::from_secs(60)).await;
        cb.set_secret("hello", true).unwrap();
        tokio::time::sleep(Duration::from_secs(61)).await;
        wait_for_clear(&cb).await;
        assert_eq!(
            *cb.clear_calls.lock().unwrap(),
            vec![("482913".to_string(), false)]
        );
        assert_eq!(cb.get_text().as_deref(), Some("hello"));
    }

    #[tokio::test(start_paused = true)]
    async fn history_capped_at_10() {
        let (p, _, _, _) = setup();
        for _ in 0..12 {
            p.handle(FolderKind::Inbox, HIGH).await;
        }
        let items = p.history().lock().unwrap().items();
        assert_eq!(items.len(), 10);
        assert_eq!(items[0].id, 12);
    }

    #[tokio::test(start_paused = true)]
    async fn spam_flag_propagates() {
        let (p, _, _, _) = setup();
        p.handle(FolderKind::Junk, HIGH).await;
        p.handle(FolderKind::Inbox, HIGH2).await;
        let items = p.history().lock().unwrap().items();
        assert!(items[1].from_spam);
        assert!(!items[0].from_spam);
    }

    #[tokio::test(start_paused = true)]
    async fn copy_item_code_schedules_clear() {
        let (p, cb, _, _) = setup();
        // Medium confidence: not auto-copied, so nothing is scheduled yet.
        p.handle(FolderKind::Inbox, MEDIUM).await;
        assert!(cb.sets.lock().unwrap().is_empty());
        assert!(p.copy_item(1).await);
        let code = cb.get_text().unwrap();
        tokio::time::sleep(Duration::from_secs(119)).await;
        assert!(cb.clear_calls.lock().unwrap().is_empty());
        tokio::time::sleep(Duration::from_secs(2)).await;
        wait_for_clear(&cb).await;
        assert_eq!(*cb.clear_calls.lock().unwrap(), vec![(code, true)]);
        assert_eq!(cb.get_text(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn copy_item_code_respects_clear_setting() {
        let (p, cb, _, _) = setup();
        p.settings.write().unwrap().clear_clipboard_after_secs = None;
        p.handle(FolderKind::Inbox, MEDIUM).await;
        assert!(p.copy_item(1).await);
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(cb.clear_calls.lock().unwrap().is_empty());
    }

    #[test]
    fn long_sender_is_truncated_to_64_chars() {
        assert_eq!(truncate_sender("Netflix"), "Netflix");
        let t = truncate_sender(&"A".repeat(200));
        assert_eq!(t.chars().count(), 64);
        assert!(t.ends_with('\u{2026}'));
        let exact = "B".repeat(64);
        assert_eq!(truncate_sender(&exact), exact);
        // Multi-byte characters are cut on char boundaries.
        assert_eq!(truncate_sender(&"\u{627}".repeat(100)).chars().count(), 64);
    }

    #[tokio::test(start_paused = true)]
    async fn pipeline_stores_truncated_sender() {
        let (p, _, n, _) = setup();
        let long = "N".repeat(150);
        let raw = String::from_utf8_lossy(HIGH).replacen("\"Google\"", &format!("\"{long}\""), 1);
        p.handle(FolderKind::Inbox, raw.as_bytes()).await;
        let items = p.history().lock().unwrap().items();
        assert_eq!(items[0].sender.chars().count(), 64);
        assert_eq!(n.shown.lock().unwrap()[0].1.sender.chars().count(), 64);
    }

    #[tokio::test(start_paused = true)]
    async fn copy_item_recopies_link_and_unknown_id() {
        let (p, cb, _, _) = setup();
        p.handle(FolderKind::Inbox, LINK).await;
        assert!(p.copy_item(1).await);
        assert!(cb.get_text().unwrap().starts_with("https://"));
        assert!(!p.copy_item(99).await);
        tokio::time::sleep(Duration::from_secs(300)).await;
        assert!(cb.clear_calls.lock().unwrap().is_empty());
    }
}
