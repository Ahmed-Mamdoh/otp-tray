# Changelog

All notable changes are listed here. Versions follow [Semantic Versioning](https://semver.org/).

## [0.1.0] - unreleased

First public release.

### Added

- Windows 11 tray app that watches IMAP inboxes (INBOX and Spam/Junk) and copies new verification codes to the clipboard.
- Provider presets for Gmail, Yahoo, iCloud, Zoho and Fastmail, plus custom IMAP over TLS. App passwords are stored in Windows Credential Manager.
- Detector with keywords in English, Arabic, Spanish, French, German, Portuguese and Turkish. Codes are copied automatically only with evidence; others become a "Possible code" notification.
- Verification links offered behind an **Open link** button, `https://` only, never opened automatically.
- Clipboard writes kept out of Win+V history and the cloud clipboard; optional auto-clear after 2 minutes.
- Flyout with the last 10 detections (in memory only), pause, light/dark/system theme.
- Signed in-app updater (manual check only) and per-user NSIS installer.

### Known gaps

- Outlook.com and Hotmail (need Microsoft OAuth).
- 5-character codes such as Steam Guard.
- The installer is not code-signed yet, so SmartScreen warns on first run.

[0.1.0]: https://github.com/Ahmed-Mamdoh/otp-tray/releases/tag/v0.1.0
