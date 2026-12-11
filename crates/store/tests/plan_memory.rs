//! Planning a Build holds what its Selection needs, not what its Source Set holds (#490): with a ListXML of MAME's size
//! class and an Audit of a non-merged Source Set of it, planning a few Games holds little beyond the parsed DAT, and no
//! more when the Source Set doubles. A test binary of its own, so that its counting allocator sees no other test
//! binary's allocations. SQLite allocates through C malloc, which the counter can't see; its page cache is bounded by
//! its own settings.

use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use stage_select_api::build::{AddLibraryFolder, ItemKind};
use stage_select_api::roots::RootSpec;
use stage_select_api::selection::{
    CoverageDrift, KeptGame, Rule, Selection, SelectionGroup, SelectionPins, SelectionProfile,
    SelectionSummary,
};
use stage_select_api::{AuditEvidence, Entry, Evidence, EvidenceLevel, Finding, JobKind, RomRef};
use stage_select_store::{Store, Workers};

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

/// The Games selected: two parents and their clones.
const SELECTED: usize = 8;

/// The Games a plan builds: the first machine needs a disk, which no Source Set holds.
const BUILT: usize = SELECTED - 1;

const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

/// The most bytes held while `f` runs, beyond what was held before it.
fn peak_of<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = HELD.load(Ordering::SeqCst);
    PEAK.store(before, Ordering::SeqCst);
    let out = f();
    (out, PEAK.load(Ordering::SeqCst) - before)
}

/// The Entries of a non-merged Source Set holding the ZIPs of the generated ListXML's first `machines` machines, of
/// its BIOS and of its device: each machine's ZIP holds its family's shared ROM, its own two, and, for the first
/// `shared` machines, the BIOS's and the device's, which every machine needs. Any other's holds two files that match
/// no ROM in their place.
fn entries(machines: usize, shared: usize) -> Vec<Entry> {
    let entry = |path: &str, member: &str, game: &str| Entry {
        path: path.to_owned(),
        member: Some(member.to_owned()),
        finding: Finding::Matched,
        roms: vec![RomRef {
            game: game.to_owned(),
            name: member.to_owned(),
        }],
        named_rom: None,
        evidence: Some(Evidence {
            level: EvidenceLevel::Payload,
            algorithms: vec!["size".into(), "crc32".into(), "sha1".into()],
            read_at: Some(jiff::Timestamp::UNIX_EPOCH),
            reused: None,
            header: None,
        }),
        reason: None,
        disks: Vec::new(),
        parent_sha1: None,
        complete_in: None,
    };
    let mut out = vec![
        entry("bios0.zip", "bios0.bin", "bios0"),
        entry("dev0.zip", "dev0.bin", "dev0"),
    ];
    for m in 0..machines {
        let name = format!("m{m:05}");
        let family = format!("m{:05}", m - m % 4);
        let path = format!("{name}.zip");
        for (member, game) in [("bios0.bin", "bios0"), ("dev0.bin", "dev0")] {
            out.push(match m < shared {
                true => entry(&path, member, game),
                false => Entry {
                    finding: Finding::Unmatched,
                    roms: Vec::new(),
                    ..entry(&path, &format!("other {member}"), game)
                },
            });
        }
        out.push(entry(&path, &format!("{family}.u1"), &name));
        for r in 2..=3 {
            out.push(entry(&path, &format!("{name}.u{r}"), &name));
        }
    }
    out
}

