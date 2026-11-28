//! Commands the flyout calls. Events "history-updated" and "status-updated"
//! carry no payload; the UI re-queries through these.

use crate::AppState;
use crate::history::HistoryItem;
use crate::notify::is_openable_link;
use crate::settings::AccountConfig;
use crate::watcher::ConnStatus;
use serde::Serialize;
use std::collections::HashMap;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StatusView {
    pub watching: usize,
    pub total: usize,
    pub paused: bool,
    /// Unix time the pause ends (for "Paused until 14:30").
    pub paused_until_unix: Option<i64>,
    /// One entry per failing account; the UI words the message.
    pub errors: Vec<StatusError>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    AuthFailed,
    Retrying,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StatusError {
    pub email: String,
    pub host: String,
    pub kind: ErrorKind,
}

/// Which problem a status is, `None` when the account is fine.
pub fn error_kind(status: &ConnStatus) -> Option<ErrorKind> {
    match status {
        ConnStatus::AuthFailed => Some(ErrorKind::AuthFailed),
        ConnStatus::Retrying { .. } | ConnStatus::Offline => Some(ErrorKind::Retrying),
        ConnStatus::Connecting | ConnStatus::Watching => None,
    }
}

pub fn build_status(
    accounts: &[AccountConfig],
    statuses: &HashMap<String, ConnStatus>,
    paused: bool,
    paused_until_unix: Option<i64>,
) -> StatusView {
    let watching = accounts
        .iter()
        .filter(|a| statuses.get(&a.id) == Some(&ConnStatus::Watching))
        .count();
    let errors = accounts
        .iter()
        .filter_map(|a| {
            Some(StatusError {
                email: a.email.clone(),
                host: a.host.clone(),
                kind: error_kind(statuses.get(&a.id)?)?,
            })
        })
        .collect();
    StatusView {
        watching,
        total: accounts.len(),
        paused,
        paused_until_unix: if paused { paused_until_unix } else { None },
        errors,
    }
}

/// The URL to open for a history item: only https links, never codes.
pub fn link_to_open(item: Option<HistoryItem>) -> Option<String> {
    let item = item?;
    is_openable_link(&item.kind, &item.value).then_some(item.value)
}

#[tauri::command]
pub fn get_history(state: State<'_, AppState>) -> Vec<HistoryItem> {
    state
        .pipeline
        .history()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .items()
}

#[tauri::command]
pub fn get_status(state: State<'_, AppState>) -> StatusView {
    let accounts = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .accounts
        .clone();
    let statuses = state.statuses.lock().unwrap_or_else(|e| e.into_inner());
    build_status(
        &accounts,
        &statuses,
        state.pipeline.is_paused(),
        state.pipeline.paused_until_unix(),
    )
}

#[tauri::command]
pub async fn copy_item(app: AppHandle, id: u64) -> bool {
    let Some(state) = app.try_state::<AppState>() else {
        return false;
    };
    let pipeline = state.pipeline.clone();
    let ok = pipeline.copy_item(id).await;
    tracing::info!(id, ok, "copy from flyout");
    ok
}

#[tauri::command]
pub async fn open_link(app: AppHandle, id: u64) -> bool {
    let Some(state) = app.try_state::<AppState>() else {
        return false;
    };
    let item = state
        .pipeline
        .history()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id);
    let Some(url) = link_to_open(item) else {
        tracing::warn!(id, "open_link refused: not an https link");
        return false;
    };
    let ok = app.opener().open_url(url, None::<&str>).is_ok();
    tracing::info!(id, ok, "open link from flyout");
    ok
}

#[tauri::command]
pub fn set_paused(app: AppHandle, state: State<'_, AppState>, minutes: Option<u32>) {
    state.pipeline.set_paused(minutes);
    tracing::info!(?minutes, "pause changed from flyout");
    crate::tray::refresh_tray(&app);
    let _ = app.emit("status-updated", ());
}

#[tauri::command]
pub fn open_settings(app: AppHandle) {
    crate::setup::open_setup_window(&app);
}

