//! Secret clipboard: writes text that stays out of cloud sync (always) and
//! out of Win+V history (unless the caller allows it).

pub trait Clipboard: Send + Sync {
    fn set_secret(&self, text: &str, allow_history: bool) -> Result<(), String>;
    fn get_text(&self) -> Option<String>;
    fn clear_if_equals(&self, expected: &str) -> bool;
}

#[cfg(windows)]
pub struct WinClipboard;

#[cfg(windows)]
mod imp {
    use super::{Clipboard, WinClipboard};
    use std::time::Duration;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    use windows::core::{PCWSTR, w};

    /// Test-only fail-point: makes the text put fail after the exclusion formats.
    #[cfg(test)]
    pub(super) static FAIL_TEXT_PUT: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    const OPEN_ATTEMPTS: u32 = 10;
    const OPEN_RETRY_DELAY: Duration = Duration::from_millis(20);

    /// Holds the clipboard open; closes it on drop on every path.
    pub(super) struct OpenGuard;

    impl OpenGuard {
        pub(super) fn open() -> Result<Self, String> {
            let mut last = String::new();
            for attempt in 0..OPEN_ATTEMPTS {
                // SAFETY: a null owner window associates the open with the current task.
                match unsafe { OpenClipboard(None) } {
                    Ok(()) => return Ok(OpenGuard),
                    Err(e) => last = e.to_string(),
                }
                if attempt + 1 < OPEN_ATTEMPTS {
                    std::thread::sleep(OPEN_RETRY_DELAY);
                }
            }
            Err(format!("OpenClipboard failed after retries: {last}"))
        }
    }

    impl Drop for OpenGuard {
        fn drop(&mut self) {
            // SAFETY: only constructed after a successful OpenClipboard.
            let _ = unsafe { CloseClipboard() };
        }
    }

