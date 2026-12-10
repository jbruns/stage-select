//! An Audit of a non-merged arcade family grows linearly with the family (#499): in a non-merged set a ROM a family
//! shares is in each of its ZIPs, and an Entry listing every Game with that ROM listed the family again for each ZIP.
//! The Entries' ROMs, the Available Elsewhere it reports, and the most memory the Audit holds are counted at a family
//! size and at twice it, read in full and as a quick inventory. A test binary of its own, so that its counting
//! allocator sees no other test binary's allocations.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_engine::{AuditEvidence, Options, Report};
use stage_select_test_fixtures::{BiosFamily, write_bios_family};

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

/// What an Audit of a family held and reported.
#[derive(Debug, Clone, Copy)]
struct Counted {
    /// The ROMs every Entry lists.
    roms: usize,
    /// The bytes of each Entry's ROMs as the store writes them, JSON.
    roms_json: usize,
    /// The Games named for each ROM Available Elsewhere.
    elsewhere: usize,
    /// The most memory the Audit held beyond what was held before it.
    peak: usize,
}

fn audit(games: usize, bios_zip: bool, evidence: AuditEvidence) -> (Counted, Report) {
    let dir = tempfile::tempdir().unwrap();
    let set = dir.path().join("set");
    std::fs::create_dir_all(&set).unwrap();
    let family = BiosFamily {
        bios_roms: 8,
        games,
        bios_zip,
        // Without the BIOS's ZIP, every other Game is Missing, each BIOS ROM of it in every ZIP there is.
        absent_every: (!bios_zip).then_some(2),
        torrentzip: false,
    };
    let dat = write_bios_family(dir.path(), &set, &family);
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let report = stage_select_engine::audit_with(
        &dat,
        &set,
        &Options {
            file: "family.xml".into(),
            confine: None,
            workers: stage_select_engine::ONE_WORKER_EACH,
            pools: None,
            progress: None,
            evidence,
            reads: None,
            tally: Default::default(),
            placed: &[],
        },
    )
    .unwrap();
    let peak = PEAK.load(Ordering::SeqCst) - before;
    let counted = Counted {
        roms: report.entries.iter().map(|e| e.roms.len()).sum(),
        roms_json: (report.entries.iter())
            .map(|e| serde_json::to_string(&e.roms).unwrap().len())
            .sum(),
        elsewhere: (report.games.iter())
            .flat_map(|g| &g.available_elsewhere)
            .map(|_| 1)
            .sum(),
        peak,
    };
    (counted, report)
}

/// Fails when any count at twice the family's size is more than about twice what it is at its size.
fn grows_linearly(at_k: Counted, at_2k: Counted, what: &str) {
    let linear = |k: usize, k2: usize| k2 <= k * 9 / 4 + 64;
    for (name, k, k2) in [
        ("ROMs listed", at_k.roms, at_2k.roms),
        ("bytes of ROMs listed", at_k.roms_json, at_2k.roms_json),
        ("Games Available Elsewhere", at_k.elsewhere, at_2k.elsewhere),
        ("peak bytes", at_k.peak, at_2k.peak),
    ] {
        assert!(
            linear(k, k2),
            "{what}: {name} grew from {k} to {k2} as the family doubled ({at_k:?} → {at_2k:?})"
        );
    }
}

/// A few hundred Games on one BIOS, as in a real BIOS family.
const GAMES: usize = 240;

#[test]
fn an_audits_entries_and_memory_grow_linearly_with_a_non_merged_family() {
    for evidence in [AuditEvidence::Full, AuditEvidence::Quick] {
        for bios_zip in [true, false] {
            let what = format!("{evidence:?}, BIOS ZIP {bios_zip}");
            let (at_k, small) = audit(GAMES, bios_zip, evidence);
            let (at_2k, _) = audit(2 * GAMES, bios_zip, evidence);
            eprintln!("{what}: {at_k:?} → {at_2k:?}");
            grows_linearly(at_k, at_2k, &what);
            // The family is what it is: every Game there Complete, and each one absent Missing with its BIOS ROMs in
            // the ZIPs there are, and so is the BIOS without its own.
            let missing = small
                .games
                .iter()
                .filter(|g| g.status == stage_select_engine::GameStatus::Missing)
                .count();
            assert_eq!(missing, if bios_zip { 0 } else { GAMES / 2 + 1 }, "{what}");
            // A Missing Game's BIOS ROM names the first Game holding it and counts the rest: every Game there.
            if !bios_zip {
                let absent = (small.games.iter())
                    .find(|g| g.name == BiosFamily::game(2))
                    .unwrap();
                let bios = &absent.available_elsewhere[0];
                assert_eq!(
                    (bios.rom.as_str(), bios.game.as_str(), bios.other_games),
                    ("bios0.u1", "g0001", GAMES / 2 - 1),
                    "{what}"
                );
            }
        }
    }
}
