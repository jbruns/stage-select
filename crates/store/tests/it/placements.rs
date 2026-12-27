//! Placements (ADR 0023): a Source Set's Games placed in the Library Folder that holds them, and the Audits, checks,
//! Repairs and unregistering that follow them there. Each test records its Placements directly, from synthetic DATs,
//! Source Sets and files; `single_copy` places them by Builds.

use stage_select_api::roots::{RootKind, RootSpec};
use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::common::*;
use stage_select_api::build::{
    AddLibraryFolder, FileOutcome, FolderCheck, LibraryFolder, RemoveAction, RemoveGames,
    RestoreGames,
};
use stage_select_api::repair::{PlanRepair, RepairChoice, RepairKind, RepairPlan, RepairStep};
use stage_select_api::selection::{
    CoverageDrift, KeptGame, Rule, Selection, SelectionGroup, SelectionPins, SelectionProfile,
    SelectionSummary,
};
use stage_select_api::storage::placed_path;
use stage_select_api::{AuditEvidence, Finding, GameStatus, JobKind, JobState, Report};
use stage_select_store::{Error, Fault, Store, Workers};

const SET: &str = "Alpha";
const PROFILE: &str = "Mine";
const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

fn games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
        ("Yars (USA)", vec![rom("Yars (USA).a26", b"yars")]),
        // Its ROM is Combat's: a placed Combat is the only copy of it.
        (
            "Combat (USA) (Rev 1)",
            vec![rom("Combat (USA) (Rev 1).a26", b"combat")],
        ),
        (
            "Joust (USA)",
            vec![
                rom("Joust (USA) (Side A).a26", b"joust-a"),
                rom("Joust (USA) (Side B).a26", b"joust-b"),
            ],
        ),
    ]
}

/// A store with the Source Set Alpha in the Root `sets`, which lists it among its `writable_paths`, and the Library
/// Folder `atari` bound to it in the writable Root `play`: the only one bound to it, so the one holding its Placed
/// Games.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
    folder: LibraryFolder,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["roots/sets/Alpha", "roots/play", "in", "dats"] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("roots/sets")),
                RootSpec::new("play", tmp.path().join("roots/play")).library(),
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
        store.register_ingest_folder("in").unwrap();
        let dat = write_dat_from(
            &tmp.path().join("dats"),
            "alpha.dat",
            "1",
            "No-Intro",
            &games(),
        );
        store.import_dat(&dat, None).unwrap();
        store
            .add_source_set("sets", SET, "No-Intro/Test - System")
            .unwrap();
        crate::let_change(&store, SET);
        store
            .save_profile(
                PROFILE,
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
                path: Some("atari".into()),
                template: None,
                source_set: SET.into(),
                profile: PROFILE.into(),
            })
            .unwrap();
        Env { tmp, store, folder }
    }

    fn set(&self) -> PathBuf {
        self.tmp.path().join("roots/sets/Alpha")
    }

    fn library(&self) -> PathBuf {
        self.tmp.path().join("roots/play/atari")
    }

    /// Writes `game` as the TorrentZip `<game>.zip` holding `members` in the Library Folder, and records it placed
    /// there.
    fn place(&self, game: &str, members: &[(&str, &[u8])]) {
        let name = format!("{game}.zip");
        write_torrentzip(&self.library().join(&name), members);
        self.store
            .record_placement(SET, game, self.folder.id, &[&name])
            .unwrap();
    }

    fn audit(&self, evidence: AuditEvidence) -> Report {
        self.store
            .audit_source_set(SET, None, evidence)
            .unwrap()
            .report
    }

    fn check(&self) -> FolderCheck {
        let job = self
            .store
            .enqueue_check(self.folder.id, "Operator")
            .unwrap();
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, job.id);
        let done = self.store.run_check_job(job.id, None).unwrap();
        assert_eq!(done.state, JobState::Succeeded, "{:?}", done.error);
        self.store.latest_check(self.folder.id).unwrap().unwrap()
    }

    /// Writes `name` in the Ingest Folder as `bytes` and scans it twice, so it settles and is assessed.
    fn ingest(&self, name: &str, bytes: &[u8]) {
        std::fs::write(self.tmp.path().join("in").join(name), bytes).unwrap();
        for _ in 0..2 {
            let job = self.store.enqueue_ingest_scan("in", "Operator").unwrap();
            self.store.claim_job().unwrap().unwrap();
            let ended = self.store.run_ingest_scan_job(job.id).unwrap();
            assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        }
    }

    /// The names in `dir`, relative to it, of every file under it.
    fn files_under(dir: &std::path::Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut walk = vec![dir.to_path_buf()];
        while let Some(at) = walk.pop() {
            let Ok(entries) = std::fs::read_dir(&at) else {
                continue;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                match path.is_dir() {
                    true => walk.push(path),
                    false => found.push(path.strip_prefix(dir).unwrap().display().to_string()),
                }
            }
        }
        found.sort();
        found
    }

    fn plan(&self, choices: &[(&str, RepairChoice)]) -> RepairPlan {
        let request = PlanRepair {
            choices: choices
                .iter()
                .map(|(key, choice)| (key.to_string(), *choice))
                .collect(),
            additions: Default::default(),
        };
        self.store.plan_repair(SET, &request).unwrap()
    }

    /// Approves `plan` and runs its Repair Job, then the incremental Audit it owes.
    fn repair(&self, plan: &RepairPlan) -> RepairPlan {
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
        let audit = done.audit_job.expect("a repair queues an audit");
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, audit);
        let audited = self.store.run_audit_job(audit, None).unwrap();
        assert_eq!(audited.state, JobState::Succeeded, "{audited:?}");
        done
    }

    /// The Game Status of each Game in `report`.
    fn statuses(report: &Report) -> BTreeMap<String, GameStatus> {
        report
            .games
            .iter()
            .map(|g| (g.name.clone(), g.status))
            .collect()
    }
}

#[test]
fn an_audit_verifies_a_placed_game_where_it_is_placed_and_reports_it_missing_once_its_file_is_gone()
{
    let env = Env::new();
    write_torrentzip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    // A file of the Library Folder that is no Placed Game's is never read as the Source Set's.
    write_torrentzip(
        &env.library().join("Yars (USA).zip"),
        &[("Yars (USA).a26", b"yars")],
    );

    let report = env.audit(AuditEvidence::Full);

    let placed = placed_path(env.folder.id, "Pong (USA).zip");
    let pong: Vec<_> = report.entries.iter().filter(|e| e.path == placed).collect();
    assert_eq!(pong.len(), 1, "{:#?}", report.entries);
    assert_eq!(pong[0].finding, Finding::Matched);
    assert_eq!(
        pong[0].evidence.as_ref().map(|e| e.level),
        Some(stage_select_api::EvidenceLevel::Payload)
    );
    assert_eq!(
        Env::statuses(&report),
        BTreeMap::from([
            ("Pong (USA)".to_owned(), GameStatus::Complete),
            ("Combat (USA)".to_owned(), GameStatus::Complete),
            ("Combat (USA) (Rev 1)".to_owned(), GameStatus::Missing),
            ("Yars (USA)".to_owned(), GameStatus::Missing),
            ("Joust (USA)".to_owned(), GameStatus::Missing),
        ]),
        "a placed game is never missing for being placed, and only placed games' files are read"
    );

    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    let report = env.audit(AuditEvidence::Incremental);

    assert!(
        report.entries.iter().all(|e| e.path != placed),
        "{:#?}",
        report.entries
    );
    assert_eq!(Env::statuses(&report)["Pong (USA)"], GameStatus::Missing);
}

#[test]
fn an_audit_never_follows_a_symbolic_link_put_in_place_of_a_placed_file_or_its_folder() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    std::fs::create_dir(env.library().join("c")).unwrap();
    write_torrentzip(
        &env.library().join("c/Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.store
        .record_placement(SET, "Combat (USA)", env.folder.id, &["c/Combat (USA).zip"])
        .unwrap();
    let report = env.audit(AuditEvidence::Full);
    assert_eq!(Env::statuses(&report)["Pong (USA)"], GameStatus::Complete);
    assert_eq!(Env::statuses(&report)["Combat (USA)"], GameStatus::Complete);
    // Exact copies elsewhere in the same Root, linked to from where each was placed.
    let elsewhere = env.tmp.path().join("roots/play/elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::rename(
        env.library().join("Pong (USA).zip"),
        elsewhere.join("Pong (USA).zip"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        elsewhere.join("Pong (USA).zip"),
        env.library().join("Pong (USA).zip"),
    )
    .unwrap();
    std::fs::rename(env.library().join("c"), elsewhere.join("c")).unwrap();
    std::os::unix::fs::symlink(elsewhere.join("c"), env.library().join("c")).unwrap();

    for evidence in [AuditEvidence::Incremental, AuditEvidence::Full] {
        let report = env.audit(evidence);

        let pong = placed_path(env.folder.id, "Pong (USA).zip");
        let combat = placed_path(env.folder.id, "c/Combat (USA).zip");
        assert!(
            report
                .entries
                .iter()
                .any(|e| e.path == pong && e.finding == Finding::Unreadable),
            "{:#?}",
            report.entries
        );
        assert!(
            report
                .entries
                .iter()
                .all(|e| e.path != combat || e.finding == Finding::Unreadable),
            "{:#?}",
            report.entries
        );
        let statuses = Env::statuses(&report);
        assert_ne!(statuses["Pong (USA)"], GameStatus::Complete);
        assert_ne!(statuses["Combat (USA)"], GameStatus::Complete);
    }
}

#[test]
pub(crate) fn a_changed_placed_game_gets_its_finding_and_an_incremental_audit_reuses_reads_of_unchanged_ones()
 {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    env.place("Combat (USA)", &[("Combat (USA).a26", b"combat")]);
    env.audit(AuditEvidence::Incremental);
    // Combat's file is rewritten with other bytes under its ROM's name: not the ROM the DAT gives.
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_torrentzip(
        &env.library().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"c0mbat")],
    );

    let report = env.audit(AuditEvidence::Incremental);

    let entry = |game: &str| {
        let path = placed_path(env.folder.id, &format!("{game}.zip"));
        report
            .entries
            .iter()
            .find(|e| e.path == path)
            .unwrap()
            .clone()
    };
    let pong = entry("Pong (USA)");
    assert_eq!(pong.finding, Finding::Matched);
    assert!(
        pong.evidence.unwrap().reused.is_some(),
        "an unchanged placed game's earlier read is reused"
    );
    let combat = entry("Combat (USA)");
    assert_eq!(combat.finding, Finding::Mismatched);
    assert!(
        combat.evidence.unwrap().reused.is_none(),
        "a changed one is read again"
    );
    let statuses = Env::statuses(&report);
    assert_eq!(statuses["Pong (USA)"], GameStatus::Complete);
    assert_eq!(statuses["Combat (USA)"], GameStatus::Missing);
}

#[test]
fn a_check_of_the_holding_folder_reports_a_changed_or_missing_placed_game_and_never_as_drift() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    env.place("Combat (USA)", &[("Combat (USA).a26", b"combat")]);
    let outcome = |check: &FolderCheck, target: &str| {
        let file = check.files.iter().find(|f| f.target == target).unwrap();
        assert!(file.placed, "{file:?}");
        file.outcome
    };

    let check = env.check();
    assert_eq!(outcome(&check, "Pong (USA).zip"), FileOutcome::Unchanged);
    assert!(check.drift.is_empty(), "{:?}", check.drift);

    std::thread::sleep(std::time::Duration::from_millis(20));
    write_torrentzip(
        &env.library().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"c0mbat")],
    );
    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    let check = env.check();

    assert_eq!(outcome(&check, "Combat (USA).zip"), FileOutcome::Conflict);
    assert_eq!(outcome(&check, "Pong (USA).zip"), FileOutcome::Missing);
    assert!(
        check.drift.is_empty(),
        "a placed game's file is never drift a cleanup could acknowledge or set aside: {:?}",
        check.drift
    );
    // The Audit is the authority, whatever the check found.
    let statuses = Env::statuses(&env.audit(AuditEvidence::Incremental));
    assert_eq!(statuses["Combat (USA)"], GameStatus::Missing);
    assert_eq!(statuses["Pong (USA)"], GameStatus::Missing);
}

#[test]
fn a_check_reads_again_a_placed_file_put_in_place_with_its_size_and_modification_time_kept() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    let path = env.library().join("Pong (USA).zip");
    let outcome = |check: &FolderCheck| {
        let file = check
            .files
            .iter()
            .find(|f| f.target == "Pong (USA).zip")
            .unwrap();
        (file.outcome, file.hashed)
    };
    // Puts `bytes` in its place by a rename, as the file it replaces was: the same modification time.
    let replace = |bytes: &[u8]| {
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        let staged = env.library().join("staged.tmp");
        std::fs::write(&staged, bytes).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&staged)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        std::fs::rename(&staged, &path).unwrap();
    };
    assert_eq!(outcome(&env.check()), (FileOutcome::Unchanged, false));

    // An exact copy: read again, found the same, and trusted as it now is.
    replace(&std::fs::read(&path).unwrap());
    assert_eq!(outcome(&env.check()), (FileOutcome::Refreshed, true));
    assert_eq!(outcome(&env.check()), (FileOutcome::Unchanged, false));

    // As long, and holding other bytes.
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    replace(&bytes);
    let check = env.check();

    assert_eq!(outcome(&check), (FileOutcome::Conflict, true));
    assert!(check.drift.is_empty(), "{:?}", check.drift);
}

