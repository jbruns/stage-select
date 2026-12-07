//! A generated non-merged arcade family (#499): one BIOS whose ROMs every Game's ZIP holds. What an Audit finds of
//! it, and the Repair and Build plans made from that Audit, are what they were when each Entry listed every ROM its
//! payload matched (ADR 0017's amendment of 2026-12-07): `tests/data/bios_family/` holds them as they were then, with
//! each ROM Available Elsewhere written as a report now writes it, naming the first Game and counting the others.
//! `BLESS=1` writes them again from what this finds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use stage_select_api::build::{AddLibraryFolder, LibraryFolder};
use stage_select_api::repair::PlanRepair;
use stage_select_api::roots::RootSpec;
use stage_select_api::selection::{
    CoverageDrift, Dependency, KeptGame, Rule, Selection, SelectionGroup, SelectionPins,
    SelectionProfile, SelectionSummary,
};
use stage_select_api::storage::{SetLayout, SystemStorage};
use stage_select_api::{AuditEvidence, JobKind};
use stage_select_store::{Store, Workers};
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
            },
        ),
        (
            "half_missing",
            BiosFamily {
                bios_roms: 2,
                games: GAMES,
                bios_zip: false,
                absent_every: Some(2),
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
