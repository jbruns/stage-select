//! Reading a DAT holds the parsed DAT, never the file's bytes beside it (#487): the most memory held while a ListXML
//! of MAME's size class is read stays near what the parsed DAT keeps, under half the file's size (#490). A test binary of its own, so that its counting
//! allocator sees no other test binary's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_engine::dat::Dat;

struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let held = HELD.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(held, Ordering::SeqCst);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::SeqCst);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Tens of thousands of machines, as a MAME ListXML has about 50,000.
const MACHINES: usize = 20_000;

#[test]
fn reading_a_listxml_holds_the_parsed_dat_and_not_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mame.xml");
    let size = stage_select_test_fixtures::write_large_listxml(&path, MACHINES) as usize;

    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let dat = Dat::read(&path).unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    let kept = HELD.load(Ordering::SeqCst) - before;

    assert_eq!(dat.games.len(), MACHINES + 2);
    // What the parse holds beyond the DAT it keeps: its read buffer, and a collection's old and new storage while
    // it grows. Holding the file whole would add all of `size`.
    assert!(
        peak < kept + size / 4,
        "{peak} bytes held at most, {kept} kept, for a {size}-byte ListXML"
    );
    // The parsed DAT holds each string it repeats once, and no room it doesn't use (#490): it took three quarters of
    // the file's size when it held each where it is used.
    assert!(
        peak < size / 2,
        "{peak} bytes held at most for a {size}-byte ListXML"
    );
}
