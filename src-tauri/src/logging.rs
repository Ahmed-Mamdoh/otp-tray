//! File logging: daily files in `<data dir>/logs`, newest 7 kept, level info.
//!
//! Log macros across the app carry ids, kinds and counts only: never codes,
//! links, message bodies or passwords. The panic hook below follows the same
//! rule (location only, never the payload, which may quote data).

use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};

/// Number of daily log files kept; older ones are pruned by the appender.
pub const KEEP_LOG_FILES: usize = 7;

/// Keeps the background writer alive; dropping it flushes and stops logging.
pub struct LogGuard(#[allow(dead_code)] WorkerGuard);

/// Starts logging into `dir`. Returns `None` if the file appender cannot be
/// created, so the app still runs (just without a log file).
pub fn init(dir: &Path) -> Option<LogGuard> {
    std::fs::create_dir_all(dir).ok()?;
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix("otp-tray")
        .filename_suffix("log")
        .max_log_files(KEEP_LOG_FILES)
        .build(dir)
        .ok()?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(writer)
        .try_init()
        .ok()?;
    std::panic::set_hook(Box::new(|info| {
        let (file, line) = info
            .location()
            .map(|l| (l.file(), l.line()))
            .unwrap_or(("?", 0));
        tracing::error!(file, line, "panic");
    }));
    Some(LogGuard(guard))
}