#[test]
fn unregistering_the_folder_or_the_source_set_is_refused_while_games_are_placed() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    env.place("Combat (USA)", &[("Combat (USA).a26", b"combat")]);

    let folder = env
        .store
        .unregister_library_folder(env.folder.id)
        .unwrap_err();
    let set = env.store.unregister_source_set(SET).unwrap_err();

    match folder {
        Error::Conflict(why) => assert!(
            why.contains("it holds 2 games of source set Alpha"),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
    match set {
        Error::Conflict(why) => assert!(
            why.contains("2 games placed in a play library folder"),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
    assert!(env.store.library_folder(env.folder.id).is_ok());
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 2);
}

#[test]
fn only_a_folder_bound_to_the_source_set_holds_its_placed_games() {
    let env = Env::new();
    assert_eq!(env.store.holding_folder(SET).unwrap(), Some(env.folder.id));
    let second = env
        .store
        .add_library_folder(&AddLibraryFolder {
            root: "play".into(),
            path: Some("atari-2".into()),
            template: None,
            source_set: SET.into(),
            profile: PROFILE.into(),
        })
        .unwrap();
    assert_eq!(
        env.store.holding_folder(SET).unwrap(),
        None,
        "with two bound and none named, none holds them"
    );
    write_torrentzip(
        &env.library().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    assert!(matches!(
        env.store
            .record_placement(SET, "Pong (USA)", env.folder.id, &["Pong (USA).zip"]),
        Err(Error::Refused(_))
    ));

    env.store
        .set_holding_folder(SET, Some(env.folder.id))
        .unwrap();
    env.place("Combat (USA)", &[("Combat (USA).a26", b"combat")]);

    // Naming another folder moves nothing: the games placed in the first stay there until its next build returns
    // them home.
    env.store.set_holding_folder(SET, Some(second.id)).unwrap();
    assert_eq!(env.store.holding_folder(SET).unwrap(), Some(second.id));
    assert!(
        env.store
            .placed_files(SET)
            .unwrap()
            .iter()
            .all(|p| p.library_folder == env.folder.id)
    );
}

/// Records `title` alone as a Selection Job's result, made with the latest Profile version.
fn select(env: &Env, title: &str, sha256: &str) -> i64 {
    select_all(env, &[title], sha256)
}

/// Records a Selection that keeps each of `titles`, each the one game of its own group.
fn select_all(env: &Env, titles: &[&str], sha256: &str) -> i64 {
    env.store
        .enqueue_selection(SET, None, PROFILE, None, "Operator", WORKERS)
        .unwrap();
    let job = env.store.claim_job().unwrap().unwrap();
    assert_eq!(job.kind, JobKind::Selection);
    let rule = Rule {
        stage: "Parent selection".into(),
        reference: Some("REF0001".into()),
        message: "m".into(),
    };
    let selection = Selection {
        pins: SelectionPins::default(),
        dat_sha256: sha256.into(),
        system: SET.into(),
        system_settings: false,
        summary: SelectionSummary::default(),
        coverage_drift: CoverageDrift::default(),
        groups: titles
            .iter()
            .map(|title| SelectionGroup {
                dependencies: Vec::new(),
                group: title.to_lowercase(),
                unresolved: false,
                kept: vec![KeptGame {
                    title: (*title).into(),
                    rule: rule.clone(),
                    unresolved: false,
                }],
                clones: vec![],
                left_out: vec![],
                choice: None,
                drift: false,
            })
            .collect(),
        stale_choices: BTreeMap::new(),
    };
    env.store
        .record_selection(job.id, &selection)
        .unwrap()
        .selection
        .unwrap()
}

#[test]
fn an_audit_and_a_build_of_the_holding_folder_exclude_each_other_before_anything_is_placed() {
    let env = Env::new();
    write_torrentzip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    let sha256 = env.audit(AuditEvidence::Full).dat_revision.sha256;
    let selection = select(&env, "Pong (USA)", &sha256);
    let plan = env.store.plan_build(env.folder.id, selection).unwrap();

    let audit = env
        .store
        .enqueue_audit(SET, None, "Operator", WORKERS, AuditEvidence::Incremental)
        .unwrap();
    assert!(matches!(
        env.store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS),
        Err(Error::Conflict(_))
    ));
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, audit.id);
    let audited = env.store.run_audit_job(audit.id, None).unwrap();
    assert_eq!(audited.state, JobState::Succeeded);

    let plan = env.store.plan_build(env.folder.id, selection).unwrap();
    env.store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(matches!(
        env.store
            .enqueue_audit(SET, None, "Operator", WORKERS, AuditEvidence::Incremental),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        env.store
            .audit_source_set(SET, None, AuditEvidence::Incremental),
        Err(Error::Conflict(_))
    ));

    // A second folder bound to the Source Set leaves it no holding folder by default: nothing an Audit reads waits.
    env.store
        .add_library_folder(&AddLibraryFolder {
            root: "play".into(),
            path: Some("atari-copy".into()),
            template: None,
            source_set: SET.into(),
            profile: PROFILE.into(),
        })
        .unwrap();
    env.store
        .enqueue_audit(SET, None, "Operator", WORKERS, AuditEvidence::Incremental)
        .unwrap();
}

#[test]
fn removing_every_file_of_the_holding_folder_returns_a_placed_game_home_and_never_keeps_it_aside() {
    let env = Env::new();
    write_torrentzip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    let sha256 = env.audit(AuditEvidence::Full).dat_revision.sha256;
    let selection = select(&env, "Pong (USA)", &sha256);
    let plan = env.store.plan_build(env.folder.id, selection).unwrap();
    let build = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, build.id);
    let built = env.store.run_build_job(build.id, None).unwrap();
    assert_eq!(built.state, JobState::Succeeded, "{built:?}");
    // The built file, now Pong's only copy: placed there.
    std::fs::remove_file(env.set().join("Pong (USA).zip")).unwrap();
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["Pong (USA).zip"])
        .unwrap();

    let plan = env.store.plan_library_removal(env.folder.id).unwrap();

    assert!(
        plan.content.removals.is_empty(),
        "{:?}",
        plan.content.removals
    );
    assert_eq!(plan.content.returns.len(), 1, "{:?}", plan.content);
    assert_eq!(plan.content.returns[0].games, ["Pong (USA)"]);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    let removed = env.store.run_build_job(job.id, None).unwrap();
    assert_eq!(removed.state, JobState::Succeeded, "{removed:?}");
    assert!(env.set().join("Pong (USA).zip").is_file());
    assert!(!env.library().join("Pong (USA).zip").exists());
    assert!(!env.library().join(".stage-select/retained/1").exists());
    assert!(env.store.placed_files(SET).unwrap().is_empty());
    // Every game home, the folder is unregistered as the removal says.
    assert!(env.store.library_folders().unwrap().is_empty());
    assert_eq!(
        Env::statuses(&env.audit(AuditEvidence::Full))["Pong (USA)"],
        GameStatus::Complete
    );
}

#[test]
fn a_running_audit_of_placed_games_holds_their_library_folders_root() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    let job = env
        .store
        .enqueue_audit(SET, None, "Operator", WORKERS, AuditEvidence::Full)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);

    let moved = env.store.edit_root(
        "play",
        &RootSpec::new("play", env.tmp.path().join("dats")).library(),
        "Operator",
    );
    assert!(
        matches!(&moved, Err(Error::Conflict(why)) if why.contains(&format!("audit job {} is running", job.id))),
        "{moved:?}"
    );
}

#[test]
fn an_approved_repair_of_a_placed_game_holds_its_library_folders_root() {
    let env = Env::new();
    write_torrentzip(
        &env.library().join("pong.zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let job = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap()
        .job
        .unwrap();
    let play = env.tmp.path().join("roots/play");
    let elsewhere = env.tmp.path().join("dats");

    let moved = env.store.edit_root(
        "play",
        &RootSpec::new("play", &elsewhere).library(),
        "Operator",
    );
    assert!(
        matches!(&moved, Err(Error::Conflict(why)) if why.contains(&format!("repair plan {}", plan.id))),
        "{moved:?}"
    );
    let held = env.store.unregister_root("play", "Operator");
    assert!(
        matches!(&held, Err(Error::Conflict(why)) if why.contains(&format!("repair plan {}", plan.id))),
        "{held:?}"
    );

    let remade = env
        .store
        .edit_root("play", &RootSpec::new("play", &play), "Operator");
    assert!(
        matches!(&remade, Err(Error::Conflict(why)) if why.contains(&format!("repair plan {}", plan.id))),
        "{remade:?}"
    );
    assert_eq!(env.store.job(job).unwrap().state, JobState::Queued);
    assert!(
        env.library().join("pong.zip").is_file(),
        "nothing was changed"
    );
}

#[test]
fn a_repair_renames_a_placed_game_where_it_is_placed() {
    let env = Env::new();
    // Pong, placed under a name that isn't its own; Combat, placed as it should be.
    write_torrentzip(
        &env.library().join("pong.zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.place("Combat (USA)", &[("Combat (USA).a26", b"combat")]);
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    let from = placed_path(env.folder.id, "pong.zip");
    let to = placed_path(env.folder.id, "Pong (USA).zip");
    let item = plan
        .content
        .items
        .iter()
        .find(|i| i.key == "game:Pong (USA)")
        .unwrap();
    assert_eq!(
        (item.kind, item.chosen),
        (RepairKind::Rename, RepairChoice::Apply)
    );
    assert!(
        matches!(
            plan.content.steps.as_slice(),
            [step] if matches!(&step.step, RepairStep::Rename { from: f, to: t, .. } if *f == from && *t == to)
        ),
        "{:#?}",
        plan.content.steps
    );

    env.repair(&plan);

    assert!(env.library().join("Pong (USA).zip").is_file());
    assert!(!env.library().join("pong.zip").exists());
    assert_eq!(
        std::fs::read_dir(env.set()).unwrap().count(),
        1,
        "nothing but the source set's marker is in its folder"
    );
    let placed: Vec<(String, String)> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| (p.game, p.path))
        .collect();
    assert_eq!(
        placed,
        [
            ("Combat (USA)".to_owned(), "Combat (USA).zip".to_owned()),
            ("Pong (USA)".to_owned(), "Pong (USA).zip".to_owned()),
        ],
        "the renamed file stays placed under its new name"
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let report = env.store.report(latest).unwrap();
    assert!(
        report
            .entries
            .iter()
            .any(|e| e.path == to && e.finding == Finding::Matched)
    );
    assert_eq!(Env::statuses(&report)["Pong (USA)"], GameStatus::Complete);
    assert!(
        env.plan(&[]).content.items.is_empty(),
        "nothing more to repair"
    );
}

/// Pong, placed under a name that isn't its own, and Combat once placed under Pong's name, its file since gone:
/// the Repair that renames Pong into place.
fn pong_renamed_onto_combats_vanished_placement() -> (Env, RepairPlan) {
    let env = Env::new();
    write_torrentzip(
        &env.library().join("pong.zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    write_torrentzip(
        &env.library().join("Pong (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.store
        .record_placement(SET, "Combat (USA)", env.folder.id, &["Pong (USA).zip"])
        .unwrap();
    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let to = placed_path(env.folder.id, "Pong (USA).zip");
    assert!(
        plan.content
            .steps
            .iter()
            .any(|s| matches!(&s.step, RepairStep::Rename { to: t, .. } if *t == to)),
        "{:#?}",
        plan.content.steps
    );
    (env, plan)
}

/// Pong renamed into place and placed there, Combat's vanished file no longer placed, and nothing left to repair.
fn assert_pong_placed_alone(env: &Env) {
    assert!(env.library().join("Pong (USA).zip").is_file());
    assert!(!env.library().join("pong.zip").exists());
    let placed: Vec<(String, String)> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| (p.game, p.path))
        .collect();
    assert_eq!(
        placed,
        [("Pong (USA)".to_owned(), "Pong (USA).zip".to_owned())],
        "combat's vanished file is no longer placed, and pong's follows its rename"
    );
}

#[test]
fn a_repair_renames_a_placed_game_onto_a_name_another_placed_games_vanished_file_still_records() {
    let (env, plan) = pong_renamed_onto_combats_vanished_placement();

    env.repair(&plan);

    assert_pong_placed_alone(&env);
}

#[test]
fn a_repair_stopped_after_renaming_onto_a_vanished_placement_finishes_when_recovered() {
    let (env, plan) = pong_renamed_onto_combats_vanished_placement();
    repair_stopped(&env, &plan, |fault| {
        if matches!(fault, Fault::RepairMoved(_)) {
            panic!("stopped just after the rename");
        }
    });

    let (_, ended) = restart(&env);

    assert!(
        ended.iter().all(|j| j.state == JobState::Succeeded),
        "{ended:?}"
    );
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    assert_pong_placed_alone(&env);
}

#[test]
fn a_repair_sets_a_placed_file_aside_into_the_source_sets_kept_files() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    // Combat's placed file holds nothing any game needs.
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    let key = format!("file:{combat}");
    let item = plan.content.items.iter().find(|i| i.key == key).unwrap();
    assert_eq!(
        (item.kind, item.chosen),
        (RepairKind::KeepAside, RepairChoice::KeepAside)
    );

    env.repair(&plan);

    assert!(!env.library().join("Combat (USA).zip").exists());
    let kept = env.store.source_kept_files(SET).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        kept[0].name, combat,
        "a kept file of the source set, from where it was placed"
    );
    assert!(
        env.set()
            .join(".stage-select/retained")
            .join(kept[0].generation.to_string())
            .join(&kept[0].kept_name)
            .is_file()
    );
    assert!(
        !env.library().join(".stage-select/retained").exists(),
        "nothing is kept in the library folder's kept files"
    );
    let placed: Vec<String> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| p.game)
        .collect();
    assert_eq!(placed, ["Pong (USA)"], "combat is no longer placed");
    let latest = env.store.history(SET).unwrap()[0].id;
    let report = env.store.report(latest).unwrap();
    assert!(report.entries.iter().all(|e| e.path != combat));
    assert_eq!(Env::statuses(&report)["Pong (USA)"], GameStatus::Complete);
}

#[test]
fn a_repair_repacks_a_placed_game_where_it_is_placed_by_a_rename_or_across_filesystems_by_a_copy() {
    for across in [false, true] {
        let env = Env::new();
        env.store.copy_across_filesystems(across);
        // Pong's placed ZIP holds its ROM under another name: a repack repairs it.
        env.place("Pong (USA)", &[("pong.a26", b"pong")]);
        let was = env.store.placed_files(SET).unwrap()[0].clone();
        env.audit(AuditEvidence::Full);

        let plan = env.plan(&[]);

        let target = placed_path(env.folder.id, "Pong (USA).zip");
        let item = plan
            .content
            .items
            .iter()
            .find(|i| i.key == "game:Pong (USA)")
            .unwrap();
        assert_eq!(item.chosen, RepairChoice::Apply, "{item:?}");
        assert!(
            plan.content
                .steps
                .iter()
                .any(|s| matches!(&s.step, RepairStep::Build { target: t, .. } if *t == target)),
            "{:#?}",
            plan.content.steps
        );

        env.repair(&plan);

        let placed = env.store.placed_files(SET).unwrap();
        assert_eq!(placed.len(), 1, "{placed:?}");
        assert_eq!(
            (placed[0].game.as_str(), placed[0].path.as_str()),
            ("Pong (USA)", "Pong (USA).zip")
        );
        assert_ne!(
            placed[0].sha256, was.sha256,
            "the repack is recorded placed"
        );
        let kept = env.store.source_kept_files(SET).unwrap();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(
            kept[0].name, target,
            "what it replaced is the source set's kept file"
        );
        assert_eq!(
            Env::files_under(&env.library())
                .into_iter()
                .filter(|f| f != ".stage-select/marker")
                .collect::<Vec<_>>(),
            ["Pong (USA).zip"],
            "nothing is staged, kept or left behind in the library folder (across: {across})"
        );
        assert_eq!(
            Env::files_under(&env.set()),
            [
                ".stage-select/marker".to_owned(),
                format!(".stage-select/retained/1/{}", kept[0].kept_name),
            ],
            "nothing staged is left in the source set's folder (across: {across})"
        );
        // Copied across, the kept file is a new one, and both files copied were deleted through a .deleting area.
        let kept_ino = std::os::unix::fs::MetadataExt::ino(
            &std::fs::metadata(
                env.set()
                    .join(".stage-select/retained/1")
                    .join(&kept[0].kept_name),
            )
            .unwrap(),
        );
        assert_eq!(kept_ino != was.ino, across);
        assert_eq!(
            env.set().join(".stage-select/retained/.deleting").exists(),
            across
        );
        assert_eq!(
            env.library()
                .join(".stage-select/retained/.deleting")
                .exists(),
            across
        );
        let latest = env.store.history(SET).unwrap()[0].id;
        let report = env.store.report(latest).unwrap();
        assert!(
            report
                .entries
                .iter()
                .any(|e| e.path == target && e.finding == Finding::Matched)
        );
        assert_eq!(Env::statuses(&report)["Pong (USA)"], GameStatus::Complete);
        assert!(
            env.plan(&[]).content.items.is_empty(),
            "nothing more to repair"
        );
    }
}

#[test]
pub(crate) fn a_repair_replaces_a_placed_games_file_from_its_own_files_and_never_from_another_games()
 {
    let env = Env::new();
    // Combat's placed file holds its ROM beside a stray file; Pong's holds Yars's ROM too, which Yars, in no
    // folder, never takes from it.
    write_torrentzip(
        &env.library().join("c.zip"),
        &[("Combat (USA).a26", b"combat"), ("readme.txt", b"stray")],
    );
    env.store
        .record_placement(SET, "Combat (USA)", env.folder.id, &["c.zip"])
        .unwrap();
    env.place(
        "Pong (USA)",
        &[("Pong (USA).a26", b"pong"), ("Yars (USA).a26", b"yars")],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    let pong = placed_path(env.folder.id, "Pong (USA).zip");
    assert!(
        plan.content.steps.iter().any(|s| matches!(
            &s.step,
            RepairStep::Build { target, sources, .. }
                if *target == combat && sources.keys().all(|p| *p == placed_path(env.folder.id, "c.zip"))
        )),
        "{:#?}",
        plan.content.steps
    );
    assert!(
        plan.content.steps.iter().all(|s| match &s.step {
            RepairStep::Build {
                target, sources, ..
            } => {
                !target.contains("Yars") && (*target == pong || !sources.contains_key(&pong))
            }
            RepairStep::Rename { to, .. } => !to.contains("Yars"),
            _ => true,
        }),
        "{:#?}",
        plan.content.steps
    );

    env.repair(&plan);

    let placed: Vec<(String, String)> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| (p.game, p.path))
        .collect();
    assert!(
        placed.contains(&("Combat (USA)".to_owned(), "Combat (USA).zip".to_owned())),
        "{placed:?}"
    );
    assert!(
        placed.iter().all(|(game, _)| game != "Yars (USA)"),
        "{placed:?}"
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let statuses = Env::statuses(&env.store.report(latest).unwrap());
    assert_eq!(statuses["Combat (USA)"], GameStatus::Complete);
    assert_eq!(statuses["Pong (USA)"], GameStatus::Complete);
}

#[test]
fn a_fill_of_a_placed_game_whose_files_are_gone_writes_it_in_the_source_sets_folder() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    env.ingest("pong.a26", b"pong");
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    assert!(
        plan.content.steps.iter().any(
            |s| matches!(&s.step, RepairStep::Fill { target, .. } if target == "Pong (USA).zip")
        ),
        "{:#?}",
        plan.content.steps
    );

    env.repair(&plan);

    assert!(env.set().join("Pong (USA).zip").is_file());
    assert!(
        env.store.placed_files(SET).unwrap().is_empty(),
        "a placed game filled in its source set's folder is no longer placed"
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let statuses = Env::statuses(&env.store.report(latest).unwrap());
    assert_eq!(statuses["Pong (USA)"], GameStatus::Complete);
}

#[test]
fn a_repair_copies_a_placed_file_aside_into_the_source_sets_kept_files_across_filesystems() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    let bytes = std::fs::read(env.library().join("Combat (USA).zip")).unwrap();
    let ino = std::os::unix::fs::MetadataExt::ino(
        &std::fs::metadata(env.library().join("Combat (USA).zip")).unwrap(),
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);
    env.repair(&plan);

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    assert!(!env.library().join("Combat (USA).zip").exists());
    let kept = env.store.source_kept_files(SET).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, combat);
    let copy = env
        .set()
        .join(".stage-select/retained")
        .join(kept[0].generation.to_string())
        .join(&kept[0].kept_name);
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        bytes,
        "the kept file is an exact copy"
    );
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(&copy).unwrap()),
        ino,
        "a copy, not the original renamed"
    );
    assert_eq!(
        Env::files_under(&env.library().join(".stage-select")),
        ["marker"],
        "the original was deleted, and nothing is left in the library folder's private folders"
    );
    let placed: Vec<String> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| p.game)
        .collect();
    assert_eq!(placed, ["Pong (USA)"]);
}