#[tauri::command]
pub fn hide_flyout(app: AppHandle) {
    crate::flyout::hide(&app);
}

/// The UI reports its content height; the window follows (max 480).
#[tauri::command]
pub fn fit_flyout(app: AppHandle, height: f64) {
    crate::flyout::fit(&app, height);
}

/// Whether the window has Mica behind it (the CSS goes see-through only then).
#[tauri::command]
pub fn flyout_env() -> bool {
    crate::flyout::mica_available()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Provider;

    fn acct(id: &str, email: &str, host: &str) -> AccountConfig {
        AccountConfig {
            id: id.into(),
            email: email.into(),
            provider: Provider::Gmail,
            host: host.into(),
            port: 993,
        }
    }

    fn item(kind: &str, value: &str) -> HistoryItem {
        HistoryItem {
            id: 1,
            kind: kind.into(),
            value: value.into(),
            sender: "x".into(),
            at_unix: 0,
            from_spam: false,
            auto_copied: false,
        }
    }

    #[test]
    fn kind_per_status() {
        assert_eq!(
            error_kind(&ConnStatus::AuthFailed),
            Some(ErrorKind::AuthFailed)
        );
        assert_eq!(
            error_kind(&ConnStatus::Retrying { in_secs: 5 }),
            Some(ErrorKind::Retrying)
        );
        assert_eq!(error_kind(&ConnStatus::Offline), Some(ErrorKind::Retrying));
        assert_eq!(error_kind(&ConnStatus::Watching), None);
        assert_eq!(error_kind(&ConnStatus::Connecting), None);
    }

    #[test]
    fn error_kind_serializes_snake_case() {
        let v = serde_json::to_string(&ErrorKind::AuthFailed).unwrap();
        assert_eq!(v, "\"auth_failed\"");
        assert_eq!(
            serde_json::to_string(&ErrorKind::Retrying).unwrap(),
            "\"retrying\""
        );
    }

    #[test]
    fn status_view_counts_and_errors() {
        let accounts = [
            acct("a", "a@gmail.com", "imap.gmail.com"),
            acct("b", "b@yahoo.com", "imap.mail.yahoo.com"),
            acct("c", "c@icloud.com", "imap.mail.me.com"),
        ];
        let mut st = HashMap::new();
        st.insert("a".to_string(), ConnStatus::Watching);
        st.insert("b".to_string(), ConnStatus::AuthFailed);
        // "c" has no status yet; "gone" is not an account any more.
        st.insert("gone".to_string(), ConnStatus::Offline);
        let v = build_status(&accounts, &st, false, Some(5));
        assert_eq!(v.watching, 1);
        assert_eq!(v.total, 3);
        assert!(!v.paused);
        assert_eq!(v.paused_until_unix, None);
        assert_eq!(
            v.errors,
            vec![StatusError {
                email: "b@yahoo.com".to_string(),
                host: "imap.mail.yahoo.com".to_string(),
                kind: ErrorKind::AuthFailed
            }]
        );
    }

    #[test]
    fn paused_keeps_the_end_time() {
        let v = build_status(&[], &HashMap::new(), true, Some(1234));
        assert!(v.paused);
        assert_eq!(v.paused_until_unix, Some(1234));
    }

    #[test]
    fn open_link_gate() {
        assert_eq!(
            link_to_open(Some(item("link", "https://notion.so/v?t=1"))),
            Some("https://notion.so/v?t=1".to_string())
        );
        assert_eq!(link_to_open(Some(item("link", "http://notion.so/v"))), None);
        assert_eq!(link_to_open(Some(item("link", "file:///c:/x"))), None);
        assert_eq!(
            link_to_open(Some(item("link", "javascript:alert(1)"))),
            None
        );
        // A code is never opened, even if its text looks like a link.
        assert_eq!(link_to_open(Some(item("code", "https://x.com"))), None);
        assert_eq!(link_to_open(None), None);
    }
}
