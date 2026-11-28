# Security policy

## Reporting a vulnerability

Please do not open a public issue for security problems.

Report privately through GitHub Security Advisories:
https://github.com/Ahmed-Mamdoh/otp-tray/security/advisories/new

Include what you found, the steps to reproduce it, and the version (the `version` field in `src-tauri/tauri.conf.json`). Do not send real email content or real codes. A synthetic `.eml` that shows the problem is enough.

This is a small open-source project. I will acknowledge a report as soon as I can, and I will keep you updated while I work on a fix. Please give me a reasonable time to ship a fix before you disclose publicly.

## In scope

- The app's code in this repository.
- How it handles IMAP connections, TLS, and the app password (stored in Windows Credential Manager).
- Clipboard handling, including the auto-clear timer and the Win+V and cloud clipboard exclusions.
- Link handling: only `https://` links may be opened, and only after a click.
- The update check and installer update path (the updater endpoint and its signature checks).
- Detection bugs that could copy the wrong value automatically.

## Out of scope

- Security problems in your email provider's IMAP service or its app-password system.
- Problems that need an attacker who already controls your Windows account or your machine.
- Social engineering, and reports about SmartScreen warnings on the unsigned v1 installer (this is a known, documented limitation).
