//! Toast notifications (tauri-plugin-notification, see docs/decisions/0001).
//!
//! Buttons: "copy-again" (code copied), "copy" (possible code), "open-link"
//! (verification link). A click on the toast body opens the flyout. The item
//! id travels in the notification id and extra so the click handler can find
//! the history item. Windows only reports clicks while the toast is on screen
//! (Ruling C); the flyout history and tray menu cover the rest.
//!
//! Notification text never contains a link; codes appear only in the titles
//! the spec requires.

use crate::AppState;
use crate::actions::{Notifier, NotifyKind};
use crate::history::HistoryItem;
use tauri::{AppHandle, Manager};
use tauri_plugin_notification::{Action, ActionPerformed, ActionType, NotificationExt};
use tauri_plugin_opener::OpenerExt;

pub const ACTION_COPY_AGAIN: &str = "copy-again";
pub const ACTION_COPY: &str = "copy";
pub const ACTION_OPEN_LINK: &str = "open-link";
/// Reported by the plugin for a click on the toast body.
const ACTION_TAP: &str = "tap";

/// `(title, body, button label, action id)` for a notification.
/// The action id doubles as the id of the registered action type.
pub fn notification_text(
    kind: NotifyKind,
    item: &HistoryItem,
) -> (String, String, &'static str, &'static str) {
    let (title, mut body, button, action) = match kind {
        NotifyKind::CodeCopied => (
            format!("{} copied", item.value),
            format!("From {} \u{b7} Ctrl+V to paste", item.sender),
            "Copy again",
            ACTION_COPY_AGAIN,
        ),
        NotifyKind::CodePossible => (
            format!("Possible code from {}: {}", item.sender, item.value),
            "Not copied automatically".to_string(),
            "Copy",
            ACTION_COPY,
        ),
        NotifyKind::Link => (
            format!("Verification link from {}", item.sender),
            "Opens in your browser only when you click".to_string(),
            "Open link",
            ACTION_OPEN_LINK,
        ),
    };
    if item.from_spam {
        body.push_str(" (from Spam)");
    }
    (title, body, button, action)
}

/// What a click on a toast should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastAction {
    Copy(u64),
    OpenLink(u64),
    OpenFlyout,
}

/// Maps a reported action id (and the item id read from the notification)
/// to an action. Unknown ids and button clicks without an item are ignored.
pub fn resolve_action(action_id: &str, item_id: Option<u64>) -> Option<ToastAction> {
    match (action_id, item_id) {
        (ACTION_TAP, _) => Some(ToastAction::OpenFlyout),
        (ACTION_COPY_AGAIN | ACTION_COPY, Some(id)) => Some(ToastAction::Copy(id)),
        (ACTION_OPEN_LINK, Some(id)) => Some(ToastAction::OpenLink(id)),
        _ => None,
    }
}

/// Only https links are ever handed to the opener (scheme match is
/// case-insensitive: `HTTPS://` is fine, `http://` is not).
pub fn is_openable_link(kind: &str, value: &str) -> bool {
    const SCHEME: &str = "https://";
    kind == "link"
        && value
            .get(..SCHEME.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(SCHEME))
}

/// Item id carried by the notification: the `item_id` extra, else its id.
fn item_id_of(a: &ActionPerformed) -> Option<u64> {
    let n = a.notification()?;
    n.extra()
        .get("item_id")
        .and_then(|v| v.as_u64())
        .or_else(|| u64::try_from(n.id()).ok())
}

/// Registers the toast buttons and the click handler. Must run before the
/// first `show()`: without a handler Windows toasts get no buttons.
pub fn init(app: &AppHandle) -> tauri_plugin_notification::Result<()> {
    let n = app.notification();
    let types = [
        (ACTION_COPY_AGAIN, "Copy again"),
        (ACTION_COPY, "Copy"),
        (ACTION_OPEN_LINK, "Open link"),
    ]
    .into_iter()
    .map(|(id, label)| {
        ActionType::builder(id)
            .actions(vec![Action::builder(id, label).build()])
            .build()
    })
    .collect();
    n.register_action_types(types)?;
    let handle = app.clone();
    n.on_action(move |a| on_action(&handle, a))
}

/// Runs on the plugin's background thread: keep it quick, never log values.
fn on_action(app: &AppHandle, a: &ActionPerformed) {
    let Some(action) = resolve_action(a.action_id(), item_id_of(a)) else {
        return;
    };
    match action {
        ToastAction::OpenFlyout => crate::tray::toggle_flyout(app),
        ToastAction::Copy(id) => {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let pipeline = state.pipeline.clone();
            tauri::async_runtime::spawn(async move {
                let ok = pipeline.copy_item(id).await;
                tracing::info!(id, ok, "copy from toast");
            });
        }
        ToastAction::OpenLink(id) => {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let item = state
                .pipeline
                .history()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(id);
            let Some(item) = item else { return };
            if !is_openable_link(&item.kind, &item.value) {
                tracing::warn!(id, "open-link refused: not an https link");
                return;
            }
            let ok = app.opener().open_url(item.value, None::<&str>).is_ok();
            tracing::info!(id, ok, "open link from toast");
        }
    }
}

