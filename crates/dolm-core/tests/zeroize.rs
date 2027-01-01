//! Does freed memory still hold the text? This test binary swaps in an
//! allocator that looks at every block before it goes back to the system
//! and counts the ones that contain a marker. `SecretText` should leave
//! none behind. A plain `String` leaves one, which shows the check works.
//!
//! Everything runs in one test, so no other test's allocations get counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use dolm_core::SecretText;

const MARKER: &[u8] = b"zq-canary-4f81c9";

struct Inspecting;

static HITS: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Inspecting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the block is still ours until System.dealloc below, and
        // `layout.size()` bytes of it were allocated.
        let block = unsafe { std::slice::from_raw_parts(ptr, layout.size()) };
        if block.windows(MARKER.len()).any(|w| w == MARKER) {
            HITS.fetch_add(1, Ordering::SeqCst);
        }
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Inspecting = Inspecting;

fn marked() -> String {
    let mut s = String::from("Kündigung, Aktenzeichen ");
    s.push_str(std::str::from_utf8(MARKER).unwrap());
    s
}

/// Run `f` and count the freed blocks that held the marker meanwhile.
fn hits(f: impl FnOnce()) -> usize {
    let before = HITS.load(Ordering::SeqCst);
    f();
    HITS.load(Ordering::SeqCst) - before
}

#[test]
fn freed_memory_holds_no_text() {
    // The check itself: a plain String goes back to the allocator as it is.
    assert_eq!(hits(|| drop(marked())), 1);

    assert_eq!(hits(|| drop(SecretText::new(marked()))), 0, "drop");

    assert_eq!(
        hits(|| {
            let mut s = SecretText::new(marked());
            s.clear();
            drop(s);
        }),
        0,
        "clear"
    );

    // Growing moves the text to a new buffer many times over. Each old
    // buffer has to be zeroed before it's freed.
    assert_eq!(
        hits(|| {
            let mut s = SecretText::default();
            s.push_str(std::str::from_utf8(MARKER).unwrap());
            for _ in 0..200 {
                s.push_str(" und weiter");
            }
        }),
        0,
        "push_str"
    );

    // into_exposed hands out a plain String. Once that's dropped, the text
    // is in freed memory again, and that's the documented limit.
    assert_eq!(hits(|| drop(SecretText::new(marked()).into_exposed())), 1);
}