#[test]
fn a_placed_file_changed_after_it_was_copied_aside_stays_placed_and_its_copy_stays_kept() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let seq = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Keep { .. }))
        .unwrap() as u32;
    // Once it is copied, it is written over in place, as long and with its modification time set back.
    let original = env.library().join("Combat (USA).zip");
    let spoiled = original.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == Fault::RepairMoved(seq) {
                let mtime = std::fs::metadata(&spoiled).unwrap().modified().unwrap();
                let mut bytes = std::fs::read(&spoiled).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                let mut file = std::fs::File::options().write(true).open(&spoiled).unwrap();
                std::io::Write::write_all(&mut file, &bytes).unwrap();
                file.set_modified(mtime).unwrap();
            }
        })));

    let done = env.repair(&plan);
    env.store.hook_faults(None);

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    assert!(
        original.is_file(),
        "the changed original stays where it was placed"
    );
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(placed.len(), 1, "{placed:?}");
    assert_eq!(placed[0].path, "Combat (USA).zip");
    let kept = env.store.source_kept_files(SET).unwrap();
    assert_eq!(kept.len(), 1, "its copy stays kept: {kept:?}");
    assert_eq!(kept[0].name, combat);
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == format!("file:{combat}"))
        .unwrap();
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|e| e.contains("it stays placed")),
        "{outcome:?}"
    );
    assert!(
        Env::files_under(&env.library().join(".stage-select/retained/.deleting")).is_empty(),
        "it was put back, not left to be deleted"
    );
}

#[test]
fn a_placed_file_changed_just_before_it_is_set_aside_to_delete_stays_placed() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let seq = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Keep { .. }))
        .unwrap() as u32;
    // Checked unchanged since it was copied, then written over in place, as long and with its modification time set
    // back, just before it is renamed aside: only its change time tells, and the rename moves that too.
    let original = env.library().join("Combat (USA).zip");
    let spoiled = original.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == Fault::RepairCarrySettingAside(seq) {
                std::thread::sleep(std::time::Duration::from_millis(20));
                let mtime = std::fs::metadata(&spoiled).unwrap().modified().unwrap();
                let mut bytes = std::fs::read(&spoiled).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                let mut file = std::fs::File::options().write(true).open(&spoiled).unwrap();
                std::io::Write::write_all(&mut file, &bytes).unwrap();
                file.set_modified(mtime).unwrap();
            }
        })));

    let done = env.repair(&plan);
    env.store.hook_faults(None);

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    assert!(
        original.is_file(),
        "the changed original stays where it was placed"
    );
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(placed.len(), 1, "{placed:?}");
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == format!("file:{combat}"))
        .unwrap();
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|e| e.contains("it stays placed")),
        "{outcome:?}"
    );
}

#[test]
fn a_placed_file_is_never_deleted_once_its_copy_aside_changed_even_across_a_stop() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let (seq, kept) = plan
        .content
        .steps
        .iter()
        .enumerate()
        .find_map(|(n, s)| match &s.step {
            RepairStep::Keep { kept_name, .. } => Some((n as u32, kept_name.clone())),
            _ => None,
        })
        .unwrap();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
    // Stopped once its copy is published in the kept files, before the original is deleted.
    env.store.inject_fault(Some(Fault::RepairMoved(seq)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_repair_job(job, None)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    // Its copy, written over in place: the same file, holding something else.
    let copy = env
        .set()
        .join(".stage-select/retained")
        .join(plan.content.generation.to_string())
        .join(&kept);
    std::fs::write(&copy, b"spoiled").unwrap();

    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, requeued.id);
    env.store.run_repair_job(requeued.id, None).unwrap();

    let combat = placed_path(env.folder.id, "Combat (USA).zip");
    assert!(
        env.library().join("Combat (USA).zip").is_file(),
        "the original stays where it was placed"
    );
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(placed.len(), 1, "it stays placed: {placed:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == format!("file:{combat}"))
        .unwrap();
    assert!(
        !outcome.done
            && outcome
                .error
                .as_deref()
                .is_some_and(|e| e.contains("its copy changed since it was published")),
        "{outcome:?}"
    );
    assert!(
        Env::files_under(&env.library().join(".stage-select/retained/.deleting")).is_empty(),
        "it was put back, not left to be deleted"
    );
}

#[test]
fn a_placed_file_is_never_deleted_once_its_copy_aside_changes_after_it_was_first_checked() {
    // Its copy written over in place, or replaced by another file, once the original is set aside to delete and read
    // back: in the run that copied it, and in one resumed after a stop there, with the original's slot recorded.
    for (replace, resumed) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("replace={replace} resumed={resumed}");
        let env = Env::new();
        env.store.copy_across_filesystems(true);
        env.place("Combat (USA)", &[("junk.bin", b"junk")]);
        env.audit(AuditEvidence::Full);
        let plan = env.plan(&[]);
        let (seq, kept) = plan
            .content
            .steps
            .iter()
            .enumerate()
            .find_map(|(n, s)| match &s.step {
                RepairStep::Keep { kept_name, .. } => Some((n as u32, kept_name.clone())),
                _ => None,
            })
            .unwrap();
        let copy = env
            .set()
            .join(".stage-select/retained")
            .join(plan.content.generation.to_string())
            .join(&kept);
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let mut job = approved.job.unwrap();
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
        if resumed {
            env.store
                .inject_fault(Some(Fault::RepairCarryChecking(seq)));
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                env.store.run_repair_job(job, None)
            }));
            assert!(ran.is_err(), "{case}: {ran:?}");
            env.store.inject_fault(None);
            assert!(
                !Env::files_under(&env.library().join(".stage-select/retained/.deleting"))
                    .is_empty(),
                "{case}: stopped with the original set aside to delete"
            );
            job = env.store.recover_jobs(WORKERS).unwrap()[0]
                .requeued
                .clone()
                .unwrap()
                .id;
            assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
        }
        let spoiled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (at, did) = (copy.clone(), spoiled.clone());
        env.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                if fault == Fault::RepairCarryChecking(seq) {
                    if replace {
                        std::fs::remove_file(&at).unwrap();
                    }
                    std::fs::write(&at, b"spoiled").unwrap();
                    did.store(true, std::sync::atomic::Ordering::SeqCst);
                }
            })));
        env.store.run_repair_job(job, None).unwrap();
        env.store.hook_faults(None);

        assert!(spoiled.load(std::sync::atomic::Ordering::SeqCst), "{case}");
        assert!(
            env.library().join("Combat (USA).zip").is_file(),
            "{case}: the original stays where it was placed"
        );
        assert_eq!(env.store.placed_files(SET).unwrap().len(), 1, "{case}");
        let combat = placed_path(env.folder.id, "Combat (USA).zip");
        let done = env.store.repair_plan(plan.id).unwrap();
        let outcome = done
            .outcomes
            .iter()
            .find(|o| o.item == format!("file:{combat}"))
            .unwrap();
        assert!(
            !outcome.done
                && outcome
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("was not deleted, since")),
            "{case}: {outcome:?}"
        );
        assert!(
            Env::files_under(&env.library().join(".stage-select/retained/.deleting")).is_empty(),
            "{case}: it was put back, not left to be deleted"
        );
    }
}

