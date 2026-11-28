//! Commands the flyout calls. Events "history-updated" and "status-updated"
//! carry no payload; the UI re-queries through these.

use crate::AppState;
use crate::history::HistoryItem;
use crate::notify::is_openable_link;
use crate::settings::{self, AccountConfig, Provider, Settings};
use crate::watcher::{ConnStatus, connect_error_message, test_login};
use serde::Serialize;
use std::collections::HashMap;
use std::time::Duration;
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
    /// Emails of accounts that have no status yet or are still connecting.
    pub connecting: Vec<String>,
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
    let connecting = accounts
        .iter()
        .filter(|a| matches!(statuses.get(&a.id), None | Some(ConnStatus::Connecting)))
        .map(|a| a.email.clone())
        .collect();
    StatusView {
        watching,
        connecting,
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

/// Overall limit for a connection test (connect + LOGIN + SELECT).
const TEST_TIMEOUT: Duration = Duration::from_secs(20);
const ERR_DUPLICATE: &str = "This account is already added";
const ERR_EMAIL: &str = "Enter a full email address";
const ERR_HOST: &str = "Enter the IMAP server host";
const ERR_PORT: &str = "Port must be between 1 and 65535";
const ERR_PASSWORD: &str = "Enter the app password";
const ERR_TIMEOUT: &str = "Can't reach server";
const DEFAULT_PORT: u16 = 993;
const ERR_SECRET_DELETE: &str =
    "Removed, but couldn't delete the saved password from Windows Credential Manager";

/// Checks the user's input for a new account and returns the config pieces
/// (trimmed email, host, port). The password is validated separately.
pub fn validate_new_account(
    existing: &[AccountConfig],
    provider: Provider,
    email: &str,
    host: Option<&str>,
    port: Option<u16>,
) -> Result<(String, String, u16), String> {
    let email = email.trim();
    if !email.contains('@') || email.starts_with('@') || email.ends_with('@') {
        return Err(ERR_EMAIL.into());
    }
    if existing.iter().any(|a| a.email.eq_ignore_ascii_case(email)) {
        return Err(ERR_DUPLICATE.into());
    }
    let (host, port) = match provider.imap_host() {
        Some(h) => (h.to_string(), DEFAULT_PORT),
        None => {
            let host = host.map(str::trim).unwrap_or("");
            if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c == '/') {
                return Err(ERR_HOST.into());
            }
            match port {
                Some(p) if p >= 1 => (host.to_string(), p),
                _ => return Err(ERR_PORT.into()),
            }
        }
    };
    Ok((email.to_string(), host, port))
}

/// Runs the login test under the overall timeout and words any failure.
async fn run_login_test(cfg: &AccountConfig, password: &str) -> Result<(), String> {
    match tokio::time::timeout(TEST_TIMEOUT, test_login(cfg, password)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(connect_error_message(&e).to_string()),
        Err(_) => Err(ERR_TIMEOUT.to_string()),
    }
}

/// Copy-then-swap: runs `change` on a copy of the settings, saves the copy,
/// and only then replaces the live settings. A failed change or save leaves
/// memory exactly as it was.
fn apply_and_save(
    live: &std::sync::RwLock<Settings>,
    dir: &std::path::Path,
    change: impl FnOnce(&mut Settings) -> Result<(), String>,
) -> Result<(), String> {
    let mut guard = live.write().unwrap_or_else(|e| e.into_inner());
    let mut next = guard.clone();
    change(&mut next)?;
    save_to(dir, &next)?;
    *guard = next;
    Ok(())
}

fn save_to(dir: &std::path::Path, s: &Settings) -> Result<(), String> {
    settings::save(dir, s).map_err(|e| {
        tracing::error!(error = %e, "saving settings failed");
        "Could not save settings".to_string()
    })
}

fn save_settings(state: &AppState, s: &Settings) -> Result<(), String> {
    save_to(&state.data_dir, s)
}

fn store_password(id: &str, password: &str) -> Result<(), String> {
    crate::secrets::set_password(id, password).map_err(|e| {
        tracing::error!(error = %e, "storing password failed");
        "Could not store the password".to_string()
    })
}