struct Env {
    _tmp: tempfile::TempDir,
    store: Store,
    folder: i64,
    selection: i64,
    /// What the parsed DAT holds.
    dat: usize,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let set = tmp.path().join("sets/MAME");
        std::fs::create_dir_all(&set).unwrap();
        std::fs::create_dir_all(tmp.path().join("play")).unwrap();
        // The selected Games' ZIPs are there, for a plan to find; the Audit says what each holds.
        for m in 0..SELECTED {
            std::fs::write(set.join(format!("m{m:05}.zip")), b"zip").unwrap();
        }
        let listxml = tmp.path().join("mame.xml");
        stage_select_test_fixtures::write_large_listxml(&listxml, MACHINES);
        let (dat, dat_held) = {
            let before = HELD.load(Ordering::SeqCst);
            let dat = stage_select_engine::dat::Dat::read(&listxml).unwrap();
            let held = HELD.load(Ordering::SeqCst) - before;
            (dat.sha256.clone(), held)
        };
        let store = Store::open(&tmp.path().join("store")).unwrap();
        for root in [
            RootSpec::new("sets", tmp.path().join("sets")),
            RootSpec::new("play", tmp.path().join("play")).library(),
        ] {
            store.register_root(&root, "test").unwrap();
        }
        let (revision, _) = store.import_dat(&listxml, None).unwrap();
        assert_eq!(revision.sha256, dat);
        store.add_source_set("sets", "MAME", &revision.dat).unwrap();
        store
            .save_profile(
                "Mine",
                &SelectionProfile::default(),
                None,
                "Operator",
                &[],
                WORKERS,
            )
            .unwrap();
        let folder = store
            .add_library_folder(&AddLibraryFolder {
                root: "play".into(),
                path: Some("arcade".into()),
                template: None,
                source_set: "MAME".into(),
                profile: "Mine".into(),
            })
            .unwrap()
            .id;
        let mut env = Env {
            _tmp: tmp,
            store,
            folder,
            selection: 0,
            dat: dat_held,
        };
        env.audit(MACHINES / 2, MACHINES / 2);
        env.selection = env.select(&revision.sha256);
        env
    }

    /// Records an Audit of the Source Set [`entries`] gives.
    fn audit(&self, machines: usize, shared: usize) {
        stage_select_store::amend_audit_reports(Some(Box::new(move |report| {
            report.entries = entries(machines, shared);
        })));
        self.store
            .audit_source_set("MAME", None, AuditEvidence::Quick)
            .unwrap();
        stage_select_store::amend_audit_reports(None);
    }

    /// Selects the first [`SELECTED`] machines, each kept in a Game Group of its own.
    fn select(&self, sha256: &str) -> i64 {
        self.store
            .enqueue_selection("MAME", None, "Mine", None, "Operator", WORKERS)
            .unwrap();
        let job = self.store.claim_job().unwrap().unwrap();
        assert_eq!(job.kind, JobKind::Selection);
        let groups = (0..SELECTED)
            .map(|m| {
                let title = format!("m{m:05}");
                SelectionGroup {
                    group: title.clone(),
                    unresolved: false,
                    kept: vec![KeptGame {
                        title,
                        rule: Rule {
                            stage: "election".into(),
                            reference: None,
                            message: "m".into(),
                        },
                        unresolved: false,
                    }],
                    clones: Vec::new(),
                    left_out: Vec::new(),
                    dependencies: Vec::new(),
                    choice: None,
                    drift: false,
                }
            })
            .collect();
        let selection = Selection {
            pins: SelectionPins::default(),
            dat_sha256: sha256.to_owned(),
            system: "MAME".into(),
            system_settings: false,
            summary: SelectionSummary::default(),
            coverage_drift: CoverageDrift::default(),
            groups,
            stale_choices: BTreeMap::new(),
        };
        self.store
            .record_selection(job.id, &selection)
            .unwrap()
            .selection
            .unwrap()
    }

    /// The most bytes planning held beyond the parsed DAT, and how many Games the plan builds.
    fn plan(&self) -> (usize, usize) {
        let (plan, peak) = peak_of(|| self.store.plan_build(self.folder, self.selection).unwrap());
        assert!(
            plan.content.blockers.is_empty(),
            "{:?}",
            plan.content.blockers
        );
        let built = (plan.content.items.iter())
            .filter(|i| i.kind == ItemKind::Repack)
            .count();
        (peak.saturating_sub(self.dat), built)
    }
}

const MIB: usize = 1024 * 1024;

#[test]
fn planning_a_few_games_holds_little_beyond_the_dat_however_large_the_source_set() {
    let env = Env::new();
    let (half, built) = env.plan();
    assert_eq!(built, BUILT);

    // Ten thousand ZIPs more, holding nothing the Selection needs.
    env.audit(MACHINES, MACHINES / 2);
    let (whole, built) = env.plan();
    assert_eq!(built, BUILT);
    assert!(half < 12 * MIB, "{half} bytes beyond the DAT");
    assert!(
        whole < half + MIB / 4,
        "{half} bytes beyond the DAT for half the Source Set, {whole} for all of it"
    );

    // As many, each holding the BIOS's and the device's ROMs, which every selected Game needs: each ZIP is a source a
    // plan may read, so it takes a little to know of.
    env.audit(MACHINES, MACHINES);
    let (sources, built) = env.plan();
    assert_eq!(built, BUILT);
    assert!(
        sources < half + 4 * MIB,
        "{half} bytes beyond the DAT for half the Source Set, {sources} with as many sources more"
    );
}
