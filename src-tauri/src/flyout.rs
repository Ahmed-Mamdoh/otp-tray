//! The tray flyout window: created on the first toggle, hidden on blur,
//! destroyed after `DESTROY_AFTER` hidden (the webview is what costs RAM).
//!
//! Never puts a code in the title or in a log line.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::utils::config::WindowEffectsConfig;
use tauri::window::Effect;
use tauri::{
    AppHandle, LogicalSize, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_positioner::{Position, WindowExt};

pub const LABEL: &str = "flyout";
const WIDTH: f64 = 360.0;
const INITIAL_HEIGHT: f64 = 240.0;
const MIN_HEIGHT: f64 = 96.0;
const MAX_HEIGHT: f64 = 480.0;
const DESTROY_AFTER: Duration = Duration::from_secs(600);
/// A tray click that follows a blur-hide this closely is the click that
/// closed the flyout (the press blurred it), not a request to reopen it.
const BLUR_TOGGLE_GUARD: Duration = Duration::from_millis(300);
/// Mica needs Windows 11 (build 22000).
const MICA_MIN_BUILD: u32 = 22000;

#[derive(Default)]
pub struct FlyoutState {
    /// Bumped on every show and hide; a destroy timer only fires if the value
    /// it started with is still current (so re-showing cancels it).
    hide_gen: AtomicU64,
    last_blur_hide: Mutex<Option<Instant>>,
}

pub fn clamp_height(h: f64) -> f64 {
    if h.is_nan() {
        return MIN_HEIGHT;
    }
    h.clamp(MIN_HEIGHT, MAX_HEIGHT)
}

pub fn is_blur_toggle(last_blur_hide: Option<Instant>, now: Instant) -> bool {
    last_blur_hide.is_some_and(|t| now.saturating_duration_since(t) < BLUR_TOGGLE_GUARD)
}

pub fn mica_supported(build: u32) -> bool {
    build >= MICA_MIN_BUILD
}

#[cfg(windows)]
fn windows_build() -> u32 {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a valid, correctly sized OSVERSIONINFOW.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status.is_ok() {
        info.dwBuildNumber
    } else {
        0
    }
}

#[cfg(not(windows))]
fn windows_build() -> u32 {
    0
}

pub fn mica_available() -> bool {
    mica_supported(windows_build())
}

/// Gap kept between the flyout and the work-area edges, in logical pixels.
const EDGE_MARGIN: f64 = 12.0;

/// Moves a window rectangle (`pos`, `size`) fully inside `area` (`area_pos`,
/// `area_size`), keeping `margin` from each edge when there is room. All values
/// are physical pixels.
pub fn clamp_into_area(
    pos: (i32, i32),
    size: (u32, u32),
    area_pos: (i32, i32),
    area_size: (u32, u32),
    margin: i32,
) -> (i32, i32) {
    let axis = |p: i32, len: u32, start: i32, avail: u32| -> i32 {
        let (len, avail) = (i64::from(len), i64::from(avail));
        let (p, start, margin) = (i64::from(p), i64::from(start), i64::from(margin));
        let lo = start + margin;
        let hi = start + avail - margin - len;
        // Too big to fit with margins: pin to the start edge.
        let v = if hi < lo { start } else { p.clamp(lo, hi) };
        v as i32
    };
    (
        axis(pos.0, size.0, area_pos.0, area_size.0),
        axis(pos.1, size.1, area_pos.1, area_size.1),
    )
}

fn place(w: &WebviewWindow) {
    // TrayBottomRight needs a tray event seen first; a launch via the single
    // instance hook has none, so fall back to the screen corner.
    if w.move_window(Position::TrayBottomRight).is_err() {
        let _ = w.move_window(Position::BottomRight);
    }
    // The positioner anchors the window's left edge at the tray icon and does
    // not keep it on screen, so an icon near the clock pushes the flyout past
    // the right edge. Pull it back inside the monitor's work area (which also
    // excludes the taskbar).
    let (Ok(pos), Ok(size), Ok(Some(monitor))) =
        (w.outer_position(), w.outer_size(), w.current_monitor())
    else {
        return;
    };
    let area = monitor.work_area();
    let margin = (EDGE_MARGIN * monitor.scale_factor()).round() as i32;
    let (x, y) = clamp_into_area(
        (pos.x, pos.y),
        (size.width, size.height),
        (area.position.x, area.position.y),
        (area.size.width, area.size.height),
        margin,
    );
    if (x, y) != (pos.x, pos.y) {
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
}

fn state(app: &AppHandle) -> tauri::State<'_, FlyoutState> {
    app.state::<FlyoutState>()
}

/// Shows the flyout, or hides it when it is already open. Runs off the event
/// loop thread: creating a window from a tray handler can deadlock on Windows.
pub fn toggle(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { toggle_now(&app) });
}

