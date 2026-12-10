//! FinalBurn Neo's arcade DAT, the first Arcade DAT in Logiqx (ADR 0027, amendment of 2026-12-05): it is known by its
//! DAT Provider and name, never its format, and gets what a ListXML gets: its Disks, a Set Layout read from `merge=` and
//! `romof`, and the MAME Build's self-contained Games. Its console DATs stay ordinary Logiqx DATs.
//!
//! The tests with Disks make their CHDs with chdman, found as the store finds it. Where it is missing they are skipped,
//! except in CI, where they fail.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::common::noise;
use stage_select_api::build::{AddLibraryFolder, LibraryFolder, Plan};
use stage_select_api::repair::{PlanRepair, RepairPlan};
use stage_select_api::roots::{RootKind, RootSpec};
use stage_select_api::selection::{
    ARCADE_COVERAGE_REFUSAL, CoverageDrift, Dependency, KeptGame, Rule, Selection, SelectionGroup,
    SelectionPins, SelectionProfile, SelectionSummary,
};
use stage_select_api::storage::{SetLayout, StorageScope, SystemStorage};
use stage_select_api::{AuditEvidence, Finding, GameStatus, JobKind, JobState, SourceSetStale};
use stage_select_store::{Error, Store, Workers};
use stage_select_test_fixtures::{finalburn_neo, write_torrentzip};

const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

const ARCADE: &str = "FinalBurn Neo/FinalBurn Neo - Arcade Games";
const SET: &str = "fbneo";

/// A ROM's payload, by its name.
fn payload(name: &str) -> &'static [u8] {
    match name {
        "sp-s2.sp1" => b"bios",
        "201-p1.p1" => b"program",
        "201-c1.c1" => b"graphics",
        "201-p1j.p1" => b"program j",
        other => panic!("no ROM {other}"),
    }
}