#[tauri::command]
pub async fn test_connection(
    state: State<'_, AppState>,
    provider: Provider,
    email: String,
    password: String,
    host: Option<String>,
    port: Option<u16>,
) -> Result<(), String> {
    let existing = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .accounts
        .clone();
    let (email, host, port) =
        validate_new_account(&existing, provider, &email, host.as_deref(), port)?;
    if password.is_empty() {
        return Err(ERR_PASSWORD.into());
    }
    let cfg = AccountConfig {
        id: "test".into(),
        email,
        provider,
        host,
        port,
    };
    run_login_test(&cfg, &password).await
}

#[tauri::command]
pub async fn add_account(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: Provider,
    email: String,
    password: String,
    host: Option<String>,
    port: Option<u16>,
) -> Result<AccountConfig, String> {
    let existing = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .accounts
        .clone();
    let (email, host, port) =
        validate_new_account(&existing, provider, &email, host.as_deref(), port)?;
    if password.is_empty() {
        return Err(ERR_PASSWORD.into());
    }
    let cfg = AccountConfig {
        id: uuid::Uuid::new_v4().to_string(),
        email,
        provider,
        host,
        port,
    };
    run_login_test(&cfg, &password).await?;
    {
        // Re-check under the write lock: another add may have raced the test.
        let mut s = state.settings.write().unwrap_or_else(|e| e.into_inner());
        validate_new_account(
            &s.accounts,
            provider,
            &cfg.email,
            Some(&cfg.host),
            Some(cfg.port),
        )?;
        store_password(&cfg.id, &password)?;
        s.accounts.push(cfg.clone());
        if let Err(e) = save_settings(&state, &s) {
            s.accounts.retain(|a| a.id != cfg.id);
            let _ = crate::secrets::delete_password(&cfg.id);
            return Err(e);
        }
    }
    tracing::info!(account = %cfg.id, "account added");
    crate::restart_account(&app, &cfg.id);
    Ok(cfg)
}

#[tauri::command]
pub fn remove_account(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    // Save first; memory changes only if the save worked.
    apply_and_save(&state.settings, &state.data_dir, |s| {
        let before = s.accounts.len();
        s.accounts.retain(|a| a.id != id);
        if s.accounts.len() == before {
            return Err("Account not found".into());
        }
        Ok(())
    })?;
    // The account is gone from settings, so this stops its watcher.
    crate::restart_account(&app, &id);
    tracing::info!(account = %id, "account removed");
    match crate::secrets::delete_password(&id) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => {
            tracing::warn!(account = %id, error = %e, "deleting saved password failed");
            Err(ERR_SECRET_DELETE.into())
        }
    }
}

/// Replaces the password of an account whose login was rejected. The new
/// password is tested first; nothing is stored if the login fails.
#[tauri::command]
pub async fn update_password(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    password: String,
) -> Result<(), String> {
    if password.is_empty() {
        return Err(ERR_PASSWORD.into());
    }
    let cfg = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .accounts
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or_else(|| "Account not found".to_string())?;
    run_login_test(&cfg, &password).await?;
    store_password(&id, &password)?;
    crate::restart_account(&app, &id);
    Ok(())
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Settings {
    state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Applies the toggles. Accounts only change through add/remove, so whatever
/// the UI sends for them is ignored.
#[tauri::command]
pub fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    s: Settings,
) -> Result<(), String> {
    let mut autostart_changed = false;
    let mut theme_changed = false;
    apply_and_save(&state.settings, &state.data_dir, |cur| {
        autostart_changed = cur.start_with_windows != s.start_with_windows;
        theme_changed = cur.theme != s.theme;
        cur.theme = s.theme;
        cur.start_with_windows = s.start_with_windows;
        cur.clear_clipboard_after_secs = s.clear_clipboard_after_secs;
        cur.allow_clipboard_history = s.allow_clipboard_history;
        Ok(())
    })?;
    if autostart_changed {
        crate::apply_autostart(&app, s.start_with_windows);
    }
    if theme_changed {
        app.set_theme(s.theme.to_tauri());
        let _ = app.emit("settings-updated", ());
    }
    Ok(())
}

/// Opens the provider's fixed https app-password page. No caller-supplied URL.
#[tauri::command]
pub fn open_app_password_page(app: AppHandle, provider: Provider) {
    if let Some(url) = provider.app_password_url() {
        let ok = app.opener().open_url(url, None::<&str>).is_ok();
        tracing::info!(?provider, ok, "opened app-password page");
    }
}

/// The app version for the settings footer.
#[tauri::command]
pub fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Checks for an update without installing. Returns the new version, if any.
#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let update = updater.check().await.map_err(|e| e.to_string())?;
    Ok(update.map(|u| u.version))
}