fn toggle_now(app: &AppHandle) {
    let existing = app.get_webview_window(LABEL);
    if let Some(w) = &existing
        && w.is_visible().unwrap_or(false)
    {
        hide_window(app, w, false);
        return;
    }
    let last = *state(app)
        .last_blur_hide
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if is_blur_toggle(last, Instant::now()) {
        return;
    }
    let w = match existing {
        Some(w) => w,
        None => match create(app) {
            Ok(w) => w,
            Err(e) => {
                tracing::error!(error = %e, "flyout window failed");
                return;
            }
        },
    };
    // Re-showing cancels a pending destroy.
    state(app).hide_gen.fetch_add(1, Ordering::SeqCst);
    place(&w);
    let _ = w.show();
    let _ = w.set_focus();
}

fn create(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let mut b = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("otp-tray")
        .inner_size(WIDTH, INITIAL_HEIGHT)
        .decorations(false)
        .transparent(true)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(false)
        .visible(false)
        .focused(true);
    if mica_available() {
        b = b.effects(WindowEffectsConfig {
            effects: vec![Effect::Mica],
            state: None,
            radius: None,
            color: None,
            interactive: false,
        });
    }
    let w = b.build()?;
    let handle = app.clone();
    w.on_window_event(move |e| {
        if let WindowEvent::Focused(false) = e
            && let Some(w) = handle.get_webview_window(LABEL)
            && w.is_visible().unwrap_or(false)
        {
            hide_window(&handle, &w, true);
        }
    });
    tracing::info!(mica = mica_available(), "flyout window created");
    Ok(w)
}

/// Hides the window and starts the destroy timer.
fn hide_window(app: &AppHandle, w: &WebviewWindow, from_blur: bool) {
    let _ = w.hide();
    let st = state(app);
    if from_blur {
        *st.last_blur_hide.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }
    let generation = st.hide_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DESTROY_AFTER).await;
        if state(&app).hide_gen.load(Ordering::SeqCst) != generation {
            return;
        }
        if let Some(w) = app.get_webview_window(LABEL)
            && !w.is_visible().unwrap_or(true)
        {
            let _ = w.destroy();
            tracing::info!("flyout window destroyed after idle");
        }
    });
}

/// Hides the flyout (Esc).
pub fn hide(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(LABEL) {
        hide_window(app, &w, false);
    }
}

/// Resizes to the content height (clamped) and re-anchors to the tray.
pub fn fit(app: &AppHandle, height: f64) {
    if let Some(w) = app.get_webview_window(LABEL) {
        let _ = w.set_size(LogicalSize::new(WIDTH, clamp_height(height)));
        place(&w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_is_clamped() {
        assert_eq!(clamp_height(10.0), MIN_HEIGHT);
        assert_eq!(clamp_height(300.0), 300.0);
        assert_eq!(clamp_height(9000.0), MAX_HEIGHT);
        assert_eq!(clamp_height(f64::NAN), MIN_HEIGHT);
    }

    #[test]
    fn blur_then_tray_click_is_not_a_reopen() {
        let t0 = Instant::now();
        assert!(is_blur_toggle(Some(t0), t0 + Duration::from_millis(50)));
        assert!(!is_blur_toggle(Some(t0), t0 + Duration::from_secs(2)));
        assert!(!is_blur_toggle(None, t0));
    }

    #[test]
    fn flyout_is_pulled_back_inside_the_work_area() {
        // 1920x1040 work area (taskbar below), 540x360 window, 18 px margin.
        let area = ((0, 0), (1920, 1040));
        // Anchored at a tray icon near the clock: past the right edge.
        assert_eq!(
            clamp_into_area((1700, 680), (540, 360), area.0, area.1, 18),
            (1362, 662)
        );
        // Already inside: unchanged.
        assert_eq!(
            clamp_into_area((800, 400), (540, 360), area.0, area.1, 18),
            (800, 400)
        );
        // Below the work area (over the taskbar): lifted above it.
        assert_eq!(
            clamp_into_area((1000, 1050), (540, 360), area.0, area.1, 18),
            (1000, 662)
        );
        // Second monitor to the left with negative coordinates.
        assert_eq!(
            clamp_into_area((-100, 500), (540, 360), (-1920, 0), (1920, 1040), 18),
            (-558, 500)
        );
        // Window larger than the area: pinned to the start edge.
        assert_eq!(
            clamp_into_area((50, 50), (4000, 360), area.0, area.1, 18),
            (0, 50)
        );
    }

    #[test]
    fn mica_needs_windows_11() {
        assert!(!mica_supported(19045));
        assert!(mica_supported(22000));
        assert!(mica_supported(26100));
    }
}