/// A ROM as FinalBurn Neo lists it, by size and CRC alone, sharing `merge` with its parent.
fn rom(name: &str, merge: Option<&str>) -> String {
    let bytes = payload(name);
    let merge = merge
        .map(|m| format!(r#" merge="{m}""#))
        .unwrap_or_default();
    format!(
        r#"		<rom name="{name}"{merge} size="{}" crc="{:08x}"/>"#,
        bytes.len(),
        crc32fast::hash(bytes)
    )
}

/// FinalBurn Neo's arcade DAT as its 1.0.0.02 release writes one family: a parent on the Neo Geo BIOS that lists none of
/// the BIOS's ROMs, only `romof` it; its clone, sharing the parent's graphics by `merge=`; and the BIOS, last, as
/// FinalBurn Neo writes its BIOSes. With `disk`, the parent lists a Disk of that SHA-1 and the clone shares it.
fn arcade(disk: Option<&str>) -> String {
    let (disk, disk_m) = match disk {
        Some(sha1) => (
            format!(r#"		<disk name="mslug" sha1="{sha1}"/>"#),
            format!(r#"		<disk name="mslug" merge="mslug" sha1="{sha1}"/>"#),
        ),
        None => Default::default(),
    };
    finalburn_neo(
        "FinalBurn Neo - Arcade Games",
        &[
            (
                "mslug",
                r#"romof="neogeo""#,
                format!(
                    "{}\n{}\n{disk}\n\t\t<driver status=\"good\"/>",
                    rom("201-p1.p1", None),
                    rom("201-c1.c1", None)
                ),
            ),
            (
                "mslugj",
                r#"cloneof="mslug" romof="mslug""#,
                format!(
                    "{}\n{}\n{disk_m}\n\t\t<driver status=\"good\"/>",
                    rom("201-p1j.p1", None),
                    rom("201-c1.c1", Some("201-c1.c1"))
                ),
            ),
            ("neogeo", r#"isbios="yes""#, rom("sp-s2.sp1", None)),
        ],
    )
}

/// The family's ZIPs as `layout` keeps them: non-merged, each Game holds its BIOS's ROMs too.
fn family(layout: SetLayout) -> Vec<(&'static str, Vec<&'static str>)> {
    let mut zips = vec![("neogeo.zip", vec!["sp-s2.sp1"])];
    zips.extend(match layout {
        SetLayout::NonMerged => vec![
            ("mslug.zip", vec!["201-c1.c1", "201-p1.p1", "sp-s2.sp1"]),
            ("mslugj.zip", vec!["201-c1.c1", "201-p1j.p1", "sp-s2.sp1"]),
        ],
        SetLayout::Split => vec![
            ("mslug.zip", vec!["201-c1.c1", "201-p1.p1"]),
            ("mslugj.zip", vec!["201-p1j.p1"]),
        ],
        SetLayout::Merged => vec![("mslug.zip", vec!["201-c1.c1", "201-p1.p1", "201-p1j.p1"])],
    });
    zips
}

/// chdman, as the store finds it; `None`, outside CI, where it isn't there.
fn chdman() -> Option<PathBuf> {
    match stage_select_engine::chd::locate(None) {
        Ok(path) if path.is_file() => Some(path),
        found if std::env::var_os("CI").is_some() => {
            panic!("CI runs these tests with chdman: {found:?}")
        }
        _ => {
            eprintln!("skipped: chdman isn't here; set STAGE_SELECT_CHDMAN to run this test");
            None
        }
    }
}

/// Makes a CHD of 64 KiB of noise at `path` with chdman; returns its combined SHA-1.
fn make_chd(chdman: &Path, path: &Path) -> String {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let raw = scratch.path().join("disk.raw");
    std::fs::write(&raw, noise(11, 64 * 1024)).unwrap();
    let out = std::process::Command::new(chdman)
        .args(["createraw", "-hs", "4096", "-us", "512", "-i"])
        .arg(&raw)
        .arg("-o")
        .arg(path)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    stage_select_engine::chd::header(&std::fs::File::open(path).unwrap())
        .unwrap()
        .sha1
}

/// A store with the Source Set `fbneo` of FinalBurn Neo's arcade DAT in the Root `sets`, which repairs and builds may
/// write; the Ingest Folder `in`, which settles at once; and the Library Folder `arcade` bound to the Source Set in the
/// Root `play`.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
    folder: LibraryFolder,
    sha256: String,
}

impl Env {
    /// The DAT is `xml`, and chdman is found at `chdman`.
    fn new(xml: &str, chdman: Option<&Path>) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("sets").join(SET)).unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        store.use_chdman(chdman.map(Path::to_path_buf));
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("sets")),
                RootSpec::new("play", tmp.path().join("play")).library(),
                RootSpec::new("in", tmp.path().join("in")).of_kind(RootKind::Ingest),
            ],
        );
        store
            .update_settings(
                &stage_select_api::settings::SettingsUpdate {
                    ingest_folders: Some(
                        [(
                            "in".to_owned(),
                            stage_select_api::settings::IngestCadence {
                                settle_secs: 0,
                                scan_every_minutes: None,
                            },
                        )]
                        .into(),
                    ),
                    ..Default::default()
                },
                "Operator",
            )
            .unwrap();
        let (revision, _) = store
            .import_dat_bytes(xml.as_bytes(), "arcade.dat", None)
            .unwrap();
        store.add_source_set("sets", SET, &revision.dat).unwrap();
        crate::let_change(&store, SET);
        store.register_ingest_folder("in").unwrap();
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
                source_set: SET.into(),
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

    /// The Source Set holds the family as `layout` keeps it, and its Storage Policy gives that layout.
    fn stored(layout: SetLayout) -> Env {
        let env = Env::new(&arcade(None), None);
        env.layout(layout);
        for (zip, members) in family(layout) {
            env.zip(zip, &members);
        }
        env
    }

    fn set(&self) -> PathBuf {
        self.tmp.path().join("sets").join(SET)
    }

    fn library(&self) -> PathBuf {
        self.tmp.path().join("play/arcade")
    }

    /// Writes the TorrentZip `zip` in the Source Set, holding `members`.
    fn zip(&self, zip: &str, members: &[&str]) {
        let members: Vec<(&str, &[u8])> = members.iter().map(|m| (*m, payload(m))).collect();
        write_torrentzip(&self.set().join(zip), &members);
    }

    /// Sets the arcade DAT's set layout.
    fn layout(&self, layout: SetLayout) {
        let mut policy = self.store.storage_policy().unwrap();
        policy.source_sets.systems.insert(
            ARCADE.into(),
            SystemStorage {
                set_layout: Some(layout),
                ..SystemStorage::default()
            },
        );
        self.store.set_storage_policy(&policy, "Operator").unwrap();
    }

    fn audit(&self) -> stage_select_api::Report {
        self.store
            .audit_source_set(SET, None, AuditEvidence::Full)
            .unwrap()
            .report
    }

    /// Scans the Ingest Folder twice, so that what is in it settles and is assessed.
    fn scan(&self) {
        for _ in 0..2 {
            let job = self.store.enqueue_ingest_scan("in", "Operator").unwrap();
            self.store.claim_job().unwrap().unwrap();
            let ended = self.store.run_ingest_scan_job(job.id).unwrap();
            assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        }
    }

    fn plan_repair(&self) -> RepairPlan {
        self.store.plan_repair(SET, &PlanRepair::default()).unwrap()
    }

    /// Approves `plan`, runs its Repair Job, then the Audit it owes, whose report it returns.
    fn repair(&self, plan: &RepairPlan) -> stage_select_api::Report {
        let approved = self
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let job = approved.job.expect("an approved repair has a job");
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, job);
        let ended = self.store.run_repair_job(job, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        self.store.fulfil_repair_audits().unwrap();
        let done = self.store.repair_plan(plan.id).unwrap();
        assert!(done.outcomes.iter().all(|o| o.done), "{:#?}", done.outcomes);
        let audit = done.audit_job.expect("a repair queues an audit");
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, audit);
        let ended = self.store.run_audit_job(audit, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        let latest = &self.store.history(SET).unwrap()[0];
        self.store.report(latest.id).unwrap()
    }

    /// Records a Selection of `titles`, each the Winner of its family, with the BIOS as their Dependency.
    fn select(&self, titles: &[&str]) -> i64 {
        self.store
            .enqueue_selection(SET, None, "Mine", None, "Operator", WORKERS)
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
        let mut groups = vec![SelectionGroup {
            dependencies: vec![Dependency {
                title: "neogeo".into(),
                needed_by: titles.iter().map(|t| (*t).to_owned()).collect(),
                rule: rule("dependency"),
            }],
            ..group("neogeo")
        }];
        groups.extend(titles.iter().map(|title| SelectionGroup {
            kept: vec![KeptGame {
                title: (*title).into(),
                rule: rule("election"),
                unresolved: false,
            }],
            ..group(title)
        }));
        let selection = Selection {
            pins: SelectionPins::default(),
            dat_sha256: self.sha256.clone(),
            system: "FinalBurn Neo - Arcade Games".into(),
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

    /// Plans a Build of the Selection `selection`, approves it and runs its Build Job, which succeeds.
    fn build(&self, selection: i64) -> Plan {
        let plan = self.store.plan_build(self.folder.id, selection).unwrap();
        assert!(
            plan.content.blockers.is_empty(),
            "{:#?}",
            plan.content.blockers
        );
        let job = self
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, job.id);
        let ended = self.store.run_build_job(job.id, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        plan
    }
}

/// Each ZIP under `dir` with its members sorted, and every other file, leaving out Stage Select's own.
fn listing(dir: &Path) -> (Vec<(String, Vec<String>)>, Vec<String>) {
    let mut zips = Vec::new();
    let mut others = Vec::new();
    for e in walkdir::WalkDir::new(dir)
        .min_depth(1)
        .into_iter()
        .filter_entry(|e| e.file_name() != ".stage-select")
    {
        let e = e.unwrap();
        if !e.file_type().is_file() {
            continue;
        }
        let rel = e
            .path()
            .strip_prefix(dir)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        match rel.ends_with(".zip") {
            true => zips.push((rel, members(e.path()))),
            false => others.push(rel),
        }
    }
    zips.sort();
    others.sort();
    (zips, others)
}

fn members(path: &Path) -> Vec<String> {
    let zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    names
}

/// The family's ZIPs as `layout` keeps them, in order of name, as [`listing`] gives them.
fn expect(layout: SetLayout) -> Vec<(String, Vec<String>)> {
    let mut zips: Vec<(String, Vec<String>)> = family(layout)
        .into_iter()
        .map(|(zip, members)| {
            (
                zip.to_owned(),
                members.iter().map(|m| m.to_string()).collect(),
            )
        })
        .collect();
    zips.sort();
    zips
}

fn statuses(report: &stage_select_api::Report) -> BTreeMap<String, GameStatus> {
    report
        .games
        .iter()
        .map(|g| (g.name.clone(), g.status))
        .collect()
}

fn complete(report: &stage_select_api::Report) {
    for e in &report.entries {
        assert_eq!(e.finding, Finding::Matched, "{e:?}");
    }
    let statuses = statuses(report);
    assert_eq!(statuses.len(), 3, "{statuses:?}");
    assert!(
        statuses.values().all(|s| *s == GameStatus::Complete),
        "{statuses:?}"
    );
}

#[test]
fn finalburn_neos_arcade_dat_imports_as_its_own_arcade_dat_and_its_console_dats_as_ordinary_ones() {
    let env = Env::new(&arcade(None), None);
    let revisions = env.store.dat_revisions().unwrap();
    let dat = revisions
        .iter()
        .find(|d| d.dat == ARCADE)
        .expect("imported");
    assert_eq!(dat.provider.as_deref(), Some("FinalBurn Neo"));
    assert!(dat.is_arcade());

    let console = finalburn_neo(
        "FinalBurn Neo - NES Games",
        &[("nes_smb", "", rom("201-p1.p1", None))],
    );
    let (console, _) = env
        .store
        .import_dat_bytes(console.as_bytes(), "nes.dat", None)
        .unwrap();
    assert_eq!(console.dat, "FinalBurn Neo/FinalBurn Neo - NES Games");
    assert_eq!(console.provider.as_deref(), Some("FinalBurn Neo"));
    assert!(!console.is_arcade());

    // Without FinalBurn Neo's site in its header, an author of FinalBurn Neo names no provider.
    let unsigned = arcade(None)
        .replace("\t\t<homepage>https://neo-source.com/</homepage>\n", "")
        .replace("\t\t<url>https://neo-source.com/</url>\n", "")
        .replace("1.0.0.02", "1.0.0.03");
    let (unsigned, _) = env
        .store
        .import_dat_bytes(unsigned.as_bytes(), "arcade.dat", None)
        .unwrap();
    assert_eq!(unsigned.dat, "unknown-logiqx/FinalBurn Neo - Arcade Games");
    assert!(!unsigned.is_arcade());

    let policy = env.store.storage_policy().unwrap();
    assert_eq!(
        policy.of(StorageScope::SourceSets, ARCADE).set_layout,
        Some(SetLayout::NonMerged),
        "non-merged by default"
    );
    for other in [&console.dat, &unsigned.dat] {
        assert_eq!(
            policy.of(StorageScope::SourceSets, other).set_layout,
            None,
            "{other}"
        );
    }
}

#[test]
pub(crate) fn a_family_stored_in_any_layout_audits_complete_and_needs_no_repair_under_that_layout()
{
    for layout in SetLayout::ALL {
        let env = Env::stored(layout);
        // Split, the clone counts its parent's graphics in the parent's ZIP and its BIOS's ROM in the BIOS's ZIP.
        complete(&env.audit());
        let plan = env.plan_repair();
        assert!(
            plan.content.items.is_empty(),
            "{layout:?}: {:#?}",
            plan.content.items
        );
    }
}

#[test]
pub(crate) fn a_split_family_repaired_non_merged_gets_zips_holding_their_bios_roms() {
    let env = Env::stored(SetLayout::Split);
    env.audit();
    env.layout(SetLayout::NonMerged);

    let report = env.repair(&env.plan_repair());

    assert_eq!(listing(&env.set()).0, expect(SetLayout::NonMerged));
    complete(&report);
    assert!(env.plan_repair().content.items.is_empty());
}

/// The case behind #506: single copy on, and FinalBurn Neo's arcade DAT's source set split. The plan says, beside
/// Approve, that single copy places nothing, and why.
#[test]
fn single_copy_places_nothing_from_its_split_source_set_and_the_plan_says_why() {
    let env = Env::stored(SetLayout::Split);
    let mut policy = env.store.storage_policy().unwrap();
    policy.play_libraries.single_copy = true;
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    env.audit();

    let plan = env
        .store
        .plan_build(env.folder.id, env.select(&["mslug"]))
        .unwrap();
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.kind != stage_select_api::build::ItemKind::Place)
    );
    let why = plan.content.places_nothing.unwrap_or_default();
    assert!(why.contains("split set layout"), "{why}");
}

