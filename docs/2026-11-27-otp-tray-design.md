# otp-tray — Design

Date: 2026-11-27
Status: draft, awaiting owner approval

## 1. Intent and why

Every login or sign-up asks for an email verification code or link. Today the owner has to open Gmail, find the message, copy the code, switch back and paste. Phones solve this for SMS with autofill; Windows has nothing equivalent for email.

The app is a small Windows tray app that watches the user's inbox and, the moment a verification email arrives, copies the code to the clipboard and shows a Windows notification. The user just presses Ctrl+V.

Why public / open source: the owner wants a project people star and talk about, and that raises his profile. So it has to be easy to install, look polished, have a strong README and demo GIF, and be clearly better than what exists.

## 2. Prior art (why this is different)

- Chrome extensions (AuthFill, Code_Autofill_Extension, InboxKey): browser-only, Gmail OAuth, crowded space.
- CLIs / libraries (otp-inbox, otpget, Nylas CLI): aimed at developers and scripts.
- Phone Link "Copy code": SMS only, not email, inconsistent availability.

Our angle: **system-wide** (works in any browser or desktop app), **local-only** (no server, no telemetry, email never leaves the PC), **native Windows 11 feel**, setup in about 2 minutes.

## 3. Goals

1. A new verification code is on the clipboard within a few seconds (target ≤ 5 s) of the email reaching the inbox.
2. First-run setup in about 2 minutes, with no developer console and no API keys.
3. It feels like part of Windows 11: tray icon, Fluent-style flyout, native notifications, light/dark follows the system.
4. It's light: an installer under 15 MB, and idle RAM under 40 MB when no window is open (Rust core only). With the flyout loaded, the total including WebView2 should stay under 150 MB. *(Builder's call: the flyout webview is created on first open, kept warm for instant reopen, and destroyed after 10 min unused.)*
5. A launch-ready repo: README with a demo GIF, a privacy section, signed releases on GitHub, MIT license.

## 4. Non-goals (v1)

- SMS codes.
- A browser extension, or typing the code into the page itself.
- macOS / Linux builds. Keep the code portable (Tauri), but ship Windows only.
- Outlook.com / Hotmail accounts (they need Microsoft OAuth; see §7). Planned for v1.1.
- Reading, searching or storing the inbox beyond what's needed to detect codes.
- Accounts, a cloud sync server, or analytics.

## 5. Anti-goals (failure even if it "works")

- **Copying the wrong number.** Overwriting the clipboard with an order number, price or year breaks trust fast. Precision beats recall: when unsure, show the notification without copying.
- Any email content, code or credential leaving the device (other than the IMAP connection itself).
- Opening links automatically. Phishing risk; the owner decided links get an "Open" button only.
- Auto-pasting into whatever window has focus.
- Feeling like a heavy background app: big RAM use, a slow start, or nagging pop-ups.

## 6. Owner decisions (as decided)

- Platform: Windows tray app.
- Stack: Tauri v2.
- On a code: auto-copy + notification "482913 copied — from Netflix". No auto-paste.
- On a verification link: notification with an **"Open link"** button; never opened automatically.
- Public open source, aimed at GitHub stars.

## 7. Constraints

- **Gmail:** IMAP with an app password (requires 2-step verification on the Google account). Avoids Google's restricted-scope OAuth review and paid security audit.
- **Yahoo, iCloud, Zoho, Fastmail, custom IMAP:** app passwords work. Ship presets (host/port) for the common ones, plus a "custom IMAP" option.
- **Outlook.com / Hotmail:** Microsoft turned off basic auth (and, in practice, app passwords) for IMAP in Sept 2024. It needs an OAuth 2.0 public-client flow (Entra app registration, scopes `IMAP.AccessAsUser.All offline_access`). There's no paid audit, but it's more work. That's v1.1.
- **Security:** the app password is stored in Windows Credential Manager (`keyring` crate), never in a plain file. Codes live in memory only; history is cleared on quit.
- **Unsigned installers trigger SmartScreen warnings.** Apply for free OSS code signing (SignPath Foundation) before launch; until then, document the warning in the README.

## 8. Approaches considered

