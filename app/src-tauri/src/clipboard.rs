//! Copying a translation out, and taking it back.
//!
//! On Windows the app writes the clipboard itself instead of leaving it to
//! the webview, because that's the only way to mark the text as private.
//! Three registered formats go along with it, as Windows documents them:
//!
//! - `ExcludeClipboardContentFromMonitorProcessing` asks clipboard monitors
//!   to skip it,
//! - `CanIncludeInClipboardHistory` = 0 keeps it out of the history (Win+V),
//! - `CanUploadToCloudClipboard` = 0 keeps it off the cloud clipboard, which
//!   would otherwise sync it to the user's other devices.
//!
//! After a delay the app clears the clipboard again, but only if the text
//! there is still its own, which the clipboard's sequence number tells. The
//! text gets overwritten with zeros before the clipboard lets go of it.
//! Quitting the app clears it early, on the same terms.
//!
//! Elsewhere [`copy`] returns `Ok(false)` and the UI copies through the
//! webview, without the marks and without clearing.

use std::time::Duration;

/// Copy `text`, and clear it again after `clear_after` unless that's zero
/// or something else got copied meanwhile. `Ok(true)` when the copy
/// happened here, `Ok(false)` when this platform leaves it to the webview.
pub fn copy(text: &str, clear_after: Duration) -> Result<bool, String> {
    imp::copy(text, clear_after)
}