#[test]
fn its_source_set_takes_no_coverage() {
    let env = Env::new(&arcade(None), None);
    match env.store.set_coverage(SET, Some(&["USA".to_owned()])) {
        Err(Error::Refused(why)) => assert_eq!(why, ARCADE_COVERAGE_REFUSAL),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_source_set_moved_onto_it_from_an_ordinary_dat_loses_its_coverage_and_says_so() {
    let env = Env::new(&arcade(None), None);
    let (console, _) = env
        .store
        .import_dat_bytes(
            finalburn_neo(
                "FinalBurn Neo - NES Games",
                &[("nes_pong", "", rom("201-p1.p1", None))],
            )
            .as_bytes(),
            "nes.dat",
            None,
        )
        .unwrap();
    std::fs::create_dir_all(env.tmp.path().join("sets").join("nes")).unwrap();
    env.store
        .add_source_set_covering("sets", "nes", &console.dat, Some(&["USA".to_owned()]))
        .unwrap();

    let previewed = env.store.dat_change("nes", ARCADE).unwrap();
    assert_eq!(previewed.cleared_coverage, Some(vec!["USA".to_owned()]));
    let changed = env
        .store
        .change_source_set_dat("nes", ARCADE, "Operator")
        .unwrap();
    assert_eq!(changed.cleared_coverage, Some(vec!["USA".to_owned()]));
    assert_eq!(changed.source_set.coverage, None);
}

#[test]
fn a_build_lays_out_each_selected_game_self_contained_with_its_bios_roms_and_its_disk_in_its_folder()
 {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("mslug.chd"));
    let env = Env::new(&arcade(Some(&sha1)), Some(&chdman));
    env.layout(SetLayout::Split);
    for (zip, members) in family(SetLayout::Split) {
        env.zip(zip, &members);
    }
    std::fs::create_dir_all(env.set().join("mslug")).unwrap();
    std::fs::copy(
        scratch.path().join("mslug.chd"),
        env.set().join("mslug/mslug.chd"),
    )
    .unwrap();
    complete(&env.audit());

    env.build(env.select(&["mslug", "mslugj"]));

    let (zips, others) = listing(&env.library());
    assert_eq!(
        zips,
        [
            (
                "mslug.zip".to_owned(),
                vec![
                    "201-c1.c1".to_owned(),
                    "201-p1.p1".into(),
                    "sp-s2.sp1".into()
                ]
            ),
            (
                "mslugj.zip".to_owned(),
                vec![
                    "201-c1.c1".to_owned(),
                    "201-p1j.p1".into(),
                    "sp-s2.sp1".into()
                ]
            ),
        ],
        "no BIOS ZIP: each Game holds its BIOS's ROMs"
    );
    assert_eq!(others, ["mslug/mslug.chd", "mslugj/mslug.chd"]);
}

#[test]
fn a_missing_disk_leaves_its_game_incomplete_until_an_ingest_folder_fills_it() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let incoming = scratch.path().join("mslug");
    let sha1 = make_chd(&chdman, &incoming.join("mslug.chd"));
    let env = Env::new(&arcade(Some(&sha1)), Some(&chdman));
    for (zip, members) in family(SetLayout::NonMerged) {
        env.zip(zip, &members);
    }
    let before = env.audit();
    assert_eq!(statuses(&before)["mslug"], GameStatus::Incomplete);
    assert_eq!(statuses(&before)["mslugj"], GameStatus::Incomplete);

    let ingest = env.tmp.path().join("in/mslug");
    std::fs::create_dir_all(&ingest).unwrap();
    std::fs::copy(incoming.join("mslug.chd"), ingest.join("mslug.chd")).unwrap();
    env.scan();
    let plan = env.plan_repair();
    assert!(
        plan.content
            .items
            .iter()
            .any(|i| i.key == "disk:mslug/mslug.chd"),
        "{:#?}",
        plan.content.items
    );

    let after = env.repair(&plan);

    assert_eq!(listing(&env.set()).1, ["mslug/mslug.chd"]);
    complete(&after);
}