    /// Allocates a movable global block holding `bytes` (at least 1 byte).
    fn alloc_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
        let size = bytes.len().max(1);
        // SAFETY: GlobalAlloc/GlobalLock/GlobalUnlock are used as documented; the
        // block is freed on every failure path and ownership passes to the
        // clipboard only after a successful SetClipboardData.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, size).map_err(|e| format!("GlobalAlloc: {e}"))?;
            let ptr = GlobalLock(h);
            if ptr.is_null() {
                let _ = GlobalFree(Some(h));
                return Err("GlobalLock returned null".into());
            }
            std::ptr::write_bytes(ptr as *mut u8, 0, size);
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(h);
            Ok(h)
        }
    }

    /// Hands a block to the clipboard; frees it if the clipboard did not take it.
    fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
        let h = alloc_bytes(bytes)?;
        // SAFETY: clipboard is open (caller holds OpenGuard); h is a valid HGLOBAL.
        match unsafe { SetClipboardData(format, Some(HANDLE(h.0))) } {
            Ok(_) => Ok(()),
            Err(e) => {
                // SAFETY: ownership was not transferred on failure.
                let _ = unsafe { GlobalFree(Some(h)) };
                Err(format!("SetClipboardData({format}): {e}"))
            }
        }
    }

    fn register(name: PCWSTR) -> Result<u32, String> {
        // SAFETY: name is a valid NUL-terminated wide string.
        let id = unsafe { RegisterClipboardFormatW(name) };
        if id == 0 {
            Err("RegisterClipboardFormatW failed".into())
        } else {
            Ok(id)
        }
    }

    fn put_dword(name: PCWSTR, value: u32) -> Result<(), String> {
        put(register(name)?, &value.to_le_bytes())
    }

    /// Reads CF_UNICODETEXT; caller must hold the clipboard open.
    fn read_text_open() -> Option<String> {
        let fmt = CF_UNICODETEXT.0 as u32;
        // SAFETY: clipboard is open; the returned handle is owned by the clipboard
        // and only read while locked.
        unsafe {
            if IsClipboardFormatAvailable(fmt).is_err() {
                return None;
            }
            let handle = GetClipboardData(fmt).ok()?;
            let h = HGLOBAL(handle.0);
            let ptr = GlobalLock(h) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let max = GlobalSize(h) / 2;
            let mut len = 0;
            while len < max && *ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(h);
            Some(text)
        }
    }

    fn write_all(text: &str, allow_history: bool) -> Result<(), String> {
        put_dword(w!("CanUploadToCloudClipboard"), 0)?;
        if allow_history {
            put_dword(w!("CanIncludeInClipboardHistory"), 1)?;
        } else {
            put(
                register(w!("ExcludeClipboardContentFromMonitorProcessing"))?,
                &[0],
            )?;
            put_dword(w!("CanIncludeInClipboardHistory"), 0)?;
        }

        #[cfg(test)]
        if FAIL_TEXT_PUT.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("injected failure".into());
        }
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
        put(CF_UNICODETEXT.0 as u32, &bytes)
    }

    impl Clipboard for WinClipboard {
        fn set_secret(&self, text: &str, allow_history: bool) -> Result<(), String> {
            let _open = OpenGuard::open()?;
            // SAFETY: clipboard is open.
            unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard: {e}"))?;

            // Exclusion formats go in first, so the text can never be on the
            // clipboard without them. Any failure wipes whatever was written.
            let result = write_all(text, allow_history);
            if result.is_err() {
                // SAFETY: clipboard is still open (guard held until return).
                let _ = unsafe { EmptyClipboard() };
            }
            result
        }

        fn get_text(&self) -> Option<String> {
            let _open = OpenGuard::open().ok()?;
            read_text_open()
        }

        fn clear_if_equals(&self, expected: &str) -> bool {
            let Ok(_open) = OpenGuard::open() else {
                return false;
            };
            if read_text_open().as_deref() != Some(expected) {
                return false;
            }
            // SAFETY: clipboard is open.
            unsafe { EmptyClipboard() }.is_ok()
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    use windows::core::w;

    // Tests touch the real, process-global clipboard.
    static LOCK: Mutex<()> = Mutex::new(());

    /// Serializes clipboard tests. Returns None (skip) on CI runners that have
    /// no usable desktop clipboard; locally a failure to open still fails.
    fn guard() -> Option<std::sync::MutexGuard<'static, ()>> {
        let g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if std::env::var_os("CI").is_some() && imp::OpenGuard::open().is_err() {
            eprintln!("CI without desktop clipboard: skipping clipboard test");
            return None;
        }
        Some(g)
    }

    fn format_available(name: windows::core::PCWSTR) -> bool {
        unsafe {
            let id = RegisterClipboardFormatW(name);
            id != 0 && IsClipboardFormatAvailable(id).is_ok()
        }
    }

    #[test]
    fn set_then_get_roundtrip() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("482913", false).unwrap();
        assert_eq!(cb.get_text().as_deref(), Some("482913"));
    }

    #[test]
    fn clear_if_equals_clears_match() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("771204", false).unwrap();
        assert!(cb.clear_if_equals("771204"));
        assert_eq!(cb.get_text(), None);
    }

    #[test]
    fn clear_if_equals_keeps_other_text() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("other text", true).unwrap();
        assert!(!cb.clear_if_equals("771204"));
        assert_eq!(cb.get_text().as_deref(), Some("other text"));
    }

    #[test]
    fn exclusion_formats_present() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("335577", false).unwrap();
        assert!(format_available(w!("CanIncludeInClipboardHistory")));
        assert!(format_available(w!("CanUploadToCloudClipboard")));
        assert!(format_available(w!(
            "ExcludeClipboardContentFromMonitorProcessing"
        )));
    }

    #[test]
    fn allow_history_omits_monitor_exclusion() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("335577", true).unwrap();
        assert!(format_available(w!("CanIncludeInClipboardHistory")));
        assert!(format_available(w!("CanUploadToCloudClipboard")));
        assert!(!format_available(w!(
            "ExcludeClipboardContentFromMonitorProcessing"
        )));
    }

    #[test]
    fn failure_after_empty_leaves_clipboard_empty() {
        let Some(_g) = guard() else { return };
        let cb = WinClipboard;
        cb.set_secret("previous", true).unwrap();
        imp::FAIL_TEXT_PUT.store(true, std::sync::atomic::Ordering::SeqCst);
        let r = cb.set_secret("999111", false);
        imp::FAIL_TEXT_PUT.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(r.is_err());
        assert_eq!(
            cb.get_text(),
            None,
            "code must not be left on the clipboard"
        );
        assert!(!format_available(w!("CanIncludeInClipboardHistory")));
        assert!(!format_available(w!("CanUploadToCloudClipboard")));
    }
}