#[test]
fn a_repacked_placed_file_whose_copy_in_place_changed_is_never_recorded_placed() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    // Placed under another name than its own, so its repack is published before it is kept aside.
    write_torrentzip(&env.library().join("pong.zip"), &[("pong.a26", b"pong")]);
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let seq = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Publish { .. }))
        .unwrap() as u32;
    let target = env.library().join("Pong (USA).zip");
    let spoiled = target.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == Fault::RepairMoved(seq) {
                std::fs::write(&spoiled, b"spoiled").unwrap();
            }
        })));

    let done = env.repair(&plan);
    env.store.hook_faults(None);

    let placed: Vec<(String, String)> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| (p.game, p.path))
        .collect();
    assert_eq!(
        placed,
        [("Pong (USA)".to_owned(), "pong.zip".to_owned())],
        "the spoiled copy is never recorded placed, and the original stays"
    );
    assert!(env.library().join("pong.zip").is_file());
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        !outcome.done
            && outcome
                .error
                .as_deref()
                .is_some_and(|e| e.contains("its copy changed since it was published")),
        "{outcome:?}"
    );
    let kept = env.store.source_kept_files(SET).unwrap();
    assert!(
        kept.iter()
            .any(|k| k.kept_name.starts_with("Pong (USA).zip")),
        "the repack it staged is kept, not deleted: {kept:?}"
    );
}

#[test]
fn an_audit_never_follows_its_library_folder_itself_replaced_by_a_symbolic_link() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    assert_eq!(
        Env::statuses(&env.audit(AuditEvidence::Full))["Pong (USA)"],
        GameStatus::Complete
    );
    // The folder, moved to a sibling in the same Root, and linked to from where it was.
    let sibling = env.tmp.path().join("roots/play/elsewhere");
    std::fs::rename(env.library(), &sibling).unwrap();
    std::os::unix::fs::symlink(&sibling, env.library()).unwrap();

    for evidence in [AuditEvidence::Incremental, AuditEvidence::Full] {
        let report = env.audit(evidence);

        let pong = placed_path(env.folder.id, "Pong (USA).zip");
        assert!(
            report
                .entries
                .iter()
                .all(|e| e.path != pong || e.finding == Finding::Unreadable),
            "{:#?}",
            report.entries
        );
        assert!(
            report
                .entries
                .iter()
                .any(|e| e.path == pong && e.finding == Finding::Unreadable),
            "{:#?}",
            report.entries
        );
        assert_ne!(Env::statuses(&report)["Pong (USA)"], GameStatus::Complete);
    }
}

#[test]
fn an_audit_is_refused_while_the_library_folder_holding_its_placed_games_is_gone() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    env.audit(AuditEvidence::Full);
    // As an unmounted share would leave it: the folder gone, its Root still there, but not on the device its files
    // were on. A folder deleted from the device its files were on is read as holding none of them
    // (`recreate::a_deleted_folders_lost_games_are_got_back_by_ingest_and_repair_before_it_is_recreated`).
    std::fs::remove_dir_all(env.library()).unwrap();
    rusqlite::Connection::open(env.store.dir().join(stage_select_store::DATABASE))
        .unwrap()
        .execute("UPDATE placed_files SET dev = dev + 1", [])
        .unwrap();

    for evidence in [AuditEvidence::Incremental, AuditEvidence::Full] {
        let refused = env.store.audit_source_set(SET, None, evidence).map(|_| ());
        let Err(Error::Refused(why)) = refused else {
            panic!("not refused: {refused:?}");
        };
        assert!(
            why.starts_with(
                "library folder atari in root play holds placed games of this source set and can't be read: "
            ),
            "{why}"
        );
    }
}

#[test]
fn a_check_reads_again_a_file_both_built_and_placed_put_in_place_with_its_size_and_modification_time_kept()
 {
    let env = Env::new();
    write_torrentzip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    let sha256 = env.audit(AuditEvidence::Full).dat_revision.sha256;
    let selection = select(&env, "Pong (USA)", &sha256);
    let plan = env.store.plan_build(env.folder.id, selection).unwrap();
    let build = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, build.id);
    let built = env.store.run_build_job(build.id, None).unwrap();
    assert_eq!(built.state, JobState::Succeeded, "{built:?}");
    std::fs::remove_file(env.set().join("Pong (USA).zip")).unwrap();
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["Pong (USA).zip"])
        .unwrap();
    let outcome = |check: &FolderCheck| {
        let file = check
            .files
            .iter()
            .find(|f| f.target == "Pong (USA).zip")
            .unwrap();
        assert!(file.placed, "{file:?}");
        file.outcome
    };
    assert_eq!(outcome(&env.check()), FileOutcome::Unchanged);

    // As long, holding other bytes, put in its place by a rename with its modification time set back.
    let path = env.library().join("Pong (USA).zip");
    let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    let staged = env.library().join("staged.tmp");
    std::fs::write(&staged, &bytes).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    std::fs::rename(&staged, &path).unwrap();

    assert_eq!(outcome(&env.check()), FileOutcome::Conflict);
}

#[test]
fn a_stop_once_a_fill_of_a_vanished_placed_game_is_done_leaves_it_no_longer_placed() {
    let env = Env::new();
    env.place("Pong (USA)", &[("Pong (USA).a26", b"pong")]);
    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    env.ingest("pong.a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let seq = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Fill { .. }))
        .unwrap() as u32;
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
    env.store.inject_fault(Some(Fault::RepairStepDone(seq)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_repair_job(job, None)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);

    assert!(env.set().join("Pong (USA).zip").is_file());
    assert!(
        env.store.placed_files(SET).unwrap().is_empty(),
        "the fill and the placement it ends are recorded together"
    );
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, requeued.id);
    env.store.run_repair_job(requeued.id, None).unwrap();
    assert!(env.store.placed_files(SET).unwrap().is_empty());
}

/// The path and Game of each of Alpha's placed files.
fn placed(env: &Env) -> Vec<(String, String)> {
    let mut placed: Vec<(String, String)> = env
        .store
        .placed_files(SET)
        .unwrap()
        .into_iter()
        .map(|p| (p.path, p.game))
        .collect();
    placed.sort();
    placed
}

#[test]
fn a_fill_of_a_partly_vanished_loose_placed_game_adds_the_missing_file_beside_the_survivors() {
    let env = Env::new();
    let (a, b) = (
        "Joust (USA)/Joust (USA) (Side A).a26",
        "Joust (USA)/Joust (USA) (Side B).a26",
    );
    std::fs::create_dir_all(env.library().join("Joust (USA)")).unwrap();
    std::fs::write(env.library().join(a), b"joust-a").unwrap();
    std::fs::write(env.library().join(b), b"joust-b").unwrap();
    env.store
        .record_placement(SET, "Joust (USA)", env.folder.id, &[a, b])
        .unwrap();
    std::fs::remove_file(env.library().join(b)).unwrap();
    env.ingest("side-b.a26", b"joust-b");
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    let target = placed_path(env.folder.id, b);
    assert!(
        plan.content
            .steps
            .iter()
            .any(|s| matches!(&s.step, RepairStep::Fill { target: t, .. } if *t == target)),
        "{:#?}",
        plan.content.steps
    );

    env.repair(&plan);

    assert_eq!(std::fs::read(env.library().join(b)).unwrap(), b"joust-b");
    assert_eq!(std::fs::read(env.library().join(a)).unwrap(), b"joust-a");
    assert!(
        !env.set().join("Joust (USA)").exists(),
        "a game is never split between two folders"
    );
    assert_eq!(
        placed(&env),
        [
            (a.to_owned(), "Joust (USA)".to_owned()),
            (b.to_owned(), "Joust (USA)".to_owned())
        ]
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let statuses = Env::statuses(&env.store.report(latest).unwrap());
    assert_eq!(statuses["Joust (USA)"], GameStatus::Complete);
    let check = env.check();
    assert!(
        check
            .files
            .iter()
            .all(|f| f.outcome == FileOutcome::Unchanged),
        "{check:#?}"
    );
}

#[test]
fn a_fill_of_a_partly_vanished_zipped_placed_game_rebuilds_it_in_place() {
    let env = Env::new();
    env.place(
        "Joust (USA)",
        &[
            ("Joust (USA) (Side A).a26", b"joust-a"),
            ("Joust (USA) (Side B).a26", b"joust-b"),
        ],
    );
    // Its zip loses a member: rewritten without it, as a tool outside Stage Select might.
    write_torrentzip(
        &env.library().join("Joust (USA).zip"),
        &[("Joust (USA) (Side A).a26", b"joust-a")],
    );
    // A fill takes a Game whole from one ingest file, as it does into the source set's folder.
    let whole = env.tmp.path().join("joust.zip");
    write_torrentzip(
        &whole,
        &[
            ("Joust (USA) (Side A).a26", b"joust-a"),
            ("Joust (USA) (Side B).a26", b"joust-b"),
        ],
    );
    env.ingest("joust.zip", &std::fs::read(&whole).unwrap());
    env.audit(AuditEvidence::Full);

    let plan = env.plan(&[]);

    let target = placed_path(env.folder.id, "Joust (USA).zip");
    let item = plan
        .content
        .items
        .iter()
        .find(|i| i.game.as_deref() == Some("Joust (USA)"))
        .unwrap_or_else(|| panic!("{:#?}", plan.content.notes));
    assert_eq!(
        item.chosen,
        RepairChoice::Apply,
        "{item:#?}\n{:#?}",
        plan.content.steps
    );
    assert!(
        plan.content.steps.iter().any(|s| s.item == item.key
            && matches!(&s.step, RepairStep::Fill { target: t, .. } | RepairStep::Publish { target: t, .. }
                if *t == target)),
        "{:#?}",
        plan.content.steps
    );
    let library = env.store.meter().root("play");

    env.repair(&plan);

    let library = env.store.meter().root("play") - library;
    // Its file is read back where it is placed once, as it is written, to check and stamp it: not again to record it
    // placed.
    let zip = std::fs::metadata(env.library().join("Joust (USA).zip"))
        .unwrap()
        .len();
    assert!(library.read < 2 * zip, "{library:?}");
    assert!(
        !env.set().join("Joust (USA).zip").exists(),
        "a game is never split between two folders"
    );
    assert_eq!(
        placed(&env),
        [("Joust (USA).zip".to_owned(), "Joust (USA)".to_owned())]
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let statuses = Env::statuses(&env.store.report(latest).unwrap());
    assert_eq!(statuses["Joust (USA)"], GameStatus::Complete);
    assert!(
        env.check()
            .files
            .iter()
            .all(|f| f.outcome == FileOutcome::Unchanged)
    );
}

#[test]
fn a_fill_where_a_game_is_placed_writes_only_through_the_folder_it_checked_and_records_only_what_is_there()
 {
    // The Library Folder moved away and an empty folder put at its path: before the fill begins, or while its file is
    // being written.
    for during in [false, true] {
        let env = Env::new();
        env.place("Joust (USA)", &[("Joust (USA) (Side A).a26", b"joust-a")]);
        let whole = env.tmp.path().join("joust.zip");
        write_torrentzip(
            &whole,
            &[
                ("Joust (USA) (Side A).a26", b"joust-a"),
                ("Joust (USA) (Side B).a26", b"joust-b"),
            ],
        );
        env.ingest("joust.zip", &std::fs::read(&whole).unwrap());
        env.audit(AuditEvidence::Full);
        let plan = env.plan(&[]);
        let keep = plan
            .content
            .steps
            .iter()
            .position(|s| matches!(s.step, RepairStep::Keep { .. }))
            .unwrap() as u32;
        let (library, moved) = (env.library(), env.tmp.path().join("roots/play/moved"));
        let swapped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let did = swapped.clone();
        env.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                let now = match during {
                    false => fault == Fault::RepairStepDone(keep),
                    true => matches!(fault, Fault::IngestRenaming | Fault::IngestStaged),
                };
                if now && !did.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    std::fs::rename(&library, &moved).unwrap();
                    std::fs::create_dir(&library).unwrap();
                }
            })));
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let job = approved.job.unwrap();
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
        env.store.run_repair_job(job, None).unwrap();
        env.store.hook_faults(None);

        assert!(
            swapped.load(std::sync::atomic::Ordering::SeqCst),
            "during={during}"
        );
        assert!(
            Env::files_under(&env.library()).is_empty(),
            "during={during}: nothing is written in what was put in the folder's place"
        );
        let done = env.store.repair_plan(plan.id).unwrap();
        let fill = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Joust (USA)")
            .unwrap();
        assert!(
            !fill.done
                && fill
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("was moved or replaced since this repair began")),
            "during={during}: {:#?}",
            done.outcomes
        );
        // Nothing is recorded placed where no file of it is.
        for (path, _) in placed(&env) {
            assert!(
                env.library().join(&path).is_file(),
                "during={during}: {path}"
            );
        }
    }
}

#[test]
fn a_check_of_a_loose_placed_game_reports_a_file_beside_its_files_as_drift() {
    let env = Env::new();
    let (a, b) = (
        "Joust (USA)/Joust (USA) (Side A).a26",
        "Joust (USA)/Joust (USA) (Side B).a26",
    );
    std::fs::create_dir_all(env.library().join("Joust (USA)")).unwrap();
    std::fs::write(env.library().join(a), b"joust-a").unwrap();
    std::fs::write(env.library().join(b), b"joust-b").unwrap();
    env.store
        .record_placement(SET, "Joust (USA)", env.folder.id, &[a, b])
        .unwrap();
    std::fs::write(env.library().join("Joust (USA)/extra.a26"), b"unrecorded").unwrap();

    let check = env.check();

    assert!(
        check
            .files
            .iter()
            .all(|f| f.outcome == FileOutcome::Unchanged),
        "{check:#?}"
    );
    let drift: Vec<&str> = check.drift.iter().map(|d| d.name.as_str()).collect();
    assert_eq!(drift, ["Joust (USA)/extra.a26"], "{check:#?}");
}