/// Clear a copy that's waiting to be cleared, if it's still there. For
/// when the app quits before the delay is up.
pub fn clear_pending() {
    imp::clear_pending();
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
    };
    use zeroize::Zeroize;

    const CF_UNICODETEXT: u32 = 13;

    /// The sequence number of the last copy that still has to be cleared,
    /// or zero.
    static PENDING: AtomicU32 = AtomicU32::new(0);

    /// The clipboard is shared, and another program may hold it for a moment.
    struct Open;

    impl Open {
        fn new() -> Result<Self, String> {
            for _ in 0..10 {
                // SAFETY: no owner window; released in Drop.
                if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                    return Ok(Self);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err("another program is holding the clipboard".into())
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: we opened it.
            unsafe { CloseClipboard() };
        }
    }

    fn format(name: &str) -> u32 {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated UTF-16 string.
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
    }

    /// Move `bytes` into a movable global block, which is what the
    /// clipboard takes ownership of.
    fn global(bytes: &[u8]) -> Result<HANDLE, String> {
        // SAFETY: the block is locked only while we write `bytes.len()`
        // bytes into it, and it's at least that big.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
            if h.is_null() {
                return Err("out of memory for the clipboard".into());
            }
            let p = GlobalLock(h).cast::<u8>();
            if p.is_null() {
                GlobalFree(h);
                return Err("couldn't lock clipboard memory".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            GlobalUnlock(h);
            Ok(h)
        }
    }

    fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
        let h = global(bytes)?;
        // SAFETY: the clipboard is open and emptied by us; on success it owns `h`.
        if unsafe { SetClipboardData(format, h) }.is_null() {
            unsafe { GlobalFree(h) };
            return Err("the clipboard refused the data".into());
        }
        Ok(())
    }

    pub fn copy(text: &str, clear_after: Duration) -> Result<bool, String> {
        let mut wide: Vec<u8> = text
            .encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        {
            let _open = Open::new()?;
            // SAFETY: the clipboard is open.
            unsafe { EmptyClipboard() };
            let result = put(CF_UNICODETEXT, &wide)
                .and_then(|()| put(format("ExcludeClipboardContentFromMonitorProcessing"), &[0]))
                .and_then(|()| put(format("CanIncludeInClipboardHistory"), &0u32.to_le_bytes()))
                .and_then(|()| put(format("CanUploadToCloudClipboard"), &0u32.to_le_bytes()));
            wide.zeroize();
            result?;
        }
        // Closing the clipboard counts as a change too, so the number that
        // stands for our copy is the one after the close, not before.
        // SAFETY: no preconditions.
        let sequence = unsafe { GetClipboardSequenceNumber() };
        if !clear_after.is_zero() {
            PENDING.store(sequence, Ordering::SeqCst);
            std::thread::spawn(move || {
                std::thread::sleep(clear_after);
                if PENDING
                    .compare_exchange(sequence, 0, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    clear_if_unchanged(sequence);
                }
            });
        }
        Ok(true)
    }

    pub fn clear_pending() {
        let sequence = PENDING.swap(0, Ordering::SeqCst);
        if sequence != 0 {
            clear_if_unchanged(sequence);
        }
    }

    /// Zero and empty the clipboard if nothing was copied since `sequence`.
    pub fn clear_if_unchanged(sequence: u32) -> bool {
        // SAFETY: no preconditions.
        if unsafe { GetClipboardSequenceNumber() } != sequence {
            return false;
        }
        let Ok(_open) = Open::new() else {
            return false;
        };
        // Check again now that nobody else can change it.
        if unsafe { GetClipboardSequenceNumber() } != sequence {
            return false;
        }
        // SAFETY: the clipboard is open, the handle is the clipboard's own
        // text block, locked only while it's zeroed.
        unsafe {
            let h = GetClipboardData(CF_UNICODETEXT);
            if !h.is_null() {
                let p = GlobalLock(h).cast::<u8>();
                if !p.is_null() {
                    std::ptr::write_bytes(p, 0, GlobalSize(h));
                    GlobalUnlock(h);
                }
            }
            EmptyClipboard();
        }
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn read_text() -> Option<String> {
            let _open = Open::new().ok()?;
            // SAFETY: the clipboard is open; the block is read while locked.
            unsafe {
                let h = GetClipboardData(CF_UNICODETEXT);
                if h.is_null() {
                    return None;
                }
                let p = GlobalLock(h).cast::<u16>();
                let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                GlobalUnlock(h);
                Some(s)
            }
        }

        fn has(name: &str) -> bool {
            let _open = Open::new().unwrap();
            // SAFETY: the clipboard is open.
            !unsafe { GetClipboardData(format(name)) }.is_null()
        }

        // One test, because they all share the one clipboard. It replaces
        // whatever is on it, so it only runs when asked for.
        #[test]
        #[ignore = "uses the real clipboard; run with --ignored"]
        fn copies_marks_and_clears_only_its_own_text() {
            copy("Vertraulich: Kündigung", Duration::ZERO).unwrap();
            assert_eq!(read_text().as_deref(), Some("Vertraulich: Kündigung"));
            assert!(has("CanIncludeInClipboardHistory"));
            assert!(has("CanUploadToCloudClipboard"));
            assert!(has("ExcludeClipboardContentFromMonitorProcessing"));

            let seq = unsafe { GetClipboardSequenceNumber() };
            assert!(clear_if_unchanged(seq));
            assert_eq!(read_text(), None);

            copy("erste", Duration::ZERO).unwrap();
            let seq = unsafe { GetClipboardSequenceNumber() };
            copy("zweite", Duration::ZERO).unwrap();
            assert!(!clear_if_unchanged(seq), "cleared text that wasn't its own");
            assert_eq!(read_text().as_deref(), Some("zweite"));

            copy("kurz", Duration::from_millis(200)).unwrap();
            std::thread::sleep(Duration::from_millis(800));
            assert_eq!(read_text(), None, "the timed clear didn't happen");

            copy("beim Beenden", Duration::from_secs(60)).unwrap();
            clear_pending();
            assert_eq!(read_text(), None, "quitting didn't clear it");
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::Duration;

    pub fn copy(_: &str, _: Duration) -> Result<bool, String> {
        Ok(false)
    }

    pub fn clear_pending() {}
}

#[cfg(test)]
mod tests {
    #[cfg(not(windows))]
    #[test]
    fn other_platforms_leave_it_to_the_webview() {
        assert_eq!(super::copy("x", std::time::Duration::ZERO), Ok(false));
    }
}