#[test]
fn an_arcade_dat_imported_before_finalburn_neo_was_recognised_moves_to_its_provider_when_the_store_opens()
 {
    let env = Env::new(&arcade(None), None);
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.systems.insert(
        ARCADE.into(),
        SystemStorage {
            delete_originals: Some(true),
            ..SystemStorage::default()
        },
    );
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    // As an earlier release kept it: under the key of a DAT whose provider is unknown, with its storage override.
    // A Logiqx DAT that names no provider stays where it is.
    let other = stage_select_test_fixtures::finalburn_neo("Someone's arcade", &[("x", "", "")])
        .replace("<author>FinalBurn Neo</author>", "<author>Someone</author>");
    let (other, _) = env
        .store
        .import_dat_bytes(other.as_bytes(), "other.dat", None)
        .unwrap();
    assert_eq!(other.dat, "unknown-logiqx/Someone's arcade");
    let Env { tmp, store, .. } = env;
    drop(store);
    let conn =
        rusqlite::Connection::open(tmp.path().join("store").join(stage_select_store::DATABASE))
            .unwrap();
    conn.execute(
        "UPDATE dats SET provider = 'unknown-logiqx' WHERE name = 'FinalBurn Neo - Arcade Games'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE storage_policy SET system = 'unknown-logiqx/FinalBurn Neo - Arcade Games' WHERE system = ?1",
        [ARCADE],
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&tmp.path().join("store")).unwrap();

    assert_eq!(store.source_set(SET).unwrap().dat, ARCADE);
    let keys: Vec<String> = store
        .dat_revisions()
        .unwrap()
        .into_iter()
        .map(|r| r.dat)
        .collect();
    assert!(keys.contains(&ARCADE.to_owned()), "{keys:?}");
    assert!(keys.contains(&other.dat), "{keys:?}");
    let policy = store.storage_policy().unwrap();
    let own = policy.of(StorageScope::SourceSets, ARCADE);
    assert!(own.delete_originals, "its override moved with it");
    assert_eq!(own.set_layout, Some(SetLayout::NonMerged));
    assert!(
        !policy
            .source_sets
            .systems
            .contains_key("unknown-logiqx/FinalBurn Neo - Arcade Games")
    );
    // Importing the same file again finds it under its provider.
    let (again, _) = store
        .import_dat_bytes(arcade(None).as_bytes(), "arcade.dat", None)
        .unwrap();
    assert_eq!(again.dat, ARCADE);
}

