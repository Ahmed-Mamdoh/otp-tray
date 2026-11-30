# otp-tray

[![CI](https://github.com/Ahmed-Mamdoh/otp-tray/actions/workflows/ci.yml/badge.svg)](https://github.com/Ahmed-Mamdoh/otp-tray/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/Ahmed-Mamdoh/otp-tray?include_prereleases)](https://github.com/Ahmed-Mamdoh/otp-tray/releases/latest)
[![License: MIT](https://img.shields.io/github/license/Ahmed-Mamdoh/otp-tray)](LICENSE)

**otp-tray — grabs email verification codes and copies them for you. Ctrl+V and you're in.**

![Demo: signing in to Slack. The code email arrives, a notification says "WV9ALU copied, From Slack", the code is pasted into the page and the sign-in completes.](docs/media/demo.gif)

otp-tray is a small Windows 11 tray app. It watches your inbox over IMAP, spots the verification code in a new email, and copies it to the clipboard. It is not an authenticator app: it does not generate codes, it only reads the emails that already carry them.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/flyout-dark.png">
  <img src="docs/media/flyout-light.png" width="380" alt="The otp-tray flyout: the latest code 482 913 from Netflix with a Copy button, and earlier items below it: a Figma verification link, a Slack code LUP-UXJ, and a GitHub code from the Spam folder.">
</picture>

**Status:** early release (v0.1). It works day to day on Gmail and the other providers listed below, but expect rough edges. Bug reports with a synthetic example email are the most useful thing you can send.

**Not for you if:** your codes come by SMS (use Phone Link), you use Outlook.com or Hotmail (not supported yet), or you're on macOS or Linux (Windows only for now).

## Download

- Get the latest installer from the [releases page](https://github.com/Ahmed-Mamdoh/otp-tray/releases/latest).
- The installer is an NSIS setup of about 4.3 MB and installs per user (no admin rights needed).
- **SmartScreen warning.** The installer is not code-signed yet, because there is no code-signing certificate yet. Windows will show "Windows protected your PC". Click **More info**, then **Run anyway**. Signing through SignPath is planned.

<!-- smartscreen.png: add docs/media/smartscreen.png here (the "Windows protected your PC" dialog with More info expanded) -->

## Setup (about 2 minutes)

1. Open the app from the tray and pick your provider.
2. Create an app password at the provider's page (links below). Your normal password is not used.
3. Paste the app password. It is stored in Windows Credential Manager, not in a settings file.

| Provider | IMAP host | App password page |
| --- | --- | --- |
| Gmail | `imap.gmail.com` | https://myaccount.google.com/apppasswords |
| Yahoo | `imap.mail.yahoo.com` | https://login.yahoo.com/account/security |
| iCloud | `imap.mail.me.com` | https://account.apple.com/account/manage |
| Zoho | `imap.zoho.com` | https://accounts.zoho.com/home#security/app_password |
| Fastmail | `imap.fastmail.com` | https://app.fastmail.com/settings/security/apps |
| Other | your server, over TLS on port 993 | depends on your provider |

Outlook and Hotmail are not supported yet. Microsoft requires OAuth for IMAP, and that support is planned for a later release.

## Privacy: what it reads, what it never does

**It reads:**
- Only messages that arrive after the app starts and are at most 10 minutes old.
- The INBOX and the Spam/Junk folder.
- Messages are fetched with `BODY.PEEK`, so nothing is marked as read.

**It never does:**
- Store codes or history on disk. Detections are kept in memory only, capped at 10 items, and are gone when the app exits.
- Store your password in a settings file. The app password lives in Windows Credential Manager.
- Send telemetry. There is no analytics code.
- Make network requests except to your IMAP server and the GitHub update endpoint.
- Open links on its own. Links open only when you click **Open link**.
- Check for updates in the background. The update check runs only when you click it.

## Defaults

- Starts with Windows: **on** (you can turn it off).
- Clears the clipboard 2 minutes after an automatic copy: **on**.
- Codes are kept out of Win+V clipboard history. The "allow clipboard history" setting is **off** by default.
- Codes are kept out of the cloud clipboard. This is **always on** and not configurable.

## What you'll see

Notifications for a copied code read:

- `482913 copied`, with the body "From Netflix · Ctrl+V to paste", and a **Copy again** button.
- `Possible code from Netflix: 482913`, with the body "Not copied automatically", and a **Copy** button.
- `Verification link from Netflix`, with the body "Opens in your browser only when you click", and an **Open link** button.

A code that came from the Spam folder gets " (from Spam)" added to the body. Notification text never includes the link itself.

## How detection works

- **Keywords in seven languages:** English, Arabic, Spanish, French, German, Portuguese and Turkish.
- **Auto-copy only with evidence.** A code is copied automatically only when it sits next to a code word, is bold or large, or is in digit boxes. Anything else becomes a "Possible code" notification, and you choose whether to copy it.
- **Links:** only `https://` links are offered, and they are never opened automatically.
- **Test corpus:** 146 synthetic `.eml` files in `crates/otp-detector/tests/fixtures`: 83 positive and 63 negative. The manifest lists 145 of them with expected results (one Steam Guard sample is kept for the known gap below).
- **CI gate:** the build fails if any negative fixture is auto-copied. The threshold is zero false auto-copies.
- **Known gap:** 5-character codes, such as Steam Guard codes, are not detected yet.

## Compared with other options

| | otp-tray | Browser autofill extensions | Phone Link |
| --- | --- | --- | --- |
| Codes from | Email (IMAP) | Browser only | SMS only |
| Works for email codes | Yes | Browser only | No |
| Runs as | Windows tray app | Browser extension | Windows app |

Pick the tool that fits your setup. If your codes arrive by email and you want them on the clipboard on Windows, otp-tray is built for that.

## Build from source

Requirements: Rust stable (MSVC toolchain), Node 20.19 or newer, and Windows 11.

```sh
npm ci
npm run tauri dev      # run in development
npm run tauri build    # produce the NSIS installer
```

Tests:

```sh
cargo test --workspace -- --test-threads=1
```

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md) for the build, test and fixture rules. Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## License

MIT. See [LICENSE](LICENSE).
