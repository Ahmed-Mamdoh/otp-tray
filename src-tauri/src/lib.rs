pub mod actions;
pub mod clipboard_win;
pub mod commands;
pub mod flyout;
pub mod history;
pub mod logging;
pub mod notify;
pub mod secrets;
pub mod settings;
pub mod setup;
pub mod tray;
pub mod watcher;

use actions::Pipeline;
use clipboard_win::WinClipboard;
use notify::ToastNotifier;
use settings::{AccountConfig, Settings};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use watcher::{ConnStatus, WatchEvent, spawn_account};

/// The concrete pipeline the app runs.
pub type AppPipeline = Pipeline<WinClipboard, ToastNotifier>;

/// A running watcher: its token plus the generation stamped on its events.
pub struct WatcherHandle {
    pub generation: u64,
    pub token: CancellationToken,
}

/// A watcher event tagged with the generation of the watcher that sent it.
pub struct RoutedEvent {
    pub generation: u64,
    pub event: WatchEvent,
}

/// Shared app state, managed by Tauri.
pub struct AppState {
    pub pipeline: Arc<AppPipeline>,
    pub settings: Arc<RwLock<Settings>>,
    pub statuses: Mutex<HashMap<String, ConnStatus>>,
    /// Current watcher per account. Lock order: `cancels`, then `statuses`.
    pub cancels: Mutex<HashMap<String, WatcherHandle>>,
    /// Source of watcher generations (unique across accounts and restarts).
    pub next_generation: AtomicU64,
    /// Where tagged watcher events go (the router's input).
    pub events: mpsc::Sender<RoutedEvent>,
    /// `%APPDATA%\otp-tray`: settings.json and logs.
    pub data_dir: PathBuf,
}

/// An event is live only if it comes from the account's current watcher.
/// Events of a cancelled or replaced watcher (or of a removed account) are
/// dropped so they can neither duplicate mail nor overwrite a newer status.
pub fn is_current_generation(current: Option<u64>, event_generation: u64) -> bool {
    current == Some(event_generation)
}

/// Channel for one watcher: a forwarder stamps its events with `generation`
/// and passes them on. It ends when the watcher drops its sender.
fn tagged_sender(events: &mpsc::Sender<RoutedEvent>, generation: u64) -> mpsc::Sender<WatchEvent> {
    let (tx, mut rx) = mpsc::channel(16);
    let events = events.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(event) = rx.recv().await {
            if events
                .send(RoutedEvent { generation, event })
                .await
                .is_err()
            {
                break;
            }
        }
    });
    tx
}

/// `%APPDATA%\otp-tray`. Not `app_data_dir()`, which is named after the
/// bundle identifier.
pub fn data_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .data_dir()
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("otp-tray")
}

/// How often the tray re-checks the paused flag so an expired pause shows.
const TRAY_TICK: Duration = Duration::from_secs(30);

/// Starts (or restarts) the watcher for `cfg`, replacing any running one.
/// The old watcher is cancelled and removed BEFORE the new one is spawned, and
/// the new one is registered in the same critical section, so there is never
/// more than one live watcher per account. A missing password counts as a
/// failed login: the icon shows the error and the account stays stopped until
/// `restart_account` is called.
fn start_account(app: &AppHandle, cfg: AccountConfig) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let id = cfg.id.clone();
    let password = secrets::get_password(&id).ok();
    {
        let mut cancels = state.cancels.lock().unwrap_or_else(|e| e.into_inner());
        let mut statuses = state.statuses.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = cancels.remove(&id) {
            old.token.cancel();
        }
        statuses.remove(&id);
        match password {
            Some(password) => {
                let generation = state.next_generation.fetch_add(1, Ordering::SeqCst);
                let tx = tagged_sender(&state.events, generation);
                let token = spawn_account(cfg, password, tx);
                cancels.insert(id, WatcherHandle { generation, token });
            }
            None => {
                tracing::warn!(account = %id, "no stored password; account not started");
                statuses.insert(id, ConnStatus::AuthFailed);
            }
        }
    }
    tray::refresh_tray(app);
    let _ = app.emit("status-updated", ());
}

/// Cancels the account's watcher and starts a fresh one from the current
/// settings and stored password. Call it after the account's settings or
/// password changed (an `AuthFailed` watcher stays stopped until then). The
/// caller updates `AppState::settings` first; if the account is no longer
/// there, the watcher is simply stopped and its status dropped.
pub fn restart_account(app: &AppHandle, id: &str) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cfg = state
        .settings
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .accounts
        .iter()
        .find(|a| a.id == id)
        .cloned();
    match cfg {
        Some(cfg) => start_account(app, cfg),
        None => {
            {
                let mut cancels = state.cancels.lock().unwrap_or_else(|e| e.into_inner());
                let mut statuses = state.statuses.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(old) = cancels.remove(id) {
                    old.token.cancel();
                }
                statuses.remove(id);
            }
            tray::refresh_tray(app);
            let _ = app.emit("status-updated", ());
        }
    }
}

/// Enables or disables "start with Windows". Skipped in debug builds so a dev
/// run never registers `target\debug\otp-tray.exe` in the Run key.
pub fn apply_autostart(app: &AppHandle, enabled: bool) {
    if cfg!(debug_assertions) {
        tracing::info!(enabled, "autostart not applied in a debug build");
        return;
    }
    let launcher = app.autolaunch();
    if launcher.is_enabled().unwrap_or(false) == enabled {
        return;
    }
    let ok = if enabled {
        launcher.enable().is_ok()
    } else {
        launcher.disable().is_ok()
    };
    tracing::info!(enabled, ok, "autostart updated");
}

