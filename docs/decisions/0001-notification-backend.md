# 0001 - Notification backend

Status: accepted (human click-through pending, see "Owner verification")

## Decision

Use `tauri-plugin-notification` **2.8.1** (official, `tauri = "2"`). Do not add the Choochmeque fork or call `tauri-winrt-notification` directly.

Why: on Windows 2.8.x renders action buttons and reports clicks to Rust itself. The chain is `notify-rust 4.19` -> `tauri-winrt-notification 0.8.1` (`Toast::add_button` + `on_activated`). It is the least custom code. The Choochmeque fork (`tauri-plugin-notifications 0.5.0-rc.17`) was read, not built. Its Windows path uses the same `notify-rust`, so it adds nothing. Latest `tauri-plugin-notification` is 3.0.0-alpha, which targets Tauri 3: stay on 2.x.

## Evidence

- Source read in `~/.cargo/registry`: `desktop.rs` `show()` adds each action of the registered `ActionType` as a button via `notify_rust::Notification::action`. notify-rust `windows.rs` maps pairs to `toast.add_button(label, id)` and `on_activated(Some(id))` -> `NotificationResponse::Action(id)`.
- Spike (Tauri 2, no window, tray only) compiled. Run with auto-fire: process stayed alive with no window, clipboard held `482913`, `show()` returned OK. Log line: `show() => true`.
- NOT verified by a machine: the button visually rendering, and the click callback firing. These need a human (below).

## Click callback (Rust)

```rust
use tauri_plugin_notification::{Action, ActionType, NotificationExt};

// in .setup(|app| { ... })
let n = app.notification();
n.register_action_types(vec![ActionType::builder("otp")
    .actions(vec![Action::builder("copy-again", "Copy again").build()])
    .build()])?;
n.on_action(|a| { /* &ActionPerformed */ println!("action={}", a.action_id()); });
// show:
app.notification().builder().title("482913 copied")
    .body("From Netflix \u{b7} Ctrl+V to paste")
    .action_type_id("otp").show()?;
```

- Handler: `Fn(&ActionPerformed) + Send + Sync + 'static`; `a.action_id()` is `"copy-again"`. A click on the toast body reports `"tap"`.
- Register `on_action` BEFORE the first `show()`: buttons are only rendered if a handler/listener exists at show time, and earlier toasts report nothing.
- The handler runs on a background thread (use `AppHandle` clones inside; keep it fast).
- Needs permissions `notification:default` (and `clipboard-manager:allow-write-text` for the clipboard plugin). Needs no window: the handler is in-process.

## Limits / gotchas

1. **Windows: clicks only reported while the toast is on screen**, not after it moves to Action Center (documented in the plugin; in-process `on_activated` only, no COM activator registered). So "Copy again" will NOT work from Action Center. Mitigations: keep the OTP toast on screen longer (notify-rust timeout >= 25000 ms gives `Duration::Long`; `Urgency::Critical` gives Reminder scenario that stays until dismissed) and keep Copy as a tray menu item.
2. **AppUserModelID**: the plugin sets `app_id` = bundle `identifier` only when the exe is NOT in `...\target\debug|release`. In `tauri dev` the toast uses PowerShell's AUMID (title shows "Windows PowerShell", PowerShell icon). That is fine for testing. For an installed build the identifier must be a registered AUMID: the NSIS/MSI installer creates the Start-menu shortcut that registers it. A bare unpackaged exe run outside `target/` may show the toast with no/odd app name or not show at all, so test the installed build.
3. Only title, body, icon, sound and actions are used on desktop. Windows `notify-rust` cannot close a shown toast.
4. Single button verified in code; notify-rust chunks `actions` in (id,label) pairs, so a second button ("Open link") is supported the same way (up to 5 per WinRT).

## Owner verification (needs a human click; ~2 min)

1. `npm create tauri-app@latest spike -- --template vanilla-ts --manager npm --yes`, then in `src-tauri`: `cargo add tauri-plugin-notification@2 tauri-plugin-clipboard-manager@2` and set `tauri = { version = "2", features = ["tray-icon"] }`.
2. Set `"windows": []` in `tauri.conf.json`; add permissions `notification:default`, `clipboard-manager:allow-write-text` to `capabilities/default.json`.
3. Paste the snippet above into `lib.rs` `run()` setup, plugins `tauri_plugin_notification::init()` and `tauri_plugin_clipboard_manager::init()`, a tray with a left-click handler that writes `482913` to clipboard and calls `show()`, and `on_action` that appends `action_id()` to a log file.
4. `npm run tauri dev`, left-click tray. PASS 1: toast shows "482913 copied" with a **Copy again** button. PASS 2: click it within the toast display time and the log shows `copy-again`.
5. Step 4 check: repeat, but wait for the toast to slide into Action Center, then click. Expected (per docs): nothing logged. Repeat with the app unfocused (another window active): expected PASS.
