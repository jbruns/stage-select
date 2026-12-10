//! A generated non-merged arcade family (#499): one BIOS whose ROMs every Game's ZIP holds. What an Audit finds of
//! it, and the Repair and Build plans made from that Audit, are what they were when each Entry listed every ROM its
//! payload matched (ADR 0017's amendment of 2026-12-07): `tests/data/bios_family/` holds them as they were then, with
//! each ROM Available Elsewhere written as a report now writes it, naming the first Game and counting the others.
//! `BLESS=1` writes them again from what this finds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use stage_select_api::build::{
    AddLibraryFolder, ItemKind, LibraryFolder, PlanBuild, PlanChoices, PlanItem,
};
use stage_select_api::repair::PlanRepair;
use stage_select_api::roots::RootSpec;
use stage_select_api::selection::{
    CoverageDrift, Dependency, KeptGame, Rule, Selection, SelectionGroup, SelectionPins,
    SelectionProfile, SelectionSummary,
};
use stage_select_api::storage::{SetLayout, SystemStorage};
use stage_select_api::{AuditEvidence, JobKind};
use stage_select_store::{PlanMeter, Store, Workers};
use stage_select_test_fixtures::{BiosFamily, write_bios_family};

const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

/// The family's size: two parents and their clones.
const GAMES: usize = 8;

struct Env {
    tmp: tempfile::TempDir,
    store: Store,
    folder: LibraryFolder,
    sha256: String,
}

impl Env {
    fn new(family: &BiosFamily) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let set = tmp.path().join("sets/mame");
        std::fs::create_dir_all(&set).unwrap();
        std::fs::create_dir_all(tmp.path().join("play")).unwrap();
        let xml = write_bios_family(tmp.path(), &set, family);
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("sets")),
                RootSpec::new("play", tmp.path().join("play")).library(),
            ],
        );
        let (revision, _) = store.import_dat(&xml, None).unwrap();
        store.add_source_set("sets", "mame", &revision.dat).unwrap();
        crate::let_change(&store, "mame");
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
                source_set: "mame".into(),
                profile: "Mine".into(),
            })
            .unwrap();
        Env {
            tmp,
            store,
            folder,
            sha256: revision.sha256,
        }
    }

    fn set(&self) -> PathBuf {
        self.tmp.path().join("sets/mame")
    }

    fn layout(&self, layout: SetLayout) {
        let mut policy = self.store.storage_policy().unwrap();
        policy.source_sets.systems.insert(
            "MAME/MAME".into(),
            SystemStorage {
                set_layout: Some(layout),
                ..SystemStorage::default()
            },
        );
        self.store.set_storage_policy(&policy, "Operator").unwrap();
    }

    /// Selects every Game of the family, each the Winner of its own group, with the BIOS as their Dependency.
    fn select(&self) -> i64 {
        self.store
            .enqueue_selection("mame", None, "Mine", None, "Operator", WORKERS)
            .unwrap();
        let job = self.store.claim_job().unwrap().unwrap();
        assert_eq!(job.kind, JobKind::Selection);
        let rule = |stage: &str| Rule {
            stage: stage.into(),
            reference: None,
            message: "m".into(),
        };
        let group = |name: &str| SelectionGroup {
            group: name.into(),
            unresolved: false,
            kept: Vec::new(),
            clones: Vec::new(),
            left_out: Vec::new(),
            dependencies: Vec::new(),
            choice: None,
            drift: false,
        };
        let titles: Vec<String> = (0..GAMES).map(BiosFamily::game).collect();
        let mut groups = vec![SelectionGroup {
            dependencies: vec![Dependency {
                title: "fambios".into(),
                needed_by: titles.clone(),
                rule: rule("dependency"),
            }],
            ..group("fambios")
        }];
        groups.extend(titles.iter().map(|title| SelectionGroup {
            kept: vec![KeptGame {
                title: title.clone(),
                rule: rule("election"),
                unresolved: false,
            }],
            ..group(title)
        }));
        let selection = Selection {
            pins: SelectionPins::default(),
            dat_sha256: self.sha256.clone(),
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

    /// What an Audit found, and the Repair plan under each Set Layout and the Build plan of every Game made from it,
    /// as JSON with what changes from one run to the next left out.
    fn outcome(&self) -> serde_json::Value {
        let audit = self
            .store
            .audit_source_set("mame", None, AuditEvidence::Full)
            .unwrap();
        let report = self.store.report(audit.id).unwrap();
        let mut repairs = serde_json::Map::new();
        for layout in [SetLayout::NonMerged, SetLayout::Split, SetLayout::Merged] {
            self.layout(layout);
            let plan = self
                .store
                .plan_repair("mame", &PlanRepair::default())
                .unwrap();
            repairs.insert(
                format!("{layout:?}"),
                serde_json::to_value(&plan.content).unwrap(),
            );
        }
        self.layout(SetLayout::NonMerged);
        let selection = self.select();
        let build = self.store.plan_build(self.folder.id, selection).unwrap();
        let mut out = serde_json::json!({
            "summary": report.summary,
            "games": report.games,
            "repairs": repairs,
            "build": { "items": build.content.items, "blockers": build.content.blockers, "notes": build.content.notes },
        });
        scrub(&mut out, &self.set().display().to_string());
        out
    }
}

/// Leaves out of `value` what differs from one run to the next: file stamps, times and ids.
fn scrub(value: &mut serde_json::Value, set: &str) {
    match value {
        serde_json::Value::Object(map) => {
            for key in [
                "stamp",
                "dev",
                "ino",
                "mtime_ns",
                "ctime_ns",
                "read_at",
                "audit",
                "selection",
                "folder",
                "created_at",
            ] {
                map.remove(key);
            }
            for v in map.values_mut() {
                scrub(v, set);
            }
        }
        serde_json::Value::Array(items) => items.iter_mut().for_each(|v| scrub(v, set)),
        serde_json::Value::String(s) => *s = s.replace(set, "<set>"),
        _ => {}
    }
}

/// The first place `found` differs from `was`, by its JSON path.
fn diff(was: &serde_json::Value, found: &serde_json::Value) -> String {
    use serde_json::Value;
    match (was, found) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()) {
                match (a.get(key), b.get(key)) {
                    (Some(x), Some(y)) if x == y => {}
                    (Some(x), Some(y)) => return format!("{key}.{}", diff(x, y)),
                    (x, y) => return format!("{key}: {x:?} → {y:?}"),
                }
            }
            String::new()
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            let n = (0..a.len()).find(|n| a[*n] != b[*n]).unwrap_or_default();
            format!("[{n}].{}", diff(&a[n], &b[n]))
        }
        _ => format!(": {was} → {found}"),
    }
}