/// Downloads and installs the available update, then relaunches (so `true`
/// is never seen by the UI). Returns `false` when the re-check finds nothing
/// to install, i.e. the app is already up to date. Only called after the user
/// confirms in the settings window.
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_updater::UpdaterExt;
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart();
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

    fn existing() -> Vec<AccountConfig> {
        vec![acct("a", "Me@Gmail.com", "imap.gmail.com")]
    }

    #[test]
    fn validate_rejects_duplicate_email_case_insensitively() {
        let r = validate_new_account(&existing(), Provider::Gmail, " me@gmail.COM ", None, None);
        assert_eq!(r, Err("This account is already added".to_string()));
    }

    #[test]
    fn validate_requires_at_sign() {
        for bad in ["", "nobody", "@x.com", "x@"] {
            assert!(
                validate_new_account(&[], Provider::Gmail, bad, None, None).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn validate_known_provider_uses_fixed_host() {
        let r = validate_new_account(
            &[],
            Provider::Yahoo,
            "a@yahoo.com",
            Some("evil.example"),
            Some(1),
        );
        assert_eq!(
            r,
            Ok(("a@yahoo.com".into(), "imap.mail.yahoo.com".into(), 993))
        );
    }

    #[test]
    fn validate_custom_needs_host_and_port() {
        let c = |h: Option<&str>, p| validate_new_account(&[], Provider::Custom, "a@x.org", h, p);
        assert!(c(None, Some(993)).is_err());
        assert!(c(Some("  "), Some(993)).is_err());
        assert!(c(Some("mail.x.org"), None).is_err());
        assert!(c(Some("mail.x.org"), Some(0)).is_err());
        assert_eq!(
            c(Some(" mail.x.org "), Some(143)),
            Ok(("a@x.org".into(), "mail.x.org".into(), 143))
        );
        assert_eq!(c(Some("mail.x.org"), Some(65535)).unwrap().2, 65535);
    }

    #[test]
    fn test_connection_maps_auth_error() {
        use crate::watcher::ImapErr;
        assert_eq!(
            connect_error_message(&ImapErr::Auth),
            "Wrong email or app password"
        );
        assert_eq!(
            connect_error_message(&ImapErr::Network("x".into())),
            "Can't reach server"
        );
        assert_eq!(
            connect_error_message(&ImapErr::Protocol("x".into())),
            "IMAP is turned off for this account"
        );
    }

    #[test]
    fn failed_save_leaves_live_settings_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the data dir should be: create_dir_all/save must fail.
        let bad = dir.path().join("not-a-dir");
        std::fs::write(&bad, "x").unwrap();
        let live = std::sync::RwLock::new(Settings::default());
        let r = apply_and_save(&live, &bad, |s| {
            s.start_with_windows = false;
            s.accounts.push(acct("a", "a@x.org", "h"));
            Ok(())
        });
        assert_eq!(r, Err("Could not save settings".to_string()));
        assert_eq!(*live.read().unwrap(), Settings::default());
    }

    #[test]
    fn successful_save_swaps_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let live = std::sync::RwLock::new(Settings::default());
        apply_and_save(&live, dir.path(), |s| {
            s.allow_clipboard_history = true;
            Ok(())
        })
        .unwrap();
        assert!(live.read().unwrap().allow_clipboard_history);
        assert!(settings::load(dir.path()).allow_clipboard_history);
    }

    #[test]
    fn rejected_change_touches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let live = std::sync::RwLock::new(Settings::default());
        let r = apply_and_save(&live, dir.path(), |s| {
            s.start_with_windows = false;
            Err("nope".into())
        });
        assert_eq!(r, Err("nope".to_string()));
        assert_eq!(*live.read().unwrap(), Settings::default());
        assert!(!dir.path().join("settings.json").exists());
    }

    #[test]
    fn status_lists_accounts_without_status_as_connecting() {
        let accounts = [acct("a", "a@x.org", "h"), acct("b", "b@x.org", "h")];
        let mut st = HashMap::new();
        st.insert("b".to_string(), ConnStatus::Watching);
        let v = build_status(&accounts, &st, false, None);
        assert_eq!(v.connecting, vec!["a@x.org".to_string()]);
    }
}