| Approach | Trade-off | Verdict |
|---|---|---|
| Tauri v2 (Rust + web UI) | Small binary and RAM; Mac/Linux possible later; UI must be styled to look Fluent | **Chosen** |
| WinUI 3 (C#) | Native Fluent look for free; Windows-only forever | Rejected: limits reach |
| Electron | Easy, but about 100 MB and heavy RAM for a tray app | Rejected |

Email access: IMAP + app password (chosen) vs Gmail API OAuth (needs Google verification and a paid CASA audit for a public app, or a painful bring-your-own-key setup with 7-day token expiry).

## 9. How it works

### 9.1 Components

- **Rust core (src-tauri)**
  - `accounts`: account config (non-secret parts in a JSON settings file in AppData) plus secrets in Credential Manager. Multiple accounts are supported.
  - `watcher`: one task per account. Connect over IMAPS (TLS, port 993) and select INBOX. Use **IMAP IDLE** for push, re-issuing IDLE every ~25 min. If the server doesn't support IDLE, poll every 15 s. On disconnect, reconnect with exponential backoff (cap 5 min) and show the status in the tray.
  - It only looks at messages that arrive after the watcher starts (track the highest UID) and whose INTERNALDATE is ≤ 10 min old. It fetches headers plus the body (text and html parts) of new messages only. It never marks mail as read (`BODY.PEEK`).
  - `detector`: pure function `email → Option<Detection { kind: Code|Link, value, sender_name, confidence }>`. It's unit-testable in isolation (see 9.3).
  - `actions`: copy to the clipboard, show the notification, push to the flyout history (last 10 items, in memory).
  - Optional clipboard auto-clear: if the clipboard still holds the code after 2 min, clear it. Setting, default on.
  - **Clipboard privacy** *(builder's call)*: codes are always excluded from Windows cloud clipboard sync. By default they're also kept out of Win+V history, the way password managers do it, with a setting to allow it. This uses the Win32 clipboard formats `ExcludeClipboardContentFromMonitorProcessing` / `CanIncludeInClipboardHistory=0` / `CanUploadToCloudClipboard=0`, so clipboard writes go through a small Win32 module (the `windows` crate) instead of `tauri-plugin-clipboard-manager`.
  - **Spam/Junk** *(builder's call)*: watched too, because a missed code feels like the app is broken. Each account gets a second connection that IDLEs on the provider's Spam/Junk folder, found via the `\Junk` special-use flag, with a poll every 30 s if IDLE isn't available. That's 2 connections per account, well under Gmail's 15. Codes found in spam get the same handling, plus a "(from Spam)" note in the notification.
- **UI (web, inside Tauri)**
  - Tray flyout window: borderless, Mica effect, anchored above the tray icon (positioner plugin), closes on blur.
  - Setup / settings window.
- **Tauri plugins:** tray icon (core), clipboard-manager, notification, autostart (start with Windows, default on), single-instance, positioner, updater (signed updates from GitHub Releases).

### 9.2 Notifications

- Code: title "482913 copied", body "From Netflix · Ctrl+V to paste", button "Copy again".
- Link: title "Verification link from Notion", button "Open link". It opens in the default browser only on click.
- Low confidence: "Possible code from X: 482913", button "Copy". Not copied automatically.
- **Risk:** whether `tauri-plugin-notification` renders action buttons on Windows is unconfirmed. Spike it first (see §11). Fallbacks: the `tauri-winrt-notification` crate directly, or the community `tauri-plugin-notifications` fork.

### 9.3 Detection rules (the core; most effort goes here)

1. **Is it a verification email?** Score from the subject + first part of the body against a multilingual keyword list (v1: English, Arabic, Spanish, French, German, Portuguese, Turkish). Examples: "verification code", "one-time", "OTP", "sign in", "confirm your email", "security code", "رمز التحقق", "كود التفعيل", "código de verificación", "code de vérification", "Bestätigungscode". Sender hints (`no-reply`, `security`, `account`) add a little.
2. **Extract the code:** candidates are 4–8 digit numbers, or 6–8 character uppercase alphanumeric tokens, possibly split with a space or dash ("482 913", "AB12-CD"). Rank by closeness to the keywords and visual emphasis in the HTML (bold, large font, its own block). Reject years (19xx/20xx near date words), prices (currency symbols), phone numbers, order or invoice numbers (near "order", "invoice", "#"), and anything inside the footer or address.
3. **Extract a link** if there's no code: anchors whose text or URL contains verify / confirm / activate / magic / login / sign-in tokens. Exclude unsubscribe, privacy and help links.
4. **Confidence:** high means auto-copy; medium means notify with a "Copy" button; low means ignore.
5. **Test corpus:** about 100 realistic synthetic fixture emails (big senders' formats rebuilt by hand, no real user mail). Each is labeled with the expected result, including tricky negatives (receipts, newsletters with numbers). CI gate: zero false auto-copies on the negative set.
6. **Sender name:** the display name from `From`, falling back to the domain.

### 9.4 Screens

**Tray flyout (~360 px wide)**
```
┌─────────────────────────────┐
│ ● Watching · 2 accounts     │
├─────────────────────────────┤
│ 482913   Netflix     2m ago │ [copy]
│ 🔗 Verify link  Notion  8m  │ [open]
├─────────────────────────────┤
│ ⏸ Pause 1h    ⚙ Settings    │
└─────────────────────────────┘
```
- Empty state: "Waiting for verification emails. Codes will be copied automatically."
- Error state: "Can't reach gmail — retrying", with a "Fix" button that opens settings.

**First-run setup (one window, 3 steps)**
1. Choose a provider (Gmail, Yahoo, iCloud, Other). Each preset fills in the host and port.
2. Email + app password, with an "Open Google's app-password page" button and a 3-line guide for each provider.
3. Test the connection, then "✓ Watching inbox". Options: start with Windows (on), clear clipboard after 2 min (on).

**Tray icon states:** normal, paused (dimmed), error (badge).

**Visual reference:** FluentFlyout (Mica, light/dark, rounded 8 px corners), the PowerToys tray menu, EarTrumpet's click-to-open panel. Segoe UI Variable, Windows accent color. RTL-safe layout; UI strings English in v1, structured for i18n (Arabic next).

## 10. Repo and launch

- MIT license, README built with the `readme-optimization` skill: a one-line pitch, a GIF of the code being copied, install in one click, a "Privacy: what it reads, what it never does" section, and a comparison table vs extensions.
- GitHub Actions: `tauri-action` builds an NSIS installer on tag push; the `github-release` skill handles release hygiene. Submit to winget after v1.0.
- Launch posts: LinkedIn (`linkedin-writer`), plus Reddit r/windows and r/opensource, and Hacker News "Show HN".

## 11. Build order (for the plan)

1. **Spike (throwaway):** Tauri tray + Windows notification with an action button + clipboard. This confirms the notification risk from §9.2.
2. Detector crate + fixture corpus + tests (TDD).
3. IMAP watcher (IDLE, reconnect) against a real Gmail account.
4. Wire watcher → detector → actions.
5. Setup and flyout UI.
6. Settings, autostart, single-instance, pause.
7. Packaging, signing, updater, CI release.
8. README, GIF, launch.

## 12. Left to the builder

- The frontend framework (suggest Svelte or vanilla TS + Vite; keep it small).
- The exact IMAP and MIME crates (e.g. `async-imap` + `mail-parser`) and the TLS backend (rustls preferred).
- Detector scoring weights and thresholds, as long as the zero-false-auto-copy rule on the corpus holds.
- The settings file format and location, and log rotation (logs must never contain codes or email bodies).

## 13. Schedule assumptions *(builder's call)*

- No fixed launch date; plan full scope. One owner plus Claude doing the building.
- If time gets tight, cut in this order: Mica styling (fall back to a solid Fluent background), then the extra languages (keep English and Arabic), then multi-account (ship single-account). Never cut: the detector corpus and the zero-false-auto-copy gate.

## 14. Owner decisions (round 2)

- **Code signing:** launch unsigned first. The README explains the SmartScreen warning, with a "More info → Run anyway" screenshot. Apply to SignPath Foundation after the first public release and switch the CI to signed builds once approved. Goal 5 becomes "signed releases after SignPath approval".
- **Name:** `otp-tray`. Bundle identifier `io.github.<owner>.otp-tray`, AppData folder `otp-tray`, Credential Manager target prefix `otp-tray:`. The winget ID is decided at submission.
</content>