#[test]
fn a_fill_where_a_game_is_placed_copies_across_filesystems() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    let (a, b) = (
        "Joust (USA)/Joust (USA) (Side A).a26",
        "Joust (USA)/Joust (USA) (Side B).a26",
    );
    std::fs::create_dir_all(env.library().join("Joust (USA)")).unwrap();
    std::fs::write(env.library().join(a), b"joust-a").unwrap();
    env.store
        .record_placement(SET, "Joust (USA)", env.folder.id, &[a])
        .unwrap();
    env.ingest("side-b.a26", b"joust-b");
    env.audit(AuditEvidence::Full);
    let ingested = std::fs::metadata(env.tmp.path().join("in/side-b.a26")).unwrap();
    let copied = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let did = copied.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::IngestStaged {
                did.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        })));

    let plan = env.plan(&[]);
    env.repair(&plan);
    env.store.hook_faults(None);

    assert!(
        copied.load(std::sync::atomic::Ordering::SeqCst),
        "it was copied, not renamed"
    );
    let written = std::fs::metadata(env.library().join(b)).unwrap();
    assert_ne!(
        std::os::unix::fs::MetadataExt::ino(&written),
        std::os::unix::fs::MetadataExt::ino(&ingested),
        "a copy is a new file"
    );
    assert_eq!(std::fs::read(env.library().join(b)).unwrap(), b"joust-b");
    assert!(!env.tmp.path().join("in/side-b.a26").exists());
    assert_eq!(
        placed(&env),
        [
            (a.to_owned(), "Joust (USA)".to_owned()),
            (b.to_owned(), "Joust (USA)".to_owned())
        ]
    );
    let latest = env.store.history(SET).unwrap()[0].id;
    let statuses = Env::statuses(&env.store.report(latest).unwrap());
    assert_eq!(statuses["Joust (USA)"], GameStatus::Complete);
    assert!(
        env.check()
            .files
            .iter()
            .all(|f| f.outcome == FileOutcome::Unchanged)
    );
}

/// Alpha with Joust placed loose, holding only its side A, and its side B in the Ingest Folder, audited.
fn joust_half_placed() -> (Env, &'static str, &'static str) {
    let env = Env::new();
    let (a, b) = (
        "Joust (USA)/Joust (USA) (Side A).a26",
        "Joust (USA)/Joust (USA) (Side B).a26",
    );
    std::fs::create_dir_all(env.library().join("Joust (USA)")).unwrap();
    std::fs::write(env.library().join(a), b"joust-a").unwrap();
    env.store
        .record_placement(SET, "Joust (USA)", env.folder.id, &[a])
        .unwrap();
    env.ingest("side-b.a26", b"joust-b");
    env.audit(AuditEvidence::Full);
    (env, a, b)
}

/// Approves `plan` and runs its Repair Job with `hook` at every fault point, without the Audit it owes.
fn repair_hooked(
    env: &Env,
    plan: &RepairPlan,
    hook: impl Fn(Fault) + Send + Sync + 'static,
) -> RepairPlan {
    env.store.hook_faults(Some(std::sync::Arc::new(hook)));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
    env.store.run_repair_job(job, None).unwrap();
    env.store.hook_faults(None);
    env.store.repair_plan(plan.id).unwrap()
}

#[test]
fn a_fill_across_filesystems_never_deletes_its_original_once_its_copy_changes_before_the_last_check()
 {
    // Its published copy written over in place, or removed, once its original is set aside to delete.
    for remove in [false, true] {
        let (env, a, b) = joust_half_placed();
        env.store.copy_across_filesystems(true);
        let plan = env.plan(&[]);
        let copy = env.library().join(b);
        let done = repair_hooked(&env, &plan, move |fault| {
            if fault == Fault::IngestIsolated {
                match remove {
                    true => std::fs::remove_file(&copy).unwrap(),
                    false => std::fs::write(&copy, b"spoiled").unwrap(),
                }
            }
        });

        assert_eq!(
            std::fs::read(env.tmp.path().join("in/side-b.a26")).unwrap(),
            b"joust-b",
            "remove={remove}: the original is put back"
        );
        assert_eq!(
            placed(&env),
            [(a.to_owned(), "Joust (USA)".to_owned())],
            "remove={remove}: nothing more is recorded placed"
        );
        let fill = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Joust (USA)")
            .unwrap();
        assert!(
            !fill.done
                && fill
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("side-b.a26 was not deleted, since")),
            "remove={remove}: {:#?}",
            done.outcomes
        );
    }
}

#[test]
fn a_fill_where_a_game_is_placed_keeps_its_original_when_the_folder_moves_before_it_is_consumed() {
    // The Library Folder moved away and an empty folder put at its path once the file is in it: by a rename, or by
    // a copy whose original is set aside to delete.
    for across in [false, true] {
        let (env, a, b) = joust_half_placed();
        env.store.copy_across_filesystems(across);
        let plan = env.plan(&[]);
        let (library, moved) = (env.library(), env.tmp.path().join("roots/play/moved"));
        let away = moved.clone();
        let swapped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let did = swapped.clone();
        let done = repair_hooked(&env, &plan, move |fault| {
            let now = match across {
                false => fault == Fault::IngestMoved,
                true => fault == Fault::IngestIsolated,
            };
            if now && !did.swap(true, std::sync::atomic::Ordering::SeqCst) {
                std::fs::rename(&library, &away).unwrap();
                std::fs::create_dir(&library).unwrap();
            }
        });

        assert!(
            swapped.load(std::sync::atomic::Ordering::SeqCst),
            "across={across}"
        );
        assert_eq!(
            std::fs::read(env.tmp.path().join("in/side-b.a26")).unwrap(),
            b"joust-b",
            "across={across}: the original stays in the ingest folder"
        );
        assert!(
            !moved.join(b).exists(),
            "across={across}: nothing of it is left in the folder moved away"
        );
        assert!(
            Env::files_under(&env.library()).is_empty(),
            "across={across}"
        );
        assert_eq!(
            placed(&env),
            [(a.to_owned(), "Joust (USA)".to_owned())],
            "across={across}"
        );
        let fill = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Joust (USA)")
            .unwrap();
        assert!(
            !fill.done
                && fill
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("was moved or replaced")),
            "across={across}: {:#?}",
            done.outcomes
        );
    }
}

/// As the service does when it next starts: requeues the Jobs a stop interrupted, settles what a stop left in the
/// Ingest Folder, and runs a Repair Job for each repair not finished, which finishes the moves out of it the repair
/// began. Returns what settling the folder left unfinished or ended, with why, and each Repair Job as it ended.
fn restart(env: &Env) -> (Vec<(i64, String)>, Vec<stage_select_api::Job>) {
    let mut jobs: Vec<i64> = env
        .store
        .recover_jobs(WORKERS)
        .unwrap()
        .into_iter()
        .filter_map(|r| r.requeued.map(|j| j.id))
        .collect();
    let left = env.store.recover_ingest_moves().unwrap();
    jobs.extend(
        env.store
            .recover_repairs()
            .unwrap()
            .into_iter()
            .map(|j| j.id),
    );
    let ended = jobs
        .into_iter()
        .map(|id| {
            assert_eq!(env.store.claim_job().unwrap().unwrap().id, id);
            env.store.run_repair_job(id, None).unwrap()
        })
        .collect();
    (left, ended)
}

/// Runs `plan` with `hook` at every fault point, catching a stop the hook makes.
fn repair_stopped(env: &Env, plan: &RepairPlan, hook: impl Fn(Fault) + Send + Sync + 'static) {
    env.store.hook_faults(Some(std::sync::Arc::new(hook)));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_repair_job(job, None)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
}

/// The files in `dir` and every folder under it, with their contents, as `cp -R` makes them.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir(to).unwrap();
    std::fs::set_permissions(to, std::fs::metadata(from).unwrap().permissions()).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_tree(&entry.path(), &target),
            false => {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
}

