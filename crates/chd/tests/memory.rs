//! Verifying a CHD holds what it reads within a small bound whatever its hunk count (ADR 0035): a CHD of three million
//! hunks, whose expanded map would take 36 MB as chdman holds it, is verified in well under 2 MiB, little more than one
//! of 65,536 hunks. A test binary of its own, so that its counting allocator sees no other test binary's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use stage_select_chd::{Digester, read_header, verify};
use stage_select_test_fixtures::chd::{V5Hunk, noise, v5_references};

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

/// The counters are global, so a test measuring them must be the only one allocating.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The hunk size: small, so that millions of hunks hash in seconds.
const HUNK: u32 = 16;
/// Stored hunks, more than the reader keeps, so that the references to them in turn are each found again from a
/// checkpoint of the map.
const STORED: u64 = 20;

/// Writes a CHD of `hunks` hunks at `path`: [`STORED`] stored, then references to them, in turn and in runs.
fn write(path: &Path, hunks: u64) {
    let chd = v5_references(hunks, HUNK, |h| match h {
        h if h < STORED => V5Hunk::Stored((0..HUNK as u8).map(|b| b ^ h as u8).collect()),
        h if h % 1000 < 500 => V5Hunk::SameAs(h % STORED),
        h => V5Hunk::SameAs((h / 1000) % STORED),
    });
    std::fs::write(path, chd).unwrap();
}

/// The most bytes held at once, above those held before, while the CHD at `path` is verified.
fn peak_while_verified(path: &Path) -> usize {
    let file = File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let mut hashed = 0;
    let verified = verify(&file, &header, &|| false, &mut |n| hashed += n);
    let peak = PEAK.load(Ordering::SeqCst) - before;
    let verified = verified.unwrap();
    assert_eq!(verified.sha1, header.sha1);
    assert_eq!(hashed, header.logical_bytes);
    peak
}

#[test]
fn verifying_a_chd_of_millions_of_hunks_holds_no_more_than_one_of_thousands() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let (small, large) = (dir.path().join("small.chd"), dir.path().join("large.chd"));
    write(&small, 65_536);
    write(&large, 3_000_000);

    let small = peak_while_verified(&small);
    let large = peak_while_verified(&large);

    assert!(large < 2 << 20, "{large} bytes held for 3,000,000 hunks");
    // What grows is a checkpoint every 4,096 hunks: about 700 of them.
    assert!(
        large - small.min(large) < 128 << 10,
        "{small} bytes held for 65,536 hunks, {large} for 3,000,000"
    );
}

/// A hunk of 1 MiB, the largest chdman makes.
const LARGE_HUNK: u32 = 1 << 20;

/// Writes a CHD of hunks of [`LARGE_HUNK`] at `path`: four stored as they are, then references to each in turn.
fn write_large(path: &Path) {
    let chd = v5_references(16, LARGE_HUNK, |h| match h {
        h if h < 4 => V5Hunk::Stored(noise(h, LARGE_HUNK as usize)),
        h => V5Hunk::SameAs(h % 4),
    });
    std::fs::write(path, chd).unwrap();
}

#[test]
fn a_digester_holds_nothing_for_its_chd_until_it_digests_a_hunk() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.chd");
    write_large(&path);
    let header = read_header(&File::open(&path).unwrap()).unwrap();

    let before = HELD.load(Ordering::SeqCst);
    let digester = Digester::new(&header).unwrap();
    let held = HELD.load(Ordering::SeqCst) - before;
    drop(digester);

    assert!(
        held < 4 << 10,
        "{held} bytes held by a digester that has digested nothing"
    );
}

#[test]
fn verifying_a_chd_of_large_hunks_holds_about_two_of_them() {
    let _alone = alone();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.chd");
    write_large(&path);

    let peak = peak_while_verified(&path);

    // One hunk kept, expanded, and one hunk's stored bytes read, with the map's window and its codec.
    assert!(peak < 3 << 20, "{peak} bytes held for hunks of 1 MiB");
}
