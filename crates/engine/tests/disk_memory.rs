//! What a full Audit holds while it reads many Disks at once (#524): each reader on a CHD of large hunks holds that
//! Disk's kept hunks and the batches it hands its hash worker, so 48 readers hold 48 of those together. They are counted
//! with 48 readers and 48 hash workers, as the unthrottled Pace allows, and with 48 readers sharing two hash workers,
//! where all but two wait for one. And a few large Disks of compressed hunks, each split across the hash workers
//! nobody is using (#517), whose lent permits each hold one batch more. A test binary of its own, so that its counting
//! allocator sees no other test binary's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_engine::pool::Pool;
use stage_select_engine::{AuditEvidence, Finding, Options, Pools, Workers};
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

const MIB: usize = 1 << 20;

/// The hunk size: chdman's largest, 1 MiB.
const HUNK: u32 = 1 << 20;
/// Hunks stored as they are, the most a hunk can cost to hand over.
const STORED: u64 = 5;
/// Hunks in all: after the stored ones, references to them in turn, each to one the reader no longer keeps, so that
/// each is read again and handed over whole.
const HUNKS: u64 = 40;

/// The readers: the Ceiling's default, all at work at the unthrottled Pace.
const READERS: usize = 48;

/// What each reader may hold for a Disk of 1 MiB hunks, as `docs/memory.md` states it.
const PER_READER: usize = 4 * MIB;

/// Writes `disks` Disks, one CHD each, as hard links to one, and a ListXML listing each; returns the ListXML's path.
fn write_disks(dir: &Path, set: &Path, disks: usize) -> std::path::PathBuf {
    let chd = v5_references(HUNKS, HUNK, |h| match h {
        h if h < STORED => V5Hunk::Stored(noise(h, HUNK as usize)),
        h => V5Hunk::SameAs(h % STORED),
    });
    write_disks_of(dir, set, disks, &chd)
}

/// Writes `disks` Disks, each a hard link to the CHD `chd`, and a ListXML listing each; returns the ListXML's path.
fn write_disks_of(dir: &Path, set: &Path, disks: usize, chd: &[u8]) -> std::path::PathBuf {
    let first = dir.join("disk.chd");
    std::fs::write(&first, chd).unwrap();
    let header = stage_select_chd::read_header(&std::fs::File::open(&first).unwrap()).unwrap();
    let sha1: String = header.sha1.iter().map(|b| format!("{b:02x}")).collect();
    let machines: Vec<(String, String)> = (0..disks)
        .map(|i| {
            let name = format!("m{i:02}");
            std::fs::create_dir_all(set.join(&name)).unwrap();
            std::fs::hard_link(&first, set.join(&name).join(format!("{name}.chd"))).unwrap();
            let body = format!(
                r#"    <disk name="{name}" sha1="{sha1}" region="ide:0:hdd" index="0" writable="no"/>"#
            );
            (name, body)
        })
        .collect();
    let machines: Vec<(&str, &str, &str)> = (machines.iter())
        .map(|(n, b)| (n.as_str(), "", b.as_str()))
        .collect();
    let dat = dir.join("mame.xml");
    std::fs::write(&dat, stage_select_test_fixtures::listxml(&machines)).unwrap();
    dat
}

/// The most memory a full Audit of `READERS` Disks held, beyond what was held before it, with `workers`.
fn peak_reading_disks(workers: Workers) -> usize {
    let dir = tempfile::tempdir().unwrap();
    let set = dir.path().join("set");
    std::fs::create_dir_all(&set).unwrap();
    let dat = write_disks(dir.path(), &set, READERS);
    peak_auditing(&dat, &set, READERS, workers, None)
}

/// The most memory a full Audit of the `disks` Disks of `set`, as `dat` lists them, held beyond what was held before
/// it, with `workers` and `pools`.
fn peak_auditing(
    dat: &Path,
    set: &Path,
    disks: usize,
    workers: Workers,
    pools: Option<Pools>,
) -> usize {
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let report = stage_select_engine::audit_with(
        dat,
        set,
        &Options {
            file: "mame.xml".into(),
            confine: None,
            workers,
            pools,
            progress: None,
            evidence: AuditEvidence::Full,
            reads: None,
            tally: Default::default(),
            placed: &[],
        },
    )
    .unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    let matched = (report.entries.iter())
        .filter(|e| e.finding == Finding::Matched)
        .count();
    assert_eq!(matched, disks, "every Disk is proven");
    peak
}

#[test]
fn many_readers_on_disks_of_large_hunks_hold_no_more_than_the_memory_rule_says() {
    for hashers in [READERS, 2] {
        let peak = peak_reading_disks(Workers {
            readers: READERS,
            hashers,
        });
        eprintln!(
            "{READERS} readers, {hashers} hash workers: {:.1} MiB",
            peak as f64 / MIB as f64
        );
        // A reader waiting for a hash worker holds nothing for its Disk, so with two hash workers only two Disks'
        // hunks are held.
        let bound = READERS.min(hashers) * PER_READER + 4 * MIB;
        assert!(
            peak <= bound,
            "{READERS} readers and {hashers} hash workers held {peak} bytes, over {bound}"
        );
    }
}

/// Hunks of a large Disk: 512 MiB of them, as large as a Disk is when its read is split.
const LARGE_HUNKS: u64 = 512;
/// The hunks of a large Disk stored compressed, each a batch of its own: the rest are the same as the last of them.
const DEFLATED: u64 = 48;

#[test]
fn large_disks_split_across_the_hash_workers_nobody_uses_hold_no_more_than_the_memory_rule_says() {
    let chd = v5_references(LARGE_HUNKS, HUNK, |h| match h {
        h if h < DEFLATED => V5Hunk::Deflated(
            format!("hunk {h} of a large disk ")
                .into_bytes()
                .into_iter()
                .cycle()
                .take(HUNK as usize)
                .collect(),
        ),
        _ => V5Hunk::SameAs(DEFLATED - 1),
    });
    for (disks, readers, hashers) in [(2, 2, 16), (4, 4, 3)] {
        let dir = tempfile::tempdir().unwrap();
        let set = dir.path().join("set");
        std::fs::create_dir_all(&set).unwrap();
        let dat = write_disks_of(dir.path(), &set, disks, &chd);
        let (reader_pool, hasher_pool) = (Pool::new(readers), Pool::new(hashers));
        let pools = Pools {
            readers: &reader_pool,
            hashers: &hasher_pool,
        };
        let workers = Workers { readers, hashers };

        let peak = peak_auditing(&dat, &set, disks, workers, Some(pools));

        let at_once = hasher_pool.most_at_once();
        eprintln!(
            "{disks} large Disks, {readers} readers, {hashers} hash workers, at most {at_once} at work: {:.1} MiB",
            peak as f64 / MIB as f64
        );
        // Every hash worker permit at work, a Disk's own or lent to one of its helpers, holds at most about 4 MiB.
        let bound = at_once * PER_READER + 4 * MIB;
        assert!(
            peak <= bound,
            "{disks} large Disks with {at_once} hash workers at work held {peak} bytes, over {bound}"
        );
        if hashers > disks {
            assert!(at_once > disks, "the hash workers nobody used helped");
        }
        assert_eq!((hasher_pool.taken(), hasher_pool.lent()), (0, 0));
    }
}