#[test]
fn an_original_that_cannot_be_returned_yet_leaves_its_fill_unfinished_until_it_is() {
    let (env, a, b) = joust_half_placed();
    env.store.copy_across_filesystems(true);
    let plan = env.plan(&[]);
    let (copy, name, retained) = (
        env.library().join(b),
        env.tmp.path().join("in/side-b.a26"),
        env.tmp.path().join("in/.stage-select/retained"),
    );
    let blocked = retained.clone();
    // Its copy removed once its original is set aside to delete, its name taken, and no kept files can be made: a
    // file in place of each generation of them not made yet.
    let done = repair_hooked(&env, &plan, move |fault| {
        if fault == Fault::IngestIsolated {
            std::fs::remove_file(&copy).unwrap();
            std::fs::write(&name, b"squatter").unwrap();
            for generation in 1..=20 {
                let at = blocked.join(generation.to_string());
                if !at.exists() {
                    std::fs::write(at.with_extension("blocked"), b"").unwrap();
                    std::fs::write(at, b"").unwrap();
                }
            }
        }
    });

    assert!(done.finished_at.is_none(), "{done:#?}");
    let deleting = Env::files_under(&retained.join(".deleting"));
    assert_eq!(
        deleting.len(),
        1,
        "the original is still set aside: {deleting:?}"
    );
    // The start leaves the move to the repair's Job, which says why it couldn't finish it.
    let (left, ended) = restart(&env);
    assert!(left.is_empty(), "{left:?}");
    assert!(
        ended.iter().any(|j| j
            .error
            .as_deref()
            .is_some_and(|e| e.contains("could not be returned to the ingest folder yet"))),
        "{ended:?}"
    );

    // Once nothing is in the way, the next start returns it.
    for generation in 1..=20 {
        let at = retained.join(generation.to_string());
        if at.with_extension("blocked").exists() {
            std::fs::remove_file(at.with_extension("blocked")).unwrap();
            std::fs::remove_file(at).unwrap();
        }
    }
    std::fs::remove_file(env.tmp.path().join("in/side-b.a26")).unwrap();
    let (_, ended) = restart(&env);

    assert_eq!(
        std::fs::read(env.tmp.path().join("in/side-b.a26")).unwrap(),
        b"joust-b"
    );
    assert!(Env::files_under(&retained.join(".deleting")).is_empty());
    assert_eq!(placed(&env), [(a.to_owned(), "Joust (USA)".to_owned())]);
    assert!(
        ended.iter().all(|j| j.state == JobState::Succeeded),
        "{ended:?}"
    );
    assert!(
        env.store
            .repair_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
}

#[test]
fn a_fills_move_an_unexpected_stop_cut_off_waits_for_you_to_queue_the_repair_again() {
    let (env, a, b) = joust_half_placed();
    let plan = env.plan(&[]);
    repair_stopped(&env, &plan, |fault| {
        if fault == Fault::IngestMoved {
            panic!("killed once the file is in the library folder");
        }
    });
    let under_way = |env: &Env| {
        env.store
            .ingest_items("in")
            .unwrap()
            .into_iter()
            .filter_map(|i| i.last_move)
            .any(|m| m.under_way)
    };
    assert!(under_way(&env));

    // As a start after a kill: the move is left as it is, and the repair's Job waits for you.
    env.store.record_start().unwrap();
    let recovered = env.store.recover_jobs(WORKERS).unwrap();
    assert!(env.store.recover_ingest_moves().unwrap().is_empty());
    assert!(env.store.recover_repairs().unwrap().is_empty());
    assert!(
        under_way(&env),
        "the start leaves the fill's move unfinished"
    );
    let [cut_off] = recovered.as_slice() else {
        panic!("{recovered:#?}")
    };
    assert!(cut_off.job.queue_again && cut_off.requeued.is_none());
    assert!(
        env.store
            .repair_plan(plan.id)
            .unwrap()
            .finished_at
            .is_none()
    );

    let (_, again) = env
        .store
        .queue_again(cut_off.job.id, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, again.id);
    let ended = env.store.run_repair_job(again.id, None).unwrap();

    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(!under_way(&env));
    assert!(
        env.store
            .repair_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
    assert_eq!(std::fs::read(env.library().join(b)).unwrap(), b"joust-b");
    assert_eq!(
        placed(&env),
        [
            (a.to_owned(), "Joust (USA)".to_owned()),
            (b.to_owned(), "Joust (USA)".to_owned())
        ]
    );
}

#[test]
fn a_fill_from_an_ingest_folder_waits_while_a_plan_of_it_has_not_finished_its_moves() {
    let (env, _, _) = joust_half_placed();
    env.ingest("mystery.a26", b"homebrew");
    // A discard of another item, cut off once it renamed it.
    let item = env
        .store
        .ingest_items("in")
        .unwrap()
        .into_iter()
        .find(|i| i.name == "mystery.a26")
        .unwrap();
    let discard = env
        .store
        .plan_ingest(
            "in",
            &stage_select_api::ingest::PlanIngest {
                action: stage_select_api::ingest::IngestAction::Discard,
                items: vec![item.id],
                additions: Default::default(),
            },
        )
        .unwrap();
    env.store.hook_faults(Some(std::sync::Arc::new(|fault| {
        if fault == Fault::IngestMoved {
            panic!("killed");
        }
    })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store
            .approve_ingest_plan(discard.id, &discard.digest, "Operator", WORKERS)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err());

    let plan = env.plan(&[]);
    let done = env.repair(&plan);

    let fill = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Joust (USA)")
        .unwrap();
    assert!(
        !fill.done
            && fill
                .error
                .as_deref()
                .is_some_and(|e| e.contains(&format!("plan {}", discard.id))),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(
        std::fs::read(env.tmp.path().join("in/side-b.a26")).unwrap(),
        b"joust-b",
        "the item is left in the ingest folder"
    );
}

#[test]
fn a_stop_while_an_original_is_returned_into_the_kept_files_finishes_the_return_and_records_it() {
    let (env, a, b) = joust_half_placed();
    env.store.copy_across_filesystems(true);
    let plan = env.plan(&[]);
    let (copy, name) = (env.library().join(b), env.tmp.path().join("in/side-b.a26"));
    // Its copy removed once its original is set aside to delete, and its name taken: the original is kept instead,
    // and the service stops just after it is moved into the kept files.
    repair_stopped(&env, &plan, move |fault| match fault {
        Fault::IngestIsolated => {
            std::fs::remove_file(&copy).unwrap();
            std::fs::write(&name, b"squatter").unwrap();
        }
        Fault::IngestSetAside => panic!("stopped as the original is kept"),
        _ => {}
    });

    let (_, ended) = restart(&env);

    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1, "the original is recorded kept: {kept:?}");
    let at = env
        .tmp
        .path()
        .join("in/.stage-select/retained")
        .join(kept[0].generation.to_string())
        .join(&kept[0].kept_name);
    assert_eq!(std::fs::read(at).unwrap(), b"joust-b");
    assert_eq!(placed(&env), [(a.to_owned(), "Joust (USA)".to_owned())]);
    assert!(
        ended.iter().all(|j| j.state == JobState::Succeeded),
        "{ended:?}"
    );
    let done = env.store.repair_plan(plan.id).unwrap();
    let fill = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Joust (USA)")
        .unwrap();
    assert!(!fill.done, "{fill:?}");
}

#[test]
fn a_fill_never_consumes_its_original_once_the_folder_it_goes_in_within_the_library_folder_moves() {
    // The loose game's own folder moved away within the Library Folder, and an empty one put at its path, once the
    // file is in it: by a rename, or by a copy whose original is set aside to delete.
    for across in [false, true] {
        let (env, a, b) = joust_half_placed();
        env.store.copy_across_filesystems(across);
        let plan = env.plan(&[]);
        let (game, moved) = (
            env.library().join("Joust (USA)"),
            env.library().join("Joust (USA) moved"),
        );
        let away = moved.clone();
        let done = repair_hooked(&env, &plan, move |fault| {
            let now = match across {
                false => fault == Fault::IngestMoved,
                true => fault == Fault::IngestIsolated,
            };
            if now {
                std::fs::rename(&game, &away).unwrap();
                std::fs::create_dir(&game).unwrap();
            }
        });

        assert_eq!(
            std::fs::read(env.tmp.path().join("in/side-b.a26")).unwrap(),
            b"joust-b",
            "across={across}: the original stays in the ingest folder"
        );
        let leaf = b.rsplit_once('/').unwrap().1;
        assert!(!moved.join(leaf).exists(), "across={across}");
        assert!(!env.library().join(b).exists(), "across={across}");
        assert_eq!(placed(&env), [(a.to_owned(), "Joust (USA)".to_owned())]);
        let fill = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Joust (USA)")
            .unwrap();
        assert!(
            !fill.done
                && fill
                    .error
                    .as_deref()
                    .is_some_and(|e| e.contains("or a folder in it was moved or replaced")),
            "across={across}: {:#?}",
            done.outcomes
        );
    }
}

#[test]
fn a_stop_once_a_fill_went_into_a_library_folder_since_moved_leaves_it_unfinished_until_the_folder_is_back()
 {
    for across in [false, true] {
        let (env, a, b) = joust_half_placed();
        env.store.copy_across_filesystems(across);
        let plan = env.plan(&[]);
        let (library, moved) = (env.library(), env.tmp.path().join("roots/play/moved"));
        let (here, away) = (library.clone(), moved.clone());
        // Moved away, an empty folder put at its path, and the service stopped: once the file is in it by a rename,
        // or once a copy's original is set aside to delete.
        repair_stopped(&env, &plan, move |fault| {
            let now = match across {
                false => fault == Fault::IngestMoved,
                true => fault == Fault::IngestIsolated,
            };
            if now {
                std::fs::rename(&here, &away).unwrap();
                std::fs::create_dir(&here).unwrap();
                panic!("stopped with the folder moved");
            }
        });
        let unfinished = |left: &[(i64, String)], ended: &[stage_select_api::Job]| {
            // The start leaves the move to the repair's Job.
            assert!(left.is_empty(), "across={across}: {left:?}");
            // The repair's Job finds the folder it fills moved before it resumes the move, and says so.
            assert!(
                ended.iter().all(|j| j.state == JobState::Failed
                    && j.error.as_deref().is_some_and(|e| e.contains("play/atari"))),
                "across={across}: {ended:?}"
            );
            assert!(
                env.store
                    .repair_plan(plan.id)
                    .unwrap()
                    .finished_at
                    .is_none()
            );
            assert_eq!(placed(&env), [(a.to_owned(), "Joust (USA)".to_owned())]);
            // The repair it belongs to holds the source set, and the move the folders it goes from and into.
            for held in [
                env.store.unregister_ingest_folder("in").unwrap_err(),
                env.store
                    .unregister_library_folder(env.folder.id)
                    .unwrap_err(),
                env.store.unregister_source_set(SET).unwrap_err(),
            ] {
                assert!(matches!(held, Error::Conflict(_)), "{held:?}");
            }
            match env.store.unregister_ingest_folder("in").unwrap_err() {
                Error::Conflict(why) => assert!(why.contains("out of it is not finished"), "{why}"),
                other => panic!("{other:?}"),
            }
        };

        let (left, ended) = restart(&env);
        unfinished(&left, &ended);
        // A copy of the folder, its marker and all, is still not the folder the file went into.
        std::fs::remove_dir(&library).unwrap();
        copy_tree(&moved, &library);
        let (left, ended) = restart(&env);
        unfinished(&left, &ended);

        // The folder itself back: the move, and the repair, finish.
        std::fs::remove_dir_all(&library).unwrap();
        std::fs::rename(&moved, &library).unwrap();
        let (left, ended) = restart(&env);

        assert!(left.is_empty(), "across={across}: {left:?}");
        assert!(
            ended.iter().all(|j| j.state == JobState::Succeeded),
            "across={across}: {ended:?}"
        );
        assert!(
            env.store
                .repair_plan(plan.id)
                .unwrap()
                .finished_at
                .is_some()
        );
        assert_eq!(std::fs::read(env.library().join(b)).unwrap(), b"joust-b");
        assert!(
            !env.tmp.path().join("in/side-b.a26").exists(),
            "across={across}"
        );
        assert_eq!(
            placed(&env),
            [
                (a.to_owned(), "Joust (USA)".to_owned()),
                (b.to_owned(), "Joust (USA)".to_owned())
            ],
            "across={across}"
        );
    }
}

impl Env {
    /// Builds `titles`, each written in the Source Set's folder first, into the Library Folder, and returns the
    /// Selection it built.
    fn build_games(&self, titles: &[&str]) -> i64 {
        for title in titles {
            let (_, roms) = games().into_iter().find(|(g, _)| g == title).unwrap();
            let members: Vec<(&str, &[u8])> = roms
                .iter()
                .map(|r| (r.name, r.payload.as_slice()))
                .collect();
            write_torrentzip(&self.set().join(format!("{title}.zip")), &members);
        }
        let sha256 = self.audit(AuditEvidence::Full).dat_revision.sha256;
        let selection = select_all(self, titles, &sha256);
        self.run_plan(&self.store.plan_build(self.folder.id, selection).unwrap());
        selection
    }

    /// Approves `plan` and runs its Build Job to success.
    fn run_plan(&self, plan: &stage_select_api::build::Plan) {
        let job = self
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, job.id);
        let ended = self.store.run_build_job(job.id, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    }

    /// Takes the built `<game>.zip` as `game`'s only copy: gone from the Source Set's folder, and placed here.
    fn take_as_placed(&self, game: &str) {
        let name = format!("{game}.zip");
        std::fs::remove_file(self.set().join(&name)).unwrap();
        self.store
            .record_placement(SET, game, self.folder.id, &[&name])
            .unwrap();
    }

    fn remove(&self, games: &[&str], action: RemoveAction) -> stage_select_api::build::Plan {
        self.store
            .plan_game_removal(
                self.folder.id,
                &RemoveGames {
                    games: games.iter().map(|g| g.to_string()).collect(),
                    action,
                },
            )
            .unwrap()
    }

    fn removed(&self) -> Vec<(String, RemoveAction)> {
        self.store
            .library_folder(self.folder.id)
            .unwrap()
            .removed
            .into_iter()
            .map(|g| (g.name, g.action))
            .collect()
    }
}

#[test]
fn a_game_set_aside_is_a_kept_file_every_later_build_leaves_out_until_you_restore_it() {
    let env = Env::new();
    let selection = env.build_games(&["Pong (USA)", "Combat (USA)"]);

    let plan = env.remove(&["Combat (USA)"], RemoveAction::SetAside);

    assert_eq!(
        plan.content.removals.len(),
        1,
        "{:?}",
        plan.content.removals
    );
    let removal = &plan.content.removals[0];
    assert_eq!(removal.target, "Combat (USA).zip");
    assert!(removal.keep.is_some(), "{removal:?}");
    assert!(
        removal
            .reason
            .starts_with("you removed Combat (USA) from this folder"),
        "{removal:?}"
    );
    assert!(
        env.removed().is_empty(),
        "nothing is removed until you approve the plan"
    );
    env.run_plan(&plan);
    assert!(!env.library().join("Combat (USA).zip").exists());
    assert!(env.library().join("Pong (USA).zip").is_file());
    let kept = env.store.kept_files(env.folder.id).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, "Combat (USA).zip");
    assert_eq!(
        env.removed(),
        [("Combat (USA)".to_owned(), RemoveAction::SetAside)]
    );

    // The next plan from the same Selection leaves it out, and says why.
    let next = env.store.plan_build(env.folder.id, selection).unwrap();
    assert!(
        next.content.items.iter().all(|i| i.game != "Combat (USA)"),
        "{:?}",
        next.content.items
    );
    assert!(
        next.content
            .notes
            .iter()
            .any(|n| n.starts_with("you removed Combat (USA) from this folder")),
        "{:?}",
        next.content.notes
    );

    let restored = env
        .store
        .restore_games(
            env.folder.id,
            &RestoreGames {
                games: vec!["Combat (USA)".into()],
            },
        )
        .unwrap();
    assert!(restored.removed.is_empty());
    let back = env.store.plan_build(env.folder.id, selection).unwrap();
    assert!(
        back.content.items.iter().any(|i| i.game == "Combat (USA)"),
        "{:?}",
        back.content.items
    );
    env.run_plan(&back);
    assert!(env.library().join("Combat (USA).zip").is_file());
}

#[test]
fn a_placed_game_sent_back_is_returned_to_its_source_set_and_audited_complete_there() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    env.take_as_placed("Pong (USA)");

    let plan = env.remove(&["Pong (USA)"], RemoveAction::SendBack);

    assert!(
        plan.content.removals.is_empty(),
        "{:?}",
        plan.content.removals
    );
    assert_eq!(plan.content.returns.len(), 1, "{:?}", plan.content);
    assert_eq!(plan.content.returns[0].games, ["Pong (USA)"]);
    env.run_plan(&plan);
    assert!(env.set().join("Pong (USA).zip").is_file());
    assert!(!env.library().join("Pong (USA).zip").exists());
    assert!(env.store.placed_files(SET).unwrap().is_empty());
    assert!(env.store.kept_files(env.folder.id).unwrap().is_empty());
    assert_eq!(
        env.removed(),
        [("Pong (USA)".to_owned(), RemoveAction::SendBack)]
    );
    assert_eq!(
        Env::statuses(&env.audit(AuditEvidence::Full))["Pong (USA)"],
        GameStatus::Complete
    );
}

#[test]
fn a_game_removed_to_delete_is_kept_aside_then_deleted_and_a_placed_one_never_goes_back() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)", "Yars (USA)"]);
    env.take_as_placed("Pong (USA)");

    let plan = env.remove(&["Pong (USA)", "Combat (USA)"], RemoveAction::Delete);

    assert!(
        plan.content.returns.is_empty(),
        "{:?}",
        plan.content.returns
    );
    let mut targets: Vec<&str> = plan
        .content
        .removals
        .iter()
        .inspect(|r| {
            let lost = r.reason.contains("so the game is lost, not returned there");
            assert!(
                r.keep.is_some() && r.reason.contains("then deleted"),
                "{r:?}"
            );
            assert_eq!(lost, r.game == "Pong (USA)", "{r:?}");
        })
        .map(|r| r.target.as_str())
        .collect();
    targets.sort();
    assert_eq!(targets, ["Combat (USA).zip", "Pong (USA).zip"]);
    env.run_plan(&plan);
    assert!(!env.library().join("Pong (USA).zip").exists());
    assert!(!env.library().join("Combat (USA).zip").exists());
    assert!(
        !env.set().join("Pong (USA).zip").exists(),
        "never sent back"
    );
    assert!(env.library().join("Yars (USA).zip").is_file());
    assert!(
        env.store.kept_files(env.folder.id).unwrap().is_empty(),
        "nothing stays kept"
    );
    assert_eq!(
        Env::files_under(&env.library().join(".stage-select/retained")),
        Vec::<String>::new()
    );
    assert!(env.store.placed_files(SET).unwrap().is_empty());
    assert_eq!(
        env.removed(),
        [
            ("Combat (USA)".to_owned(), RemoveAction::Delete),
            ("Pong (USA)".to_owned(), RemoveAction::Delete)
        ]
    );
    assert_eq!(
        Env::statuses(&env.audit(AuditEvidence::Full))["Pong (USA)"],
        GameStatus::Missing
    );
}

#[test]
fn files_kept_aside_to_delete_are_deleted_when_the_service_next_starts_if_it_stopped_first() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    let plan = env.remove(&["Pong (USA)"], RemoveAction::Delete);
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    // Stopped once the build succeeded, before the files it kept aside are deleted.
    env.store.inject_fault(Some(Fault::RemovedKept));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let kept = env.store.kept_files(env.folder.id).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, "Pong (USA).zip");

    let Env { tmp, store, folder } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    assert!(store.recover_builds().unwrap().is_empty());
    assert!(store.recover_kept_deletions().unwrap().is_empty());
    assert!(store.recover_removal_deletions().unwrap().is_empty());
    let env = Env { tmp, store, folder };

    assert!(
        env.store.kept_files(env.folder.id).unwrap().is_empty(),
        "the kept file is deleted"
    );
    assert_eq!(
        Env::files_under(&env.library().join(".stage-select/retained")),
        Vec::<String>::new()
    );
    assert_eq!(
        env.removed(),
        [("Pong (USA)".to_owned(), RemoveAction::Delete)]
    );
    // Finished: a later start deletes nothing more.
    assert!(env.store.recover_removal_deletions().unwrap().is_empty());
}

