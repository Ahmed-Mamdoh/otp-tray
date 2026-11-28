//! The setup / settings window: created on demand, focused when it already
//! exists. Closing it destroys the webview (the tray app keeps running).

use tauri::utils::config::WindowEffectsConfig;
use tauri::window::Effect;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const LABEL: &str = "setup";
const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 700.0;
const MIN_WIDTH: f64 = 460.0;
const MIN_HEIGHT: f64 = 520.0;

/// Opens the setup window, or brings the existing one to the front. Runs off
/// the caller's thread: creating a window from a tray handler can deadlock.
pub fn open_setup_window(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { open_now(&app) });
}

fn open_now(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let mica = crate::flyout::mica_available();
    let mut b = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("setup.html".into()))
        .title("otp-tray")
        .inner_size(WIDTH, HEIGHT)
        .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
        .resizable(true)
        .maximizable(false)
        .center()
        .focused(true);
    if mica {
        b = b.transparent(true).effects(WindowEffectsConfig {
            effects: vec![Effect::Mica],
            state: None,
            radius: None,
            color: None,
            interactive: false,
        });
    }
    match b.build() {
        Ok(w) => {
            let _ = w.set_focus();
            tracing::info!(mica, "setup window created");
        }
        Err(e) => tracing::error!(error = %e, "setup window failed"),
    }
}