/// Routes watcher events: new mail to the pipeline, statuses to the map, the
/// tray and the frontend. Messages are handled in arrival order. Events from
/// a watcher that is no longer the account's current one are dropped.
async fn route_events(app: AppHandle, mut rx: mpsc::Receiver<RoutedEvent>) {
    while let Some(RoutedEvent { generation, event }) = rx.recv().await {
        let Some(state) = app.try_state::<AppState>() else {
            continue;
        };
        match event {
            WatchEvent::NewMessage {
                account_id,
                folder,
                raw,
            } => {
                let current = state
                    .cancels
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&account_id)
                    .map(|w| w.generation);
                if is_current_generation(current, generation) {
                    state.pipeline.handle(folder, &raw).await;
                }
            }
            WatchEvent::Status { account_id, status } => {
                {
                    // Check and write under both locks so a restart cannot
                    // slip in between.
                    let cancels = state.cancels.lock().unwrap_or_else(|e| e.into_inner());
                    let mut statuses = state.statuses.lock().unwrap_or_else(|e| e.into_inner());
                    let current = cancels.get(&account_id).map(|w| w.generation);
                    if !is_current_generation(current, generation) {
                        continue;
                    }
                    statuses.insert(account_id, status);
                }
                tray::refresh_tray(&app);
                let _ = app.emit("status-updated", ());
            }
        }
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let dir = data_dir(&handle);
    let _ = std::fs::create_dir_all(&dir);
    if let Some(guard) = logging::init(&dir.join("logs")) {
        app.manage(guard);
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "otp-tray starting");

    let loaded = settings::load(&dir);
    apply_autostart(&handle, loaded.start_with_windows);
    handle.set_theme(loaded.theme.to_tauri());
    let accounts = loaded.accounts.clone();
    let settings = Arc::new(RwLock::new(loaded));

    // The click handler must exist before the first toast is shown.
    // A failure only costs the toast buttons: keep the app running.
    if let Err(e) = notify::init(&handle) {
        tracing::warn!(error = %e, "notification setup failed; toasts will have no buttons");
    }

    let on_history = {
        let h = handle.clone();
        Arc::new(move || {
            let _ = h.emit("history-updated", ());
        })
    };
    let pipeline = Arc::new(Pipeline::new(
        Arc::new(WinClipboard),
        Arc::new(ToastNotifier::new(handle.clone())),
        settings.clone(),
        on_history,
    ));

    let (tx, rx) = mpsc::channel(64);
    app.manage(AppState {
        pipeline,
        settings,
        statuses: Mutex::new(HashMap::new()),
        cancels: Mutex::new(HashMap::new()),
        next_generation: AtomicU64::new(1),
        events: tx,
        data_dir: dir,
    });

    app.manage(flyout::FlyoutState::default());
    tray::build(&handle)?;
    tauri::async_runtime::spawn(route_events(handle.clone(), rx));
    {
        let h = handle.clone();
        tauri::async_runtime::spawn(async move {
            let mut tick = tokio::time::interval(TRAY_TICK);
            loop {
                tick.tick().await;
                tray::refresh_tray(&h);
            }
        });
    }

    tracing::info!(accounts = accounts.len(), "starting watchers");
    for cfg in &accounts {
        start_account(&handle, cfg.clone());
    }
    if accounts.is_empty() {
        tray::open_setup(&handle);
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // A second launch just opens the flyout of the running instance.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            tray::toggle_flyout(app);
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_history,
            commands::get_status,
            commands::copy_item,
            commands::open_link,
            commands::set_paused,
            commands::open_settings,
            commands::hide_flyout,
            commands::fit_flyout,
            commands::flyout_env,
            commands::test_connection,
            commands::add_account,
            commands::remove_account,
            commands::update_password,
            commands::get_settings,
            commands::update_settings,
            commands::open_app_password_page,
            commands::app_version,
            commands::check_for_updates,
            commands::install_update,
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("error while building tauri application");
    app.run(|_app, event| {
        // A tray app keeps running when its last window closes.
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event
            && code.is_none()
        {
            api.prevent_exit();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_generation_events_are_dropped() {
        // The current watcher is generation 5.
        assert!(is_current_generation(Some(5), 5));
        // An event from the cancelled watcher (generation 4) is stale.
        assert!(!is_current_generation(Some(5), 4));
        // Account removed or never started: everything is stale.
        assert!(!is_current_generation(None, 5));
    }

    #[tokio::test]
    async fn tagged_sender_stamps_every_event_with_its_generation() {
        let (events, mut rx) = mpsc::channel(8);
        let old = tagged_sender(&events, 1);
        let new = tagged_sender(&events, 2);
        let status = |s| WatchEvent::Status {
            account_id: "a".into(),
            status: s,
        };
        old.send(status(ConnStatus::Watching)).await.unwrap();
        new.send(status(ConnStatus::Connecting)).await.unwrap();
        let mut seen = vec![];
        for _ in 0..2 {
            seen.push(rx.recv().await.unwrap().generation);
        }
        seen.sort();
        assert_eq!(seen, vec![1, 2]);
        // With generation 2 current, only the second event survives.
        let live: Vec<_> = seen
            .into_iter()
            .filter(|g| is_current_generation(Some(2), *g))
            .collect();
        assert_eq!(live, vec![2]);
    }
}