#[test]
pub(crate) fn a_placed_game_whose_roms_another_game_needs_is_never_deleted_but_can_be_sent_back() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    env.take_as_placed("Combat (USA)");

    let refused = env.store.plan_game_removal(
        env.folder.id,
        &RemoveGames {
            games: vec!["Combat (USA)".into()],
            action: RemoveAction::Delete,
        },
    );
    assert!(
        matches!(&refused, Err(Error::Refused(why)) if why.contains("Combat (USA) (Rev 1) also need its ROMs")),
        "{refused:?}"
    );
    env.run_plan(&env.remove(&["Combat (USA)"], RemoveAction::SendBack));
    assert!(env.set().join("Combat (USA).zip").is_file());
}

#[test]
fn removing_a_game_is_refused_where_its_files_have_nowhere_to_go() {
    let env = Env::new();
    let removal = |games: &[&str], action| {
        env.store.plan_game_removal(
            env.folder.id,
            &RemoveGames {
                games: games.iter().map(|g| g.to_string()).collect(),
                action,
            },
        )
    };
    assert!(
        matches!(removal(&["Pong (USA)"], RemoveAction::SetAside), Err(Error::Refused(why)) if why.contains("nothing was built")),
    );
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    env.take_as_placed("Pong (USA)");

    for (game, action, says) in [
        ("Yars (USA)", RemoveAction::Delete, "no file built"),
        ("Combat (USA)", RemoveAction::SendBack, "isn't placed here"),
        ("Pong (USA)", RemoveAction::SetAside, "only copy"),
    ] {
        let refused = removal(&[game], action);
        assert!(
            matches!(&refused, Err(Error::Refused(why)) if why.contains(says)),
            "{game}: {refused:?}"
        );
    }
    assert!(matches!(
        removal(&[], RemoveAction::Delete),
        Err(Error::Refused(_))
    ));
    let restore = env.store.restore_games(
        env.folder.id,
        &RestoreGames {
            games: vec!["Combat (USA)".into()],
        },
    );
    assert!(
        matches!(&restore, Err(Error::Refused(why)) if why.contains("isn't removed")),
        "{restore:?}"
    );
}

/// The names of the built files `plan` keeps aside, and the kept files and leftovers deleting the folder lists.
fn deletion_of(plan: &stage_select_api::build::Plan) -> (Vec<String>, Vec<String>, Vec<String>) {
    let deletion = plan.content.folder_deletion.clone().unwrap();
    let kept_aside = plan
        .content
        .removals
        .iter()
        .filter(|r| r.keep.is_some())
        .map(|r| r.target.clone())
        .collect();
    (
        kept_aside,
        deletion.kept.into_iter().map(|k| k.name).collect(),
        deletion.left.into_iter().map(|l| l.name).collect(),
    )
}

#[test]
fn deleting_the_folder_returns_its_placed_games_deletes_every_file_it_wrote_and_removes_it() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)", "Yars (USA)"]);
    // Combat is kept aside by a later build: a kept file of the folder.
    env.build_games(&["Pong (USA)", "Yars (USA)"]);
    env.take_as_placed("Pong (USA)");

    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();

    let choices = &plan.content.choices;
    assert!(choices.remove_all && choices.delete_folder, "{choices:?}");
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    assert_eq!(
        deletion_of(&plan),
        (
            vec!["Yars (USA).zip".to_owned()],
            vec!["Combat (USA).zip".to_owned()],
            vec![]
        )
    );
    assert_eq!(plan.content.returns[0].games, ["Pong (USA)"]);
    assert!(plan.folder_deleted.is_none(), "nothing is deleted yet");
    env.run_plan(&plan);

    assert!(!env.library().exists(), "the folder itself is gone");
    assert!(env.store.library_folders().unwrap().is_empty());
    assert!(env.store.kept_files(env.folder.id).unwrap().is_empty());
    let outcome = env.store.plan(plan.id).unwrap().folder_deleted.unwrap();
    assert!(
        outcome.removed && outcome.finished_at.is_some(),
        "{outcome:?}"
    );
    assert!(outcome.left.is_empty());
    // The placed game went back to its source set, never deleted.
    assert!(env.set().join("Pong (USA).zip").is_file());
    assert!(env.store.placed_files(SET).unwrap().is_empty());
    assert_eq!(
        Env::statuses(&env.audit(AuditEvidence::Full))["Pong (USA)"],
        GameStatus::Complete
    );
}

#[test]
fn deleting_a_folder_holding_files_stage_select_did_not_write_leaves_them_and_the_folder() {
    let env = Env::new();
    env.build_games(&["Pong (USA)"]);
    std::fs::create_dir_all(env.library().join("saves")).unwrap();
    std::fs::write(env.library().join("saves/pong.sav"), b"mine").unwrap();
    std::fs::create_dir_all(env.library().join("empty")).unwrap();

    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();

    let left = plan.content.folder_deletion.clone().unwrap().left;
    assert_eq!(left.len(), 1, "an empty folder is not left: {left:?}");
    assert_eq!(left[0].name, "saves/pong.sav");
    assert!(left[0].why.contains("didn't write"), "{left:?}");
    assert!(plan.approvable(), "{:?}", plan.content.blockers);
    env.run_plan(&plan);

    assert_eq!(
        Env::files_under(&env.library()),
        ["saves/pong.sav"],
        "the file you put there is left, and nothing Stage Select wrote"
    );
    assert!(env.store.library_folders().unwrap().is_empty());
    let outcome = env.store.plan(plan.id).unwrap().folder_deleted.unwrap();
    assert!(
        !outcome.removed && outcome.finished_at.is_some(),
        "{outcome:?}"
    );
    assert_eq!(outcome.left, left);
}

#[test]
fn deleting_the_folder_is_finished_when_the_service_next_starts_if_it_stopped_first() {
    for fault in [Fault::FolderDeleting, Fault::FolderRemoving] {
        let env = Env::new();
        env.build_games(&["Pong (USA)", "Combat (USA)"]);
        env.build_games(&["Pong (USA)"]);
        let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
        let job = env
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
        env.store.inject_fault(Some(fault));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.store.run_build_job(job.id, None)
        }));
        assert!(ran.is_err(), "{fault:?}: {ran:?}");
        env.store.inject_fault(None);
        assert!(env.library().exists(), "{fault:?}");

        let Env { tmp, store, folder } = env;
        let path = store.dir().to_path_buf();
        drop(store);
        let store = Store::open(&path).unwrap();
        store.recover_jobs(WORKERS).unwrap();
        assert!(store.recover_builds().unwrap().is_empty());
        assert!(store.recover_kept_deletions().unwrap().is_empty());
        assert!(store.recover_removal_deletions().unwrap().is_empty());
        assert!(store.recover_folder_deletions().unwrap().is_empty());
        let env = Env { tmp, store, folder };

        assert!(!env.library().exists(), "{fault:?}");
        assert!(env.store.library_folders().unwrap().is_empty());
        assert!(env.store.kept_files(env.folder.id).unwrap().is_empty());
        let outcome = env.store.plan(plan.id).unwrap().folder_deleted.unwrap();
        assert!(outcome.removed, "{fault:?}: {outcome:?}");
        assert!(env.store.recover_folder_deletions().unwrap().is_empty());
    }
}

#[test]
fn deleting_the_folder_is_refused_when_the_folder_changed_since_you_reviewed_it() {
    let env = Env::new();
    env.build_games(&["Pong (USA)"]);
    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
    std::fs::write(env.library().join("notes.txt"), b"mine").unwrap();

    let approved = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS);

    assert!(
        matches!(&approved, Err(Error::Conflict(why)) if why.contains("changed since you reviewed")),
        "{approved:?}"
    );
    assert!(env.library().join("Pong (USA).zip").is_file());
    assert_eq!(env.store.library_folders().unwrap().len(), 1);
}

/// Approves plan `plan`, which deletes the folder, and runs its Build until the service stops at `fault`.
fn stop_deleting_at(env: &Env, plan: &stage_select_api::build::Plan, fault: Fault) -> i64 {
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    env.store.inject_fault(Some(fault));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_build_job(job.id, None)
    }));
    assert!(ran.is_err(), "{fault:?}: {ran:?}");
    env.store.inject_fault(None);
    job.id
}

/// Starts the service again over `env`'s store, `meanwhile` run on its database while it is stopped, and recovers
/// up to deleting folders: what is left unfinished, by plan.
fn restart_deleting(
    env: Env,
    meanwhile: impl FnOnce(&rusqlite::Connection),
) -> (Env, Vec<(i64, String)>) {
    let Env { tmp, store, folder } = env;
    let path = store.dir().to_path_buf();
    drop(store);
    meanwhile(&rusqlite::Connection::open(path.join("stage-select.sqlite")).unwrap());
    let store = Store::open(&path).unwrap();
    store.recover_jobs(WORKERS).unwrap();
    store.recover_builds().unwrap();
    store.recover_kept_deletions().unwrap();
    store.recover_removal_deletions().unwrap();
    let unfinished = store.recover_folder_deletions().unwrap();
    (Env { tmp, store, folder }, unfinished)
}

#[test]
fn a_stopped_deletion_of_the_folder_deletes_nothing_once_its_root_is_read_only() {
    let env = Env::new();
    env.build_games(&["Pong (USA)"]);
    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
    stop_deleting_at(&env, &plan, Fault::FolderRemoving);

    let read_only = env.store.edit_root(
        "play",
        &RootSpec::new("play", env.tmp.path().join("roots/play")),
        "Operator",
    );
    assert!(
        matches!(&read_only, Err(Error::Conflict(why)) if why.contains("deletion")),
        "{read_only:?}"
    );

    let (env, unfinished) = restart_deleting(env, |db| {
        db.execute(
            "UPDATE roots SET writable = 0, kind = 'sources' WHERE name = 'play'",
            [],
        )
        .unwrap();
    });
    assert!(
        matches!(unfinished.as_slice(), [(p, why)] if *p == plan.id && why.contains("not writable")),
        "{unfinished:?}"
    );
    assert!(
        env.library()
            .join(stage_select_api::build::MARKER)
            .is_file()
    );
    assert_eq!(env.store.library_folders().unwrap().len(), 1);
    assert_eq!(
        env.store
            .plan(plan.id)
            .unwrap()
            .folder_deleted
            .unwrap()
            .finished_at,
        None
    );
}

#[test]
fn deleting_the_folder_goes_on_after_a_stop_once_its_build_had_committed() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    env.build_games(&["Pong (USA)"]);
    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
    stop_deleting_at(&env, &plan, Fault::AfterMarker);

    let (env, unfinished) = restart_deleting(env, |_| {});

    assert!(unfinished.is_empty(), "{unfinished:?}");
    let outcome = env.store.plan(plan.id).unwrap().folder_deleted.unwrap();
    assert!(outcome.removed, "{outcome:?}");
    assert!(!env.library().exists());
    assert!(env.store.library_folders().unwrap().is_empty());
}

#[test]
fn deleting_the_folder_is_refused_when_a_kept_file_changed_or_went_since_you_reviewed_it() {
    for change in ["changed", "gone"] {
        let env = Env::new();
        env.build_games(&["Pong (USA)", "Combat (USA)"]);
        env.build_games(&["Pong (USA)"]);
        let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
        let [kept] = env
            .store
            .kept_files(env.folder.id)
            .unwrap()
            .try_into()
            .unwrap();
        let file = env.library().join(format!(
            "{}/{}/{}",
            stage_select_api::build::RETENTION,
            kept.generation,
            kept.kept_name
        ));
        match change {
            "changed" => std::fs::write(&file, b"another").unwrap(),
            _ => std::fs::remove_file(&file).unwrap(),
        }

        let approved = env
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS);

        assert!(
            matches!(&approved, Err(Error::Conflict(why)) if why.contains("changed since you reviewed")),
            "{change}: {approved:?}"
        );
        assert!(env.library().join("Pong (USA).zip").is_file(), "{change}");
    }
}

#[test]
fn a_deletion_of_the_folder_ended_before_its_build_started_lets_you_plan_again() {
    for end in ["cancelled", "voided"] {
        let env = Env::new();
        env.build_games(&["Pong (USA)"]);
        let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
        let job = env
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        match end {
            "cancelled" => {
                assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
                env.store.cancel_job(job.id).unwrap();
                env.store.run_build_job(job.id, None).unwrap();
            }
            _ => {
                let other = write_dat_from(
                    &env.tmp.path().join("dats"),
                    "alpha (Redump).dat",
                    "1",
                    "Redump",
                    &games(),
                );
                env.store.import_dat(&other, None).unwrap();
                let changed = env
                    .store
                    .change_source_set_dat(SET, "Redump/Test - System", "Operator")
                    .unwrap();
                assert_eq!(changed.voided.len(), 1, "{end}");
            }
        }
        assert_ne!(env.store.job(job.id).unwrap().state, JobState::Succeeded);

        let outcome = env.store.plan(plan.id).unwrap().folder_deleted.unwrap();
        assert!(
            outcome.finished_at.is_some() && !outcome.removed,
            "{end}: {outcome:?}"
        );
        assert!(env.library().join("Pong (USA).zip").is_file(), "{end}");
        let again = env.store.plan_folder_deletion(env.folder.id).unwrap();
        env.store
            .approve_plan(again.id, &again.digest, "Operator", WORKERS)
            .unwrap_or_else(|e| panic!("{end}: {e:?}"));
    }
}

