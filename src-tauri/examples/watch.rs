//! Manual check for the IMAP watcher against a real account.
//!
//! PowerShell:
//!   $env:OTP_TRAY_EMAIL = "you@gmail.com"
//!   $env:OTP_TRAY_PASSWORD = "<16-char app password>"
//!   # optional, defaults to imap.gmail.com:
//!   $env:OTP_TRAY_HOST = "imap.gmail.com"
//!   cargo run --example watch -p otp-tray
//!
//! Prints status changes and, for each new message, its folder and size
//! (never the message itself). Stop with Ctrl+C.

use otp_tray_lib::settings::{AccountConfig, Provider};
use otp_tray_lib::watcher::{WatchEvent, connect_error_message, spawn_account, test_login};
use tokio::sync::mpsc;

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        eprintln!("set {name} first");
        std::process::exit(2);
    })
}

#[tokio::main]
async fn main() {
    let email = env("OTP_TRAY_EMAIL");
    let password = env("OTP_TRAY_PASSWORD");
    let host = std::env::var("OTP_TRAY_HOST").unwrap_or_else(|_| "imap.gmail.com".to_string());
    let provider = if host == "imap.gmail.com" {
        Provider::Gmail
    } else {
        Provider::Custom
    };
    let cfg = AccountConfig {
        id: "example".to_string(),
        email,
        provider,
        host,
        port: 993,
    };

    print!("connection test: ");
    match test_login(&cfg, &password).await {
        Ok(()) => println!("ok"),
        Err(e) => {
            println!("{} ({e})", connect_error_message(&e));
            std::process::exit(1);
        }
    }

    let (tx, mut rx) = mpsc::channel(32);
    let _cancel = spawn_account(cfg, password, tx);
    let start = std::time::Instant::now();
    while let Some(ev) = rx.recv().await {
        let t = start.elapsed().as_secs_f32();
        match ev {
            WatchEvent::Status { account_id, status } => {
                println!("[{t:7.1}s] {account_id}: status {status:?}");
            }
            WatchEvent::NewMessage {
                account_id,
                folder,
                raw,
            } => {
                println!(
                    "[{t:7.1}s] {account_id}: NewMessage in {folder:?}, {} bytes",
                    raw.len()
                );
            }
        }
    }
}