pub struct ToastNotifier {
    app: AppHandle,
}

impl ToastNotifier {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl Notifier for ToastNotifier {
    fn show(&self, kind: NotifyKind, item: &HistoryItem) {
        let (title, body, _button, action) = notification_text(kind, item);
        let res = self
            .app
            .notification()
            .builder()
            .title(title)
            .body(body)
            .id(i32::try_from(item.id).unwrap_or(i32::MAX))
            .extra("item_id", item.id)
            .action_type_id(action)
            .show();
        if res.is_err() {
            tracing::warn!(id = item.id, "notification failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, value: &str, spam: bool) -> HistoryItem {
        HistoryItem {
            id: 7,
            kind: kind.into(),
            value: value.into(),
            sender: "Netflix".into(),
            at_unix: 0,
            from_spam: spam,
            auto_copied: false,
        }
    }

    #[test]
    fn code_copied_text() {
        let it = item("code", "482913", false);
        let (t, b, btn, id) = notification_text(NotifyKind::CodeCopied, &it);
        assert_eq!(t, "482913 copied");
        assert_eq!(b, "From Netflix \u{b7} Ctrl+V to paste");
        assert_eq!(btn, "Copy again");
        assert_eq!(id, "copy-again");
    }

    #[test]
    fn code_possible_text() {
        let it = item("code", "482913", false);
        let (t, _b, btn, id) = notification_text(NotifyKind::CodePossible, &it);
        assert_eq!(t, "Possible code from Netflix: 482913");
        assert_eq!(btn, "Copy");
        assert_eq!(id, "copy");
    }

    #[test]
    fn link_text_never_contains_the_link() {
        let it = item("link", "https://notion.so/verify?t=secret", false);
        let (t, b, btn, id) = notification_text(NotifyKind::Link, &it);
        assert_eq!(t, "Verification link from Netflix");
        assert_eq!(btn, "Open link");
        assert_eq!(id, "open-link");
        assert!(!t.contains("secret") && !b.contains("secret"));
    }

    #[test]
    fn spam_suffix_on_every_kind() {
        for (k, kind) in [
            (NotifyKind::CodeCopied, "code"),
            (NotifyKind::CodePossible, "code"),
            (NotifyKind::Link, "link"),
        ] {
            let (_, plain, _, _) = notification_text(k, &item(kind, "482913", false));
            let (_, spam, _, _) = notification_text(k, &item(kind, "482913", true));
            assert!(!plain.contains("(from Spam)"));
            assert_eq!(spam, format!("{plain} (from Spam)"));
        }
        let it = item("code", "482913", true);
        let (_, b, _, _) = notification_text(NotifyKind::CodeCopied, &it);
        assert_eq!(b, "From Netflix \u{b7} Ctrl+V to paste (from Spam)");
    }

    #[test]
    fn actions_resolve() {
        assert_eq!(
            resolve_action("copy-again", Some(3)),
            Some(ToastAction::Copy(3))
        );
        assert_eq!(resolve_action("copy", Some(4)), Some(ToastAction::Copy(4)));
        assert_eq!(
            resolve_action("open-link", Some(5)),
            Some(ToastAction::OpenLink(5))
        );
        assert_eq!(resolve_action("tap", None), Some(ToastAction::OpenFlyout));
        assert_eq!(
            resolve_action("tap", Some(1)),
            Some(ToastAction::OpenFlyout)
        );
        assert_eq!(resolve_action("copy", None), None);
        assert_eq!(resolve_action("rm-rf", Some(1)), None);
    }

    #[test]
    fn only_https_links_open() {
        assert!(is_openable_link("link", "https://a.example/v"));
        assert!(is_openable_link("link", "HTTPS://A.EXAMPLE/v"));
        assert!(is_openable_link("link", "HttpS://a.example/v"));
        assert!(!is_openable_link("link", "https:/a.example"));
        assert!(!is_openable_link("link", "https"));
        assert!(!is_openable_link("link", "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}"));
        assert!(!is_openable_link("link", "http://a.example/v"));
        assert!(!is_openable_link("code", "https://a.example/v"));
        assert!(!is_openable_link(
            "link",
            "file:///C:/Windows/system32/calc.exe"
        ));
        assert!(!is_openable_link("link", "javascript:alert(1)"));
    }

    #[test]
    fn plugin_action_json_carries_item_id() {
        let a: ActionPerformed = serde_json::from_value(serde_json::json!({
            "actionId": "copy-again",
            "notification": { "id": 9, "extra": { "item_id": 42 } }
        }))
        .unwrap();
        assert_eq!(item_id_of(&a), Some(42));
        let b: ActionPerformed = serde_json::from_value(serde_json::json!({
            "actionId": "copy",
            "notification": { "id": 9 }
        }))
        .unwrap();
        assert_eq!(item_id_of(&b), Some(9));
    }
}
