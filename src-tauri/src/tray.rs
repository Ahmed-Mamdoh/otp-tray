//! Tray icon, its menu and its three states.
//!
//! Left click toggles the flyout, right click shows the menu
//! ("Pause 1 hour" / "Resume", "Settings...", "Quit"). `toggle_flyout`,
//! `open_settings` and `open_setup` are stubs until Tasks 11 and 12 add the
//! windows.

use crate::AppState;
use crate::watcher::ConnStatus;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

const TRAY_ID: &str = "main";
const ID_PAUSE: &str = "pause";
const ID_SETTINGS: &str = "settings";
const ID_QUIT: &str = "quit";
const PAUSE_MINUTES: u32 = 60;
const LABEL_PAUSE: &str = "Pause 1 hour";
const LABEL_RESUME: &str = "Resume";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayState {
    Normal,
    Paused,
    Error,
}

/// Picks the icon: any account that failed to log in, is retrying or is
/// offline shows Error (the user has to know); otherwise Paused while paused;
/// otherwise Normal.
pub fn tray_state(statuses: &HashMap<String, ConnStatus>, paused: bool) -> TrayState {
    let failing = statuses.values().any(|s| {
        matches!(
            s,
            ConnStatus::AuthFailed | ConnStatus::Retrying { .. } | ConnStatus::Offline
        )
    });
    if failing {
        TrayState::Error
    } else if paused {
        TrayState::Paused
    } else {
        TrayState::Normal
    }
}

fn icon_for(s: TrayState) -> tauri::Result<Image<'static>> {
    let bytes: &[u8] = match s {
        TrayState::Normal => include_bytes!("../icons/tray-normal.ico"),
        TrayState::Paused => include_bytes!("../icons/tray-paused.ico"),
        TrayState::Error => include_bytes!("../icons/tray-error.ico"),
    };
    Image::from_bytes(bytes)
}

fn tooltip_for(s: TrayState) -> &'static str {
    match s {
        TrayState::Normal => "otp-tray: watching for codes",
        TrayState::Paused => "otp-tray: paused",
        TrayState::Error => "otp-tray: connection problem",
    }
}

/// Managed handle to the menu item whose label flips, and the last applied
/// state so repeated refreshes do not touch the shell.
struct TrayUi {
    pause_item: MenuItem<Wry>,
    last: Mutex<Option<(TrayState, bool)>>,
}

/// Creates the tray icon and menu.
pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let pause_item = MenuItem::with_id(app, ID_PAUSE, LABEL_PAUSE, true, None::<&str>)?;
    let settings_item =
        MenuItem::with_id(app, ID_SETTINGS, "Settings\u{2026}", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, ID_QUIT, "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&pause_item, &settings_item, &sep, &quit_item])?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon_for(TrayState::Normal)?)
        .tooltip(tooltip_for(TrayState::Normal))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            ID_PAUSE => toggle_pause(app),
            ID_SETTINGS => open_settings(app),
            ID_QUIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            tauri_plugin_positioner::on_tray_event(app, &event);
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_flyout(app);
            }
        })
        .build(app)?;

    app.manage(TrayUi {
        pause_item,
        last: Mutex::new(Some((TrayState::Normal, false))),
    });
    Ok(())
}

fn apply(app: &AppHandle, state: TrayState, paused: bool) {
    let Some(ui) = app.try_state::<TrayUi>() else {
        return;
    };
    {
        let mut last = ui.last.lock().unwrap_or_else(|e| e.into_inner());
        if *last == Some((state, paused)) {
            return;
        }
        *last = Some((state, paused));
    }
    tracing::info!(?state, paused, "tray state");
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if let Ok(icon) = icon_for(state) {
            let _ = tray.set_icon(Some(icon));
        }
        let _ = tray.set_tooltip(Some(tooltip_for(state)));
    }
    let _ = ui
        .pause_item
        .set_text(if paused { LABEL_RESUME } else { LABEL_PAUSE });
}

