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

/// Making a disc's CHD (ADR 0013) holds a few MiB for each thread it compresses on and, for chd-rs's writer, its map
/// and its index of the hunks it has stored, at most 115 bytes a hunk: what `docs/memory.md` records.
mod making {
    use super::*;
    use stage_select_chd::make::{Disc, Sheet, make};
    use stage_select_test_fixtures::disc::{self, Data, Track, track};
    use std::num::NonZeroUsize;
    use std::os::unix::fs::FileExt;

    const MIB: usize = 1 << 20;

    /// The most bytes held at once, above those held before, while `disc` is made on `threads` threads, its bytes read
    /// with `input`.
    fn peak_while_made(
        disc: &Disc,
        input: &mut stage_select_chd::make::Input<'_>,
        out: &Path,
        threads: usize,
    ) -> usize {
        let before = HELD.load(Ordering::SeqCst);
        PEAK.store(before, Ordering::SeqCst);
        make(
            disc,
            input,
            File::create(out).unwrap(),
            NonZeroUsize::new(threads).unwrap(),
            &|| false,
            &mut |_| {},
        )
        .unwrap();
        PEAK.load(Ordering::SeqCst) - before
    }

    /// The most bytes held at once while the CD whose cue sheet is `cue`, in `dir`, is made on `threads` threads.
    fn peak_of_cd(dir: &Path, cue: &str, threads: usize) -> usize {
        let disc = Disc::Cd(
            Sheet::parse(cue.as_bytes(), &mut |name| {
                std::fs::metadata(dir.join(name)).map(|m| m.len())
            })
            .unwrap(),
        );
        let files: Vec<File> = disc
            .files()
            .iter()
            .map(|f| File::open(dir.join(f)).unwrap())
            .collect();
        peak_while_made(
            &disc,
            &mut |i, at, buf| files[i].read_exact_at(buf, at),
            &dir.join("out.chd"),
            threads,
        )
    }

    /// The most bytes held at once while a DVD of `hunks` hunks is made on one thread: each hunk different, so that
    /// each is stored and indexed, but quick to compress, zeros but for its number.
    fn peak_of_dvd(dir: &Path, hunks: u64) -> usize {
        let disc = Disc::dvd(hunks * 4096).unwrap();
        peak_while_made(
            &disc,
            &mut |_, at, buf| {
                buf.fill(0);
                buf[..8].copy_from_slice(&(at / 4096).to_le_bytes());
                Ok(())
            },
            &dir.join("out.chd"),
            1,
        )
    }

    #[test]
    fn making_a_cd_holds_a_few_mib_and_under_3_mib_for_each_thread() {
        use Data::*;
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let cue = disc::cd(
            dir.path(),
            "cd",
            &[
                track("MODE1/2352", Mode1, 1201),
                track("AUDIO", Audio, 905).pregap(150),
                track("AUDIO", Audio, 735).pregap(150),
            ],
            7,
        );

        let one = peak_of_cd(dir.path(), &cue, 1);
        let four = peak_of_cd(dir.path(), &cue, 4);
        eprintln!("CD: {one} bytes on one thread, {four} on four");

        assert!(one < 5 * MIB, "{one} bytes on one thread");
        let each = four.saturating_sub(one) / 3;
        assert!(
            each < 3 * MIB,
            "{each} bytes for each thread past the first"
        );
    }

    #[test]
    fn making_a_gd_rom_holds_what_a_cd_does_though_its_single_density_area_is_padded() {
        use Data::*;
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let cue = disc::cd(
            dir.path(),
            "gd",
            &[
                Track {
                    ahead: "REM SINGLE-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 300)
                },
                track("AUDIO", Audio, 225).pregap(150),
                Track {
                    ahead: "REM HIGH-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 1003)
                },
            ],
            5,
        );

        let one = peak_of_cd(dir.path(), &cue, 1);
        eprintln!("GD-ROM: {one} bytes on one thread");

        // Padded to 45,000 frames, the single-density area is over 5,000 hunks, all but a few of them the same.
        assert!(one < 5 * MIB, "{one} bytes on one thread");
    }