#[test]
fn a_source_set_whose_dat_becomes_an_arcade_dat_when_the_store_opens_loses_its_coverage_and_owes_an_audit()
 {
    let env = Env::stored(SetLayout::NonMerged);
    complete(&env.audit());
    let Env { tmp, store, .. } = env;
    drop(store);
    // As an earlier release kept it: an ordinary Logiqx DAT, whose source set may have a coverage, audited by a
    // parser that read none of its disks.
    let conn =
        rusqlite::Connection::open(tmp.path().join("store").join(stage_select_store::DATABASE))
            .unwrap();
    conn.execute(
        "UPDATE dats SET provider = 'unknown-logiqx' WHERE name = 'FinalBurn Neo - Arcade Games'",
        [],
    )
    .unwrap();
    conn.execute("UPDATE source_sets SET coverage = '[\"USA\"]'", [])
        .unwrap();
    drop(conn);

    let store = Store::open(&tmp.path().join("store")).unwrap();

    let set = store.source_set(SET).unwrap();
    assert_eq!(set.dat, ARCADE);
    assert_eq!(set.coverage, None, "arcade source sets have no coverage");
    assert!(
        matches!(
            &set.stale[..],
            [SourceSetStale::DatChanged { from, .. }]
                if from == "unknown-logiqx/FinalBurn Neo - Arcade Games"
        ),
        "{:?}",
        set.stale
    );
    match store.plan_repair(SET, &PlanRepair::default()) {
        Err(Error::Refused(why)) => assert!(why.contains("audit it against"), "{why}"),
        other => panic!("{other:?}"),
    }
    // Opening it again changes nothing more; an audit against its DAT ends it.
    drop(store);
    let store = Store::open(&tmp.path().join("store")).unwrap();
    assert_eq!(store.source_set(SET).unwrap().stale.len(), 1);
    complete(
        &store
            .audit_source_set(SET, None, AuditEvidence::Full)
            .unwrap()
            .report,
    );
    assert!(store.source_set(SET).unwrap().stale.is_empty());
    assert!(store.plan_repair(SET, &PlanRepair::default()).is_ok());
}

