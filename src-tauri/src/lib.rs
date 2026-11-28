pub mod actions;
pub mod clipboard_win;
pub mod history;
pub mod logging;
pub mod notify;
pub mod secrets;
pub mod settings;
pub mod tray;
pub mod watcher;

use actions::Pipeline;
use clipboard_win::WinClipboard;
use notify::ToastNotifier;
use settings::{AccountConfig, Settings};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use watcher::{ConnStatus, WatchEvent, spawn_account};

/// The concrete pipeline the app runs.
pub type AppPipeline = Pipeline<WinClipboard, ToastNotifier>;

/// Shared app state, managed by Tauri.
pub struct AppState {
    pub pipeline: Arc<AppPipeline>,
    pub settings: Arc<RwLock<Settings>>,
    pub statuses: Mutex<HashMap<String, ConnStatus>>,
    pub cancels: Mutex<HashMap<String, CancellationToken>>,
    /// Sender cloned into every watcher.
    pub events: mpsc::Sender<WatchEvent>,
    /// `%APPDATA%\otp-tray`: settings.json and logs.
    pub data_dir: PathBuf,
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
/// A missing password counts as a failed login: the icon shows the error and
/// the account stays stopped until `restart_account` is called.
fn start_account(app: &AppHandle, cfg: AccountConfig) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let id = cfg.id.clone();
    let token = match secrets::get_password(&id) {
        Ok(password) => Some(spawn_account(cfg, password, state.events.clone())),
        Err(_) => {
            tracing::warn!(account = %id, "no stored password; account not started");
            None
        }
    };
    let replaced = {
        let mut cancels = state.cancels.lock().unwrap_or_else(|e| e.into_inner());
        match token {
            Some(t) => cancels.insert(id.clone(), t),
            None => cancels.remove(&id),
        }
    };
    if let Some(old) = replaced {
        old.cancel();
    }
    if state
        .cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&id)
    {
        return;
    }
    state
        .statuses
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id, ConnStatus::AuthFailed);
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
    if let Some(old) = state
        .cancels
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id)
    {
        old.cancel();
    }
    state
        .statuses
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id);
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
/// tray and the frontend. Messages are handled in arrival order.
async fn route_events(app: AppHandle, mut rx: mpsc::Receiver<WatchEvent>) {
    while let Some(event) = rx.recv().await {
        let Some(state) = app.try_state::<AppState>() else {
            continue;
        };
        match event {
            WatchEvent::NewMessage { folder, raw, .. } => {
                state.pipeline.handle(folder, &raw).await;
            }
            WatchEvent::Status { account_id, status } => {
                let known = state
                    .settings
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .accounts
                    .iter()
                    .any(|a| a.id == account_id);
                if !known {
                    continue;
                }
                state
                    .statuses
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(account_id, status);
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
    let accounts = loaded.accounts.clone();
    let settings = Arc::new(RwLock::new(loaded));

    // The click handler must exist before the first toast is shown.
    notify::init(&handle)?;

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
        events: tx,
        data_dir: dir,
    });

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
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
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