#[test]
fn a_plan_that_drops_a_placed_game_whose_only_copy_is_gone_says_so_and_keeps_its_placement() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    env.take_as_placed("Pong (USA)");
    std::fs::remove_file(env.library().join("Pong (USA).zip")).unwrap();
    env.check();
    let sha256 = env.audit(AuditEvidence::Full).dat_revision.sha256;

    let plan = env
        .store
        .plan_build(env.folder.id, select(&env, "Combat (USA)", &sha256))
        .unwrap();

    let pong: Vec<_> = plan
        .content
        .removals
        .iter()
        .filter(|r| r.target == "Pong (USA).zip")
        .collect();
    assert_eq!(pong.len(), 1, "{:#?}", plan.content.removals);
    let reason = &pong[0].reason;
    for said in [
        "Pong (USA).zip is gone",
        "the only copy of Pong (USA) Stage Select knew of",
        "its placement is kept",
    ] {
        assert!(reason.contains(said), "{said}: {reason}");
    }
    assert!(!reason.contains("stays"), "{reason}");
    assert!(
        plan.content.returns.is_empty(),
        "{:?}",
        plan.content.returns
    );
    env.run_plan(&plan);
    assert_eq!(
        placed(&env),
        [("Pong (USA).zip".to_owned(), "Pong (USA)".to_owned())]
    );
}

/// The size of `game`'s file in the folder.
fn size_of(env: &Env, game: &str) -> u64 {
    std::fs::metadata(env.library().join(format!("{game}.zip")))
        .unwrap()
        .len()
}

#[test]
fn deleting_the_folder_or_games_removed_to_delete_reads_each_file_once() {
    for deletes_folder in [false, true] {
        let env = Env::new();
        env.build_games(&["Pong (USA)", "Combat (USA)", "Yars (USA)"]);
        let read_once = if deletes_folder {
            // Combat is kept by a later build: its kept file, already set aside, is deleted with nothing read.
            let once = size_of(&env, "Pong (USA)") + size_of(&env, "Yars (USA)");
            env.build_games(&["Pong (USA)", "Yars (USA)"]);
            once
        } else {
            size_of(&env, "Pong (USA)") + size_of(&env, "Combat (USA)")
        };
        env.store.meter_outside_jobs(Some(-405));
        let hashed = stage_select_store::payload_read();
        let plan = if deletes_folder {
            env.store.plan_folder_deletion(env.folder.id).unwrap()
        } else {
            env.remove(&["Pong (USA)", "Combat (USA)"], RemoveAction::Delete)
        };
        assert!(
            plan.content
                .removals
                .iter()
                .all(|r| r.keep.is_some() && r.reason.ends_with(", then deleted")),
            "{deletes_folder}: {:#?}",
            plan.content.removals
        );
        let job = env
            .store
            .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
        let ended = env.store.run_build_job(job.id, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");

        assert!(env.store.kept_files(env.folder.id).unwrap().is_empty());
        assert_eq!(!env.library().exists(), deletes_folder);
        let build = env.store.meter().so_far(job.id).unwrap().counted;
        assert_eq!(build.read, read_once, "{deletes_folder}: {build:?}");
        let outside = env.store.meter().so_far(-405).unwrap().counted;
        assert_eq!(outside.read, 0, "{deletes_folder}: {outside:?}");
        assert_eq!(
            stage_select_store::payload_read() - hashed,
            read_once,
            "{deletes_folder}: bytes hashed to plan, set aside and delete"
        );
    }
}

/// Changes the change time of the kept file of `game` in the folder at `library`, and nothing else of it.
fn touch_kept(library: &std::path::Path, game: &str) {
    let retained = library.join(stage_select_api::build::RETENTION);
    let path = std::fs::read_dir(&retained)
        .unwrap()
        .map(|g| g.unwrap().path())
        .filter(|g| {
            g.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .parse::<u64>()
                .is_ok()
        })
        .flat_map(|g| std::fs::read_dir(g).unwrap().map(|f| f.unwrap().path()))
        .find(|f| f.file_name().unwrap().to_str().unwrap().starts_with(game))
        .unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions();
    let mut other = mode.clone();
    other.set_readonly(!mode.readonly());
    std::fs::set_permissions(&path, other).unwrap();
    std::fs::set_permissions(&path, mode).unwrap();
}

/// Hooks `env`'s store to run `then` at `fault`, once.
fn at_fault(env: &Env, fault: Fault, then: impl Fn() + Send + Sync + 'static) {
    let once = std::sync::Once::new();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == fault {
                once.call_once(&then);
            }
        })));
}

#[test]
fn a_file_set_aside_to_delete_that_changed_since_it_was_set_aside_stays_kept() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)"]);
    let plan = env.remove(&["Pong (USA)", "Combat (USA)"], RemoveAction::Delete);
    let library = env.library();
    at_fault(&env, Fault::RemovedKept, move || {
        touch_kept(&library, "Pong (USA)")
    });
    env.run_plan(&plan);
    env.store.hook_faults(None);

    let kept = env.store.kept_files(env.folder.id).unwrap();
    let names: Vec<&str> = kept.iter().map(|k| k.name.as_str()).collect();
    assert_eq!(names, ["Pong (USA).zip"], "only what changed stays kept");
}

#[test]
fn deleting_the_folder_leaves_kept_a_file_that_changed_since_it_was_reviewed_or_set_aside() {
    let env = Env::new();
    env.build_games(&["Pong (USA)", "Combat (USA)", "Yars (USA)"]);
    // Combat and Yars are kept files you review with the plan.
    env.build_games(&["Pong (USA)"]);
    let plan = env.store.plan_folder_deletion(env.folder.id).unwrap();
    let job = env
        .store
        .approve_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let library = env.library();
    // Once the build has set Pong aside, and checked that the kept files are as you reviewed them.
    at_fault(&env, Fault::FolderDeleting, move || {
        touch_kept(&library, "Combat (USA)");
        touch_kept(&library, "Pong (USA)");
    });
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    let ended = env.store.run_build_job(job.id, None).unwrap();
    env.store.hook_faults(None);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");

    let kept = env.store.kept_files(env.folder.id).unwrap();
    let mut names: Vec<&str> = kept.iter().map(|k| k.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        ["Combat (USA).zip", "Pong (USA).zip"],
        "Yars, unchanged since you reviewed it, is deleted"
    );
    assert!(
        env.library().exists(),
        "the folder stays while it keeps files"
    );
}

#[test]
fn a_later_plan_sets_aside_a_game_removed_to_delete_and_says_it_only_keeps_it() {
    let env = Env::new();
    let selection = env.build_games(&["Pong (USA)", "Combat (USA)"]);
    // Removed to delete, but its build never ran: the file is still in the folder.
    let removal = env.remove(&["Pong (USA)"], RemoveAction::Delete);
    let job = env
        .store
        .approve_plan(removal.id, &removal.digest, "Operator", WORKERS)
        .unwrap();
    env.store.cancel_job(job.id).unwrap();
    if !env.store.job(job.id).unwrap().state.is_final() {
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
        let ended = env.store.run_build_job(job.id, None).unwrap();
        assert_ne!(ended.state, JobState::Succeeded, "{ended:?}");
    }
    assert!(env.library().join("Pong (USA).zip").is_file());

    let plan = env.store.plan_build(env.folder.id, selection).unwrap();

    let pong = plan
        .content
        .removals
        .iter()
        .find(|r| r.target == "Pong (USA).zip")
        .unwrap();
    assert!(pong.keep.is_some(), "{pong:?}");
    assert!(!pong.reason.contains("deleted"), "{pong:?}");
    env.run_plan(&plan);
    let kept = env.store.kept_files(env.folder.id).unwrap();
    assert_eq!(kept.len(), 1, "set aside, not deleted: {kept:?}");
    assert_eq!(kept[0].name, "Pong (USA).zip");
}

#[test]
fn a_repair_copying_a_placed_file_aside_across_filesystems_reads_it_once_and_its_copy_once() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    let size = std::fs::metadata(env.library().join("Combat (USA).zip"))
        .unwrap()
        .len();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);

    // Copied through this process, as on every platform but Linux, where the kernel may copy it unseen.
    stage_select_store::pretend_kernel_copy(Some(stage_select_store::PretendKernel::Refusing));
    let hashed = stage_select_store::payload_read();
    env.repair(&plan);
    let read = stage_select_store::payload_read() - hashed;
    stage_select_store::pretend_kernel_copy(None);

    assert!(!env.library().join("Combat (USA).zip").exists());
    assert_eq!(env.store.source_kept_files(SET).unwrap().len(), 1);
    // Read once as it is copied, and its copy read back once: nothing read again to delete it.
    assert_eq!(read, 2 * size);
}

#[test]
fn a_placed_file_the_kernel_copied_wrong_stays_placed() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    let original = env.library().join("Combat (USA).zip");
    let bytes = std::fs::read(&original).unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);

    // Copied in the kernel, wrong, as by the block cloning of OpenZFS 2.2.0 and 2.2.1: its copy then reads back
    // as what the kernel wrote, not as the original.
    stage_select_store::pretend_kernel_copy(Some(stage_select_store::PretendKernel::Altering));
    env.repair(&plan);
    stage_select_store::pretend_kernel_copy(None);

    assert_eq!(
        std::fs::read(&original).unwrap(),
        bytes,
        "the original stays where it was placed"
    );
    assert_eq!(env.store.placed_files(SET).unwrap().len(), 1);
    assert!(
        Env::files_under(&env.library().join(".stage-select/retained/.deleting")).is_empty(),
        "nothing is left to be deleted"
    );
}

#[test]
fn a_repair_copying_a_placed_file_aside_in_the_kernel_reads_it_once_and_its_copy_once() {
    let env = Env::new();
    env.store.copy_across_filesystems(true);
    env.place("Combat (USA)", &[("junk.bin", b"junk")]);
    let size = std::fs::metadata(env.library().join("Combat (USA).zip"))
        .unwrap()
        .len();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);

    stage_select_store::pretend_kernel_copy(Some(stage_select_store::PretendKernel::Faithful));
    let hashed = stage_select_store::payload_read();
    env.repair(&plan);
    let read = stage_select_store::payload_read() - hashed;
    stage_select_store::pretend_kernel_copy(None);

    assert!(!env.library().join("Combat (USA).zip").exists());
    assert_eq!(env.store.source_kept_files(SET).unwrap().len(), 1);
    // The kernel's copy counts as a read of the original, which this process never sees: the original is then read
    // once to hash it, and its copy read back once. Nothing is read again to delete it.
    assert_eq!(read, 3 * size);
}

#[test]
fn a_placed_game_both_misnamed_and_repacked_is_put_in_place_and_its_original_kept_aside() {
    let env = Env::new();
    // Pong's placed ZIP has neither its name nor its ROM's: one item renames and repacks it where it is placed.
    write_torrentzip(&env.library().join("pong.zip"), &[("pong.a26", b"pong")]);
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.audit(AuditEvidence::Full);

    env.repair(&env.plan(&[]));

    assert!(
        !env.library().join("pong.zip").exists(),
        "the original is set aside once the new file verifies"
    );
    assert!(env.library().join("Pong (USA).zip").exists());
    let kept = env.store.source_kept_files(SET).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let placed = env.store.placed_files(SET).unwrap();
    assert_eq!(
        placed.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(),
        ["Pong (USA).zip"]
    );
    assert!(
        env.plan(&[]).content.items.is_empty(),
        "nothing more to repair"
    );
}

#[test]
fn with_delete_originals_on_a_placed_games_repacked_original_is_kept_aside_once_its_new_file_verifies()
 {
    let env = Env::new();
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.delete_originals = true;
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    // Pong's placed ZIP has neither its name nor its ROM's: a repack rewrites it beside it, where it is placed.
    write_torrentzip(&env.library().join("pong.zip"), &[("pong.a26", b"pong")]);
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    // A placed game is never converted, so nothing of it is deleted: its original is kept aside, as with the
    // setting off.
    assert!(
        !(plan.content.steps.iter()).any(|s| matches!(s.step, RepairStep::Delete { .. })),
        "{:#?}",
        (plan.content.steps.iter())
            .map(|s| s.step.describe())
            .collect::<Vec<_>>()
    );

    let done = env.repair(&plan);

    assert_eq!(
        Env::files_under(&env.library())
            .into_iter()
            .filter(|f| f != ".stage-select/marker")
            .collect::<Vec<_>>(),
        ["Pong (USA).zip"],
        "the original is set aside once the new file verifies: {:#?}",
        done.outcomes
    );
    let kept = env.store.source_kept_files(SET).unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, placed_path(env.folder.id, "pong.zip"));
    assert!(
        env.plan(&[]).content.items.is_empty(),
        "nothing more to repair"
    );
}

#[test]
fn a_placed_games_new_file_changed_once_it_is_in_place_leaves_its_original_where_it_is() {
    let env = Env::new();
    write_torrentzip(&env.library().join("pong.zip"), &[("pong.a26", b"pong")]);
    env.store
        .record_placement(SET, "Pong (USA)", env.folder.id, &["pong.zip"])
        .unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan(&[]);
    let publish = (plan.content.steps.iter())
        .position(|s| matches!(s.step, RepairStep::Publish { .. }))
        .unwrap() as u32;
    // Once it is put in place, the new file is written over, as long and with its modification time set back.
    let new = env.library().join("Pong (USA).zip");
    let spoiled = new.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == Fault::RepairStepDone(publish) {
                let mtime = std::fs::metadata(&spoiled).unwrap().modified().unwrap();
                let mut bytes = std::fs::read(&spoiled).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 1;
                let mut file = std::fs::File::options().write(true).open(&spoiled).unwrap();
                std::io::Write::write_all(&mut file, &bytes).unwrap();
                file.set_modified(mtime).unwrap();
            }
        })));

    let done = env.repair(&plan);
    env.store.hook_faults(None);

    assert!(
        env.library().join("pong.zip").is_file(),
        "the original stays where it was placed"
    );
    assert!(env.store.source_kept_files(SET).unwrap().is_empty());
    let pong = (done.outcomes.iter())
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    let target = placed_path(env.folder.id, "Pong (USA).zip");
    let why = pong.error.as_deref().unwrap_or_default();
    // As long and as old as it was, it is the file written by its stamp, but its change time shows the descriptor
    // that wrote it no longer proves it: read again, it no longer reads as it was written.
    assert!(
        why.contains(&format!(
            "its converted file did not verify: {target} no longer reads as it was written"
        )),
        "it is refused because the new file changed, not because it could not be read: {pong:?}"
    );
}