    /// What `docs/memory.md` states making a CHD holds at most: 1.5 MiB, 2.5 MiB for each thread, and this for each
    /// hunk, whose index of distinct hunks, as it grows, briefly holds its old table beside the new one.
    const RULE_PER_HUNK: usize = 115;
    const RULE_BASE: usize = 3 * MIB / 2;
    const RULE_PER_THREAD: usize = 5 * MIB / 2;

    #[test]
    fn a_disc_over_the_limit_is_refused_holding_nothing_for_it() {
        use stage_select_chd::make::{DVD_IMAGE_LIMIT, Failure};
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        let out = File::create(dir.path().join("out.chd")).unwrap();
        let disc = Disc::Dvd {
            bytes: DVD_IMAGE_LIMIT + 2048,
        };
        let before = HELD.load(Ordering::SeqCst);
        PEAK.store(before, Ordering::SeqCst);
        let made = make(
            &disc,
            &mut |_, _, _| panic!("nothing is read"),
            &out,
            NonZeroUsize::new(4).unwrap(),
            &|| false,
            &mut |_| {},
        );
        let peak = PEAK.load(Ordering::SeqCst) - before;
        assert!(matches!(made, Err(Failure::Refused(_))), "{made:?}");
        // Its reason alone, a sentence.
        assert!(peak < 1024, "{peak} bytes held to refuse it");
        assert_eq!(out.metadata().unwrap().len(), 0);
    }

    /// What making the largest DVD image a CHD is made of holds: the figure `docs/memory.md`, the API's
    /// `LARGE_CHD_MIB` and the "Large CHDs at once" setting state for one large CHD, measured, as this test does in a
    /// release build in about eight minutes. Run it with `--ignored` whenever chd-rs or the maker changes, and restate
    /// the figure if it moves out of its MiB.
    #[test]
    #[ignore = "makes a 9 GiB DVD's CHD; run with --ignored, in release, to measure LARGE_CHD_MIB"]
    fn making_a_dvd_image_at_the_limit_holds_the_figure_stated_for_a_large_chd() {
        use stage_select_api::settings::LARGE_CHD_MIB;
        use stage_select_chd::make::{DVD_IMAGE_LIMIT, MOST_HUNKS};
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(DVD_IMAGE_LIMIT / 4096, MOST_HUNKS);
        let peak = peak_of_dvd(dir.path(), MOST_HUNKS);
        eprintln!("DVD at the limit: {peak} bytes for {MOST_HUNKS} hunks");
        let stated = LARGE_CHD_MIB as usize * MIB;
        assert!(
            peak <= stated && peak > stated - MIB,
            "{peak} bytes, {:.2} MiB, where {LARGE_CHD_MIB} MiB is stated",
            peak as f64 / MIB as f64
        );
    }

    #[test]
    fn making_a_dvd_holds_at_most_115_bytes_a_hunk_as_its_index_grows() {
        let _alone = alone();
        let dir = tempfile::tempdir().unwrap();
        // chd-rs's index of distinct hunks is a hash table that doubles once it is seven eighths full, so making a
        // disc's last hunk the first past 57,344 and 114,688 measures it while its old and new tables are both held:
        // the most it holds for its hunks.
        let (small, large) = (57_345, 114_689);
        let at_small = peak_of_dvd(dir.path(), small);
        let at_large = peak_of_dvd(dir.path(), large);
        eprintln!("DVD: {at_small} bytes for {small} hunks, {at_large} for {large}");

        for (hunks, peak) in [(small, at_small), (large, at_large)] {
            let rule = RULE_BASE + RULE_PER_THREAD + RULE_PER_HUNK * hunks as usize;
            assert!(
                peak <= rule,
                "{peak} bytes for {hunks} hunks, past the rule's {rule}"
            );
        }
        let each = (at_large - at_small) / (large - small) as usize;
        assert!(
            each <= RULE_PER_HUNK,
            "{each} bytes for each hunk more, past the rule's {RULE_PER_HUNK}"
        );
    }
}