#[test]
fn an_earlier_import_kept_apart_from_a_newer_revision_joins_it_when_the_store_opens() {
    let env = Env::new(&arcade(None), None);
    let newer = arcade(None).replace("1.0.0.02", "1.0.0.03");
    let (newer, _) = env
        .store
        .import_dat_bytes(newer.as_bytes(), "arcade.dat", None)
        .unwrap();
    let Env {
        tmp, store, sha256, ..
    } = env;
    drop(store);
    // As an earlier release kept the first import: a DAT of its own, whose provider is unknown, with the source set.
    let conn =
        rusqlite::Connection::open(tmp.path().join("store").join(stage_select_store::DATABASE))
            .unwrap();
    conn.execute(
        "INSERT INTO dats (provider, name) VALUES ('unknown-logiqx', 'FinalBurn Neo - Arcade Games')",
        [],
    )
    .unwrap();
    let old = conn.last_insert_rowid();
    conn.execute(
        "UPDATE dat_revisions SET dat_id = ?1 WHERE sha256 = ?2",
        rusqlite::params![old, sha256],
    )
    .unwrap();
    conn.execute("UPDATE source_sets SET dat_id = ?1", [old])
        .unwrap();
    drop(conn);

    let store = Store::open(&tmp.path().join("store")).unwrap();

    assert_eq!(store.source_set(SET).unwrap().dat, ARCADE);
    let revisions = store.dat_revisions().unwrap();
    assert!(revisions.iter().all(|r| r.dat == ARCADE), "{revisions:#?}");
    assert_eq!(revisions.len(), 2);
    assert_eq!(newer.dat, ARCADE);
}