#[test]
fn a_non_merged_familys_audit_and_plans_are_what_the_full_lists_gave() {
    for (name, family) in [
        (
            "complete",
            BiosFamily {
                bios_roms: 2,
                games: GAMES,
                bios_zip: true,
                absent_every: None,
                torrentzip: false,
            },
        ),
        (
            "half_missing",
            BiosFamily {
                bios_roms: 2,
                games: GAMES,
                bios_zip: false,
                absent_every: Some(2),
                torrentzip: false,
            },
        ),
    ] {
        let found = Env::new(&family).outcome();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/data/bios_family/{name}.json"));
        if std::env::var_os("BLESS").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(&found).unwrap() + "\n").unwrap();
        }
        let was: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(found == was, "{name}: {}", diff(&was, &found));
    }
}

/// A family of TorrentZip ZIPs, each Game's BIOS ROMs in every Game's ZIP: each ZIP a candidate for every Game.
fn torrentzipped() -> BiosFamily {
    BiosFamily {
        bios_roms: 2,
        games: GAMES,
        bios_zip: true,
        absent_every: None,
        torrentzip: true,
    }
}

impl Env {
    /// Plans a Build of `selection`, returning how many source files planning opened, and how many Games the plan
    /// copies as they are.
    fn plan_counting(&self, selection: i64) -> (u64, usize) {
        let (opened, items) = self.plan_items(selection);
        let copied = (items.iter())
            .filter(|item| item.kind == ItemKind::Copy)
            .count();
        (opened, copied)
    }

    /// Plans a Build of `selection`, returning how many source files planning opened, and the plan's items.
    fn plan_items(&self, selection: i64) -> (u64, Vec<PlanItem>) {
        let meter = PlanMeter::default();
        let request = PlanBuild {
            selection,
            choices: PlanChoices::default(),
        };
        let plan = self
            .store
            .plan_build_metered(self.folder.id, &request, &meter)
            .unwrap();
        (meter.files_opened(), plan.content.items)
    }

    /// Forgets what Audit `audit` recorded of whether each file is TorrentZip, as an Audit made by an earlier release
    /// never recorded it.
    fn forget_torrentzip(&self, audit: i64) {
        let db = rusqlite::Connection::open(self.store.dir().join(stage_select_store::DATABASE))
            .unwrap();
        db.execute(
            "UPDATE audit_stamps SET torrentzip = NULL WHERE audit_id = ?1",
            [audit],
        )
        .unwrap();
    }
}

#[test]
fn planning_from_an_audit_that_recorded_whether_each_zip_is_torrentzip_opens_no_source_set_file() {
    let env = Env::new(&torrentzipped());
    env.store
        .audit_source_set("mame", None, AuditEvidence::Full)
        .unwrap();
    let selection = env.select();

    let (opened, copied) = env.plan_counting(selection);

    assert_eq!(opened, 0);
    // What the Audit recorded still says each Game's ZIP can be copied as it is.
    assert_eq!(copied, GAMES);
}

