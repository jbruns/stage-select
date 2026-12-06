//! An Ingest scan matches against each DAT Revision's Ingest index and never parses a DAT (#487): with a Source Set
//! of a ListXML of MAME's size class registered, a scan of a small file holds far less than the DAT. A test binary
//! of its own, so that its counting allocator sees no other test binary's allocations. SQLite allocates through C
//! malloc, which the counter can't see; its page cache is bounded by its own settings.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_api::JobState;
use stage_select_api::ingest::ItemState;
use stage_select_api::roots::{RootKind, RootSpec};
use stage_select_api::settings::{IngestCadence, SettingsUpdate};
use stage_select_store::Store;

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

fn scan(store: &Store) {
    let job = store.enqueue_ingest_scan("in", "Operator").unwrap();
    let claimed = store.claim_job().unwrap().unwrap();
    assert_eq!(claimed.id, job.id);
    let ended = store.run_ingest_scan_job(job.id).unwrap();
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
}

#[test]
fn an_ingest_scan_with_a_mame_source_set_registered_holds_far_less_than_its_dat() {
    let tmp = tempfile::tempdir().unwrap();
    let (sets, ingest) = (tmp.path().join("sets"), tmp.path().join("in"));
    std::fs::create_dir_all(sets.join("MAME")).unwrap();
    std::fs::create_dir_all(&ingest).unwrap();
    let store = Store::open(&tmp.path().join("store")).unwrap();
    for root in [
        RootSpec::new("sets", &sets),
        RootSpec::new("in", &ingest).of_kind(RootKind::Ingest),
    ] {
        store.register_root(&root, "test").unwrap();
    }
    let settle = IngestCadence {
        settle_secs: 0,
        scan_every_minutes: None,
    };
    store
        .update_settings(
            &SettingsUpdate {
                ingest_folders: Some([("in".to_owned(), settle)].into()),
                ..Default::default()
            },
            "Operator",
        )
        .unwrap();
    let listxml = tmp.path().join("mame.xml");
    let size = stage_select_test_fixtures::write_large_listxml(&listxml, MACHINES) as usize;
    store.import_dat(&listxml, None).unwrap();
    store.add_source_set("sets", "MAME", "MAME/MAME").unwrap();
    store.register_ingest_folder("in").unwrap();
    std::fs::write(ingest.join("note.bin"), b"hello!").unwrap();
    // The first scan sees it arrive; the next assesses it.
    scan(&store);

    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    scan(&store);
    let peak = PEAK.load(Ordering::SeqCst) - before;

    let item = store.ingest_items("in").unwrap().pop().unwrap();
    assert_eq!(item.state, ItemState::Assessed, "{item:?}");
    assert!(
        peak < size / 20,
        "{peak} bytes held at most while scanning, for a {size}-byte ListXML"
    );
}