/// Shows `s` on the tray (icon and tooltip). The menu label follows the
/// pipeline's real paused flag.
pub fn set_tray_state(app: &AppHandle, s: TrayState) {
    let paused = app
        .try_state::<AppState>()
        .map(|st| st.pipeline.is_paused())
        .unwrap_or(s == TrayState::Paused);
    apply(app, s, paused);
}

/// Recomputes the tray state from the account statuses and the paused flag.
/// Also runs on a timer so a pause that expires is reflected.
pub fn refresh_tray(app: &AppHandle) {
    let Some(st) = app.try_state::<AppState>() else {
        return;
    };
    let paused = st.pipeline.is_paused();
    let state = {
        let statuses = st.statuses.lock().unwrap_or_else(|e| e.into_inner());
        tray_state(&statuses, paused)
    };
    apply(app, state, paused);
}

/// "Pause 1 hour" when running, "Resume" when paused.
pub fn toggle_pause(app: &AppHandle) {
    let Some(st) = app.try_state::<AppState>() else {
        return;
    };
    if st.pipeline.is_paused() {
        st.pipeline.set_paused(None);
        tracing::info!("resumed");
    } else {
        st.pipeline.set_paused(Some(PAUSE_MINUTES));
        tracing::info!(minutes = PAUSE_MINUTES, "paused");
    }
    refresh_tray(app);
    let _ = app.emit("status-updated", ());
}

/// Shows or hides the flyout window.
pub fn toggle_flyout(app: &AppHandle) {
    crate::flyout::toggle(app);
}

/// Opens the setup window on the settings view (Task 12 fills it in).
pub fn open_settings(app: &AppHandle) {
    crate::setup::open_setup_window(app);
}

/// Opens the first-run setup window (Task 12 fills it in).
pub fn open_setup(app: &AppHandle) {
    crate::setup::open_setup_window(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(list: &[ConnStatus]) -> HashMap<String, ConnStatus> {
        list.iter()
            .enumerate()
            .map(|(i, s)| (format!("a{i}"), s.clone()))
            .collect()
    }

    #[test]
    fn empty_and_healthy_is_normal() {
        assert_eq!(tray_state(&HashMap::new(), false), TrayState::Normal);
        let m = map(&[ConnStatus::Watching, ConnStatus::Connecting]);
        assert_eq!(tray_state(&m, false), TrayState::Normal);
    }

    #[test]
    fn paused_is_paused() {
        assert_eq!(tray_state(&HashMap::new(), true), TrayState::Paused);
        let m = map(&[ConnStatus::Watching]);
        assert_eq!(tray_state(&m, true), TrayState::Paused);
    }

    #[test]
    fn auth_failed_retrying_offline_are_error() {
        for bad in [
            ConnStatus::AuthFailed,
            ConnStatus::Retrying { in_secs: 5 },
            ConnStatus::Offline,
        ] {
            let m = map(&[ConnStatus::Watching, bad.clone()]);
            assert_eq!(tray_state(&m, false), TrayState::Error, "{bad:?}");
        }
    }

    #[test]
    fn error_wins_over_paused() {
        let m = map(&[ConnStatus::AuthFailed]);
        assert_eq!(tray_state(&m, true), TrayState::Error);
    }

    #[test]
    fn recovery_returns_to_normal() {
        let mut m = map(&[ConnStatus::Retrying { in_secs: 30 }]);
        assert_eq!(tray_state(&m, false), TrayState::Error);
        m.insert("a0".into(), ConnStatus::Watching);
        assert_eq!(tray_state(&m, false), TrayState::Normal);
    }

    #[test]
    fn tray_icons_decode() {
        for s in [TrayState::Normal, TrayState::Paused, TrayState::Error] {
            let img = icon_for(s).expect("tray icon should decode");
            assert!(img.width() >= 16 && img.height() >= 16, "{s:?}");
        }
    }
}