#[test]
fn planning_from_an_audit_without_the_fact_opens_each_zip_that_could_be_copied_once() {
    let env = Env::new(&torrentzipped());
    let audit = env
        .store
        .audit_source_set("mame", None, AuditEvidence::Full)
        .unwrap();
    let selection = env.select();
    let (_, recorded) = env.plan_items(selection);
    env.forget_torrentzip(audit.id);

    let (opened, read) = env.plan_items(selection);

    // Each Game's own ZIP, once, though every Game's BIOS ROMs are in each: no other ZIP could be copied as a Game's.
    assert_eq!(opened, GAMES as u64);
    // The same plan, item for item, as from what the Audit recorded: each Game copied as it is.
    assert_eq!(read, recorded);
    let copied = read.iter().filter(|item| item.kind == ItemKind::Copy);
    assert_eq!(copied.count(), GAMES);
}

#[test]
fn planning_opens_again_only_a_zip_whose_stamp_moved_since_the_audit() {
    let env = Env::new(&torrentzipped());
    env.store
        .audit_source_set("mame", None, AuditEvidence::Full)
        .unwrap();
    let moved = std::fs::File::options()
        .write(true)
        .open(env.set().join(format!("{}.zip", BiosFamily::game(1))))
        .unwrap();
    moved
        .set_modified(std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1))
        .unwrap();
    let selection = env.select();

    let (opened, _) = env.plan_counting(selection);

    assert_eq!(opened, 1);
}

/// Rewrites Game `g`'s ZIP in place so that it is no longer TorrentZip, its members unchanged: one hex digit of its
/// comment's CRC-32 changed, its size and modification time kept, so that only its change time moves.
fn untorrentzip(set: &Path, g: usize) {
    use std::io::{Seek, SeekFrom, Write};
    let path = set.join(format!("{}.zip", BiosFamily::game(g)));
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    let last = *std::fs::read(&path).unwrap().last().unwrap();
    let mut file = std::fs::File::options().write(true).open(&path).unwrap();
    file.seek(SeekFrom::End(-1)).unwrap();
    file.write_all(&[if last == b'0' { b'1' } else { b'0' }])
        .unwrap();
    file.set_modified(mtime).unwrap();
}

#[test]
fn under_single_copy_a_zip_no_longer_torrentzip_with_only_its_change_time_moved_is_never_placed_as_it_is()
 {
    let env = Env::new(&torrentzipped());
    let mut policy = env.store.storage_policy().unwrap();
    policy.play_libraries.single_copy = true;
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    env.store
        .audit_source_set("mame", None, AuditEvidence::Full)
        .unwrap();
    let selection = env.select();
    let kind = |items: &[PlanItem]| {
        let g = BiosFamily::game(1);
        items.iter().find(|i| i.game == g).unwrap().kind
    };
    assert_eq!(kind(&env.plan_items(selection).1), ItemKind::Place);
    untorrentzip(&env.set(), 1);

    // Planning reads it again, finds it holds what the Audit read, and so confirms its new stamp, once.
    let (opened, first) = env.plan_items(selection);
    let (opened_again, again) = env.plan_items(selection);
    assert_eq!((opened, opened_again), (1, 0));
    let (first, again) = (kind(&first), kind(&again));
    env.store
        .audit_source_set("mame", None, AuditEvidence::Incremental)
        .unwrap();
    let after_audit = kind(&env.plan_items(selection).1);

    assert_eq!(
        [first, again, after_audit],
        [ItemKind::Repack, ItemKind::Repack, ItemKind::Repack]
    );
}

#[test]
fn planning_a_second_library_from_zips_placed_in_the_first_opens_no_source_file() {
    let env = Env::new(&torrentzipped());
    let mut policy = env.store.storage_policy().unwrap();
    policy.play_libraries.single_copy = true;
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    env.store
        .audit_source_set("mame", None, AuditEvidence::Full)
        .unwrap();
    let selection = env.select();
    let plan = env.store.plan_build(env.folder.id, selection).unwrap();
    let placed = plan.content.items.iter();
    assert_eq!(placed.filter(|i| i.kind == ItemKind::Place).count(), GAMES);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    let ended = env.store.run_build_job(job.id, None).unwrap();
    assert_eq!(
        ended.state,
        stage_select_api::JobState::Succeeded,
        "{ended:?}"
    );
    let second = env
        .store
        .add_library_folder(&AddLibraryFolder {
            root: "play".into(),
            path: Some("arcade2".into()),
            template: None,
            source_set: "mame".into(),
            profile: "Mine".into(),
        })
        .unwrap();

    let meter = PlanMeter::default();
    let request = PlanBuild {
        selection,
        choices: PlanChoices::default(),
    };
    let plan = env
        .store
        .plan_build_metered(second.id, &request, &meter)
        .unwrap();

    assert_eq!(meter.files_opened(), 0);
    // Each Game is copied as it is from its ZIP placed in the first library, as the Audit's stamps follow it there.
    let copied = plan.content.items.iter();
    assert_eq!(copied.filter(|i| i.kind == ItemKind::Copy).count(), GAMES);
}
