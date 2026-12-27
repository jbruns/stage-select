//! Repairing Source Sets: plans proposed from the latest Audit and assessed ingest items, the choices you make before
//! approving one, and what an approved repair does, from synthetic DATs, Source Sets and files.

use stage_select_api::roots::{RootKind, RootSpec};
use std::path::{Path, PathBuf};

use crate::common::*;
use crate::sevenz_fixtures;
use stage_select_api::build::PlanKeptDeletion;
use stage_select_api::ingest::Need;
use stage_select_api::repair::{
    Fill, LackedRom, LeftIncomplete, PlanRepair, RepairChoice, RepairKind, RepairOutcome,
    RepairPlan, RepairStep,
};
use stage_select_api::storage::{StorageFormat, SystemStorage};
use stage_select_api::{AuditEvidence, Finding, GameStatus, ImportOutcome, JobKind, JobState};
use stage_select_engine::build::is_torrentzip;
use stage_select_store::{Error, Fault, Store, Workers};

mod kept_jobs;
mod restore;

const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

fn alpha_games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
        ("Yars (USA)", vec![rom("Yars (USA).a26", b"yars")]),
        (
            "Adventure (USA)",
            vec![
                rom("Adventure (USA).a26", b"adventure"),
                rom("Adventure (USA).txt", b"manual"),
            ],
        ),
    ]
}

/// A store with the Source Set Alpha in the read-only Root `sets`, which lists it among its `writable_paths`, and
/// Gamma, with the same DAT, in the read-only Root `ro`, which does not. `in` is an Ingest Folder that settles at once.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    fn new() -> Env {
        Env::with("No-Intro", &alpha_games())
    }

    /// Alpha and Gamma bound to the DAT of `games` from `provider`.
    fn with(provider: &str, games: &[(&str, Vec<RomSpec>)]) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["roots/sets/Alpha", "roots/ro/Gamma", "in", "dats"] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("roots/sets")),
                RootSpec::new("ro", tmp.path().join("roots/ro")),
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
        let dat = write_dat_from(&tmp.path().join("dats"), "alpha.dat", "1", provider, games);
        store.import_dat(&dat, None).unwrap();
        let system = format!("{provider}/Test - System");
        store.add_source_set("sets", "Alpha", &system).unwrap();
        crate::let_change(&store, "Alpha");
        store.add_source_set("ro", "Gamma", &system).unwrap();
        let env = Env { tmp, store };
        env.store.register_ingest_folder("in").unwrap();
        env
    }

    fn set(&self) -> PathBuf {
        self.tmp.path().join("roots/sets/Alpha")
    }

    fn put(&self, rel: &str, bytes: &[u8]) {
        write_file(&self.set().join(rel), bytes);
    }

    fn audit(&self, evidence: AuditEvidence) {
        self.store
            .audit_source_set("Alpha", None, evidence)
            .unwrap();
    }

    /// Puts `name` in the Ingest Folder and scans it twice, so it settles and is assessed.
    fn ingest(&self, name: &str, write: impl FnOnce(&Path)) {
        write(&self.tmp.path().join("in").join(name));
        for _ in 0..2 {
            let job = self.store.enqueue_ingest_scan("in", "Operator").unwrap();
            self.store.claim_job().unwrap().unwrap();
            let ended = self.store.run_ingest_scan_job(job.id).unwrap();
            assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        }
    }

    fn plan(&self) -> RepairPlan {
        self.plan_with(&[])
    }

    fn plan_with(&self, choices: &[(&str, RepairChoice)]) -> RepairPlan {
        let request = PlanRepair {
            choices: choices
                .iter()
                .map(|(key, choice)| (key.to_string(), *choice))
                .collect(),
            additions: Default::default(),
        };
        self.store.plan_repair("Alpha", &request).unwrap()
    }

    /// Approves `plan`, runs the Repair Job that queues, and queues the Audit it owes.
    fn approve(&self, plan: &RepairPlan) -> RepairPlan {
        let approved = self
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        assert!(approved.finished_at.is_none(), "approval only queues it");
        let ended = self.run_repair_job(&approved);
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
        self.store.fulfil_repair_audits().unwrap();
        let done = self.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{done:?}");
        assert!(done.outcomes.iter().all(|o| o.done), "{:#?}", done.outcomes);
        done
    }

    /// Claims and runs the Repair Job queued for `plan`.
    fn run_repair_job(&self, plan: &RepairPlan) -> stage_select_api::Job {
        let job = plan.job.expect("an approved repair has a job");
        let claimed = self.store.claim_job().unwrap().unwrap();
        assert_eq!(claimed.id, job);
        self.store.run_repair_job(job, None).unwrap()
    }

    /// Runs the incremental Audit a repair queued.
    fn run_queued_audit(&self, plan: &RepairPlan) {
        let job = plan.audit_job.expect("a repair queues an audit");
        let claimed = self.store.claim_job().unwrap().unwrap();
        assert_eq!(claimed.id, job);
        let ended = self.store.run_audit_job(job, None).unwrap();
        assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    }

    fn latest_report(&self) -> stage_select_api::Report {
        let latest = &self.store.history("Alpha").unwrap()[0];
        self.store.report(latest.id).unwrap()
    }

    /// Every file under `dir`, as paths relative to it.
    fn files(dir: &Path) -> Vec<String> {
        let mut found: Vec<String> = walkdir::WalkDir::new(dir)
            .min_depth(1)
            .into_iter()
            .map(|e| e.unwrap())
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        found.sort();
        found
    }

    fn listing(&self) -> Vec<String> {
        Env::files(&self.set())
    }

    fn ingest_listing(&self) -> Vec<String> {
        Env::files(&self.tmp.path().join("in"))
            .into_iter()
            .filter(|p| p != ".stage-select/marker")
            .collect()
    }
}

fn item<'a>(plan: &'a RepairPlan, key: &str) -> &'a stage_select_api::repair::RepairItem {
    plan.content
        .items
        .iter()
        .find(|i| i.key == key)
        .unwrap_or_else(|| panic!("no item {key} in {:#?}", plan.content.items))
}

#[test]
fn a_source_set_its_root_does_not_let_you_write_to_is_refused() {
    let env = Env::new();
    write_file(
        &env.tmp.path().join("roots/ro/Gamma/Pong (Anthology).a26"),
        b"pong",
    );
    env.store
        .audit_source_set("Gamma", None, AuditEvidence::Full)
        .unwrap();

    let refused = env.store.plan_repair("Gamma", &PlanRepair::default());

    match refused {
        Err(Error::Refused(why)) => assert!(
            why.contains("Stage Select may change this source set"),
            "{why}"
        ),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_misnamed_game_is_renamed_as_torrentzip_and_the_first_repair_writes_the_marker() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let before = env.listing();

    let plan = env.plan();

    let pong = item(&plan, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Rename);
    assert_eq!(pong.default, RepairChoice::Apply);
    assert!(plan.content.creates_marker);
    assert_eq!(env.listing(), before, "planning changes nothing");

    let done = env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Pong (Anthology).a26.kept",
            "Pong (USA).zip"
        ]
    );
    assert!(is_torrentzip(&env.set().join("Pong (USA).zip")));
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "Pong (Anthology).a26");

    env.run_queued_audit(&done);
    let report = env.latest_report();
    assert_eq!(report.evidence, AuditEvidence::Incremental);
    assert_eq!(report.entries.len(), 1, "own entries are not audited");
    assert_eq!(report.entries[0].path, "Pong (USA).zip");
    assert_eq!(report.entries[0].finding, Finding::Matched);
    let pong = report.games.iter().find(|g| g.name == "Pong (USA)");
    assert_eq!(pong.unwrap().status, GameStatus::Complete);
    assert!(
        env.plan().content.items.is_empty(),
        "nothing more to repair"
    );
}

#[test]
fn a_game_not_stored_as_torrentzip_is_repacked_and_its_original_kept() {
    let env = Env::new();
    write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.put("Yars (USA).a26", b"yars");
    write_zip(
        &env.set().join("Adventure (USA).zip"),
        &[
            ("Adventure (USA).a26", b"adventure"),
            ("Adventure (USA).txt", b"manual"),
            ("cover.jpg", b"extra"),
        ],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    for (game, kind) in [
        ("Combat (USA)", RepairKind::Repack),
        ("Yars (USA)", RepairKind::Convert),
        ("Adventure (USA)", RepairKind::Repack),
    ] {
        let found = item(&plan, &format!("game:{game}"));
        assert_eq!(found.kind, kind, "{game}");
        assert_eq!(found.default, RepairChoice::Apply, "{game}");
    }
    let done = env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Adventure (USA).zip.kept",
            ".stage-select/retained/1/Combat (USA).zip.kept",
            ".stage-select/retained/1/Yars (USA).a26.kept",
            "Adventure (USA).zip",
            "Combat (USA).zip",
            "Yars (USA).zip",
        ]
    );
    for game in ["Combat (USA)", "Yars (USA)", "Adventure (USA)"] {
        assert!(is_torrentzip(&env.set().join(format!("{game}.zip"))));
    }
    env.run_queued_audit(&done);
    let report = env.latest_report();
    assert!(
        report.entries.iter().all(|e| e.finding == Finding::Matched),
        "{:#?}",
        report.entries
    );
    assert_eq!(
        report.entries.len(),
        4,
        "the extra member is only in the kept original"
    );
}

#[test]
fn a_game_is_repaired_without_an_optional_rom_no_file_holds() {
    let env = Env::new();
    audit_manual_without_its_optional_rom(&env);

    let plan = env.plan();

    assert_eq!(
        item(&plan, "game:Manual (USA)").kind,
        RepairKind::Rename,
        "{:?}",
        plan.content.notes
    );
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.game.as_deref() != Some("Extras (USA)")),
        "{:#?}",
        plan.content.items
    );
    env.approve(&plan);
    assert!(
        env.listing().contains(&"Manual (USA).zip".to_owned()),
        "{:?}",
        env.listing()
    );
}

#[test]
fn a_game_listing_more_than_one_rom_stays_torrentzip_though_only_one_is_written() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::Loose, false);
    audit_manual_without_its_optional_rom(&env);

    let plan = env.plan();

    env.approve(&plan);
    let listing = env.listing();
    assert!(
        listing.contains(&"Manual (USA).zip".to_owned())
            && !listing.contains(&"Manual (USA).a26".to_owned()),
        "{listing:?}"
    );
    assert!(is_torrentzip(&env.set().join("Manual (USA).zip")));
}

/// Imports a DAT in which Manual lists a ROM and an optional one no file holds, and Extras lists only an optional ROM,
/// which no file holds, then audits the Source Set holding Manual's needed ROM.
fn audit_manual_without_its_optional_rom(env: &Env) {
    let revision = import_manual_with_an_optional_rom(env);
    env.put("manual.bin", b"manual game");
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
}

/// Imports a DAT in which Manual lists a ROM and an optional one, and Extras lists only an optional ROM; returns its
/// SHA-256.
fn import_manual_with_an_optional_rom(env: &Env) -> String {
    let mut games = alpha_games();
    games.extend([
        (
            "Manual (USA)",
            vec![
                rom("Manual (USA).a26", b"manual game"),
                rom("Manual (USA).txt", b"manual text"),
            ],
        ),
        ("Extras (USA)", vec![rom("Extras (USA).bin", b"extras")]),
    ]);
    let dat = write_dat_from(
        &env.tmp.path().join("dats"),
        "alpha-2.dat",
        "2",
        "No-Intro",
        &games,
    );
    let mut xml = std::fs::read_to_string(&dat).unwrap();
    for optional in ["Manual (USA).txt", "Extras (USA).bin"] {
        xml = xml.replace(
            &format!(r#"<rom name="{optional}""#),
            &format!(r#"<rom optional="yes" name="{optional}""#),
        );
    }
    std::fs::write(&dat, xml).unwrap();
    env.store.import_dat(&dat, None).unwrap().0.sha256
}

/// Imports a DAT in which Adventure's manual is a nodump ROM, and audits Alpha holding Adventure in a ZIP that isn't
/// TorrentZip, with a member under the manual's name, which no file can match.
fn audit_adventure_with_a_member_under_a_nodump_roms_name(env: &Env) {
    let revision = import_adventure_with_a_nodump_manual(env);
    write_zip(
        &env.set().join("Adventure (USA).zip"),
        &[
            ("Adventure (USA).a26", b"adventure"),
            ("Adventure (USA).txt", b"manual"),
        ],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
}

/// Imports a DAT in which Adventure's manual is a nodump ROM; returns its SHA-256.
fn import_adventure_with_a_nodump_manual(env: &Env) -> String {
    let games: Vec<(&str, Option<&str>, Vec<RomSpec>)> = alpha_games()
        .into_iter()
        .map(|(game, roms)| (game, None, roms))
        .collect();
    import_with_nodumps(env, &games, &[("Adventure (USA)", "Adventure (USA).txt")])
}

#[test]
fn an_ingest_item_holding_the_optional_rom_a_complete_game_lacks_fills_it() {
    let env = Env::new();
    audit_manual_without_its_optional_rom(&env);
    let manual = env
        .latest_report()
        .games
        .into_iter()
        .find(|g| g.name == "Manual (USA)");
    assert_eq!(manual.unwrap().status, GameStatus::Complete);
    env.ingest("manual.zip", |p| {
        write_zip(
            p,
            &[
                ("Manual (USA).a26", b"manual game"),
                ("Manual (USA).txt", b"manual text"),
            ],
        )
    });

    let items = env.store.ingest_items("in").unwrap();
    let alpha = items[0]
        .assessment
        .matches
        .iter()
        .find(|m| m.source_set == "Alpha");
    assert_eq!(
        alpha.map(|m| m.need),
        Some(Need::Missing),
        "{:#?}",
        items[0]
    );
    let plan = env.plan();
    assert_eq!(
        item(&plan, "game:Manual (USA)").kind,
        RepairKind::Replace,
        "{:?}",
        plan.content.notes
    );
    env.approve(&plan);

    env.audit(AuditEvidence::Full);
    let manual = env
        .latest_report()
        .games
        .into_iter()
        .find(|g| g.name == "Manual (USA)");
    let manual = manual.unwrap();
    assert_eq!(manual.status, GameStatus::Complete);
    assert!(manual.missing_roms.is_empty(), "{manual:?}");
}

#[test]
fn a_missing_game_is_filled_from_an_ingest_item_without_its_optional_rom() {
    let env = Env::new();
    let revision = import_manual_with_an_optional_rom(&env);
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    env.ingest("manual.zip", |p| {
        write_zip(p, &[("Manual (USA).a26", b"manual game")])
    });

    let plan = env.plan();
    assert_eq!(
        item(&plan, "game:Manual (USA)").kind,
        RepairKind::Fill,
        "{:?}",
        plan.content.notes
    );
    env.approve(&plan);

    env.audit(AuditEvidence::Full);
    let manual = env
        .latest_report()
        .games
        .into_iter()
        .find(|g| g.name == "Manual (USA)");
    let manual = manual.unwrap();
    assert_eq!(manual.status, GameStatus::Complete);
    assert_eq!(manual.missing_roms, ["Manual (USA).txt"]);
}

#[test]
fn an_ingest_item_without_the_optional_rom_a_file_holds_never_replaces_that_file() {
    let env = Env::new();
    let revision = import_manual_with_an_optional_rom(&env);
    write_zip(
        &env.set().join("Manual (USA).zip"),
        &[("Manual (USA).txt", b"manual text")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    env.ingest("manual.zip", |p| {
        write_zip(p, &[("Manual (USA).a26", b"manual game")])
    });

    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.game.as_deref() != Some("Manual (USA)")),
        "{:#?}",
        plan.content.items
    );
    assert!(
        plan.content.notes.contains(
            &"Manual (USA) is left as it is: manual.zip in ingest folder in holds every ROM the game needs, but \
              not Manual (USA).txt, which your source set holds and a repair would set aside; add it to \
              manual.zip to repair the game"
                .to_owned()
        ),
        "{:?}",
        plan.content.notes
    );

    // An item that also holds the optional ROM fills it, beside the one that doesn't.
    env.ingest("manual both.zip", |p| {
        write_zip(
            p,
            &[
                ("Manual (USA).a26", b"manual game"),
                ("Manual (USA).txt", b"manual text"),
            ],
        )
    });
    let plan = env.plan();
    let manual = item(&plan, "game:Manual (USA)");
    assert_eq!(manual.kind, RepairKind::Replace);
    assert!(
        manual.summary.contains("from manual both.zip"),
        "{}",
        manual.summary
    );
    assert!(
        plan.content
            .notes
            .iter()
            .all(|n| !n.starts_with("Manual (USA)")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn an_optional_rom_only_another_ingest_item_holds_never_holds_back_a_fill() {
    let env = Env::new();
    let revision = import_manual_with_an_optional_rom(&env);
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    env.ingest("manual.zip", |p| {
        write_zip(p, &[("Manual (USA).a26", b"manual game")])
    });
    env.ingest("manual text.zip", |p| {
        write_zip(p, &[("Manual (USA).txt", b"manual text")])
    });

    let plan = env.plan();

    assert_eq!(
        item(&plan, "game:Manual (USA)").kind,
        RepairKind::Fill,
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_missing_game_is_filled_from_the_ingest_item_that_also_holds_its_optional_rom() {
    let env = Env::new();
    let revision = import_manual_with_an_optional_rom(&env);
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    env.ingest("manual.zip", |p| {
        write_zip(p, &[("Manual (USA).a26", b"manual game")])
    });
    env.ingest("manual both.zip", |p| {
        write_zip(
            p,
            &[
                ("Manual (USA).a26", b"manual game"),
                ("Manual (USA).txt", b"manual text"),
            ],
        )
    });

    let plan = env.plan();

    let manual = item(&plan, "game:Manual (USA)");
    assert_eq!(manual.kind, RepairKind::Fill);
    assert!(
        manual.summary.contains("from manual both.zip"),
        "{}",
        manual.summary
    );
}

#[test]
fn a_missing_game_with_a_nodump_rom_is_filled_from_an_ingest_item() {
    let env = Env::new();
    let revision = import_adventure_with_a_nodump_manual(&env);
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    env.ingest("adventure.zip", |p| {
        write_zip(p, &[("Adventure (USA).a26", b"adventure")])
    });

    let plan = env.plan();
    assert_eq!(
        item(&plan, "game:Adventure (USA)").kind,
        RepairKind::Fill,
        "{:?}",
        plan.content.notes
    );
    env.approve(&plan);

    assert!(is_torrentzip(&env.set().join("Adventure (USA).zip")));
    env.audit(AuditEvidence::Full);
    let adventure = env
        .latest_report()
        .games
        .into_iter()
        .find(|g| g.name == "Adventure (USA)");
    let adventure = adventure.unwrap();
    assert_eq!(adventure.status, GameStatus::Complete);
    assert_eq!(adventure.not_dumped, ["Adventure (USA).txt"]);
}

#[test]
fn a_repair_keeps_a_file_under_a_nodump_roms_name_by_default() {
    let env = Env::new();
    audit_adventure_with_a_member_under_a_nodump_roms_name(&env);
    let report = env.latest_report();
    let manual = report
        .entries
        .iter()
        .find(|e| e.member.as_deref() == Some("Adventure (USA).txt"))
        .unwrap();
    assert_eq!(manual.finding, Finding::Mismatched);
    assert_eq!(manual.reason.as_deref(), Some("no good dump known"));
    let adventure = report
        .games
        .iter()
        .find(|g| g.name == "Adventure (USA)")
        .unwrap();
    assert_eq!(adventure.status, GameStatus::Complete);
    assert_eq!(adventure.not_dumped, ["Adventure (USA).txt"]);

    let plan = env.plan();

    let repack = item(&plan, "game:Adventure (USA)");
    assert_eq!(repack.default, RepairChoice::Leave, "{repack:#?}");
    assert_eq!(repack.chosen, RepairChoice::Leave);
    assert!(repack.choices.contains(&RepairChoice::Apply), "{repack:#?}");
    assert!(
        repack
            .note
            .as_deref()
            .is_some_and(|n| n.contains("Adventure (USA).txt")),
        "{repack:#?}"
    );
    let zip = env.set().join("Adventure (USA).zip");
    let before = std::fs::read(&zip).unwrap();
    env.approve(&plan);
    assert_eq!(std::fs::read(&zip).unwrap(), before, "{:?}", env.listing());
}

#[test]
fn you_can_choose_to_repair_a_game_whose_file_holds_a_file_under_a_nodump_roms_name() {
    let env = Env::new();
    audit_adventure_with_a_member_under_a_nodump_roms_name(&env);

    let plan = env.plan_with(&[("game:Adventure (USA)", RepairChoice::Apply)]);

    assert_eq!(
        item(&plan, "game:Adventure (USA)").chosen,
        RepairChoice::Apply
    );
    env.approve(&plan);
    assert!(is_torrentzip(&env.set().join("Adventure (USA).zip")));
}

/// Imports a DAT of `games`, each with its parent if it is a clone, in which each ROM `nodumps` names, by its Game and
/// name, is a nodump ROM; returns its SHA-256.
fn import_with_nodumps(
    env: &Env,
    games: &[(&str, Option<&str>, Vec<RomSpec>)],
    nodumps: &[(&str, &str)],
) -> String {
    import_edited_with_nodumps(env, games, nodumps, |xml| xml)
}

/// [`import_with_nodumps`], with the DAT's text edited by `edit` first.
fn import_edited_with_nodumps(
    env: &Env,
    games: &[(&str, Option<&str>, Vec<RomSpec>)],
    nodumps: &[(&str, &str)],
    edit: impl Fn(String) -> String,
) -> String {
    let dat = write_dat_with_clones(&env.tmp.path().join("dats"), games);
    let xml = edit(std::fs::read_to_string(&dat).unwrap());
    let mut game = "";
    let xml: Vec<String> = xml
        .lines()
        .map(|line| {
            if let Some(name) = line.trim_start().strip_prefix(r#"<game name=""#) {
                game = name.split('"').next().unwrap();
            }
            match nodumps
                .iter()
                .find(|(g, r)| *g == game && line.contains(&format!(r#"<rom name="{r}""#)))
            {
                Some((_, r)) => format!(r#"    <rom name="{r}" size="8" status="nodump"/>"#),
                None => line.to_owned(),
            }
        })
        .collect();
    std::fs::write(&dat, xml.join("\n")).unwrap();
    env.store.import_dat(&dat, None).unwrap().0.sha256
}

/// Alpha lists `pal.u1`, and Beta lists its own `pal.u1` as a nodump ROM; returns the DAT's SHA-256.
fn import_alpha_and_beta_sharing_a_nodump_roms_name(env: &Env) -> String {
    import_with_nodumps(
        env,
        &[
            ("Alpha (USA)", None, vec![rom("pal.u1", b"pal-good")]),
            (
                "Beta (USA)",
                None,
                vec![rom("Beta (USA).a26", b"beta"), rom("pal.u1", b"pal-beta")],
            ),
        ],
        &[("Beta (USA)", "pal.u1")],
    )
}

/// Approves `plan`, and checks that the item for `game` was left by default, with a note, and that `file` is as it was.
fn assert_left_by_default(env: &Env, plan: &RepairPlan, game: &str, file: &str) {
    let left = item(plan, &format!("game:{game}"));
    assert_eq!(left.default, RepairChoice::Leave, "{left:#?}");
    assert_eq!(left.chosen, RepairChoice::Leave);
    assert!(left.choices.contains(&RepairChoice::Apply), "{left:#?}");
    assert!(
        left.note.as_deref().is_some_and(|n| n.contains("pal.u1")),
        "{left:#?}"
    );
    let path = env.set().join(file);
    let before = std::fs::read(&path).unwrap();
    env.approve(plan);
    assert_eq!(std::fs::read(&path).unwrap(), before, "{:?}", env.listing());
}

#[test]
fn a_repair_keeps_another_games_rom_under_a_nodump_roms_name_in_its_games_file_by_default() {
    let env = Env::new();
    let revision = import_alpha_and_beta_sharing_a_nodump_roms_name(&env);
    // Beta's ZIP isn't TorrentZip, and its `pal.u1` holds the bytes of Alpha's.
    write_zip(
        &env.set().join("Beta (USA).zip"),
        &[("Beta (USA).a26", b"beta"), ("pal.u1", b"pal-good")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    let report = env.latest_report();
    let pal = report
        .entries
        .iter()
        .find(|e| e.member.as_deref() == Some("pal.u1"))
        .unwrap();
    // Matched by name and payload with Alpha's ROM, which it Counts Towards nowhere, inside Beta's ZIP: it lists none
    // (ADR 0017's amendment of 2026-12-07), and planning reads its payload from the Audit's read of it.
    assert_eq!(pal.finding, Finding::Matched);
    assert!(pal.roms.is_empty(), "{pal:?}");

    let plan = env.plan();

    assert_eq!(item(&plan, "game:Beta (USA)").kind, RepairKind::Repack);
    assert_left_by_default(&env, &plan, "Beta (USA)", "Beta (USA).zip");
}

#[test]
pub(crate) fn a_repair_never_moves_a_file_under_a_nodump_roms_name_to_the_game_it_matches_by_default()
 {
    let env = Env::new();
    let revision = import_alpha_and_beta_sharing_a_nodump_roms_name(&env);
    // Beta's TorrentZip holds only its `pal.u1`, with the bytes of Alpha's: exactly Alpha, under Beta's name.
    write_torrentzip(
        &env.set().join("Beta (USA).zip"),
        &[("pal.u1", b"pal-good")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();

    let plan = env.plan();

    assert_eq!(item(&plan, "game:Alpha (USA)").kind, RepairKind::Rename);
    assert_left_by_default(&env, &plan, "Alpha (USA)", "Beta (USA).zip");
}

#[test]
fn a_repair_keeps_a_file_under_a_parents_nodump_roms_name_that_a_clone_listed_first_has_dumped() {
    let env = Env::new();
    let revision = import_with_nodumps(
        &env,
        &[
            (
                "Clone (USA)",
                Some("Parent (USA)"),
                vec![rom("pal.u1", b"pal-good")],
            ),
            (
                "Parent (USA)",
                None,
                vec![
                    rom("Parent (USA).a26", b"parent"),
                    rom("pal.u1", b"pal-parent"),
                ],
            ),
        ],
        &[("Parent (USA)", "pal.u1")],
    );
    write_zip(
        &env.set().join("Parent (USA).zip"),
        &[("Parent (USA).a26", b"parent"), ("pal.u1", b"8 bytes!")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();

    let plan = env.plan();

    assert_eq!(item(&plan, "game:Parent (USA)").kind, RepairKind::Repack);
    assert_left_by_default(&env, &plan, "Parent (USA)", "Parent (USA).zip");
}

#[test]
fn a_repair_keeps_a_file_in_an_ancestors_zip_under_a_nodump_roms_name_of_a_game_on_it() {
    let env = Env::new();
    // Board is on Base by `romof` alone, so Base's ZIP counts as Board's own. Rival, outside the family, lists a
    // dumped `pal.u1` first.
    let revision = import_edited_with_nodumps(
        &env,
        &[
            ("Rival (USA)", None, vec![rom("pal.u1", b"pal-good")]),
            ("Board (USA)", None, vec![rom("pal.u1", b"pal-board")]),
            ("Base (USA)", None, vec![rom("Base (USA).a26", b"base")]),
        ],
        &[("Board (USA)", "pal.u1")],
        |xml| xml.replace(r#""Board (USA)""#, r#""Board (USA)" romof="Base (USA)""#),
    );
    write_zip(
        &env.set().join("Base (USA).zip"),
        &[("Base (USA).a26", b"base"), ("pal.u1", b"8 bytes!")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();
    let report = env.latest_report();
    let pal = report
        .entries
        .iter()
        .find(|e| e.member.as_deref() == Some("pal.u1"))
        .unwrap();
    assert_eq!(pal.named_rom.as_ref().unwrap().game, "Board (USA)");

    let plan = env.plan();

    assert_eq!(item(&plan, "game:Base (USA)").kind, RepairKind::Repack);
    assert_left_by_default(&env, &plan, "Base (USA)", "Base (USA).zip");
}

#[test]
fn a_repair_keeps_a_file_in_a_parents_zip_under_a_nodump_roms_name_of_one_clone_though_another_has_it_dumped()
 {
    let env = Env::new();
    let revision = import_with_nodumps(
        &env,
        &[
            (
                "Dumped (USA)",
                Some("Parent (USA)"),
                vec![rom("pal.u1", b"pal-good")],
            ),
            (
                "Undumped (USA)",
                Some("Parent (USA)"),
                vec![rom("pal.u1", b"pal-undumped")],
            ),
            (
                "Parent (USA)",
                None,
                vec![rom("Parent (USA).a26", b"parent")],
            ),
        ],
        &[("Undumped (USA)", "pal.u1")],
    );
    write_zip(
        &env.set().join("Parent (USA).zip"),
        &[("Parent (USA).a26", b"parent"), ("pal.u1", b"8 bytes!")],
    );
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();

    let plan = env.plan();

    assert_eq!(item(&plan, "game:Parent (USA)").kind, RepairKind::Repack);
    assert_left_by_default(&env, &plan, "Parent (USA)", "Parent (USA).zip");
}

#[test]
fn a_loose_file_under_a_nodump_roms_name_in_its_games_folder_is_never_moved_or_kept_aside_by_default()
 {
    let env = Env::new();
    let revision = import_with_nodumps(
        &env,
        &[
            ("Alpha (USA)", None, vec![rom("pal.u1", b"pal-good")]),
            (
                "Beta (USA)",
                None,
                vec![
                    rom("Beta (USA).a26", b"beta"),
                    rom("Beta (USA).b", b"beta b"),
                    rom("pal.u1", b"pal-beta"),
                ],
            ),
        ],
        &[("Beta (USA)", "pal.u1")],
    );
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.systems.insert(
        "No-Intro/Test - System".into(),
        SystemStorage {
            format: Some(StorageFormat::LooseFolder),
            ..Default::default()
        },
    );
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    // Beta's folder is as it should be, and its `pal.u1` holds the bytes of Alpha's, which Alpha holds too.
    env.put("Beta (USA)/Beta (USA).a26", b"beta");
    env.put("Beta (USA)/Beta (USA).b", b"beta b");
    env.put("Beta (USA)/pal.u1", b"pal-good");
    let audit = || {
        env.store
            .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
            .unwrap()
    };
    audit();

    // Alpha lacks its own copy, and the only one is Beta's.
    let plan = env.plan();
    let alpha = item(&plan, "game:Alpha (USA)");
    assert_eq!(alpha.kind, RepairKind::Rename, "{alpha:#?}");
    assert_eq!(alpha.default, RepairChoice::Leave, "{alpha:#?}");
    assert!(
        alpha.note.as_deref().is_some_and(|n| n.contains("pal.u1")),
        "{alpha:#?}"
    );

    // With its own copy, Beta's is a file holding only a copy of a ROM Alpha's own file holds.
    env.put("Alpha (USA)/pal.u1", b"pal-good");
    audit();
    let plan = env.plan();
    let pal = item(&plan, "file:Beta (USA)/pal.u1");
    assert_eq!(pal.default, RepairChoice::Leave, "{pal:#?}");
    assert_eq!(pal.chosen, RepairChoice::Leave);
    assert!(pal.choices.contains(&RepairChoice::KeepAside), "{pal:#?}");
    assert!(
        pal.note.as_deref().is_some_and(|n| n.contains("pal.u1")),
        "{pal:#?}"
    );
    env.approve(&plan);
    assert!(
        env.set().join("Beta (USA)/pal.u1").exists(),
        "{:?}",
        env.listing()
    );
}

#[test]
fn a_duplicate_under_an_old_name_beside_a_complete_correctly_named_file_is_set_aside_by_default() {
    let env = Env::new();
    write_torrentzip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    write_zip(
        &env.set().join("Pong (Old).zip"),
        &[("Pong (Old).a26", b"pong")],
    );
    env.audit(AuditEvidence::Full);
    let complete_in = |path: &str| {
        let report = env.latest_report();
        let entry = report.entries.iter().find(|e| e.path == path).unwrap();
        entry.complete_in.clone().map(|c| (c.game, c.path))
    };
    assert_eq!(
        complete_in("Pong (Old).zip"),
        Some(("Pong (USA)".into(), "Pong (USA).zip".into()))
    );
    assert_eq!(complete_in("Pong (USA).zip"), None);

    let plan = env.plan();
    let old = item(&plan, "file:Pong (Old).zip");
    assert_eq!(old.kind, RepairKind::KeepAside);
    assert_eq!(old.default, RepairChoice::KeepAside, "{old:#?}");
    assert_eq!(old.chosen, RepairChoice::KeepAside);
    assert!(
        old.note
            .as_deref()
            .is_some_and(|n| n.contains("nothing in this repair reads it")),
        "{old:#?}"
    );
    env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Pong (Old).zip.kept",
            "Pong (USA).zip"
        ]
    );
}

#[test]
fn a_spare_copy_covered_only_by_a_write_of_the_same_repair_is_left_by_default() {
    let env = Env::new();
    // Pong's own ZIP isn't TorrentZip, so the repair repacks it: the copy the old-named ZIP holds is covered only by
    // that write.
    write_zip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    write_zip(
        &env.set().join("Pong (Old).zip"),
        &[("Pong (Old).a26", b"pong")],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Repack);
    let old = item(&plan, "file:Pong (Old).zip");
    assert_eq!(old.default, RepairChoice::Leave, "{old:#?}");
    assert!(
        old.note
            .as_deref()
            .is_some_and(|n| n.contains("only when you choose to")),
        "{old:#?}"
    );
}

#[test]
fn a_file_with_nothing_a_game_needs_is_kept_aside_and_deleted_only_once_you_approve_it() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let readme = item(&plan, "file:readme.txt");
    assert_eq!(readme.kind, RepairKind::KeepAside);
    assert_eq!(readme.default, RepairChoice::KeepAside);
    env.approve(&plan);
    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/readme.txt.kept"
        ]
    );

    let kept = env.store.source_kept_files("Alpha").unwrap();
    let deletion = env
        .store
        .plan_source_kept_deletion(
            "Alpha",
            &PlanKeptDeletion {
                ids: vec![kept[0].id],
                all: false,
            },
        )
        .unwrap();
    assert_eq!(env.listing().len(), 2, "planning deletes nothing");
    let wrong = env.store.approve_source_kept_deletion(
        deletion.id,
        deletion.content.source_set,
        "0000",
        "Operator",
    );
    assert!(matches!(wrong, Err(Error::Conflict(_))), "{wrong:?}");

    let deleted = env
        .store
        .approve_source_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
        .unwrap();

    assert!(deleted.outcomes.iter().all(|o| o.deleted), "{deleted:?}");
    assert_eq!(env.listing(), [".stage-select/marker"]);
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
}

/// Rewrites `path` in place, through a descriptor, to `bytes` of the same length, and sets its mtime back.
fn rewrite_unnoticed(path: &Path, bytes: &[u8]) {
    use std::io::Write;
    let mtime = std::fs::metadata(path).unwrap().modified().unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    assert_eq!(file.metadata().unwrap().len(), bytes.len() as u64);
    file.write_all(bytes).unwrap();
    file.set_modified(mtime).unwrap();
}

#[test]
fn a_kept_file_rewritten_since_you_reviewed_its_deletion_is_never_deleted() {
    // The last only by its ctime: written once moved with the bytes it held.
    for (once_moved, bytes) in [(false, b"jello"), (true, b"jello"), (true, b"hello")] {
        let env = Env::new();
        env.put("readme.txt", b"hello");
        env.audit(AuditEvidence::Full);
        env.approve(&env.plan());
        let id = env.store.source_kept_files("Alpha").unwrap()[0].id;
        let deletion = env
            .store
            .plan_source_kept_deletion(
                "Alpha",
                &PlanKeptDeletion {
                    ids: vec![id],
                    all: false,
                },
            )
            .unwrap();
        let set = env.set();
        let kept = set.join(".stage-select/retained/1/readme.txt.kept");
        if once_moved {
            let deleting = set.join(".stage-select/retained/.deleting");
            env.store
                .hook_faults(Some(std::sync::Arc::new(move |fault| {
                    if fault == Fault::SourceKeptMoved(id) {
                        let slot = std::fs::read_dir(&deleting)
                            .unwrap()
                            .next()
                            .unwrap()
                            .unwrap();
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        rewrite_unnoticed(&slot.path(), bytes);
                    }
                })));
        } else {
            rewrite_unnoticed(&kept, bytes);
        }

        let done = env.store.approve_source_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        );
        env.store.hook_faults(None);

        let done = done.unwrap();
        assert!(
            done.outcomes.iter().all(|o| !o.deleted
                && o.detail
                    .as_deref()
                    .is_some_and(|d| d.contains("changed since you reviewed"))),
            "once_moved {once_moved}: {:#?}",
            done.outcomes
        );
        assert_eq!(std::fs::read(&kept).unwrap(), bytes);
        assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
    }
}

#[test]
fn planning_and_approving_a_kept_deletion_read_no_kept_file_and_plan_in_as_many_queries_for_any_number()
 {
    let env = Env::new();
    // Two repairs, each keeping files in a generation of its own: planning must not query once per generation.
    let batches = [
        &["a.txt", "b.txt", "c.txt"][..],
        &["d.txt", "e.txt", "f.txt"],
    ];
    for (i, names) in batches.iter().enumerate() {
        for name in *names {
            env.put(name, &[name.as_bytes()[0]; 4096]);
        }
        env.audit(AuditEvidence::Full);
        let done = env.approve(&env.plan());
        if i + 1 < batches.len() {
            env.run_queued_audit(&env.store.repair_plan(done.id).unwrap());
        }
    }
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 6, "{kept:#?}");
    let generations: std::collections::BTreeSet<u64> = kept.iter().map(|k| k.generation).collect();
    assert_eq!(generations.len(), batches.len(), "{kept:#?}");
    let plan = |ids: Vec<i64>| {
        let before = stage_select_store::statements_run();
        let deletion = env
            .store
            .plan_source_kept_deletion("Alpha", &PlanKeptDeletion { ids, all: false })
            .unwrap();
        (deletion, stage_select_store::statements_run() - before)
    };
    env.store.meter_outside_jobs(Some(-401));
    let hashed = stage_select_store::payload_read();

    let (_, one) = plan(vec![kept[0].id]);
    let (deletion, every) = plan(kept.iter().map(|k| k.id).collect());
    assert_eq!(
        one,
        every,
        "statements to plan one kept file, and all {}",
        kept.len()
    );
    let done = env
        .store
        .approve_source_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
        .unwrap();

    assert!(
        done.outcomes.iter().all(|o| o.deleted),
        "{:#?}",
        done.outcomes
    );
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    let read = env.store.meter().so_far(-401).unwrap().counted;
    assert_eq!((read.read, read.files_read), (0, 0), "{read:?}");
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        0,
        "bytes of kept files read to plan and approve"
    );
}

#[test]
fn a_stopped_deletion_of_a_kept_file_is_finished_only_once_both_folders_are_synced() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    env.approve(&env.plan());
    let id = env.store.source_kept_files("Alpha").unwrap()[0].id;
    let deletion = env
        .store
        .plan_source_kept_deletion(
            "Alpha",
            &PlanKeptDeletion {
                ids: vec![id],
                all: false,
            },
        )
        .unwrap();
    env.store.inject_fault(Some(Fault::SourceKeptMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.approve_source_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
    }));
    assert!(ran.is_err(), "{ran:?}");
    let moved = env.listing();
    let slot = moved
        .iter()
        .find(|p| p.starts_with(".stage-select/retained/.deleting/"))
        .unwrap_or_else(|| panic!("{moved:?}"))
        .clone();
    let recover_until_synced = || {
        env.store.inject_fault(Some(Fault::SourceKeptSynced(id)));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.store.recover_source_kept_deletions()
        }));
        env.store.inject_fault(None);
        assert!(ran.is_err(), "recovery decided before it synced: {ran:?}");
        assert!(
            env.store
                .source_kept_deletion(deletion.id)
                .unwrap()
                .finished_at
                .is_none()
        );
    };

    // Found in the slot it was moved to.
    recover_until_synced();
    assert!(env.listing().contains(&slot));
    // Already gone from both places.
    std::fs::remove_file(env.set().join(&slot)).unwrap();
    recover_until_synced();

    assert!(
        env.store
            .recover_source_kept_deletions()
            .unwrap()
            .is_empty()
    );
    let done = env.store.source_kept_deletion(deletion.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:?}");
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
}

#[test]
fn a_plan_is_refused_once_its_digest_its_audit_or_the_source_set_changed() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();

    let wrong = env
        .store
        .approve_repair(plan.id, "0000", "Operator", WORKERS);
    assert!(matches!(wrong, Err(Error::Conflict(_))), "{wrong:?}");

    env.put("new arrival.a26", b"new");
    let before = env.listing();
    let changed = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(matches!(changed, Err(Error::Conflict(_))), "{changed:?}");
    assert_eq!(env.listing(), before, "nothing changed");

    std::fs::remove_file(env.set().join("new arrival.a26")).unwrap();
    env.audit(AuditEvidence::Full);
    let audited = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(
        matches!(&audited, Err(Error::Conflict(why)) if why.contains("audit")),
        "{audited:?}"
    );

    let first = env.plan();
    let second = env.plan();
    env.approve(&second);
    let stale = env
        .store
        .approve_repair(first.id, &first.digest, "Operator", WORKERS);
    assert!(matches!(stale, Err(Error::Conflict(_))), "{stale:?}");
}

#[test]
fn no_repair_is_proposed_while_an_approved_one_runs() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let request = PlanRepair::default();
    let refused = env.store.plan_repair("Alpha", &request);
    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains("hasn't finished")),
        "{refused:?}"
    );
    let ended = env.run_repair_job(&approved);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    env.store.fulfil_repair_audits().unwrap();
    env.plan();
}

#[test]
fn an_approval_is_refused_when_an_audit_finishes_while_it_is_being_checked() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let (reached, wait) = std::sync::mpsc::channel::<()>();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let (reached, resumed) = (
        std::sync::Mutex::new(reached),
        std::sync::Mutex::new(resumed),
    );
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairApproving {
                reached.lock().unwrap().send(()).unwrap();
                resumed.lock().unwrap().recv().unwrap();
            }
        })));

    let approved = std::thread::scope(|s| {
        let approving = s.spawn(|| {
            env.store
                .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        });
        wait.recv().unwrap();
        env.audit(AuditEvidence::Full);
        resume.send(()).unwrap();
        approving.join().unwrap()
    });
    env.store.hook_faults(None);

    assert!(
        matches!(&approved, Err(Error::Conflict(why)) if why.contains("audit")),
        "{approved:?}"
    );
    assert!(env.store.repair_plan(plan.id).unwrap().approval.is_none());
    assert_eq!(env.listing(), ["readme.txt"]);
}

#[test]
fn once_a_source_set_has_been_repaired_a_repair_is_refused_without_its_marker() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    env.approve(&env.plan());
    env.put("notes.txt", b"more");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert!(!plan.content.creates_marker);

    std::fs::remove_file(env.set().join(".stage-select/marker")).unwrap();
    let before = env.listing();
    let refused = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS);

    match refused {
        Err(Error::Refused(why)) => assert!(why.contains("marker"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(env.listing(), before);
}

#[test]
fn a_conflicting_entry_is_left_unless_you_choose_otherwise() {
    let env = Env::new();
    env.put("Combat (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let conflict = item(&plan, "entry:Combat (USA).a26");
    assert_eq!(conflict.kind, RepairKind::Conflict);
    assert_eq!(conflict.default, RepairChoice::Leave);
    assert!(plan.content.steps.is_empty(), "{:#?}", plan.content.steps);

    let chosen = env.plan_with(&[("entry:Combat (USA).a26", RepairChoice::Apply)]);
    assert_eq!(
        item(&chosen, "entry:Combat (USA).a26").chosen,
        RepairChoice::Apply
    );
    env.approve(&chosen);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Combat (USA).a26.kept",
            "Pong (USA).zip"
        ]
    );
}

#[test]
fn a_conflicting_entry_you_choose_to_keep_aside_is_kept_aside() {
    let env = Env::new();
    env.put("Combat (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);

    let plan = env.plan_with(&[("entry:Combat (USA).a26", RepairChoice::KeepAside)]);
    let note = item(&plan, "entry:Combat (USA).a26").note.as_deref();
    assert!(
        note.is_some_and(
            |n| n.contains("last copy in the source set of Pong (USA).a26 of Pong (USA)")
        ),
        "{note:?}"
    );
    env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Combat (USA).a26.kept"
        ]
    );
}

#[test]
fn a_missing_game_filled_from_a_loose_ingest_item_that_is_exactly_its_rom_deletes_the_original() {
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("pong.a26", |p| write_file(p, b"pong"));

    let plan = env.plan();
    let pong = item(&plan, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Fill);
    assert_eq!(pong.default, RepairChoice::Apply);
    let done = env.approve(&plan);

    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).zip"]);
    assert!(is_torrentzip(&env.set().join("Pong (USA).zip")));
    assert!(
        env.ingest_listing().is_empty(),
        "{:?}",
        env.ingest_listing()
    );
    assert!(env.store.ingest_kept_files("in").unwrap().is_empty());
    let items = env.store.ingest_items("in").unwrap();
    let moved = items[0].last_move.as_ref().expect("the repair moved it");
    assert_eq!(
        (moved.repair, moved.job),
        (Some(plan.id), done.job),
        "{moved:?}"
    );
    assert!(!moved.under_way);
    env.run_queued_audit(&done);
    let report = env.latest_report();
    let pong = report.games.iter().find(|g| g.name == "Pong (USA)");
    assert_eq!(pong.unwrap().status, GameStatus::Complete);
}

#[test]
fn a_missing_game_filled_from_a_zip_ingest_item_keeps_the_original_in_the_ingest_folder() {
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("combat.zip", |p| {
        write_zip(p, &[("Combat (USA).a26", b"combat")])
    });

    let plan = env.plan();
    assert_eq!(item(&plan, "game:Combat (USA)").kind, RepairKind::Fill);
    env.approve(&plan);

    assert_eq!(env.listing(), [".stage-select/marker", "Combat (USA).zip"]);
    assert!(is_torrentzip(&env.set().join("Combat (USA).zip")));
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name, "combat.zip");
    assert_eq!(
        env.ingest_listing(),
        [format!(
            ".stage-select/retained/{}/combat.zip.kept",
            kept[0].generation
        )]
    );
}

#[test]
fn a_mismatched_entry_is_replaced_from_ingest_and_kept() {
    let env = Env::new();
    env.put("Yars (USA).a26", b"bad dump");
    env.audit(AuditEvidence::Full);
    assert_eq!(
        item(&env.plan(), "file:Yars (USA).a26").default,
        RepairChoice::KeepAside,
        "without an ingest item it is set aside"
    );
    env.ingest("yars.a26", |p| write_file(p, b"yars"));

    let plan = env.plan();
    let yars = item(&plan, "game:Yars (USA)");
    assert_eq!(yars.kind, RepairKind::Replace);
    assert_eq!(yars.default, RepairChoice::Apply);
    assert!(
        !plan
            .content
            .items
            .iter()
            .any(|i| i.key.starts_with("file:")),
        "{:#?}",
        plan.content.items
    );
    env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Yars (USA).a26.kept",
            "Yars (USA).zip"
        ]
    );
    assert!(env.ingest_listing().is_empty());
}

fn crc32(bytes: &[u8]) -> String {
    format!("{:08x}", crc32fast::hash(bytes))
}

fn sha1(bytes: &[u8]) -> String {
    use sha1::Digest;
    sha1::Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn a_mismatched_file_no_ingest_item_replaces_is_set_aside_by_default_and_its_game_is_then_missing()
{
    let env = Env::new();
    env.put("Yars (USA).a26", b"bad dump");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let yars = item(&plan, "file:Yars (USA).a26");
    assert_eq!(yars.kind, RepairKind::KeepAside);
    assert_eq!(yars.default, RepairChoice::KeepAside);
    assert_eq!(yars.choices, [RepairChoice::KeepAside, RepairChoice::Leave]);
    for shown in [
        "Yars (USA).a26 of Yars (USA)".to_owned(),
        format!(
            "8 bytes, CRC32 {}, SHA-1 {}",
            crc32(b"bad dump"),
            sha1(b"bad dump")
        ),
        format!(
            "the DAT gives 4 bytes, CRC32 {}, SHA-1 {}",
            crc32(b"yars"),
            sha1(b"yars")
        ),
    ] {
        assert!(yars.summary.contains(&shown), "{shown} in {}", yars.summary);
    }
    let done = env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Yars (USA).a26.kept"
        ]
    );
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Yars (USA)"), GameStatus::Missing);
}

#[test]
fn a_mismatched_files_checksums_read_under_another_header_rule_are_not_shown() {
    let env = Env::new();
    env.put("Yars (USA).a26", b"bad dump");
    env.audit(AuditEvidence::Full);
    // As a later Audit against a revision naming a Header Rule does when it reads the unchanged file and stops before
    // it finishes: its read, leaving out a Header, replaces this Audit's.
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let changed = db
        .execute(
            "UPDATE payload_reads SET header_rule = 'atari7800',
                    members = replace(members, ?1, ?2)
             WHERE path = 'Yars (USA).a26'",
            [crc32(b"bad dump"), crc32(b"dump")],
        )
        .unwrap();
    assert_eq!(changed, 1);

    let plan = env.plan();
    let yars = item(&plan, "file:Yars (USA).a26");

    assert!(
        yars.summary.contains("its checksums aren't on record"),
        "{}",
        yars.summary
    );
    assert!(!yars.summary.contains(&crc32(b"dump")), "{}", yars.summary);
    assert_eq!(yars.default, RepairChoice::KeepAside);
}

#[test]
fn a_mismatched_file_under_a_nodump_roms_name_is_left_by_default() {
    let env = Env::new();
    let revision = import_adventure_with_a_nodump_manual(&env);
    env.put("Adventure (USA).txt", b"a manual");
    env.store
        .audit_source_set("Alpha", Some(&revision), AuditEvidence::Full)
        .unwrap();

    let plan = env.plan();
    let manual = item(&plan, "file:Adventure (USA).txt");
    assert_eq!(manual.default, RepairChoice::Leave, "{manual:#?}");
    assert!(manual.choices.contains(&RepairChoice::KeepAside));
    assert!(
        manual
            .note
            .as_deref()
            .is_some_and(|n| n.contains("no good dump known")),
        "{manual:#?}"
    );
    assert!(plan.content.steps.is_empty(), "{:#?}", plan.content.steps);
}

#[test]
fn a_zip_holding_a_mismatched_member_beside_matched_ones_is_only_left() {
    let env = Env::new();
    write_zip(
        &env.set().join("Adventure (USA).zip"),
        &[
            ("Adventure (USA).a26", b"adventure"),
            ("Adventure (USA).txt", b"not the manual"),
        ],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let zip = item(&plan, "file:Adventure (USA).zip");
    assert_eq!(zip.choices, [RepairChoice::Leave]);
    assert_eq!(zip.default, RepairChoice::Leave);
    assert!(
        zip.note
            .as_deref()
            .is_some_and(|n| n.contains("also holds ROMs the audit matched")),
        "{zip:#?}"
    );
    assert!(
        zip.summary
            .contains("Adventure (USA).zip (Adventure (USA).txt)"),
        "{zip:#?}"
    );
    let refused = env.store.plan_repair(
        "Alpha",
        &PlanRepair {
            choices: [(
                "file:Adventure (USA).zip".to_owned(),
                RepairChoice::KeepAside,
            )]
            .into(),
            additions: Default::default(),
        },
    );
    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
}

#[test]
fn a_file_read_only_by_its_claim_is_never_touched() {
    let env = Env::new();
    write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.audit(AuditEvidence::Quick);

    let plan = env.plan();

    assert!(plan.content.steps.is_empty(), "{:#?}", plan.content.steps);
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Combat (USA).zip")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_new_file_kept_aside_never_takes_the_kept_name_of_an_original_kept_after_it() {
    let adventure = &alpha_games()[3].1;
    // Adventure's ROMs are in old.zip; Pong's is in a file named as Adventure's, so both originals are kept aside
    // once their new files are in place, and the name the second one is kept as is Adventure's new file's name.
    let publish_of = |target: &'static str| move |s: &RepairStep| matches!(s, RepairStep::Publish { target: t, .. } if t == target);
    // The name differs from Adventure's new file's only in case, which a case-insensitive file system ignores.
    for (original, stop) in [
        ("Adventure (USA).zip", None),
        ("Adventure (USA).zip", Some("moved")),
        ("Adventure (USA).zip", Some("done")),
        ("adventure (usa).zip", None),
        ("adventure (usa).zip", Some("moved")),
    ] {
        let incoming = format!("incoming/{original}");
        let env = Env::new();
        let members: Vec<(&str, &[u8])> = adventure
            .iter()
            .map(|r| (r.name, r.payload.as_slice()))
            .collect();
        write_zip(&env.set().join("old.zip"), &members);
        std::fs::create_dir(env.set().join("incoming")).unwrap();
        write_zip(&env.set().join(&incoming), &[("Pong (USA).a26", b"pong")]);
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let fault = match stop {
            Some("moved") => Some(Fault::RepairMoved(step_seq(
                &plan,
                publish_of("Adventure (USA).zip"),
            ))),
            Some(_) => Some(Fault::RepairStepDone(step_seq(
                &plan,
                publish_of("Pong (USA).zip"),
            ))),
            None => None,
        };
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        // A file appears where Adventure's new file goes, so that new file is kept aside instead.
        env.put("Adventure (USA).zip", b"in the way");
        if fault.is_some() {
            env.store.inject_fault(fault);
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                env.run_repair_job(&approved)
            }));
            assert!(ran.is_err(), "{stop:?}: {ran:?}");
            env.store.inject_fault(None);
            let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
                .requeued
                .clone()
                .expect("a repair runs on");
            assert_eq!(requeued.repair, Some(plan.id));
            env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
        } else {
            env.run_repair_job(&approved);
        }

        let done = env.store.repair_plan(plan.id).unwrap();
        let pong = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Pong (USA)")
            .unwrap();
        assert!(pong.done, "{stop:?}: {pong:?}");
        let listing = env.listing();
        assert!(!listing.contains(&incoming), "{stop:?}: {listing:?}");
        assert!(
            listing.contains(&"old.zip".to_string()),
            "{stop:?}: {listing:?}"
        );
        assert!(
            listing.contains(&"Pong (USA).zip".to_string()),
            "{stop:?}: {listing:?}"
        );
        let kept: Vec<&String> = listing
            .iter()
            .filter(|p| p.starts_with(".stage-select/retained/"))
            .collect();
        assert_eq!(
            kept.len(),
            2,
            "{stop:?}: both the new Adventure and the old Pong are kept: {listing:?}"
        );
    }
}

#[test]
fn originals_named_alike_but_for_case_are_kept_under_names_that_differ_beyond_case() {
    let env = Env::new();
    let games = alpha_games();
    let adventure: Vec<(&str, &[u8])> = games[3]
        .1
        .iter()
        .map(|r| (r.name, r.payload.as_slice()))
        .collect();
    for dir in ["one", "two"] {
        std::fs::create_dir(env.set().join(dir)).unwrap();
    }
    write_zip(&env.set().join("one/Adventure (USA).zip"), &adventure);
    write_zip(
        &env.set().join("two/adventure (usa).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    env.audit(AuditEvidence::Full);
    let plan = env.plan();

    // A case-insensitive file system takes two names differing only in case for one file.
    let kept: Vec<String> = plan
        .content
        .steps
        .iter()
        .filter_map(|s| match &s.step {
            RepairStep::Keep { kept_name, .. } => Some(kept_name.to_lowercase()),
            _ => None,
        })
        .collect();
    let unique: std::collections::BTreeSet<&String> = kept.iter().collect();
    assert_eq!(kept.len(), 2, "{:#?}", plan.content.steps);
    assert_eq!(unique.len(), 2, "{kept:?}");

    let done = env.approve(&plan);
    assert!(done.outcomes.iter().all(|o| o.done), "{:#?}", done.outcomes);
    let listing = env.listing();
    for path in ["Adventure (USA).zip", "Pong (USA).zip"] {
        assert!(listing.contains(&path.to_string()), "{listing:?}");
    }
    assert_eq!(
        listing
            .iter()
            .filter(|p| p.starts_with(".stage-select/retained/"))
            .count(),
        2,
        "{listing:?}"
    );
}

#[test]
fn a_repair_the_service_stopped_in_is_finished_when_it_next_starts() {
    for stop in [
        Fault::RepairStaged(0),
        Fault::RepairMoved(1),
        Fault::RepairStepDone(1),
        Fault::RepairMoved(2),
        Fault::RepairStepDone(2),
    ] {
        let env = Env::new();
        env.put("Pong (Anthology).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        assert_eq!(plan.content.steps.len(), 3, "{:#?}", plan.content.steps);

        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.store.inject_fault(Some(stop));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.run_repair_job(&approved)
        }));
        assert!(ran.is_err(), "{stop:?}: {ran:?}");
        env.store.inject_fault(None);
        let unfinished = env.store.repair_plan(plan.id).unwrap();
        assert!(unfinished.finished_at.is_none(), "{stop:?}");

        let recovered = env.store.recover_jobs(WORKERS).unwrap();

        assert_eq!(recovered.len(), 1, "{stop:?}");
        assert_eq!(recovered[0].job.state, JobState::Interrupted, "{stop:?}");
        let requeued = recovered[0].requeued.clone().expect("a repair runs on");
        assert_eq!(requeued.repair, Some(plan.id), "{stop:?}");
        let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
        assert_eq!(ended.state, JobState::Succeeded, "{stop:?}: {ended:?}");
        env.store.fulfil_repair_audits().unwrap();
        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{stop:?}");
        assert!(done.outcomes.iter().all(|o| o.done), "{stop:?}: {done:#?}");
        assert_eq!(
            env.listing(),
            [
                ".stage-select/marker",
                ".stage-select/retained/1/Pong (Anthology).a26.kept",
                "Pong (USA).zip"
            ],
            "{stop:?}"
        );
        assert!(done.audit_job.is_some(), "{stop:?}");
    }
}

#[test]
fn an_audit_of_a_source_set_and_a_repair_of_it_never_overlap() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let audit = env
        .store
        .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full)
        .unwrap();

    let refused = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains(&format!("audit job {}", audit.id))),
        "{refused:?}"
    );

    env.store.claim_job().unwrap().unwrap();
    env.store.run_audit_job(audit.id, None).unwrap();
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let queued = env
        .store
        .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full);
    let direct = env
        .store
        .audit_source_set("Alpha", None, AuditEvidence::Full);
    for refused in [queued.map(|_| ()), direct.map(|_| ())] {
        assert!(
            matches!(
                &refused,
                Err(Error::JobActive { job, kind: JobKind::Repair, .. }) if Some(*job) == approved.job
            ),
            "{refused:?}"
        );
    }
}

#[test]
fn a_finished_repair_queues_the_audit_it_owes_even_after_a_stop_right_after_it_finished() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(Fault::RepairFinished));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let finished = env.store.repair_plan(plan.id).unwrap();
    assert!(finished.finished_at.is_some());
    assert!(finished.audit_owed, "{finished:?}");

    let owed = env.store.fulfil_repair_audits().unwrap();

    assert_eq!(owed.queued.len(), 1, "{owed:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    assert_eq!(done.audit_job, Some(owed.queued[0].id));
    env.run_queued_audit(&done);
}

#[test]
fn a_repair_you_cancel_finishes_the_item_it_started_and_skips_the_rest() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let first_keep = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Keep { .. }))
        .unwrap();
    let started = plan.content.steps[first_keep].item.clone();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store
        .inject_fault(Some(Fault::RepairMoved(first_keep as u32)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();

    let cancelling = env.store.cancel_job(requeued.id).unwrap();
    assert!(cancelling.cancel_requested_at.is_some());
    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some());
    for outcome in &done.outcomes {
        match outcome.item == started {
            true => assert!(outcome.done, "{outcome:?}"),
            false => assert!(
                !outcome.done && outcome.error.as_deref().unwrap().contains("cancelled"),
                "{outcome:?}"
            ),
        }
    }
    assert_eq!(done.outcomes.len(), 2, "{:#?}", done.outcomes);
    let listing = env.listing();
    assert!(
        !listing
            .iter()
            .any(|p| p.contains("staging") || p.contains(".new")),
        "{listing:?}"
    );
    assert_eq!(
        listing.contains(&"Pong (USA).zip".to_owned()),
        started == "game:Pong (USA)",
        "{listing:?}"
    );
}

#[test]
fn a_repair_cancelled_after_a_shared_keep_finishes_every_item_that_keep_displaced_for() {
    let env = Env::new();
    write_zip(
        &env.set().join("Mixed.zip"),
        &[("pong.a26", b"pong"), ("Combat (USA).a26", b"cmbt")],
    );
    env.audit(AuditEvidence::Full);
    env.ingest("combat.a26", |p| write_file(p, b"combat"));
    let plan = env.plan();
    let keeps: Vec<usize> = plan
        .content
        .steps
        .iter()
        .enumerate()
        .filter(|(_, s)| matches!(&s.step, RepairStep::Keep { path, .. } if path == "Mixed.zip"))
        .map(|(n, _)| n)
        .collect();
    assert_eq!(keeps.len(), 1, "{:#?}", plan.content.steps);
    assert_eq!(item(&plan, "game:Combat (USA)").kind, RepairKind::Replace);
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store
        .inject_fault(Some(Fault::RepairStepDone(keeps[0] as u32)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();

    env.store.cancel_job(requeued.id).unwrap();
    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    let done = env.store.repair_plan(plan.id).unwrap();
    for game in ["game:Pong (USA)", "game:Combat (USA)"] {
        let outcome = done.outcomes.iter().find(|o| o.item == game);
        assert!(
            outcome.is_some_and(|o| o.done),
            "{game}: {:#?}",
            done.outcomes
        );
    }
    let listing = env.listing();
    for game in ["Pong (USA).zip", "Combat (USA).zip"] {
        assert!(listing.contains(&game.to_owned()), "{listing:?}");
    }
}

/// Approves a plan to repack `Pong (Anthology).a26` as Pong and keep `readme.txt` aside, stopped once Pong's Build
/// staged its file, and cancels the job a restart queued again.
fn cancelled_after_a_build_staged(env: &Env) -> RepairPlan {
    env.put("Pong (Anthology).a26", b"pong");
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(Fault::RepairStaged(0)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    env.store.cancel_job(requeued.id).unwrap();
    plan
}

fn assert_nothing_done(env: &Env, plan: &RepairPlan) {
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:?}");
    assert!(
        done.outcomes.iter().all(|o| !o.done),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(
        env.listing(),
        [".stage-select/marker", "Pong (Anthology).a26", "readme.txt"]
    );
}

#[test]
fn a_step_a_cancellation_skipped_never_commits_its_item() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    // A cancellation that skipped Pong's file being kept aside, but not yet the rest of Pong.
    let keep = plan
        .content
        .steps
        .iter()
        .position(|s| s.item == "game:Pong (USA)" && matches!(s.step, RepairStep::Keep { .. }))
        .unwrap();
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    db.execute(
        "UPDATE repair_steps SET state = 'skipped', error = 'cancelled' WHERE seq = ?1",
        [keep as i64],
    )
    .unwrap();

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_nothing_done(&env, &plan);
}

#[test]
fn a_cancellation_a_stop_cut_short_is_never_run_past_after_a_restart() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    env.store.inject_fault(Some(Fault::RepairCancelled));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap())
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    assert!(requeued.cancel_requested_at.is_some(), "{requeued:?}");

    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert_nothing_done(&env, &plan);
}

#[test]
fn a_staged_file_a_stop_left_being_deleted_is_deleted_after_a_restart() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    env.store.inject_fault(Some(Fault::RepairDiscarding(0)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap())
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    env.store.recover_jobs(WORKERS).unwrap();

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_nothing_done(&env, &plan);
}

#[test]
fn a_file_swapped_in_for_a_staged_file_being_deleted_is_put_back_and_never_deleted() {
    // A file put in its place either gets a new inode number or, as on Linux, may reuse the one freed.
    for reusing_its_inode in [false, true] {
        swapped_in_for_a_staged_file_being_deleted(reusing_its_inode);
    }
}

fn swapped_in_for_a_staged_file_being_deleted(reusing_its_inode: bool) {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    env.store.inject_fault(Some(Fault::RepairDiscarding(0)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap())
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    // What was moved to be deleted is, by the time the repair goes on, another file.
    let deleting = env.set().join(".stage-select/retained/.deleting");
    let slot = std::fs::read_dir(&deleting)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let staged = std::fs::read_dir(env.set().join(".stage-select"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("new-"));
    assert!(staged.is_none(), "{staged:?}");
    if reusing_its_inode {
        std::thread::sleep(std::time::Duration::from_millis(20));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&slot)
            .unwrap();
        std::io::Write::write_all(&mut &file, b"someone else's").unwrap();
    } else {
        std::fs::remove_file(&slot).unwrap();
        std::fs::write(&slot, b"someone else's").unwrap();
    }
    env.store.recover_jobs(WORKERS).unwrap();

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert!(
        std::fs::read_dir(&deleting).unwrap().next().is_none(),
        "{:?}",
        env.listing()
    );
    let back = env
        .listing()
        .into_iter()
        .find(|n| {
            n.starts_with(".stage-select/new-") || n.starts_with(".stage-select/retained/1/new-")
        })
        .unwrap_or_else(|| panic!("{:?}", env.listing()));
    assert_eq!(
        std::fs::read(env.set().join(back)).unwrap(),
        b"someone else's"
    );
}

#[test]
fn a_staged_file_changed_since_it_was_written_is_kept_and_never_deleted() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    let staged = std::fs::read_dir(env.set().join(".stage-select"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.file_name().unwrap().to_string_lossy().starts_with("new-"))
        .unwrap();
    // Written over in place, as a file put there looks when it reuses the freed inode number, as on Linux.
    std::thread::sleep(std::time::Duration::from_millis(20));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&staged)
        .unwrap();
    std::io::Write::write_all(&mut &file, b"someone else's").unwrap();
    drop(file);

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        std::fs::read(
            env.set()
                .join(".stage-select/retained/1")
                .join(&kept[0].kept_name)
        )
        .unwrap(),
        b"someone else's"
    );
    assert!(
        std::fs::read_dir(env.set().join(".stage-select/retained/.deleting"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[test]
fn a_staged_file_written_to_once_moved_to_be_deleted_is_kept_even_with_the_same_bytes() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    let deleting = env.set().join(".stage-select/retained/.deleting");
    // Only its ctime tells: written through a descriptor with what it held, its mtime set back.
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if matches!(fault, Fault::RepairDiscarding(_)) {
                let slot = std::fs::read_dir(&deleting)
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                let held = std::fs::read(&slot).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(20));
                rewrite_unnoticed(&slot, &held);
            }
        })));

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    env.store.hook_faults(None);

    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
}

#[test]
fn a_cancelled_repair_whose_staged_file_could_not_be_deleted_stays_unfinished_until_it_is() {
    let env = Env::new();
    let plan = cancelled_after_a_build_staged(&env);
    // The kept files folder can't be made, so nothing can be moved to be deleted.
    let blocker = env.set().join(".stage-select/retained");
    let at = blocker.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairCancelled {
                std::fs::write(&at, b"in the way").unwrap();
            }
        })));
    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    env.store.hook_faults(None);

    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    assert!(
        env.store
            .repair_plan(plan.id)
            .unwrap()
            .finished_at
            .is_none(),
        "a staged file was left untracked"
    );
    std::fs::remove_file(&blocker).unwrap();
    let requeued = env.store.recover_repairs().unwrap();
    assert_eq!(requeued.len(), 1, "{requeued:?}");
    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    assert_nothing_done(&env, &plan);
}

#[test]
fn a_repair_an_unexpected_stop_cut_off_is_finished_once_you_queue_it_again() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let cut_off = approved.job.unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, cut_off);
    env.store.record_start().unwrap();

    let recovered = env.store.recover_jobs(WORKERS).unwrap();
    assert_eq!(recovered[0].requeued, None);
    assert!(env.store.recover_repairs().unwrap().is_empty());
    // Not by a later start either, however the service stopped before it.
    env.store.record_clean_stop().unwrap();
    assert!(env.store.recover_jobs(WORKERS).unwrap().is_empty());
    assert!(env.store.recover_repairs().unwrap().is_empty());

    let (_, again) = env.store.queue_again(cut_off, "Operator", WORKERS).unwrap();
    assert_eq!(again.requeued_from, Some(cut_off));
    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
}

#[test]
fn a_new_file_kept_aside_is_recorded_as_stage_selects_only_while_it_matches_what_was_written() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let publish = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Publish { .. }))
        .unwrap() as u32;
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let target = env.set().join("Pong (USA).zip");
    let kept = env
        .set()
        .join(".stage-select/retained/1/Pong (USA).zip.kept");
    // Once moved aside, the file under that inode is rewritten before the service, stopping, records it kept.
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairStaged(0) {
                std::fs::write(&target, b"someone else's").unwrap();
            } else if fault == Fault::RepairMoved(publish) {
                std::fs::write(&kept, b"not what was written").unwrap();
                panic!("stopped");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    env.store.recover_jobs(WORKERS).unwrap();

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert!(
        kept.iter()
            .all(|k| !k.reason.contains("could not be put in place")),
        "{kept:#?}"
    );
}

#[test]
fn a_file_found_in_place_of_a_new_file_being_kept_aside_is_recorded_kept_after_a_stop() {
    for at_staged_name in [false, true] {
        let env = Env::new();
        env.put("Pong (Anthology).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let publish = plan
            .content
            .steps
            .iter()
            .position(|s| matches!(s.step, RepairStep::Publish { .. }))
            .unwrap() as u32;
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let set = env.set();
        let kept = set.join(".stage-select/retained/1/Pong (USA).zip.kept");
        let staged = std::sync::Arc::new(std::sync::Mutex::new(None));
        let found = staged.clone();
        let kept_path = kept.clone();
        // Once the new file is moved aside, another file takes its kept name, or its staged name, before a stop.
        env.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                if fault == Fault::RepairStaged(0) {
                    std::fs::write(set.join("Pong (USA).zip"), b"someone else's").unwrap();
                    *found.lock().unwrap() = std::fs::read_dir(set.join(".stage-select"))
                        .unwrap()
                        .map(|e| e.unwrap().path())
                        .find(|p| {
                            let name = p.file_name().unwrap().to_string_lossy().into_owned();
                            name.starts_with("new-") && name.ends_with("-Pong (USA).zip")
                        });
                } else if fault == Fault::RepairMoved(publish) {
                    if at_staged_name {
                        std::fs::remove_file(&kept).unwrap();
                        let staged = found.lock().unwrap().clone().unwrap();
                        std::fs::write(staged, b"an intruder").unwrap();
                    } else {
                        substitute(&kept, b"an intruder");
                    }
                    panic!("stopped");
                }
            })));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.run_repair_job(&approved)
        }));
        env.store.hook_faults(None);
        assert!(ran.is_err(), "{ran:?}");
        env.store.recover_jobs(WORKERS).unwrap();

        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{:#?}", done.outcomes);
        let recorded = env.store.source_kept_files("Alpha").unwrap();
        let intruder = recorded
            .iter()
            .find(|k| k.reason.contains("found in place of"))
            .unwrap_or_else(|| panic!("at_staged_name {at_staged_name}: {recorded:#?}"));
        assert_eq!(intruder.kept_name, "Pong (USA).zip.kept");
        assert_eq!(std::fs::read(&kept_path).unwrap(), b"an intruder");
        assert!(staged.lock().unwrap().as_ref().is_some_and(|p| !p.exists()));
    }
}

#[test]
fn a_file_found_in_place_of_a_new_file_being_kept_aside_is_recorded_only_once_both_folders_are_synced()
 {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let publish = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Publish { .. }))
        .unwrap() as u32;
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let set = env.set();
    let kept = set.join(".stage-select/retained/1/Pong (USA).zip.kept");
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairStaged(0) {
                std::fs::write(set.join("Pong (USA).zip"), b"someone else's").unwrap();
            } else if fault == Fault::RepairMoved(publish) {
                substitute(&kept, b"an intruder");
                panic!("stopped");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    env.store.recover_jobs(WORKERS).unwrap();

    env.store
        .inject_fault(Some(Fault::RepairFoundSynced(publish)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap())
    }));
    env.store.inject_fault(None);

    assert!(
        ran.is_err(),
        "recorded before both folders were synced: {ran:?}"
    );
    assert!(
        env.store
            .source_kept_files("Alpha")
            .unwrap()
            .iter()
            .all(|k| !k.reason.contains("found in place of"))
    );
    env.store.recover_jobs(WORKERS).unwrap();
    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    assert!(
        env.store
            .source_kept_files("Alpha")
            .unwrap()
            .iter()
            .any(|k| k.reason.contains("found in place of"))
    );
}

#[test]
fn a_new_file_kept_aside_because_its_place_was_taken_is_recorded_kept_after_a_stop() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let publish = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Publish { .. }))
        .unwrap() as u32;
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    // Something takes Pong's place once its file is staged; the service stops once that file is moved aside.
    let target = env.set().join("Pong (USA).zip");
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairStaged(0) {
                std::fs::write(&target, b"someone else's").unwrap();
            } else if fault == Fault::RepairMoved(publish) {
                panic!("stopped");
            }
        })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "{ran:?}");
    env.store.recover_jobs(WORKERS).unwrap();

    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    let kept = env.store.source_kept_files("Alpha").unwrap();
    let new = kept
        .iter()
        .find(|k| k.kept_name == "Pong (USA).zip.kept")
        .unwrap_or_else(|| panic!("{kept:#?}"));
    assert!(new.reason.contains("could not be put in place"), "{new:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    let pong = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        !pong.done
            && pong
                .error
                .as_deref()
                .is_some_and(|e| e.contains("set aside as Pong (USA).zip.kept")),
        "{pong:?}"
    );
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).zip")).unwrap(),
        b"someone else's"
    );
    assert!(
        env.listing()
            .contains(&".stage-select/retained/1/Pong (USA).zip.kept".to_owned())
    );
}

#[test]
fn a_repair_cancelled_before_it_ran_changes_nothing_not_even_the_marker() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let before = env.listing();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    env.store.cancel_job(approved.job.unwrap()).unwrap();
    let ended = env.run_repair_job(&approved);

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert_eq!(env.listing(), before);
}

#[test]
fn a_kept_file_recorded_before_a_stop_is_accepted_when_its_step_runs_again() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let keep = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Keep { .. }))
        .unwrap();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store
        .inject_fault(Some(Fault::RepairStepDone(keep as u32)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    // As a stop between recording the kept file and ending its step would leave it.
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    db.execute(
        "UPDATE repair_steps SET state = 'moving', kept_id = NULL, finished_at = NULL WHERE seq = ?1",
        [keep as i64],
    )
    .unwrap();
    env.store.recover_jobs(WORKERS).unwrap();

    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.outcomes.iter().all(|o| o.done), "{:#?}", done.outcomes);
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
}

#[test]
fn a_first_marker_a_stop_left_unpublished_is_published_when_the_repair_runs_again() {
    for stop in [Fault::RepairMarkerWritten, Fault::RepairMarkerPublished] {
        let env = Env::new();
        env.put("readme.txt", b"hello");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.store.inject_fault(Some(stop));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.run_repair_job(&approved)
        }));
        assert!(ran.is_err(), "{stop:?}: {ran:?}");
        env.store.inject_fault(None);
        env.store.recover_jobs(WORKERS).unwrap();

        let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

        assert_eq!(ended.state, JobState::Succeeded, "{stop:?}: {ended:?}");
        assert_eq!(
            env.listing(),
            [
                ".stage-select/marker",
                ".stage-select/retained/1/readme.txt.kept"
            ],
            "{stop:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_first_marker_stage_select_cannot_open_after_a_stop_is_refused_with_the_fix_and_kept() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(Fault::RepairMarkerWritten));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let temp = env.set().join(".stage-select/marker.new");
    crate::builds::set_mode(&temp, 0o400);
    env.store.recover_jobs(WORKERS).unwrap();

    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    let message = ended.error.unwrap();
    assert!(
        message.starts_with(&format!(
            "{} can't be used: Stage Select can't read and write it (",
            temp.display()
        )),
        "{message}"
    );
    assert!(!message.contains("move it"), "{message}");
    // The Operator runs the command, and the next repair takes up the marker it left.
    crate::builds::run_fix(&message, &temp);
    env.approve(&env.plan());
    assert!(env.set().join(".stage-select/marker").exists());
    assert!(!temp.exists());
}

#[test]
fn a_file_put_in_place_of_a_first_marker_a_stop_left_is_never_written_over() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(Fault::RepairMarkerWritten));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    // Written over in place, as a file put there looks when it reuses the freed inode number, as on Linux.
    let temp = env.set().join(".stage-select/marker.new");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&temp)
        .unwrap();
    std::io::Write::write_all(&mut &file, b"someone else's").unwrap();
    drop(file);
    env.store.recover_jobs(WORKERS).unwrap();

    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    assert_eq!(std::fs::read(&temp).unwrap(), b"someone else's");
    assert!(!env.set().join(".stage-select/marker").exists());
    assert!(env.set().join("readme.txt").exists());
}

#[test]
fn a_file_put_in_place_of_the_first_marker_once_it_is_checked_is_never_written_over() {
    // Fresh, and left by a stop before it was written.
    for after_a_stop in [false, true] {
        let env = Env::new();
        env.put("readme.txt", b"hello");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let mut approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        if after_a_stop {
            env.store.inject_fault(Some(Fault::RepairMarkerChecked));
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                env.run_repair_job(&approved)
            }));
            assert!(ran.is_err(), "{ran:?}");
            env.store.inject_fault(None);
            env.store.recover_jobs(WORKERS).unwrap();
            approved = env.store.repair_plan(plan.id).unwrap();
        }
        let temp = env.set().join(".stage-select/marker.new");
        let swapped = temp.clone();
        // A file put in its place, which on Linux may get the inode number just freed.
        env.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                if fault == Fault::RepairMarkerChecked {
                    std::fs::remove_file(&swapped).unwrap();
                    std::fs::write(&swapped, b"someone else's").unwrap();
                }
            })));

        let ended = env.run_repair_job(&approved);

        env.store.hook_faults(None);
        assert_eq!(ended.state, JobState::Failed, "{after_a_stop}: {ended:?}");
        assert_eq!(
            std::fs::read(&temp).unwrap(),
            b"someone else's",
            "{after_a_stop}"
        );
        assert!(
            !env.set().join(".stage-select/marker").exists(),
            "{after_a_stop}"
        );
        assert!(env.set().join("readme.txt").exists(), "{after_a_stop}");
    }
}

#[test]
fn a_marker_that_appears_while_the_first_one_is_written_is_never_replaced() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let marker = env.set().join(".stage-select/marker");
    let planted = marker.clone();
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairMarkerWritten {
                std::fs::write(&planted, b"someone else's").unwrap();
            }
        })));

    let ended = env.run_repair_job(&approved);

    env.store.hook_faults(None);
    assert_eq!(ended.state, JobState::Failed, "{ended:?}");
    assert!(
        ended.error.as_deref().unwrap().contains("marker appeared"),
        "{ended:?}"
    );
    assert_eq!(std::fs::read(&marker).unwrap(), b"someone else's");
    assert!(env.set().join("readme.txt").exists());
    let ended = env.store.repair_plan(plan.id).unwrap();
    assert!(
        ended.finished_at.is_some(),
        "a repair that never started ends: {ended:#?}"
    );
    assert!(
        ended
            .outcomes
            .iter()
            .all(|o| !o.done && o.error.as_deref().unwrap().contains("marker appeared")),
        "{:#?}",
        ended.outcomes
    );
    assert!(env.store.recover_jobs(WORKERS).unwrap().is_empty());
}

#[test]
fn an_unreadable_entry_is_replaced_only_while_it_is_as_the_audit_found_it() {
    let env = Env::new();
    env.put("Yars (USA).zip", b"PK\x03\x04 not really a zip");
    env.audit(AuditEvidence::Full);
    assert_eq!(
        env.latest_report().entries[0].finding,
        Finding::Unreadable,
        "{:?}",
        env.latest_report().entries
    );
    env.ingest("yars.a26", |p| write_file(p, b"yars"));
    assert_eq!(
        item(&env.plan(), "game:Yars (USA)").kind,
        RepairKind::Replace
    );

    env.put("Yars (USA).zip", b"PK\x03\x04 something else since");
    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.key != "game:Yars (USA)"),
        "{:#?}",
        plan.content.items
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Yars (USA).zip changed since the audit")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_game_filled_from_ingest_never_displaces_a_conflicting_entry_you_left() {
    let env = Env::new();
    write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"pong")],
    );
    env.audit(AuditEvidence::Full);
    env.ingest("combat.a26", |p| write_file(p, b"combat"));

    let plan = env.plan();

    assert_eq!(
        item(&plan, "entry:Combat (USA).zip#Combat (USA).a26").chosen,
        RepairChoice::Leave
    );
    assert!(plan.content.steps.is_empty(), "{:#?}", plan.content.steps);
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("conflicting entry you chose to leave")),
        "{:?}",
        plan.content.notes
    );

    let kept = env.plan_with(&[(
        "entry:Combat (USA).zip#Combat (USA).a26",
        RepairChoice::KeepAside,
    )]);
    assert_eq!(
        item(&kept, "game:Combat (USA)").kind,
        RepairKind::Fill,
        "{:#?}",
        kept.content.items
    );
}

#[test]
fn a_file_swapped_after_its_audit_is_left_alone_even_once_an_interrupted_audit_read_it() {
    let env = Env::new();
    write_torrentzip(&env.set().join("Wrong.zip"), &[("Pong (USA).a26", b"pong")]);
    env.audit(AuditEvidence::Full);
    assert_eq!(
        item(&env.plan(), "game:Pong (USA)").kind,
        RepairKind::Rename
    );
    std::fs::remove_file(env.set().join("Wrong.zip")).unwrap();
    write_torrentzip(
        &env.set().join("Wrong.zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    // An Audit that reads the swapped file, and stops before it finishes.
    let job = env
        .store
        .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full)
        .unwrap();
    env.store.claim_job().unwrap();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let progress = |p: stage_select_engine::Progress| {
            if p.files_done == 1 {
                panic!("stopped");
            }
        };
        env.store.run_audit_job(job.id, Some(&progress))
    }));
    assert!(stopped.is_err());
    env.store.recover_jobs(WORKERS).unwrap();

    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.key != "game:Pong (USA)"),
        "{:#?}",
        plan.content.items
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Wrong.zip changed since the audit")),
        "{:?}",
        plan.content.notes
    );
}

/// Approves `plan` and runs its Repair Job with `swap` called at every fault point, returning the plan as it ended.
fn run_with_hook(
    env: &Env,
    plan: &RepairPlan,
    swap: impl Fn(Fault) + Send + Sync + 'static,
) -> RepairPlan {
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.hook_faults(Some(std::sync::Arc::new(swap)));
    env.run_repair_job(&approved);
    env.store.hook_faults(None);
    env.store.repair_plan(plan.id).unwrap()
}

/// Replaces the file at `path` with another holding `bytes`, as something else renaming one in its place would.
fn substitute(path: &Path, bytes: &[u8]) {
    std::fs::remove_file(path).unwrap();
    write_file(path, bytes);
}

#[test]
fn a_file_moved_in_place_of_one_being_kept_aside_is_recorded_kept_under_its_own_identity() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let kept = env.set().join(".stage-select/retained/1/readme.txt.kept");

    let ended = run_with_hook(&env, &plan, move |fault| {
        if matches!(fault, Fault::RepairMoved(_)) {
            substitute(&kept, b"intruder");
        }
    });

    assert!(
        ended.outcomes.iter().all(|o| !o.done),
        "{:#?}",
        ended.outcomes
    );
    let recorded = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(recorded.len(), 1, "{recorded:?}");
    assert!(recorded[0].reason.contains("found in place of readme.txt"));
    let at = std::fs::metadata(env.set().join(".stage-select/retained/1/readme.txt.kept")).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(
        (recorded[0].identity.dev, recorded[0].identity.ino),
        (at.dev(), at.ino())
    );
}

#[test]
fn a_file_moved_in_place_of_one_being_renamed_is_put_back_under_its_old_name() {
    let env = Env::new();
    write_torrentzip(&env.set().join("Wrong.zip"), &[("Pong (USA).a26", b"pong")]);
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Rename);
    let renamed = env.set().join("Pong (USA).zip");

    let ended = run_with_hook(&env, &plan, move |fault| {
        if matches!(fault, Fault::RepairMoved(_)) && renamed.exists() {
            substitute(&renamed, b"intruder");
        }
    });

    assert!(
        ended.outcomes.iter().all(|o| !o.done),
        "{:#?}",
        ended.outcomes
    );
    assert_eq!(env.listing(), [".stage-select/marker", "Wrong.zip"]);
    assert_eq!(
        std::fs::read(env.set().join("Wrong.zip")).unwrap(),
        b"intruder"
    );
}

#[test]
fn a_misnamed_zip_whose_local_header_is_not_torrentzips_is_not_renamed_into_place() {
    let env = Env::new();
    let wrong = env.set().join("Wrong.zip");
    write_torrentzip(&wrong, &[("Pong (USA).a26", b"pong")]);
    // The central directory still reads as TorrentZip, but the member's local header time is not TorrentZip's.
    let mut bytes = std::fs::read(&wrong).unwrap();
    bytes[10] ^= 0xff;
    std::fs::write(&wrong, &bytes).unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Rename);

    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);
    let ended = env.store.repair_plan(plan.id).unwrap();

    let pong = ended.outcomes.iter().find(|o| o.item == "game:Pong (USA)");
    assert!(
        pong.is_some_and(|o| !o.done
            && o.error
                .as_deref()
                .is_some_and(|e| e.contains("is not valid TorrentZip"))),
        "{:#?}",
        ended.outcomes
    );
    assert_eq!(env.listing(), [".stage-select/marker", "Wrong.zip"]);
    assert_eq!(std::fs::read(&wrong).unwrap(), bytes);
}

#[test]
fn a_file_published_in_place_of_the_first_marker_is_moved_back_and_never_left_as_the_marker() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let marker = env.set().join(".stage-select/marker");

    let ended = run_with_hook(&env, &plan, move |fault| {
        if fault == Fault::RepairMarkerPublished {
            substitute(&marker, b"intruder");
        }
    });

    assert!(ended.finished_at.is_none() || ended.outcomes.iter().all(|o| !o.done));
    assert!(!env.set().join(".stage-select/marker").exists());
    assert_eq!(
        std::fs::read(env.set().join(".stage-select/marker.new")).unwrap(),
        b"intruder"
    );
    assert!(
        env.set().join("readme.txt").exists(),
        "nothing else changed"
    );
}

#[test]
fn a_file_moved_in_place_of_an_ingest_original_being_kept_is_recorded_kept_under_its_own_identity()
{
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("combat.zip", |p| {
        write_zip(p, &[("Combat (USA).a26", b"combat")])
    });
    let plan = env.plan();
    let ingest = env.tmp.path().join("in");

    let ended = run_with_hook(&env, &plan, move |fault| {
        if fault == Fault::IngestSetAside {
            let retained = ingest.join(".stage-select/retained");
            for generation in std::fs::read_dir(&retained).unwrap() {
                let kept = generation.unwrap().path().join("combat.zip.kept");
                if kept.exists() {
                    substitute(&kept, b"intruder");
                }
            }
        }
    });

    assert!(ended.finished_at.is_some(), "{ended:#?}");
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(
        kept[0].reason.contains("found in place of combat.zip"),
        "{kept:?}"
    );
    assert_eq!(kept[0].file.size, b"intruder".len() as u64);
}

#[test]
fn a_repair_uses_the_stamps_its_own_audit_read_even_when_an_overlapping_audit_read_the_file_since()
{
    let env = Env::new();
    write_torrentzip(&env.set().join("Wrong.zip"), &[("Pong (USA).a26", b"pong")]);
    let job = env
        .store
        .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full)
        .unwrap();
    env.store.claim_job().unwrap();
    // Once this Audit has read Wrong.zip as Pong, the file is swapped and another Audit reads and finishes first.
    let progress = |p: stage_select_engine::Progress| {
        if p.files_done == 1 {
            std::fs::remove_file(env.set().join("Wrong.zip")).unwrap();
            write_torrentzip(
                &env.set().join("Wrong.zip"),
                &[("Combat (USA).a26", b"combat")],
            );
            env.audit(AuditEvidence::Full);
        }
    };
    let ended = env.store.run_audit_job(job.id, Some(&progress)).unwrap();
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert_eq!(
        env.latest_report().entries[0].roms[0].game,
        "Pong (USA)",
        "the latest audit is the one that read Pong"
    );

    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.key != "game:Pong (USA)"),
        "{:#?}",
        plan.content.items
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Wrong.zip changed since the audit")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_file_moved_in_place_of_a_published_fill_ends_the_fill_and_leaves_the_ingest_original_in_place()
{
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("combat.zip", |p| {
        write_zip(p, &[("Combat (USA).a26", b"combat")])
    });
    let plan = env.plan();
    let published = env.set().join("Combat (USA).zip");

    let ended = run_with_hook(&env, &plan, move |fault| {
        if fault == Fault::IngestRenamed {
            substitute(&published, b"intruder");
        }
    });

    assert!(ended.finished_at.is_some(), "{ended:#?}");
    let fill = ended
        .outcomes
        .iter()
        .find(|o| o.item == "game:Combat (USA)")
        .unwrap();
    assert!(!fill.done, "{fill:?}");
    assert_eq!(
        std::fs::read(env.set().join("Combat (USA).zip")).unwrap(),
        b"intruder"
    );
    assert_eq!(env.ingest_listing(), ["combat.zip"]);
    assert!(env.store.ingest_kept_files("in").unwrap().is_empty());
}

#[test]
fn a_repair_planned_from_an_incremental_audit_trusts_the_reads_that_audit_reused() {
    let env = Env::new();
    write_torrentzip(&env.set().join("Wrong.zip"), &[("Pong (USA).a26", b"pong")]);
    env.audit(AuditEvidence::Full);
    env.audit(AuditEvidence::Incremental);
    assert_eq!(env.latest_report().evidence, AuditEvidence::Incremental);

    let plan = env.plan();

    assert_eq!(
        item(&plan, "game:Pong (USA)").kind,
        RepairKind::Rename,
        "{:?}",
        plan.content.notes
    );
}

/// Approves `plan`, stops its Repair Job at `fault`, runs `meanwhile`, then recovers and runs the job again.
fn stop_and_resume(
    env: &Env,
    plan: &RepairPlan,
    fault: Fault,
    meanwhile: impl FnOnce(),
) -> RepairPlan {
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(fault));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    meanwhile();
    env.store.recover_jobs(WORKERS).unwrap();
    env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    env.store.repair_plan(plan.id).unwrap()
}

#[test]
fn a_published_fill_replaced_before_its_original_is_disposed_of_ends_the_fill_once_recovered() {
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("combat.zip", |p| {
        write_zip(p, &[("Combat (USA).a26", b"combat")])
    });
    let plan = env.plan();
    let published = env.set().join("Combat (USA).zip");

    let ended = stop_and_resume(&env, &plan, Fault::IngestPublished, || {
        substitute(&published, b"intruder")
    });

    assert!(ended.finished_at.is_some(), "{ended:#?}");
    let fill = ended
        .outcomes
        .iter()
        .find(|o| o.item == "game:Combat (USA)")
        .unwrap();
    assert!(
        !fill.done
            && fill
                .error
                .as_deref()
                .unwrap()
                .contains("no longer the copy"),
        "{fill:?}"
    );
    assert_eq!(std::fs::read(&published).unwrap(), b"intruder");
    assert_eq!(env.ingest_listing(), ["combat.zip"]);
}

fn set_source_policy(env: &Env, format: StorageFormat, delete_originals: bool) {
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.format = format;
    policy.source_sets.delete_originals = delete_originals;
    env.store.set_storage_policy(&policy, "Operator").unwrap();
}

/// The sequence number of the first step of `plan` that `which` picks.
fn step_seq(plan: &RepairPlan, which: impl Fn(&RepairStep) -> bool) -> u32 {
    plan.content
        .steps
        .iter()
        .position(|s| which(&s.step))
        .unwrap_or_else(|| panic!("no such step in {:#?}", plan.content.steps)) as u32
}

#[test]
fn a_conversion_names_the_loose_file_it_reads_beside_the_zip_it_writes() {
    let env = Env::new();
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let pong = item(&plan, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Convert);
    assert_eq!(pong.from, ["Pong (USA).a26"]);
    assert_eq!(pong.path.as_deref(), Some("Pong (USA).zip"));
}

#[test]
fn a_source_set_is_converted_to_loose_and_back_with_each_original_kept() {
    let env = Env::new();
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let to_zip = env.plan();
    assert_eq!(item(&to_zip, "game:Pong (USA)").kind, RepairKind::Convert);
    let zipped = env.approve(&to_zip);
    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Pong (USA).a26.kept",
            "Pong (USA).zip"
        ]
    );
    assert!(is_torrentzip(&env.set().join("Pong (USA).zip")));

    env.run_queued_audit(&zipped);
    set_source_policy(&env, StorageFormat::Loose, false);
    let to_loose = env.plan();
    let pong = item(&to_loose, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Convert);
    assert!(pong.summary.contains("loose"), "{}", pong.summary);
    let adventure_note = to_loose
        .content
        .notes
        .iter()
        .any(|n| n.contains("more than one ROM"));
    assert!(adventure_note, "{:?}", to_loose.content.notes);
    let done = env.approve(&to_loose);
    let listing = env.listing();
    assert!(
        listing.contains(&"Pong (USA).a26".to_string()),
        "{listing:?}"
    );
    assert!(
        !listing.contains(&"Pong (USA).zip".to_string()),
        "{listing:?}"
    );
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).a26")).unwrap(),
        b"pong"
    );
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept.iter().any(|k| k.name == "Pong (USA).zip"), "{kept:?}");

    env.run_queued_audit(&done);
    let report = env.latest_report();
    let pong = report.games.iter().find(|g| g.name == "Pong (USA)");
    assert_eq!(pong.unwrap().status, GameStatus::Complete);
    assert!(
        env.plan().content.items.is_empty(),
        "nothing more to convert"
    );
}

#[test]
fn a_game_with_more_than_one_rom_is_never_stored_loose() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::Loose, false);
    env.put("Adventure (USA).a26", b"adventure");
    env.put("Adventure (USA).txt", b"manual");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let adventure = item(&plan, "game:Adventure (USA)");
    assert_ne!(adventure.kind, RepairKind::Convert);
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("more than one ROM") && n.contains("TorrentZip")),
        "{:?}",
        plan.content.notes
    );
    env.approve(&plan);
    assert!(is_torrentzip(&env.set().join("Adventure (USA).zip")));
}

/// Each member of the TorrentZip at `path`, by name, with its deflated data as stored.
fn deflated_members(path: &Path) -> Vec<(String, Vec<u8>)> {
    let bytes = std::fs::read(path).unwrap();
    let members =
        stage_select_engine::torrentzip::validate(&mut std::io::Cursor::new(&bytes)).unwrap();
    members
        .iter()
        .map(|m| {
            let at = m.offset as usize
                + 30
                + stage_select_engine::torrentzip::encode_name(&m.name)
                    .0
                    .len();
            (
                m.name.clone(),
                bytes[at..at + m.compressed as usize].to_vec(),
            )
        })
        .collect()
}

/// Adventure's ROMs in `Adventure (USA).zip` under Europe's names, deflated at zlib's level 1, so that a member
/// deflated again would differ from one copied.
fn adventure_with_misnamed_members(env: &Env) -> PathBuf {
    let zip = env.set().join("Adventure (USA).zip");
    write_torrentzip_deflated_at(
        &zip,
        &[
            ("Adventure (Europe).a26", b"adventure"),
            ("Adventure (Europe).txt", b"manual"),
        ],
        1,
    );
    zip
}

#[test]
fn a_torrentzip_whose_members_are_misnamed_is_rewritten_by_copying_their_deflated_data() {
    let env = Env::new();
    let zip = adventure_with_misnamed_members(&env);
    let before = deflated_members(&zip);
    let original = std::fs::metadata(&zip).unwrap().len();
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let adventure = item(&plan, "game:Adventure (USA)");
    assert_eq!(adventure.kind, RepairKind::Rename, "{adventure:?}");
    assert_eq!(
        adventure.summary,
        "rename the members of Adventure (USA).zip to the names the DAT gives"
    );
    let sets = env.store.meter().root("sets");
    let done = env.approve(&plan);

    let after = deflated_members(&zip);
    assert_eq!(
        after
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["Adventure (USA).a26", "Adventure (USA).txt"]
    );
    // Each member's deflated data is copied as it was: nothing is deflated again.
    assert_eq!(
        after.iter().map(|(_, data)| data).collect::<Vec<_>>(),
        before.iter().map(|(_, data)| data).collect::<Vec<_>>()
    );
    assert!(is_torrentzip(&zip));
    // The original is read once, with its directory, end records and local headers again, as it is checked to be
    // TorrentZip; the new file is read once, its payloads inflated to verify them as it is hashed whole to stamp it.
    let sets = env.store.meter().root("sets") - sets;
    let new = std::fs::metadata(&zip).unwrap().len();
    let headers: u64 = before
        .iter()
        .map(|(name, _)| 46 + 30 + 2 * name.len() as u64)
        .sum();
    assert_eq!(
        sets.read,
        original + headers + 2 * 44 + 22 + new,
        "{sets:?}"
    );
    // With Delete Originals After Conversion off, the original is kept.
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Adventure (USA)"), GameStatus::Complete);
}

#[test]
fn with_delete_originals_on_a_torrentzip_whose_members_were_renamed_has_its_original_deleted() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    let zip = adventure_with_misnamed_members(&env);
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    assert!(
        plan.content.steps.iter().any(
            |s| matches!(&s.step, RepairStep::Delete { path, .. } if path == "Adventure (USA).zip")
        ),
        "{:#?}",
        plan.content.steps
    );
    let done = env.approve(&plan);

    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    assert_eq!(
        env.listing(),
        [".stage-select/marker", "Adventure (USA).zip"]
    );
    assert!(is_torrentzip(&zip));
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Adventure (USA)")
        .unwrap();
    assert!(
        outcome
            .detail
            .iter()
            .any(|d| d
                .contains("Adventure (USA).zip was deleted once its converted file was verified")),
        "{outcome:?}"
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Adventure (USA)"), GameStatus::Complete);
}

#[test]
fn a_misnamed_torrentzip_with_misnamed_members_is_renamed_and_its_original_deleted_once_verified() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    write_torrentzip(
        &env.set().join("Pong (Europe).zip"),
        &[("Pong (Europe).a26", b"pong")],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let pong = item(&plan, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Rename, "{pong:?}");
    assert_eq!(
        pong.summary,
        "rename Pong (Europe).zip to Pong (USA).zip, and its members to the names the DAT gives"
    );
    let done = env.approve(&plan);

    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).zip"]);
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        outcome.detail.iter().any(|d| d.contains("was deleted")),
        "{outcome:?}"
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Pong (USA)"), GameStatus::Complete);
}

#[test]
fn a_torrentzip_renamed_member_by_member_whose_new_file_breaks_keeps_its_original() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    let zip = adventure_with_misnamed_members(&env);
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let publish = step_seq(&plan, |s| matches!(s, RepairStep::Publish { .. }));
    let set = env.set();
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStepDone(publish) {
            // The new file is damaged once it is in place, before the original is deleted.
            let path = set.join("Adventure (USA).zip");
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[30 + "Adventure (USA).a26".len()] ^= 0xFF;
            std::fs::write(&path, bytes).unwrap();
        }
    })));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);
    env.store.hook_faults(None);

    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(
        kept.len(),
        1,
        "the original stays in the kept files: {kept:?}"
    );
    assert!(zip.exists());
}

/// Runs the repair of Adventure's misnamed members, `plan`, with a folder made at `Adventure (USA).zip` once the
/// original is kept aside, so that the new file can't be put in place; `hook` sees every other fault. Returns the
/// repair as it ended.
fn renamed_members_blocked(
    env: &Env,
    plan: &RepairPlan,
    hook: impl Fn(Fault, u32) + Send + Sync + 'static,
) -> RepairPlan {
    let keep = step_seq(
        plan,
        |s| matches!(s, RepairStep::Keep { path, .. } if path == "Adventure (USA).zip"),
    );
    let publish = step_seq(plan, |s| matches!(s, RepairStep::Publish { .. }));
    assert!(keep < publish, "{:#?}", plan.content.steps);
    let zip = env.set().join("Adventure (USA).zip");
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStepDone(keep) {
            std::fs::create_dir(&zip).unwrap();
        }
        hook(at, publish);
    })));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    if ran.is_err() {
        env.store.hook_faults(None);
        env.store.recover_jobs(WORKERS).unwrap();
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    }
    env.store.hook_faults(None);
    env.store.fulfil_repair_audits().unwrap();
    env.store.repair_plan(plan.id).unwrap()
}

/// The outcome of Adventure in `done`, which failed as its new file could not be put in place.
fn adventure_failed(done: &RepairPlan) -> &RepairOutcome {
    assert!(done.finished_at.is_some(), "{done:?}");
    let outcome = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Adventure (USA)")
        .unwrap();
    assert!(!outcome.done, "{outcome:?}");
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|e| e.contains("could not be put in place")),
        "{outcome:?}"
    );
    outcome
}

#[test]
fn a_torrentzip_whose_renamed_members_cant_be_put_in_place_has_its_original_put_back() {
    for delete_originals in [false, true] {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::TorrentZip, delete_originals);
        let zip = adventure_with_misnamed_members(&env);
        let original = std::fs::read(&zip).unwrap();
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let blocker = zip.clone();
        // The folder in the way is gone once the publish has failed, so the original can go back.
        let done = renamed_members_blocked(&env, &plan, move |at, publish| {
            if at == Fault::RepairPublishFailed(publish) {
                std::fs::remove_dir(&blocker).unwrap();
            }
        });

        let outcome = adventure_failed(&done);
        assert_eq!(std::fs::read(&zip).unwrap(), original, "{outcome:?}");
        assert!(
            outcome
                .detail
                .iter()
                .any(|d| d.contains("Adventure (USA).zip was put back")),
            "{outcome:?}"
        );
        // Only the new file that could not be put in place is kept.
        let kept = env.store.source_kept_files("Alpha").unwrap();
        assert_eq!(kept.len(), 1, "{kept:#?}");
        assert!(
            kept[0].reason.contains("could not be put in place"),
            "{kept:#?}"
        );

        env.run_queued_audit(&done);
        let again = env.plan();
        let adventure = item(&again, "game:Adventure (USA)");
        assert_eq!(adventure.kind, RepairKind::Rename, "{adventure:?}");
        let done = env.approve(&again);
        env.run_queued_audit(&done);
        assert_eq!(status_of(&env, "Adventure (USA)"), GameStatus::Complete);
        assert!(is_torrentzip(&zip));
    }
}

#[test]
fn an_original_put_back_as_a_stop_cut_short_is_recorded_put_back_on_recovery() {
    let env = Env::new();
    let zip = adventure_with_misnamed_members(&env);
    let original = std::fs::read(&zip).unwrap();
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let blocker = zip.clone();
    let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop = stopped.clone();
    // The service stops once the original is renamed back, before that is recorded.
    let done = renamed_members_blocked(&env, &plan, move |at, publish| {
        if at == Fault::RepairPublishFailed(publish) {
            std::fs::remove_dir(&blocker).unwrap();
        } else if at == Fault::RepairPutBack(publish) {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
            panic!("stopped");
        }
    });

    assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
    adventure_failed(&done);
    assert_eq!(std::fs::read(&zip).unwrap(), original);
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert!(
        kept.iter()
            .all(|k| k.name != "Adventure (USA).zip"
                || k.reason.contains("could not be put in place")),
        "{kept:#?}"
    );
    env.run_queued_audit(&done);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Adventure (USA)"), GameStatus::Complete);
}

#[test]
fn an_original_that_cant_be_put_back_stays_kept_and_the_outcome_says_where() {
    let env = Env::new();
    let zip = adventure_with_misnamed_members(&env);
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let done = renamed_members_blocked(&env, &plan, |_, _| {});

    let outcome = adventure_failed(&done);
    let kept = env.store.source_kept_files("Alpha").unwrap();
    let original = kept
        .iter()
        .find(|k| !k.reason.contains("could not be put in place"))
        .unwrap_or_else(|| panic!("{kept:#?}"));
    let at = format!(
        ".stage-select/retained/{}/{}",
        original.generation, original.kept_name
    );
    assert!(env.set().join(&at).is_file());
    assert!(
        outcome
            .detail
            .iter()
            .any(|d| d.contains("could not be put back") && d.contains(&at)),
        "{outcome:?}"
    );
    assert!(zip.is_dir());
}

#[test]
fn a_misnamed_loose_file_is_renamed_into_place_with_nothing_written_or_kept() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::Loose, false);
    env.put("Pong (Europe).a26", b"pong");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let pong = item(&plan, "game:Pong (USA)");
    assert_eq!(pong.kind, RepairKind::Rename, "{pong:?}");
    assert_eq!(pong.summary, "rename Pong (Europe).a26 to Pong (USA).a26");
    let steps: Vec<&RepairStep> = plan
        .content
        .steps
        .iter()
        .filter(|s| s.item == "game:Pong (USA)")
        .map(|s| &s.step)
        .collect();
    assert!(
        matches!(steps.as_slice(), [RepairStep::Rename { from, to, loose: true, .. }]
            if from == "Pong (Europe).a26" && to == "Pong (USA).a26"),
        "{steps:#?}"
    );
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // Nothing is written, nor read again: the Game is renamed as the Audit read it.
    let sets = env.store.meter().root("sets") - sets;
    assert_eq!((sets.written, sets.files_written), (0, 0), "{sets:?}");
    assert_eq!((sets.read, sets.files_read), (0, 0), "{sets:?}");
    assert_eq!(stage_select_store::payload_read() - hashed, 0);
    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).a26"]);
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).a26")).unwrap(),
        b"pong"
    );
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Pong (USA)"), GameStatus::Complete);
}

#[test]
fn a_misnamed_loose_file_changed_while_its_rename_is_queued_leaves_the_file_at_its_name_in_place() {
    // Before the keep of the file at the name starts, and when a stop left it moving with that file still there.
    for stopped in [false, true] {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::Loose, false);
        env.put("Pong (Europe).a26", b"pong");
        env.put("Pong (USA).a26", b"not pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let keep = plan.content.steps.iter().position(
            |s| matches!(&s.step, RepairStep::Keep { path, .. } if path == "Pong (USA).a26"),
        );
        assert!(
            keep.is_some()
                && plan
                    .content
                    .steps
                    .iter()
                    .any(|s| matches!(&s.step, RepairStep::Rename { from, to, .. }
                    if from == "Pong (Europe).a26" && to == "Pong (USA).a26")),
            "{:#?}",
            plan.content.steps
        );
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        if stopped {
            let db =
                rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
            db.execute(
                "UPDATE repair_steps SET state = 'moving' WHERE plan_id = ?1 AND seq = ?2",
                rusqlite::params![plan.id, keep.unwrap() as i64],
            )
            .unwrap();
        }

        // While the repair is queued, the file to be renamed changes.
        env.put("Pong (Europe).a26", b"pong, changed");
        env.run_repair_job(&approved);

        assert_eq!(
            std::fs::read(env.set().join("Pong (USA).a26")).unwrap(),
            b"not pong",
            "stopped: {stopped}: the file at the name is never set aside for a rename that cannot happen"
        );
        assert_eq!(
            std::fs::read(env.set().join("Pong (Europe).a26")).unwrap(),
            b"pong, changed"
        );
        assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(
            done.outcomes.iter().any(|o| !o.done
                && o.detail.iter().any(|d| d.contains(
                    "Pong (Europe).a26 changed since the plan was made; it was left as it is"
                ))),
            "{:#?}",
            done.outcomes
        );
    }
}

#[test]
fn a_systems_own_format_beats_the_default() {
    let env = Env::new();
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.format = StorageFormat::Loose;
    policy.source_sets.systems.insert(
        "No-Intro/Test - System".into(),
        SystemStorage {
            format: Some(StorageFormat::TorrentZip),
            delete_originals: None,
            ..Default::default()
        },
    );
    env.store.set_storage_policy(&policy, "Operator").unwrap();
    write_zip(
        &env.set().join("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    env.put("Yars (USA).a26", b"yars");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    assert_eq!(item(&plan, "game:Yars (USA)").kind, RepairKind::Convert);
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Repack);
    env.approve(&plan);
    assert!(is_torrentzip(&env.set().join("Yars (USA).zip")));
    assert!(is_torrentzip(&env.set().join("Pong (USA).zip")));
}

#[test]
fn a_plan_made_before_the_storage_policy_changed_is_refused() {
    let env = Env::new();
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    set_source_policy(&env, StorageFormat::Loose, false);

    let refused = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS);

    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains("storage policy")),
        "{refused:?}"
    );
}

#[test]
fn with_delete_originals_on_an_original_is_deleted_once_its_converted_file_verifies() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    assert!(
        plan.content
            .steps
            .iter()
            .any(|s| matches!(s.step, RepairStep::Delete { .. })),
        "{:#?}",
        plan.content.steps
    );
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // Each read of the Repair Job is counted to the source set's root. The original's four bytes are read once, as
    // the new ZIP is written from them: the descriptor that read them, held through the rename that keeps the
    // original aside, the rename into `.deleting` and the unlink, stands in for any later read. The new ZIP is read
    // once, checked and hashed whole to stamp it in one pass; then the descriptor that wrote it, held through its
    // publish, proves it before the original is set aside and before it is deleted.
    let sets = env.store.meter().root("sets") - sets;
    let zip = std::fs::metadata(env.set().join("Pong (USA).zip"))
        .unwrap()
        .len();
    assert_eq!(sets.read, zip + b"pong".len() as u64);
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        sets.read,
        "bytes read on this thread, every one of them counted to the source set's root"
    );

    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).zip"]);
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    let pong = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        pong.detail.iter().any(|d| d.contains("was deleted")),
        "{pong:?}"
    );
}

#[test]
fn with_delete_originals_on_a_zip_converted_loose_reads_its_new_file_once() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let zipped = env.approve(&env.plan());
    env.run_queued_audit(&zipped);
    set_source_policy(&env, StorageFormat::Loose, true);
    let plan = env.plan();
    let extracted = extraction_read(&env, &plan, "Pong (USA).zip");
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // Each read of the Repair Job is counted to the source set's root. The ZIP is read as once extracting from it
    // reads it, as the loose file is written. The loose file is read once, verified and stamped in one pass, then
    // proven by the descriptor that staged it, held through its publish.
    let sets = env.store.meter().root("sets") - sets;
    assert_eq!(sets.read, extracted + b"pong".len() as u64);
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        sets.read,
        "bytes read on this thread, every one of them counted to the source set's root"
    );
    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).a26"]);
    let pong = item_outcome(&done, "game:Pong (USA)");
    assert!(
        pong.detail.iter().any(|d| d.contains("was deleted")),
        "{pong:?}"
    );
}

#[test]
fn a_zip_extracted_to_a_loose_folder_reads_each_track_once() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    env.audit(AuditEvidence::Full);
    set_disc_policy(&env, StorageFormat::TorrentZip, true);
    let zipped = env.approve(&env.plan());
    env.run_queued_audit(&zipped);
    set_disc_policy(&env, StorageFormat::LooseFolder, true);
    let plan = env.plan();
    let extracted = extraction_read(&env, &plan, "Quest (USA).zip");
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // The ZIP is read as once extracting every track from it reads it. Each track is read once, verified and stamped
    // in one pass, then proven by the descriptor that staged it, held through its publish.
    let sets = env.store.meter().root("sets") - sets;
    let tracks: u64 = quest.iter().map(|r| r.payload.len() as u64).sum();
    assert_eq!(sets.read, extracted + tracks);
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        sets.read,
        "bytes read on this thread, every one of them counted to the source set's root"
    );
    let outcome = item_outcome(&done, "game:Quest (USA)");
    assert!(
        outcome.detail.iter().any(|d| d.contains("was deleted")),
        "{outcome:?}"
    );
}

/// The bytes of `zip` in the source set read to extract, in one pass, every ROM `plan`'s Build steps write loose
/// from it, into files outside any root.
fn extraction_read(env: &Env, plan: &RepairPlan, zip: &str) -> u64 {
    let roms: Vec<_> = plan
        .content
        .steps
        .iter()
        .filter_map(|s| match &s.step {
            RepairStep::Build { roms, .. } => Some(roms.iter()),
            _ => None,
        })
        .flatten()
        .filter(|r| r.from == zip)
        .map(|r| (r.rom.clone(), r.member.clone().unwrap()))
        .collect();
    let out = tempfile::tempdir().unwrap();
    let dests: Vec<std::fs::File> = (0..roms.len())
        .map(|i| std::fs::File::create_new(out.path().join(i.to_string())).unwrap())
        .collect();
    let job = env.store.meter().job(-436);
    stage_select_engine::build::write_loose_members(
        &dests.iter().collect::<Vec<_>>(),
        &roms
            .iter()
            .map(|(r, m)| (r, m.as_str()))
            .collect::<Vec<_>>(),
        &std::fs::File::open(env.set().join(zip)).unwrap(),
        &job.tally(Some("probe")),
        &Default::default(),
    )
    .unwrap();
    env.store.meter().end(-436).unwrap().counted.read
}

fn item_outcome<'a>(
    plan: &'a RepairPlan,
    item: &str,
) -> &'a stage_select_api::repair::RepairOutcome {
    plan.outcomes.iter().find(|o| o.item == item).unwrap()
}

#[test]
fn an_original_written_to_while_its_conversion_holds_it_is_never_deleted() {
    // Written to, its bytes and stamps put back, at each point between the Repair's one read of it and its unlink:
    // once its converted file is staged, before the rename that keeps it aside; before the rename into `.deleting`;
    // and before the unlink.
    for at in ["keep", "delete move", "unlink"] {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::TorrentZip, true);
        env.put("Pong (USA).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let build = step_seq(&plan, |s| matches!(s, RepairStep::Build { .. }));
        let set = env.set();
        let written = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let once = written.clone();
        env.store
            .hook_faults(Some(std::sync::Arc::new(move |fault| {
                let retained = set.join(".stage-select/retained");
                let path = match (at, fault) {
                    ("keep", Fault::RepairStaged(seq)) if seq == build => {
                        set.join("Pong (USA).a26")
                    }
                    ("delete move", Fault::SourceKeptSynced(_)) => {
                        retained.join("1/Pong (USA).a26.kept")
                    }
                    ("unlink", Fault::SourceKeptMoved(_)) => {
                        match std::fs::read_dir(retained.join(".deleting"))
                            .unwrap()
                            .next()
                        {
                            Some(slot) => slot.unwrap().path(),
                            None => return,
                        }
                    }
                    _ => return,
                };
                if path.is_file() && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    rewrite_unnoticed(&path, &std::fs::read(&path).unwrap());
                }
            })));

        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.run_repair_job(&approved);
        let done = env.store.repair_plan(plan.id).unwrap();

        assert!(written.load(std::sync::atomic::Ordering::SeqCst), "{at}");
        let pong = done
            .outcomes
            .iter()
            .find(|o| o.item == "game:Pong (USA)")
            .unwrap();
        assert!(
            !pong.detail.iter().any(|d| d.contains("was deleted")),
            "{at}: {pong:?}"
        );
        let listing = env.listing();
        let kept = listing
            .iter()
            .any(|p| p == ".stage-select/retained/1/Pong (USA).a26.kept");
        let in_place = listing.iter().any(|p| p == "Pong (USA).a26");
        assert!(kept || in_place, "{at}: {listing:?}");
        let original = match kept {
            true => env
                .set()
                .join(".stage-select/retained/1/Pong (USA).a26.kept"),
            false => env.set().join("Pong (USA).a26"),
        };
        assert_eq!(std::fs::read(original).unwrap(), b"pong", "{at}");
    }
}

#[test]
fn an_original_that_changed_after_it_was_converted_is_kept() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let delete = step_seq(&plan, |s| matches!(s, RepairStep::Delete { .. }));
    let kept = env
        .set()
        .join(".stage-select/retained/1/Pong (USA).a26.kept");
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::ConversionVerified(delete) {
            write_file(&kept, b"pong, changed");
        }
    })));

    let done = env.approve(&plan);

    let listing = env.listing();
    assert!(
        listing.contains(&".stage-select/retained/1/Pong (USA).a26.kept".to_string()),
        "{listing:?}"
    );
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
    let pong = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        pong.detail
            .iter()
            .any(|d| d.contains("stays in the kept files")),
        "{pong:?}"
    );
}

#[test]
fn an_original_whose_converted_file_does_not_verify_is_kept() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let delete = step_seq(&plan, |s| matches!(s, RepairStep::Delete { .. }));
    let target = env.set().join("Pong (USA).zip");
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStepDone(delete - 1) {
            write_file(&target, b"not a zip");
        }
    })));

    let done = env.approve(&plan);

    let listing = env.listing();
    assert!(
        listing.contains(&".stage-select/retained/1/Pong (USA).a26.kept".to_string()),
        "{listing:?}"
    );
    let pong = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Pong (USA)")
        .unwrap();
    assert!(
        pong.detail.iter().any(|d| d.contains("did not verify")),
        "{pong:?}"
    );
}

#[test]
fn an_original_whose_converted_file_does_not_verify_before_it_is_set_aside_stays_in_place() {
    for delete_originals in [true, false] {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::TorrentZip, delete_originals);
        env.put("Pong (USA).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        assert_eq!(
            plan.content
                .steps
                .iter()
                .any(|s| matches!(s.step, RepairStep::Delete { .. })),
            delete_originals
        );
        let publish = step_seq(&plan, |s| matches!(s, RepairStep::Publish { .. }));
        let target = env.set().join("Pong (USA).zip");
        env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
            if at == Fault::RepairStepDone(publish) {
                write_file(&target, b"not a zip");
            }
        })));

        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.run_repair_job(&approved);

        // Every converted file is verified before the original is set aside, so the original stays where it is.
        assert_converted_unverified_left_in_place(&env, plan.id);
    }
}

#[test]
fn a_conversion_stopped_once_its_new_file_is_in_place_leaves_the_original_if_that_file_changed() {
    for delete_originals in [true, false] {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::TorrentZip, delete_originals);
        env.put("Pong (USA).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let publish = step_seq(&plan, |s| matches!(s, RepairStep::Publish { .. }));
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.store.inject_fault(Some(Fault::RepairStepDone(publish)));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.run_repair_job(&approved)
        }));
        assert!(ran.is_err(), "{ran:?}");
        env.store.inject_fault(None);
        write_file(&env.set().join("Pong (USA).zip"), b"not a zip");

        let recovered = env.store.recover_jobs(WORKERS).unwrap();
        let requeued = recovered.first().and_then(|r| r.requeued.clone()).unwrap();
        assert_eq!(requeued.repair, Some(plan.id));
        env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

        assert_converted_unverified_left_in_place(&env, plan.id);
    }
}

#[test]
fn with_delete_originals_off_an_original_is_kept_once_its_converted_file_verifies_read_once() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, false);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // The original is read once, as the new ZIP is written from it. The new ZIP is read once, checked and hashed
    // whole to stamp it in one pass; then the descriptor that wrote it, held through its publish, proves it before
    // the original is set aside, with nothing read again.
    let sets = env.store.meter().root("sets") - sets;
    let zip = std::fs::metadata(env.set().join("Pong (USA).zip"))
        .unwrap()
        .len();
    assert_eq!(sets.read, zip + b"pong".len() as u64);
    assert_eq!(stage_select_store::payload_read() - hashed, sets.read);
    assert!(
        env.listing()
            .contains(&".stage-select/retained/1/Pong (USA).a26.kept".to_string()),
        "{:?}",
        env.listing()
    );
    assert!(item_outcome(&done, "game:Pong (USA)").done, "{done:#?}");
}

/// The original Pong stayed where it was, nothing was kept aside, and its outcome says its converted file did not
/// verify, as it is no longer the file written.
fn assert_converted_unverified_left_in_place(env: &Env, plan: i64) {
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).a26")).ok(),
        Some(b"pong".to_vec()),
        "{:?}",
        env.listing()
    );
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    let done = env.store.repair_plan(plan).unwrap();
    let pong = item_outcome(&done, "game:Pong (USA)");
    assert_eq!(
        pong.error.as_deref(),
        Some(
            "Pong (USA).a26 was left as it is, since its converted file did not verify: Pong (USA).zip is no \
             longer the file written"
        ),
        "{pong:?}"
    );
}

#[test]
fn a_conversion_the_service_stopped_in_ends_with_its_original_deleted_or_kept() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::TorrentZip, true);
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let delete = step_seq(&plan, |s| matches!(s, RepairStep::Delete { .. }));
    let stops = [
        Fault::ConversionVerified(delete),
        Fault::SourceKeptSynced(1),
        Fault::SourceKeptMoved(1),
        Fault::RepairStepDone(delete),
    ];
    drop(env);
    for stop in stops {
        let env = Env::new();
        set_source_policy(&env, StorageFormat::TorrentZip, true);
        env.put("Pong (USA).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        env.store.inject_fault(Some(stop));
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            env.run_repair_job(&approved)
        }));
        assert!(ran.is_err(), "{stop:?}: {ran:?}");
        env.store.inject_fault(None);

        let recovered = env.store.recover_jobs(WORKERS).unwrap();
        if let Some(requeued) = recovered.first().and_then(|r| r.requeued.clone()) {
            assert_eq!(requeued.repair, Some(plan.id), "{stop:?}");
            let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
            assert_eq!(ended.state, JobState::Succeeded, "{stop:?}: {ended:?}");
        }
        env.store.fulfil_repair_audits().unwrap();
        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{stop:?}");
        assert!(done.outcomes.iter().all(|o| o.done), "{stop:?}: {done:#?}");
        assert_eq!(
            env.listing(),
            [".stage-select/marker", "Pong (USA).zip"],
            "{stop:?}"
        );
        assert!(
            env.store.source_kept_files("Alpha").unwrap().is_empty(),
            "{stop:?}"
        );
    }
}

#[test]
fn a_conversion_whose_new_file_finds_its_name_taken_leaves_the_original_in_place() {
    let env = Env::new();
    env.put("Pong (USA).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let build = step_seq(&plan, |s| matches!(s, RepairStep::Build { .. }));
    let publish = step_seq(&plan, |s| matches!(s, RepairStep::Publish { .. }));
    let keep = step_seq(&plan, |s| matches!(s, RepairStep::Keep { .. }));
    assert!(publish < keep, "the new file is put in place first");
    let target = env.set().join("Pong (USA).zip");
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStaged(build) {
            write_file(&target, b"someone else's");
        }
    })));

    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);

    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).a26")).ok(),
        Some(b"pong".to_vec()),
        "the original stays where it was: {:?}",
        env.listing()
    );
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).zip")).unwrap(),
        b"someone else's"
    );
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert!(kept.iter().all(|k| k.name != "Pong (USA).a26"), "{kept:?}");
}

#[test]
fn a_conversion_keeps_an_approved_occupant_of_its_new_name_aside_before_it_puts_the_new_file_in_place()
 {
    let env = Env::new();
    env.put("Pong (USA).a26", b"pong");
    write_zip(&env.set().join("Pong (USA).zip"), &[("notes.txt", b"mine")]);
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Convert);
    let publish = step_seq(&plan, |s| matches!(s, RepairStep::Publish { .. }));
    let occupant = step_seq(
        &plan,
        |s| matches!(s, RepairStep::Keep { path, .. } if path == "Pong (USA).zip"),
    );
    let original = step_seq(
        &plan,
        |s| matches!(s, RepairStep::Keep { path, .. } if path == "Pong (USA).a26"),
    );
    assert!(
        occupant < publish && publish < original,
        "{:#?}",
        plan.content.steps
    );

    env.approve(&plan);

    assert_eq!(
        env.listing(),
        [
            ".stage-select/marker",
            ".stage-select/retained/1/Pong (USA).a26.kept",
            ".stage-select/retained/1/Pong (USA).zip.kept",
            "Pong (USA).zip"
        ]
    );
    assert!(is_torrentzip(&env.set().join("Pong (USA).zip")));
    let kept: std::collections::BTreeSet<String> = env
        .store
        .source_kept_files("Alpha")
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(
        kept,
        std::collections::BTreeSet::from(["Pong (USA).a26".into(), "Pong (USA).zip".into()])
    );
}

#[test]
fn an_ingest_fill_into_a_loose_source_set_is_stored_loose() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::Loose, false);
    env.audit(AuditEvidence::Full);
    env.ingest("pong.a26", |p| write_file(p, b"pong"));
    env.ingest("combat.zip", |p| {
        write_zip(p, &[("Combat (USA).a26", b"combat")])
    });

    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Fill);
    assert_eq!(item(&plan, "game:Combat (USA)").kind, RepairKind::Fill);
    let done = env.approve(&plan);

    assert_eq!(
        env.listing(),
        [".stage-select/marker", "Combat (USA).a26", "Pong (USA).a26"]
    );
    assert_eq!(
        std::fs::read(env.set().join("Combat (USA).a26")).unwrap(),
        b"combat"
    );
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1, "the zip is kept; the loose file was moved");
    assert_eq!(kept[0].name, "combat.zip");
    env.run_queued_audit(&done);
    let report = env.latest_report();
    for game in ["Pong (USA)", "Combat (USA)"] {
        let found = report.games.iter().find(|g| g.name == game);
        assert_eq!(found.unwrap().status, GameStatus::Complete, "{game}");
    }
}

#[test]
fn a_source_sets_summary_shows_its_latest_audit_and_the_repair_open_on_it() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    let summary = |env: &Env| {
        env.store
            .source_set_summaries()
            .unwrap()
            .into_iter()
            .find(|s| s.set.name == "Alpha")
            .unwrap()
    };
    assert_eq!(summary(&env).latest, None, "never audited");
    env.audit(AuditEvidence::Full);
    let audited = summary(&env);
    let latest = audited.latest.expect("its audit").id;
    assert_eq!(audited.repair, None);

    let older = env.plan();
    let plan = env.plan();
    let open = summary(&env).repair.expect("a proposed repair is open");
    assert_eq!(
        (open.id, open.audit, open.approved),
        (plan.id, latest, false)
    );

    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let open = summary(&env).repair.expect("an approved repair is open");
    assert_eq!(
        (open.id, open.approved, open.job),
        (plan.id, true, approved.job)
    );
    assert_ne!(open.id, older.id);

    env.run_repair_job(&approved);
    env.store.fulfil_repair_audits().unwrap();
    assert_eq!(
        summary(&env).repair,
        None,
        "a finished repair isn't open, and neither is the plan it was approved over"
    );
}

#[test]
fn a_stat_walk_never_holds_a_source_set_against_a_repair_and_waits_for_it() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let walk = env.store.enqueue_stat_walk("Alpha", "Operator").unwrap();
    let plan = env.plan();

    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let repair = env.store.claim_job().unwrap().unwrap();
    assert_eq!(Some(repair.id), approved.job, "the repair goes first");
    assert_eq!(
        env.store.claim_job().unwrap(),
        None,
        "the walk waits while the repair runs"
    );
    env.store.run_repair_job(repair.id, None).unwrap();
    env.store.fulfil_repair_audits().unwrap();
    let audit = env.store.claim_job().unwrap().unwrap();
    assert_eq!(
        audit.kind,
        JobKind::Audit,
        "the audit the repair owes first"
    );
    env.store.run_audit_job(audit.id, None).unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, walk.id);
}

#[test]
fn a_running_stat_walk_stops_for_a_repair_and_records_nothing() {
    let env = Env::new();
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let walk = env.store.enqueue_stat_walk("Alpha", "Operator").unwrap();
    env.store.claim_job().unwrap().unwrap();
    let plan = env.plan();
    env.store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.put("new.bin", b"new");

    let ended = env.store.run_stat_walk_job(walk.id).unwrap();

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert!(ended.error.unwrap().contains("repair or build"));
    assert_eq!(env.store.stat_walks("Alpha").unwrap(), []);
    assert_eq!(env.store.source_set("Alpha").unwrap().stale, []);
}

/// Runs `call`, and `act` on another thread once `call` reaches `fault`. `call` goes on once `act` returns, or once
/// `act` waits for `call`'s change to what is registered to finish.
fn race<A: Send, B: Send>(
    store: &Store,
    fault: Fault,
    call: impl FnOnce() -> A + Send,
    act: impl FnOnce() -> B + Send,
) -> (A, B) {
    let (reached, wait) = std::sync::mpsc::channel();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let resumed = std::sync::Mutex::new(resumed);
    let waiting = resume.clone();
    store.hook_faults(Some(std::sync::Arc::new(move |f| {
        if f == fault {
            let _ = reached.send(());
            resumed
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(60))
                .expect("act returned or waited for call");
        } else if f == Fault::LifecycleWaiting {
            let _ = waiting.send(());
        }
    })));
    let out = std::thread::scope(|s| {
        let calling = s.spawn(call);
        wait.recv().unwrap();
        let acted = s.spawn(act).join().unwrap();
        let _ = resume.send(());
        (calling.join().unwrap(), acted)
    });
    store.hook_faults(None);
    out
}

#[test]
fn an_approved_fill_holds_its_ingest_folder_against_unregistering() {
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("pong.a26", |p| write_file(p, b"pong"));
    let plan = env.plan();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    let refused = env.store.unregister_ingest_folder("in");
    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains("repair")),
        "{refused:?}"
    );
    let ended = env.run_repair_job(&approved);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(env.ingest_listing().is_empty());
}

#[test]
fn a_repair_is_refused_when_stage_select_is_stopped_changing_its_source_set_while_it_is_being_approved()
 {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();

    let (approved, edited) = race(
        &env.store,
        Fault::RepairApproving,
        || {
            env.store
                .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        },
        || env.store.set_repairs_may_change("Alpha", false, "Operator"),
    );

    assert!(edited.unwrap().voided.is_empty());
    assert!(
        matches!(&approved, Err(Error::Conflict(why)) if why.contains("roots changed")),
        "{approved:?}"
    );
    assert!(env.store.claim_job().unwrap().is_none(), "nothing queued");
}

#[test]
fn a_fill_is_refused_when_its_ingest_folder_is_registered_anew_while_the_repair_is_being_approved()
{
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("pong.a26", |p| write_file(p, b"pong"));
    let plan = env.plan();

    let (approved, ()) = race(
        &env.store,
        Fault::RepairApproving,
        || {
            env.store
                .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        },
        || {
            env.store.unregister_ingest_folder("in").unwrap();
            env.store.register_ingest_folder("in").unwrap();
        },
    );

    assert!(
        matches!(&approved, Err(Error::Conflict(why)) if why.contains("unregistered")),
        "{approved:?}"
    );
    assert!(env.store.claim_job().unwrap().is_none(), "nothing queued");
    assert_eq!(env.ingest_listing(), ["pong.a26"]);
}

const DISC_SYSTEM: &str = "Redump/Test - System";

/// A Redump DAT of disc games: one of two tracks, a game on two discs, and a disc with no tracks of its own.
fn disc_games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        ("Quest (USA)", disc("Quest (USA)", 3, 70_000, 1)),
        (
            "Saga (USA) (Disc 1)",
            disc("Saga (USA) (Disc 1)", 1, 9_000, 20),
        ),
        (
            "Saga (USA) (Disc 2)",
            disc("Saga (USA) (Disc 2)", 1, 9_000, 30),
        ),
    ]
}

fn disc_of(game: &str) -> Vec<RomSpec> {
    disc_games()
        .into_iter()
        .find(|(name, _)| *name == game)
        .unwrap()
        .1
}

/// Sets the storage policy's format for the disc system's Source Sets.
fn set_disc_policy(env: &Env, format: StorageFormat, delete_originals: bool) {
    let mut policy = env.store.storage_policy().unwrap();
    policy.source_sets.systems.insert(
        DISC_SYSTEM.into(),
        SystemStorage {
            format: Some(format),
            delete_originals: Some(delete_originals),
            ..Default::default()
        },
    );
    env.store.set_storage_policy(&policy, "Operator").unwrap();
}

fn status_of(env: &Env, game: &str) -> GameStatus {
    env.latest_report()
        .games
        .iter()
        .find(|g| g.name == game)
        .unwrap_or_else(|| panic!("no game {game}"))
        .status
}

#[test]
fn a_disc_systems_loose_tracks_are_moved_into_loose_folders_by_default() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    for r in &quest {
        env.put(r.name, &r.payload);
    }
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let item = item(&plan, "game:Quest (USA)");
    assert_eq!(item.kind, RepairKind::Rename, "{item:?}");
    assert!(
        item.summary.contains("into Quest (USA)/"),
        "{}",
        item.summary
    );
    let done = env.approve(&plan);

    let mut wanted = vec![".stage-select/marker".to_string()];
    wanted.extend(quest.iter().map(|r| format!("Quest (USA)/{}", r.name)));
    wanted.sort();
    assert_eq!(env.listing(), wanted);
    for r in &quest {
        assert_eq!(
            std::fs::read(env.set().join("Quest (USA)").join(r.name)).unwrap(),
            r.payload
        );
    }
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
    assert!(
        !env.plan()
            .content
            .items
            .iter()
            .any(|i| i.key == "game:Quest (USA)"),
        "a loose folder as the DAT names it is left as it is"
    );
}

#[test]
fn a_loose_folder_whose_files_are_misnamed_is_renamed_file_by_file() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    let misnamed = |name: &str| name.replace("Quest (USA)", "Quest (Europe)");
    for r in &quest {
        env.put(&format!("Quest (USA)/{}", misnamed(r.name)), &r.payload);
    }
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let item = item(&plan, "game:Quest (USA)");
    assert_eq!(item.kind, RepairKind::Rename, "{item:?}");
    assert_eq!(
        item.summary,
        "move Quest (USA)/Quest (Europe) (Track 1).bin, Quest (USA)/Quest (Europe) (Track 2).bin, \
         Quest (USA)/Quest (Europe) (Track 3).bin, Quest (USA)/Quest (Europe).cue into Quest (USA)/"
    );
    let steps: Vec<&RepairStep> = plan
        .content
        .steps
        .iter()
        .filter(|s| s.item == "game:Quest (USA)")
        .map(|s| &s.step)
        .collect();
    assert_eq!(steps.len(), quest.len(), "{steps:#?}");
    for r in &quest {
        let (from, to) = (
            format!("Quest (USA)/{}", misnamed(r.name)),
            format!("Quest (USA)/{}", r.name),
        );
        assert!(
            steps.iter().any(
                |s| matches!(s, RepairStep::Rename { from: f, to: t, loose: true, .. }
                if *f == from && *t == to)
            ),
            "{from}: {steps:#?}"
        );
    }
    let sets = env.store.meter().root("sets");
    let hashed = stage_select_store::payload_read();
    let done = env.approve(&plan);

    // Nothing is written, nor read again: each file is renamed as the Audit read it.
    let sets = env.store.meter().root("sets") - sets;
    assert_eq!((sets.written, sets.files_written), (0, 0), "{sets:?}");
    assert_eq!((sets.read, sets.files_read), (0, 0), "{sets:?}");
    assert_eq!(stage_select_store::payload_read() - hashed, 0);
    let mut wanted = vec![".stage-select/marker".to_string()];
    wanted.extend(quest.iter().map(|r| format!("Quest (USA)/{}", r.name)));
    wanted.sort();
    assert_eq!(env.listing(), wanted);
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_loose_folders_rename_names_only_the_files_it_moves() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    // The tracks are misnamed; the cue sheet is already under its own name.
    for r in &quest {
        let name = match r.name.ends_with(".cue") {
            true => r.name.to_owned(),
            false => r.name.replace("Quest (USA)", "Quest (Europe)"),
        };
        env.put(&format!("Quest (USA)/{name}"), &r.payload);
    }
    env.audit(AuditEvidence::Full);

    let plan = env.plan();

    let item = item(&plan, "game:Quest (USA)");
    assert_eq!(item.kind, RepairKind::Rename, "{item:?}");
    assert_eq!(
        item.summary,
        "move Quest (USA)/Quest (Europe) (Track 1).bin, Quest (USA)/Quest (Europe) (Track 2).bin, \
         Quest (USA)/Quest (Europe) (Track 3).bin into Quest (USA)/"
    );
}

#[test]
fn a_loose_folder_converts_to_torrentzip_and_back_deleting_each_original_once_verified() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    env.audit(AuditEvidence::Full);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
    set_disc_policy(&env, StorageFormat::TorrentZip, true);

    let to_zip = env.plan();
    let item_zip = item(&to_zip, "game:Quest (USA)");
    assert_eq!(item_zip.kind, RepairKind::Convert, "{item_zip:?}");
    assert!(
        item_zip.summary.contains("Quest (USA)/") && item_zip.summary.contains("TorrentZip"),
        "{}",
        item_zip.summary
    );
    let deletes = to_zip
        .content
        .steps
        .iter()
        .filter(|s| matches!(s.step, RepairStep::Delete { .. }))
        .count();
    assert_eq!(deletes, quest.len(), "{:#?}", to_zip.content.steps);
    let zipped = env.approve(&to_zip);
    assert_eq!(env.listing(), [".stage-select/marker", "Quest (USA).zip"]);
    assert!(is_torrentzip(&env.set().join("Quest (USA).zip")));
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    env.run_queued_audit(&zipped);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);

    set_disc_policy(&env, StorageFormat::LooseFolder, true);
    let to_folder = env.plan();
    let item_folder = item(&to_folder, "game:Quest (USA)");
    assert_eq!(item_folder.kind, RepairKind::Convert, "{item_folder:?}");
    assert!(
        item_folder.summary.contains("loose folder"),
        "{}",
        item_folder.summary
    );
    // Every track is extracted in one pass over the ZIP: when the first is staged, every other is too.
    let build = step_seq(&to_folder, |s| matches!(s, RepairStep::Build { .. }));
    let set = env.set();
    let staged_together = std::sync::Arc::new(std::sync::Mutex::new(None));
    let seen = staged_together.clone();
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStaged(build) {
            let staged = Env::files(&set)
                .iter()
                .filter(|p| p.starts_with(".stage-select/new-"))
                .count();
            *seen.lock().unwrap() = Some(staged);
        }
    })));
    let foldered = env.approve(&to_folder);
    env.store.hook_faults(None);
    assert_eq!(*staged_together.lock().unwrap(), Some(quest.len()));
    let mut wanted = vec![".stage-select/marker".to_string()];
    wanted.extend(quest.iter().map(|r| format!("Quest (USA)/{}", r.name)));
    wanted.sort();
    assert_eq!(env.listing(), wanted);
    let outcome = foldered
        .outcomes
        .iter()
        .find(|o| o.item == "game:Quest (USA)")
        .unwrap();
    assert!(
        outcome.detail.iter().any(|d| d.contains("was deleted")),
        "{outcome:?}"
    );
    env.run_queued_audit(&foldered);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_conversion_stopped_once_its_tracks_were_extracted_together_finishes_them_all() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    env.audit(AuditEvidence::Full);
    set_disc_policy(&env, StorageFormat::TorrentZip, true);
    let zipped = env.approve(&env.plan());
    env.run_queued_audit(&zipped);
    set_disc_policy(&env, StorageFormat::LooseFolder, true);
    let plan = env.plan();
    let build = step_seq(&plan, |s| matches!(s, RepairStep::Build { .. }));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.inject_fault(Some(Fault::RepairStaged(build)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    assert_eq!(ended.id, requeued.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");

    // The tracks staged with the first are checked and put in place. The ZIP's one read was recorded with the
    // finished first track, so it is still trusted, and the original goes once the folder verifies.
    for r in &quest {
        assert_eq!(
            std::fs::read(env.set().join("Quest (USA)").join(r.name)).unwrap(),
            r.payload
        );
    }
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(
        done.outcomes[0]
            .detail
            .iter()
            .any(|d| d.contains("was deleted once its converted file was verified")),
        "{:#?}",
        done.outcomes
    );
}

#[test]
fn every_disc_of_a_game_stays_torrentzip_when_one_cannot_be_a_loose_folder() {
    let mut games = disc_games();
    // A ROM named under a folder of its own can't be a file directly in a loose folder.
    games[2].1[1].name = "tracks/Saga (USA) (Disc 2).bin";
    let env = Env::with("Redump", &games);
    write_games_zipped(
        &env,
        &games,
        &["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"],
    );
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    for game in ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"] {
        let saga = item(&plan, &format!("game:{game}"));
        assert_eq!(
            saga.path.as_deref(),
            Some(format!("{game}.zip").as_str()),
            "{saga:?}"
        );
    }
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Saga (USA) (Disc 1)") && n.contains("another disc")),
        "{:?}",
        plan.content.notes
    );
}

/// Writes each game of `games` named `names` as a ZIP of its ROMs, as the DAT names them.
fn write_games_zipped(env: &Env, games: &[(&str, Vec<RomSpec>)], names: &[&str]) {
    for (game, roms) in games.iter().filter(|(g, _)| names.contains(g)) {
        let members: Vec<(&str, &[u8])> = roms
            .iter()
            .map(|r| (r.name, r.payload.as_slice()))
            .collect();
        write_zip(&env.set().join(format!("{game}.zip")), &members);
    }
}

#[test]
fn leaving_one_disc_of_a_game_leaves_every_disc_and_a_split_choice_is_refused() {
    let games = disc_games();
    let env = Env::with("Redump", &games);
    let discs = ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"];
    write_games_zipped(&env, &games, &discs);
    env.audit(AuditEvidence::Full);
    let both = env.plan();
    for disc in discs {
        let saga = item(&both, &format!("game:{disc}"));
        assert_eq!(saga.chosen, RepairChoice::Apply, "{saga:?}");
        assert_eq!(saga.path.as_deref(), Some(disc));
    }

    let left = env.plan_with(&[("game:Saga (USA) (Disc 2)", RepairChoice::Leave)]);
    let first = item(&left, "game:Saga (USA) (Disc 1)");
    assert_eq!(first.chosen, RepairChoice::Leave, "{first:?}");
    assert!(
        first
            .note
            .as_deref()
            .is_some_and(|n| n.contains("Saga (USA) (Disc 2)") && n.contains("every disc")),
        "{first:?}"
    );
    assert!(
        !left
            .content
            .steps
            .iter()
            .any(|s| s.item.starts_with("game:Saga")),
        "{:#?}",
        left.content.steps
    );

    let request = PlanRepair {
        choices: [
            ("game:Saga (USA) (Disc 1)".to_string(), RepairChoice::Apply),
            ("game:Saga (USA) (Disc 2)".to_string(), RepairChoice::Leave),
        ]
        .into(),
        additions: Default::default(),
    };
    let split = env.store.plan_repair("Alpha", &request);
    assert!(
        matches!(&split, Err(Error::Refused(why)) if why.contains("every disc")),
        "{split:?}"
    );
}

#[test]
fn under_a_loose_policy_every_disc_stays_torrentzip_when_one_has_more_than_one_rom() {
    let mut games = disc_games();
    // Disc 1 is one ROM, which alone could be loose; Disc 2 has two.
    games[1].1.remove(0);
    let env = Env::with("Redump", &games);
    set_disc_policy(&env, StorageFormat::Loose, false);
    let track = &games[1].1[0];
    env.put(track.name, &track.payload);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 2)"]);
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let first = item(&plan, "game:Saga (USA) (Disc 1)");
    assert_eq!(
        first.path.as_deref(),
        Some("Saga (USA) (Disc 1).zip"),
        "{first:?}"
    );
    assert!(
        plan.content
            .notes
            .iter()
            .any(|n| n.contains("Saga (USA) (Disc 1)") && n.contains("another disc")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_disc_is_not_converted_while_another_disc_of_its_game_cannot_be_repaired() {
    let mut games = disc_games();
    let env = Env::with("Redump", &games);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 1)"]);
    // Disc 2 lacks a track no folder holds, so it stays the ZIP it is.
    games[2].1.truncate(1);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 2)"]);
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let first = item(&plan, "game:Saga (USA) (Disc 1)");
    assert_eq!(first.chosen, RepairChoice::Leave, "{first:?}");
    assert!(
        first
            .note
            .as_deref()
            .is_some_and(|n| n.contains("Saga (USA) (Disc 2)") && n.contains("every disc")),
        "{first:?}"
    );
    assert!(
        !plan
            .content
            .steps
            .iter()
            .any(|s| s.item.starts_with("game:Saga")),
        "{:#?}",
        plan.content.steps
    );
}

#[test]
fn a_disc_zipped_in_a_subfolder_is_not_taken_for_a_loose_folder() {
    let mut games = disc_games();
    let env = Env::with("Redump", &games);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 1)"]);
    // Disc 2, a ZIP lacking a track no folder holds, in a subfolder.
    games[2].1.truncate(1);
    let members: Vec<(&str, &[u8])> = games[2]
        .1
        .iter()
        .map(|r| (r.name, r.payload.as_slice()))
        .collect();
    write_zip(&env.set().join("region/Saga (USA) (Disc 2).zip"), &members);
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let first = item(&plan, "game:Saga (USA) (Disc 1)");
    assert_eq!(first.chosen, RepairChoice::Leave, "{first:?}");
}

#[test]
fn a_disc_is_not_converted_while_another_disc_of_its_game_is_unreadable() {
    let games = disc_games();
    let env = Env::with("Redump", &games);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 1)"]);
    env.put("Saga (USA) (Disc 2).zip", b"PK\x03\x04 not a whole ZIP");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let first = item(&plan, "game:Saga (USA) (Disc 1)");
    assert_eq!(first.chosen, RepairChoice::Leave, "{first:?}");
    assert!(
        first
            .note
            .as_deref()
            .is_some_and(|n| n.contains("Saga (USA) (Disc 2)")),
        "{first:?}"
    );
}

#[test]
fn a_disc_is_not_converted_while_another_disc_of_its_game_is_an_unreadable_folder() {
    use std::os::unix::fs::PermissionsExt;
    let games = disc_games();
    let env = Env::with("Redump", &games);
    write_games_zipped(&env, &games, &["Saga (USA) (Disc 1)"]);
    let folder = env.set().join("Saga (USA) (Disc 2)");
    std::fs::create_dir(&folder).unwrap();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o000)).unwrap();
    env.audit(AuditEvidence::Full);
    // A plan reads the source set again, so the folder is readable once more by then, though still empty.
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    let plan = env.plan();

    assert!(
        env.latest_report()
            .entries
            .iter()
            .any(|e| e.path == "Saga (USA) (Disc 2)" && e.finding == Finding::Unreadable),
        "the audit reports the folder as unreadable"
    );
    let first = item(&plan, "game:Saga (USA) (Disc 1)");
    assert_eq!(first.chosen, RepairChoice::Leave, "{first:?}");
    assert!(
        first
            .note
            .as_deref()
            .is_some_and(|n| n.contains("Saga (USA) (Disc 2)")),
        "{first:?}"
    );
}

#[test]
fn a_shared_original_stays_in_place_while_a_disc_written_from_it_could_not_be_put_in_place() {
    let games = disc_games();
    let env = Env::with("Redump", &games);
    // One ZIP holds both discs, so their repairs share it and are carried out together.
    let members: Vec<(&str, &[u8])> = games[1..]
        .iter()
        .flat_map(|(_, roms)| roms.iter().map(|r| (r.name, r.payload.as_slice())))
        .collect();
    let shared = env.set().join("Saga (USA).zip");
    write_zip(&shared, &members);
    let before = std::fs::read(&shared).unwrap();
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    for disc in ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"] {
        let it = item(&plan, &format!("game:{disc}"));
        assert_eq!(it.chosen, RepairChoice::Apply, "{it:?}");
    }
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    // A file appears where Disc 2's track would be put in place.
    let folder = env.set().join("Saga (USA) (Disc 2)");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Saga (USA) (Disc 2).bin"), b"in the way").unwrap();
    env.run_repair_job(&approved);

    assert_eq!(
        std::fs::read(&shared).ok().as_deref(),
        Some(before.as_slice()),
        "the original Disc 2 was read from stays where it was"
    );
}

/// Plans converting both discs of Saga, zipped, into loose folders, and stops the repair once the first disc's
/// conversion has changed something, then cancels the job a restart queued again.
fn cancelled_once_one_disc_converted(env: &Env, before_rerun: impl FnOnce()) -> RepairPlan {
    let plan = env.plan();
    let first = plan
        .content
        .steps
        .iter()
        .position(|s| {
            s.item.starts_with("game:Saga") && !matches!(s.step, RepairStep::Build { .. })
        })
        .unwrap();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store
        .inject_fault(Some(Fault::RepairStepDone(first as u32)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.run_repair_job(&approved)
    }));
    assert!(ran.is_err(), "{ran:?}");
    env.store.inject_fault(None);
    let requeued = env.store.recover_jobs(WORKERS).unwrap()[0]
        .requeued
        .clone()
        .unwrap();
    env.store.cancel_job(requeued.id).unwrap();
    before_rerun();
    let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    env.store.repair_plan(plan.id).unwrap()
}

#[test]
fn a_cancelled_repair_converts_every_disc_of_a_game_once_one_is_converted() {
    let games = disc_games();
    let env = Env::with("Redump", &games);
    let discs = ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"];
    write_games_zipped(&env, &games, &discs);
    env.audit(AuditEvidence::Full);

    let done = cancelled_once_one_disc_converted(&env, || {});
    for disc in discs {
        let outcome = done
            .outcomes
            .iter()
            .find(|o| o.item == format!("game:{disc}"))
            .unwrap();
        assert!(outcome.done, "{:#?}", done.outcomes);
        assert!(env.set().join(disc).is_dir(), "{:?}", env.listing());
    }
}

#[test]
fn a_disc_left_converted_alone_says_its_game_is_stored_apart_and_the_next_plan_converts_it() {
    let games = disc_games();
    let env = Env::with("Redump", &games);
    let discs = ["Saga (USA) (Disc 1)", "Saga (USA) (Disc 2)"];
    write_games_zipped(&env, &games, &discs);
    env.audit(AuditEvidence::Full);

    let set = env.set();
    // Disc 2's ZIP is written again after the plan is made, so it stays where it is, and a file appears where its
    // track would be put in place, so its conversion can't finish.
    let done = cancelled_once_one_disc_converted(&env, || {
        let roms: Vec<(&str, &[u8])> = games[2]
            .1
            .iter()
            .map(|r| (r.name, r.payload.as_slice()))
            .collect();
        let zip = set.join("Saga (USA) (Disc 2).zip");
        std::fs::remove_file(&zip).unwrap();
        write_zip(&zip, &roms);
        let folder = set.join("Saga (USA) (Disc 2)");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Saga (USA) (Disc 2).bin"), b"in the way").unwrap();
    });
    let second = done
        .outcomes
        .iter()
        .find(|o| o.item == "game:Saga (USA) (Disc 2)")
        .unwrap();
    assert!(!second.done, "{second:?}");
    assert!(
        second.detail.iter().any(|d| d.contains("stored apart")),
        "{second:?}"
    );

    env.store.fulfil_repair_audits().unwrap();
    env.run_queued_audit(&env.store.repair_plan(done.id).unwrap());
    let next = env.plan();
    let again = item(&next, "game:Saga (USA) (Disc 2)");
    assert_eq!(again.chosen, RepairChoice::Apply, "{again:?}");
    assert_eq!(
        again.path.as_deref(),
        Some("Saga (USA) (Disc 2)"),
        "{again:?}"
    );
}

/// Imports a cue pack holding `cues` for the disc system's DAT.
fn import_cue_pack(env: &Env, cues: &[(&str, &[u8])]) {
    let pack = env.tmp.path().join("Test - System (cues).zip");
    write_zip(&pack, cues);
    env.store
        .import_cue_pack(&pack, DISC_SYSTEM, Some("https://example.invalid/cues"))
        .unwrap();
}

/// Quest (USA), left Incomplete lacking `lacks` with the fill each needs, as a plan says when the Ingest Folder `in`
/// was looked in with `cue_packs`.
fn quest_left_incomplete(lacks: &[(&str, Fill)], cue_packs: &[&str]) -> LeftIncomplete {
    LeftIncomplete {
        game: "Quest (USA)".into(),
        dat: DISC_SYSTEM.into(),
        lacks: (lacks.iter())
            .map(|&(name, fill)| LackedRom {
                name: name.into(),
                fill,
            })
            .collect(),
        placed: false,
        ingest_folders: vec!["in".into()],
        cue_packs: cue_packs.iter().map(|p| p.to_string()).collect(),
        whole: false,
        item: None,
    }
}

/// Whether any of `plan`'s notes names Quest (USA): its reason is told once, as a Game left Incomplete.
fn notes_name_quest(plan: &RepairPlan) -> bool {
    plan.content.notes.iter().any(|n| n.contains("Quest (USA)"))
}

/// The Games the source set's summary says no repair can fill, which are those a plan proposed now leaves Incomplete:
/// asserts they agree, and returns the plan.
fn plan_agreeing(env: &Env) -> RepairPlan {
    let summary = env.store.unfillable_games("Alpha").unwrap();
    let plan = env.plan();
    let left: Vec<LeftIncomplete> = (plan.content.left_incomplete.iter())
        .map(|l| LeftIncomplete {
            item: None,
            ..l.clone()
        })
        .collect();
    assert_eq!(summary, left, "the summary and the plan disagree");
    plan
}

#[test]
fn a_summary_flags_a_game_whose_cue_sheet_no_imported_cue_pack_holds() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );

    let unfillable = env.store.unfillable_games("Alpha").unwrap();

    assert_eq!(
        unfillable,
        [quest_left_incomplete(
            &[("Quest (USA).cue", Fill::NotInCuePacks)],
            &["Test - System (cues).zip"]
        )]
    );
    plan_agreeing(&env);
}

#[test]
fn a_game_whose_rom_only_a_file_holding_a_conflicting_entry_holds_is_left_with_a_note_not_a_reason()
{
    let env = Env::with(
        "No-Intro",
        &[
            (
                "Trio (USA)",
                vec![
                    rom("Trio (USA) (1).bin", b"one"),
                    rom("Trio (USA) (2).bin", b"two"),
                    rom("Trio (USA) (3).bin", b"three"),
                ],
            ),
            ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
            ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
        ],
    );
    write_zip(
        &env.set().join("Trio (USA).zip"),
        &[("Trio (USA) (1).bin", b"one")],
    );
    // Pong's ZIP holds Trio's second ROM, and a member named as Combat's ROM that holds Pong's: a conflicting entry,
    // left as it is by default, so no repair reads a copy from it.
    write_zip(
        &env.set().join("Pong (USA).zip"),
        &[
            ("Pong (USA).a26", b"pong"),
            ("Trio (USA) (2).bin", b"two"),
            ("Combat (USA).a26", b"pong"),
        ],
    );
    env.audit(AuditEvidence::Full);
    assert_eq!(status_of(&env, "Trio (USA)"), GameStatus::Incomplete);

    let plan = plan_agreeing(&env);

    // Left as it is while you leave that entry, with a note saying so: no reason, in the plan or the summary.
    assert_eq!(plan.content.left_incomplete, []);
    assert!(
        (plan.content.notes.iter())
            .any(|n| n.starts_with("Trio (USA) is left as it is: Pong (USA).zip is in the way")),
        "{:?}",
        plan.content.notes
    );
}

#[test]
fn a_summary_reads_no_file_of_the_source_set() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    // Gone since the audit: the summary tells what the audit found.
    std::fs::remove_dir_all(env.set().join("Quest (USA)")).unwrap();

    assert_eq!(
        env.store.unfillable_games("Alpha").unwrap(),
        [quest_left_incomplete(
            &[("Quest (USA).cue", Fill::ImportCuePack)],
            &[]
        )]
    );
}

#[test]
fn a_game_lacking_its_cue_sheet_with_no_cue_pack_imported_says_to_import_one_for_its_dat() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);

    let plan = plan_agreeing(&env);
    assert!(plan.content.items.is_empty(), "{:#?}", plan.content.items);
    assert_eq!(
        plan.content.left_incomplete,
        [quest_left_incomplete(
            &[("Quest (USA).cue", Fill::ImportCuePack)],
            &[]
        )]
    );
    assert!(!notes_name_quest(&plan), "{:?}", plan.content.notes);
}

#[test]
fn a_game_lacking_a_cue_sheet_no_imported_cue_pack_holds_names_the_packs_looked_in() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );

    let plan = plan_agreeing(&env);
    assert!(plan.content.items.is_empty(), "{:#?}", plan.content.items);
    assert_eq!(
        plan.content.left_incomplete,
        [quest_left_incomplete(
            &[("Quest (USA).cue", Fill::NotInCuePacks)],
            &["Test - System (cues).zip"]
        )]
    );
}

#[test]
fn a_zipped_game_lacking_a_sheet_no_cue_pack_holds_says_to_add_the_whole_game() {
    let env = Env::with("Redump", &disc_games());
    set_disc_policy(&env, StorageFormat::TorrentZip, false);
    let quest = disc_of("Quest (USA)");
    let tracks: Vec<(&str, &[u8])> = quest[1..]
        .iter()
        .map(|r| (r.name, r.payload.as_slice()))
        .collect();
    write_zip(&env.set().join("Quest (USA).zip"), &tracks);
    env.audit(AuditEvidence::Full);
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );

    let plan = plan_agreeing(&env);

    assert_eq!(
        plan.content.left_incomplete,
        [LeftIncomplete {
            whole: true,
            ..quest_left_incomplete(
                &[("Quest (USA).cue", Fill::NotInCuePacks)],
                &["Test - System (cues).zip"]
            )
        }]
    );
}

#[test]
fn a_game_lacking_a_track_says_an_ingest_folder_item_would_fill_it() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[..3]);
    env.audit(AuditEvidence::Full);

    let plan = plan_agreeing(&env);
    assert!(plan.content.items.is_empty(), "{:#?}", plan.content.items);
    assert_eq!(
        plan.content.left_incomplete,
        [quest_left_incomplete(
            &[(quest[3].name, Fill::IngestItem)],
            &[]
        )]
    );
    assert!(!notes_name_quest(&plan), "{:?}", plan.content.notes);
}

#[test]
fn a_misnamed_game_lacking_its_cue_sheet_is_left_whole_and_says_what_it_lacks() {
    // As a Game held under an older spelling: each track misnamed, and its sheet, naming the old tracks, unmatched.
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    let old: Vec<(String, &[u8])> = quest[1..]
        .iter()
        .map(|r| (r.name.replace("Quest", "Qwest"), r.payload.as_slice()))
        .collect();
    let mut members: Vec<(&str, &[u8])> = old.iter().map(|(n, b)| (n.as_str(), *b)).collect();
    members.push((
        "Qwest (USA).cue",
        b"FILE \"Qwest (USA) (Track 1).bin\" BINARY\n",
    ));
    write_zip(&env.set().join("Qwest (USA).zip"), &members);
    env.audit(AuditEvidence::Full);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Incomplete);

    let plan = plan_agreeing(&env);
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.game.as_deref() != Some("Quest (USA)")),
        "no track is renamed while the game stays incomplete: {:#?}",
        plan.content.items
    );
    assert_eq!(
        plan.content.left_incomplete,
        [quest_left_incomplete(
            &[("Quest (USA).cue", Fill::ImportCuePack)],
            &[]
        )]
    );
}

#[test]
fn a_plan_never_reads_a_cue_pack_deleted_while_it_was_made() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    let cue = ("Quest (USA).cue", quest[0].payload.as_slice());
    import_cue_pack(&env, &[cue]);
    let older = env.store.cue_packs().unwrap()[0].sha256.clone();

    // While the plan is made from the older pack, a newer one is imported, which deletes the older.
    let (paused, pause) = std::sync::mpsc::channel::<()>();
    let (resume, resumed) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(Some((paused, resumed)));
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairPlanned
            && let Some((paused, resumed)) = gate.lock().unwrap().take()
        {
            paused.send(()).unwrap();
            resumed.recv().unwrap();
        }
    })));
    let plan = std::thread::scope(|s| {
        let planning = s.spawn(|| env.plan());
        pause.recv().unwrap();
        import_cue_pack(
            &env,
            &[
                cue,
                ("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n"),
            ],
        );
        resume.send(()).unwrap();
        planning.join().unwrap()
    });
    env.store.hook_faults(None);
    let packs = env.store.cue_packs().unwrap();
    assert!(!packs[0].blob_present, "{packs:?}");

    let read: Vec<&str> = plan
        .content
        .steps
        .iter()
        .filter_map(|s| match &s.step {
            RepairStep::Build { roms, .. } => Some(roms),
            _ => None,
        })
        .flatten()
        .filter_map(|r| r.cue_pack.as_deref())
        .collect();
    assert_eq!(read, [packs[1].sha256.as_str()], "not {older}");
    env.approve(&plan);
    assert_eq!(
        std::fs::read(env.set().join("Quest (USA)/Quest (USA).cue")).unwrap(),
        quest[0].payload
    );
}

#[test]
fn a_missing_cue_sheet_is_filled_from_a_cue_pack() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    assert_ne!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
    import_cue_pack(
        &env,
        &[
            ("Quest (USA).cue", quest[0].payload.as_slice()),
            ("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n"),
        ],
    );

    let plan = env.plan();
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
    assert!(fill.summary.contains("cue pack"), "{}", fill.summary);
    assert_eq!(fill.from, ["Quest (USA)/"], "its tracks are there already");
    assert_eq!(fill.from_outside, ["cue pack Test - System (cues).zip"]);
    let done = env.approve(&plan);

    assert_eq!(
        std::fs::read(env.set().join("Quest (USA)/Quest (USA).cue")).unwrap(),
        quest[0].payload
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_cue_packs_bytes_are_counted_for_the_job_alone_and_the_written_sheets_for_the_source_sets_root()
{
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    let pack = std::fs::metadata(env.tmp.path().join("Test - System (cues).zip"))
        .unwrap()
        .len();
    let (sets, total) = (env.store.meter().root("sets"), env.store.meter().total());

    env.approve(&env.plan());

    let cue = quest[0].payload.len() as u64;
    let sets = env.store.meter().root("sets") - sets;
    let total = env.store.meter().total() - total;
    assert_eq!((sets.written, sets.files_written), (cue, 1));
    // The sheet written is read back once from the source set's root, checked and stamped in one pass.
    assert_eq!((sets.read, sets.files_read), (cue, 1));
    // The pack, in the store, is read for the Job alone: from the start again after each seek, so at least whole.
    let store = total - sets;
    assert_eq!(store.files_read, 1);
    assert!(store.read >= pack, "{} of {pack}", store.read);
    assert_eq!(store.written, 0);
}

#[test]
fn a_cue_pack_imported_under_another_spelling_of_its_provider_is_kept_under_its_dat_and_used() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    let pack = env.tmp.path().join("Test - System (cues).zip");
    write_zip(&pack, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    let lower = DISC_SYSTEM.replacen("Redump", "redump", 1);
    let (record, _) = env.store.import_cue_pack(&pack, &lower, None).unwrap();
    assert_eq!(record.dat, DISC_SYSTEM);

    let plan = env.plan();
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
}

#[test]
fn a_mismatched_cue_sheet_is_replaced_from_a_cue_pack_and_kept() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    env.put(
        "Quest (USA)/Quest (USA).cue",
        b"FILE \"wrong.bin\" BINARY\n",
    );
    env.audit(AuditEvidence::Full);
    import_cue_pack(
        &env,
        &[("cues/Quest (USA).cue", quest[0].payload.as_slice())],
    );

    let plan = env.plan();
    let replace = item(&plan, "game:Quest (USA)");
    assert_eq!(replace.kind, RepairKind::Replace, "{replace:?}");
    assert_eq!(
        replace.from,
        ["Quest (USA)/"],
        "the sheet it sets aside and its tracks"
    );
    assert_eq!(replace.from_outside, ["cue pack Test - System (cues).zip"]);
    let done = env.approve(&plan);

    assert_eq!(
        std::fs::read(env.set().join("Quest (USA)/Quest (USA).cue")).unwrap(),
        quest[0].payload
    );
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, "Quest (USA)/Quest (USA).cue");
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_cue_pack_for_a_dat_not_imported_or_without_cue_sheets_is_refused() {
    let env = Env::with("Redump", &disc_games());
    let pack = env.tmp.path().join("pack.zip");
    write_zip(&pack, &[("Quest (USA).cue", b"FILE")]);
    let unknown = env.store.import_cue_pack(&pack, "Redump/Other", None);
    assert!(matches!(unknown, Err(Error::Refused(_))), "{unknown:?}");
    write_zip(&pack, &[("readme.txt", b"hello")]);
    let empty = env.store.import_cue_pack(&pack, DISC_SYSTEM, None);
    assert!(matches!(empty, Err(Error::Refused(_))), "{empty:?}");
    assert!(env.store.cue_packs().unwrap().is_empty());
}

#[test]
fn a_cue_pack_expanding_past_its_budget_or_listing_too_many_members_is_refused() {
    let env = Env::with("Redump", &disc_games());
    let pack = env.tmp.path().join("pack.zip");
    let sheet = vec![b' '; 1 << 20];
    let names: Vec<String> = (0..65).map(|i| format!("Game {i}.cue")).collect();
    let members: Vec<(&str, &[u8])> = names
        .iter()
        .map(|n| (n.as_str(), sheet.as_slice()))
        .collect();
    write_zip(&pack, &members);
    let expanding = env.store.import_cue_pack(&pack, DISC_SYSTEM, None);
    assert!(
        matches!(&expanding, Err(Error::Refused(why)) if why.contains("together")),
        "{expanding:?}"
    );

    let names: Vec<String> = (0..32769).map(|i| format!("{i}.txt")).collect();
    let mut members: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b""[..])).collect();
    members.push(("Quest (USA).cue", b"FILE"));
    write_zip(&pack, &members);
    let crowded = env.store.import_cue_pack(&pack, DISC_SYSTEM, None);
    assert!(matches!(crowded, Err(Error::Refused(_))), "{crowded:?}");
    assert!(env.store.cue_packs().unwrap().is_empty());
}

#[test]
fn planning_matches_cue_sheets_indexed_at_import_without_reading_the_pack() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    let pack = env.store.cue_packs().unwrap().remove(0);
    // The pack's file no longer reads as a ZIP: planning matches the sheet's checksums from the index all the same,
    // and only the repair, reading the sheet, finds it unreadable and writes nothing.
    std::fs::write(env.store.cue_pack_path(&pack.sha256), b"not a zip").unwrap();

    let plan = env.plan();
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
    assert!(fill.summary.contains("cue pack"), "{}", fill.summary);
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);
    let done = env.store.repair_plan(plan.id).unwrap();
    let outcome = &done.outcomes[0];
    assert!(
        !outcome.done && outcome.error.as_deref() == Some("it is not a ZIP archive"),
        "{outcome:?}"
    );
    assert!(!env.set().join("Quest (USA)/Quest (USA).cue").exists());
    assert!(
        env.listing()
            .iter()
            .all(|name| !name.starts_with(".stage-select/new-")),
        "{:?}",
        env.listing()
    );
}

#[test]
fn an_older_cue_pack_is_deleted_unless_a_repair_plan_refers_to_it() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    env.plan();
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );
    import_cue_pack(
        &env,
        &[("Another (USA).cue", b"FILE \"Another (USA).bin\" BINARY\n")],
    );

    let packs = env.store.cue_packs().unwrap();
    let present: Vec<(bool, bool)> = packs
        .iter()
        .map(|p| (p.blob_present, env.store.cue_pack_path(&p.sha256).is_file()))
        .collect();
    assert_eq!(
        present,
        [(true, true), (false, false), (true, true)],
        "the planned pack is kept, the older unplanned one deleted, the latest kept"
    );

    let older = env.tmp.path().join("older.zip");
    write_zip(
        &older,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );
    let (restored, outcome) = env
        .store
        .import_cue_pack(&older, DISC_SYSTEM, None)
        .unwrap();
    assert_eq!(outcome, ImportOutcome::Restored);
    assert!(restored.blob_present);
    env.store.retain_blobs().unwrap();
    assert!(env.store.cue_pack_path(&restored.sha256).is_file());
}

#[test]
fn a_dat_revision_counts_the_cue_sheets_it_lists_and_a_store_counts_them_when_it_opens() {
    let counted = |store: &Store| {
        store
            .dat_revisions()
            .unwrap()
            .into_iter()
            .map(|r| (r.dat, r.cue_sheets))
            .collect::<Vec<_>>()
    };
    let carts = Env::new();
    assert_eq!(
        counted(&carts.store),
        [("No-Intro/Test - System".to_string(), Some(0))]
    );
    let Env { tmp, store } = Env::with("Redump", &disc_games());
    assert_eq!(counted(&store), [(DISC_SYSTEM.to_string(), Some(3))]);

    // A revision imported before its cue sheets were counted is counted from its kept file.
    drop(store);
    let db = tmp.path().join("store").join("stage-select.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE dat_revisions SET cue_sheets = NULL", [])
        .unwrap();
    let store = Store::open(&tmp.path().join("store")).unwrap();
    assert_eq!(counted(&store), [(DISC_SYSTEM.to_string(), Some(3))]);
}

#[test]
fn a_dat_revision_counts_the_cue_sheets_no_kept_cue_pack_holds() {
    let uncovered = |store: &Store| {
        store
            .dat_revisions()
            .unwrap()
            .into_iter()
            .map(|r| (r.version, r.cue_sheets_uncovered))
            .collect::<Vec<_>>()
    };
    let env = Env::with("Redump", &disc_games());
    assert_eq!(uncovered(&env.store), [("1".to_string(), Some(3))]);
    let games = disc_games();
    let cues: Vec<(String, Vec<u8>)> = games
        .iter()
        .map(|(game, roms)| (format!("{game}.cue"), roms[0].payload.clone()))
        .collect();
    let named: Vec<(&str, &[u8])> = cues
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    import_cue_pack(&env, &named);
    assert_eq!(uncovered(&env.store), [("1".to_string(), Some(0))]);

    // Revision 2 changes Quest's cue sheet: the kept pack holds revision 1's, which a repair can't use.
    let mut changed = disc_games();
    changed[0].1[0].payload = b"FILE \"Quest (USA) (Track 1).bin\" BINARY\nREM changed\n".to_vec();
    let dat = write_dat_from(
        &env.tmp.path().join("dats"),
        "alpha-2.dat",
        "2",
        "Redump",
        &changed,
    );
    env.store.import_dat(&dat, None).unwrap();
    assert_eq!(
        uncovered(&env.store),
        [("1".to_string(), Some(0)), ("2".to_string(), Some(1))]
    );

    // A revision imported before its cue sheets were recorded has them recorded from its kept file when the store opens.
    let Env { tmp, store } = env;
    drop(store);
    let db = tmp.path().join("store").join("stage-select.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("UPDATE dat_revisions SET cue_sheets = NULL", [])
        .unwrap();
    conn.execute("DELETE FROM dat_cue_sheets", []).unwrap();
    drop(conn);
    let store = Store::open(&tmp.path().join("store")).unwrap();
    // Revision 1's file was deleted once revision 2 came, so it can't be counted again.
    assert_eq!(
        uncovered(&store),
        [("1".to_string(), None), ("2".to_string(), Some(1))]
    );
}

#[test]
fn a_cue_pack_a_repair_plan_refers_to_is_not_removed_and_says_which_plan() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    let planned = env.store.cue_packs().unwrap().remove(0);
    let plan = env.plan();

    let refused = env.store.remove_cue_pack(&planned.sha256);

    let Err(Error::Conflict(message)) = refused else {
        panic!("expected a conflict, got {refused:?}");
    };
    assert!(
        message.contains(&format!("repair plan #{} of Alpha", plan.id)),
        "{message}"
    );
    assert!(message.contains("Nothing was changed"), "{message}");
    assert_eq!(
        env.store.cue_packs().unwrap(),
        std::slice::from_ref(&planned)
    );
    assert!(env.store.cue_pack_path(&planned.sha256).is_file());
}

#[test]
fn removing_the_newest_cue_pack_leaves_its_dat_the_packs_before_it() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[1..]);
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Quest (USA).cue", quest[0].payload.as_slice())]);
    env.plan();
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );
    let packs = env.store.cue_packs().unwrap();
    let (older, newest) = (packs[0].clone(), packs[1].clone());

    let removed = env.store.remove_cue_pack(&newest.sha256).unwrap();

    assert_eq!(removed.pack, newest);
    assert_eq!(removed.kept, 1, "the planned pack still keeps its file");
    assert_eq!(env.store.cue_packs().unwrap(), std::slice::from_ref(&older));
    assert!(!env.store.cue_pack_path(&newest.sha256).exists());
    env.store.retain_blobs().unwrap();
    assert!(env.store.cue_pack_path(&older.sha256).is_file());

    // The same file imported again is a new pack, the newest.
    let again = env.tmp.path().join("again.zip");
    write_zip(
        &again,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );
    let (back, outcome) = env
        .store
        .import_cue_pack(&again, DISC_SYSTEM, None)
        .unwrap();
    assert_eq!(outcome, ImportOutcome::Added);
    assert_eq!(back.sha256, newest.sha256);
}

#[test]
fn a_fetched_cue_pack_is_removed_and_an_unknown_one_is_not_found() {
    let env = Env::with("Redump", &disc_games());
    let pack = env.tmp.path().join("fetched.zip");
    write_zip(&pack, &[("A (USA).cue", b"FILE \"A (USA).bin\" BINARY\n")]);
    let bytes = std::fs::read(&pack).unwrap();
    let (fetched, _) = env
        .store
        .import_cue_pack_bytes(
            &bytes,
            "fetched.zip",
            DISC_SYSTEM,
            Some("https://example.invalid/cues"),
            stage_select_api::CuePackOrigin::Fetch,
        )
        .unwrap();

    let removed = env.store.remove_cue_pack(&fetched.sha256).unwrap();

    assert_eq!(removed.kept, 0);
    assert!(env.store.cue_packs().unwrap().is_empty());
    assert!(!env.store.cue_pack_path(&fetched.sha256).exists());
    assert!(matches!(
        env.store.remove_cue_pack(&fetched.sha256),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn a_cue_pack_opens_only_by_its_sha256_and_only_while_its_file_is_kept() {
    use std::io::Read;

    let env = Env::with("Redump", &disc_games());
    import_cue_pack(
        &env,
        &[("Other (USA).cue", b"FILE \"Other (USA).bin\" BINARY\n")],
    );
    import_cue_pack(
        &env,
        &[("Another (USA).cue", b"FILE \"Another (USA).bin\" BINARY\n")],
    );
    let packs = env.store.cue_packs().unwrap();
    let (older, newest) = (packs[0].clone(), packs[1].clone());
    assert!(!older.blob_present, "nothing holds the older pack");

    let (record, file) = env.store.open_cue_pack_file(&newest.sha256).unwrap();
    assert_eq!(record, newest);
    let mut bytes = Vec::new();
    file.expect("the newest pack keeps its file")
        .read_to_end(&mut bytes)
        .unwrap();
    assert_eq!(
        bytes,
        std::fs::read(env.store.cue_pack_path(&newest.sha256)).unwrap()
    );

    let (record, file) = env.store.open_cue_pack_file(&older.sha256).unwrap();
    assert!(
        record == older && file.is_none(),
        "a dropped file is not kept"
    );

    // A file in the cue packs' directory that no pack is recorded for is never served.
    let stray = "1".repeat(64);
    std::fs::write(env.store.cue_pack_path(&stray), b"stray").unwrap();
    assert!(matches!(
        env.store.open_cue_pack_file(&stray),
        Err(Error::NotFound(_))
    ));
    for bad in [
        "../dats".to_string(),
        newest.sha256.to_uppercase(),
        newest.sha256[..63].to_string(),
        format!("{}/", &newest.sha256[..63]),
    ] {
        assert!(
            matches!(env.store.open_cue_pack_file(&bad), Err(Error::Refused(_))),
            "{bad}"
        );
    }
}

#[test]
fn garbage_collection_finishes_deleting_a_cue_pack_and_removes_a_stray_file() {
    let env = Env::with("Redump", &disc_games());
    import_cue_pack(&env, &[("A (USA).cue", b"FILE \"A (USA).bin\" BINARY\n")]);
    import_cue_pack(&env, &[("B (USA).cue", b"FILE \"B (USA).bin\" BINARY\n")]);
    let packs = env.store.cue_packs().unwrap();
    assert!(!packs[0].blob_present && packs[1].blob_present, "{packs:?}");
    // A stop after the older pack's deletion was recorded, before its file was deleted, left the file; and a file
    // no pack is.
    let dropped = env.store.cue_pack_path(&packs[0].sha256);
    std::fs::write(&dropped, b"left by a stop").unwrap();
    let stray = dropped.with_file_name(format!("{:064x}", 1));
    std::fs::write(&stray, b"no row").unwrap();

    let removed = env.store.collect_garbage().unwrap();

    assert!(!dropped.exists() && !stray.exists(), "{removed:?}");
    assert!(env.store.cue_pack_path(&packs[1].sha256).is_file());
}

#[test]
fn a_disc_game_arriving_as_one_zip_is_extracted_into_its_loose_folder_and_the_zip_kept() {
    let env = Env::with("Redump", &disc_games());
    env.audit(AuditEvidence::Full);
    let quest = disc_of("Quest (USA)");
    env.ingest("quest.zip", |p| {
        let members: Vec<(&str, &[u8])> = quest
            .iter()
            .map(|r| (r.name, r.payload.as_slice()))
            .collect();
        write_zip(p, &members)
    });

    let plan = env.plan();
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
    assert!(fill.summary.contains("quest.zip"), "{}", fill.summary);
    let done = env.approve(&plan);

    let mut wanted = vec![".stage-select/marker".to_string()];
    wanted.extend(quest.iter().map(|r| format!("Quest (USA)/{}", r.name)));
    wanted.sort();
    assert_eq!(env.listing(), wanted);
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, "quest.zip");
    assert_eq!(
        env.ingest_listing(),
        [format!(
            ".stage-select/retained/{}/quest.zip.kept",
            kept[0].generation
        )]
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_disc_game_arriving_as_one_zip_is_read_once_as_its_tracks_are_extracted() {
    let env = Env::with("Redump", &disc_games());
    env.audit(AuditEvidence::Full);
    let quest = disc_of("Quest (USA)");
    env.ingest("quest.zip", |p| {
        let members: Vec<(&str, &[u8])> = quest
            .iter()
            .map(|r| (r.name, r.payload.as_slice()))
            .collect();
        write_zip(p, &members)
    });
    let plan = env.plan();
    let whole = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = whole.clone();
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::IngestReadWhole {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    })));
    let done = env.approve(&plan);
    env.store.hook_faults(None);

    // Each track is read from the ZIP's member alone, trusting the rest by the stamp the scan hashed it under.
    assert_eq!(whole.load(std::sync::atomic::Ordering::SeqCst), 0);
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn tracks_arriving_one_by_one_are_moved_into_the_loose_folder_and_the_plan_says_what_is_missing() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    assert_eq!(quest.len(), 4, "a cue sheet and three tracks");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[..2]);
    env.audit(AuditEvidence::Full);
    env.ingest("track 2.bin", |p| write_file(p, &quest[2].payload));
    // Chosen to be left, its item writes nothing, so the reason names no item.
    let left = env.plan_with(&[("game:Quest (USA)", RepairChoice::Leave)]);
    assert_eq!(
        left.content.left_incomplete,
        [quest_left_incomplete(
            &[(quest[3].name, Fill::IngestItem)],
            &[]
        )]
    );

    let plan = plan_agreeing(&env);
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
    assert!(
        fill.summary.contains(quest[3].name) && fill.summary.contains("still missing"),
        "{}",
        fill.summary
    );
    assert_eq!(fill.from, ["Quest (USA)/"], "the tracks it has already");
    assert_eq!(fill.from_outside.len(), 1, "{fill:?}");
    assert!(
        fill.from_outside[0].starts_with("track 2.bin in ingest folder "),
        "{fill:?}"
    );
    assert_eq!(
        plan.content.left_incomplete,
        [LeftIncomplete {
            item: Some("game:Quest (USA)".into()),
            ..quest_left_incomplete(&[(quest[3].name, Fill::IngestItem)], &[])
        }]
    );
    assert!(!notes_name_quest(&plan), "{:?}", plan.content.notes);
    let done = env.approve(&plan);

    assert_eq!(
        std::fs::read(env.set().join("Quest (USA)").join(quest[2].name)).unwrap(),
        quest[2].payload
    );
    assert!(
        env.ingest_listing().is_empty(),
        "a loose track written exactly as its ROM leaves nothing behind: {:?}",
        env.ingest_listing()
    );
    env.run_queued_audit(&done);
    assert_ne!(status_of(&env, "Quest (USA)"), GameStatus::Complete);

    env.ingest("track 3.bin", |p| write_file(p, &quest[3].payload));
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Quest (USA)").kind, RepairKind::Fill);
    let done = env.approve(&plan);
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
    let mut wanted = vec![".stage-select/marker".to_string()];
    wanted.extend(quest.iter().map(|r| format!("Quest (USA)/{}", r.name)));
    wanted.sort();
    assert_eq!(env.listing(), wanted);
}

#[test]
fn one_loose_ingest_file_fills_every_track_it_is_and_goes_only_after_the_last() {
    let mut games = disc_games();
    // Tracks 2 and 3 of Quest read alike, so one file is both.
    games[0].1[3].payload = games[0].1[2].payload.clone();
    let env = Env::with("Redump", &games);
    let quest = &games[0].1;
    write_loose_folder(&env.set(), "Quest (USA)", &quest[..2]);
    env.audit(AuditEvidence::Full);
    env.ingest("track.bin", |p| write_file(p, &quest[2].payload));

    let plan = env.plan();
    let fill = item(&plan, "game:Quest (USA)");
    assert_eq!(fill.kind, RepairKind::Fill, "{fill:?}");
    let done = env.approve(&plan);
    assert_eq!(done.outcomes[0].error, None, "{:#?}", done.outcomes);

    for r in &quest[2..] {
        assert_eq!(
            std::fs::read(env.set().join("Quest (USA)").join(r.name)).unwrap(),
            r.payload
        );
    }
    assert!(
        env.ingest_listing().is_empty(),
        "{:?}",
        env.ingest_listing()
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_mismatched_track_is_replaced_from_ingest_and_kept_aside() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    let track = format!("Quest (USA)/{}", quest[1].name);
    env.put(&track, b"not the track");
    env.audit(AuditEvidence::Full);
    env.ingest("track.bin", |p| write_file(p, &quest[1].payload));

    let plan = env.plan();
    let replace = item(&plan, "game:Quest (USA)");
    assert_eq!(replace.kind, RepairKind::Replace, "{replace:?}");
    let done = env.approve(&plan);

    assert_eq!(
        std::fs::read(env.set().join(&track)).unwrap(),
        quest[1].payload
    );
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert!(
        kept.iter().any(|k| k.name.ends_with(quest[1].name)),
        "{kept:?}"
    );
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

#[test]
fn a_loose_folders_mismatched_track_is_set_aside_alone() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest);
    let track = format!("Quest (USA)/{}", quest[1].name);
    env.put(&track, b"not the track");
    env.audit(AuditEvidence::Full);

    let plan = env.plan();
    let aside = item(&plan, &format!("file:{track}"));
    assert_eq!(aside.default, RepairChoice::KeepAside, "{aside:#?}");
    let done = env.approve(&plan);

    assert!(!env.set().join(&track).exists());
    for rom in [&quest[0], &quest[2]] {
        let path = env.set().join("Quest (USA)").join(rom.name);
        assert_eq!(std::fs::read(path).unwrap(), rom.payload);
    }
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert!(
        kept.iter().any(|k| k.name.ends_with(quest[1].name)),
        "{kept:?}"
    );
    env.run_queued_audit(&done);
    assert_ne!(status_of(&env, "Quest (USA)"), GameStatus::Complete);
}

/// A Redump DAT where `Ball (USA) (Canada)`, renamed since it was dumped, shares its second track's payload with
/// `Wrestle (Europe)`, which the Source Set lacks. With `weaker`, the DAT lists Ball's track without the SHA-256 it gives
/// Wrestle's, so writing Ball's says less about the bytes than Wrestle's copy needs. The Source Set holds Ball's tracks under its old name, `Ball (USA).zip`, with its old
/// `.cue`, and the cue pack holds its new one.
fn renamed_with_a_shared_track(weaker: bool) -> Env {
    let mut ball = disc("Ball (USA) (Canada)", 2, 9_000, 40);
    let mut wrestle = disc("Wrestle (Europe)", 2, 9_000, 50);
    wrestle[2].payload = ball[2].payload.clone();
    ball[2].sha256 = !weaker;
    let [cue, track_1, track_2] = [0, 1, 2].map(|n| ball[n].payload.clone());
    let env = Env::with(
        "Redump",
        &[("Ball (USA) (Canada)", ball), ("Wrestle (Europe)", wrestle)],
    );
    set_disc_policy(&env, StorageFormat::TorrentZip, false);
    write_zip(
        &env.set().join("Ball (USA).zip"),
        &[
            (
                "Ball (USA).cue",
                b"FILE \"Ball (USA) (Track 1).bin\" BINARY\n",
            ),
            ("Ball (USA) (Track 1).bin", &track_1),
            ("Ball (USA) (Track 2).bin", &track_2),
        ],
    );
    env.audit(AuditEvidence::Full);
    import_cue_pack(&env, &[("Ball (USA) (Canada).cue", &cue)]);
    env
}

#[test]
fn a_renamed_game_whose_track_another_game_shares_is_written_under_its_new_name() {
    let env = renamed_with_a_shared_track(false);

    let plan = env.plan();
    let fill = item(&plan, "game:Ball (USA) (Canada)");
    assert_eq!(fill.chosen, RepairChoice::Apply, "{fill:?}");
    let done = env.approve(&plan);

    assert!(is_torrentzip(&env.set().join("Ball (USA) (Canada).zip")));
    let kept = env.store.source_kept_files("Alpha").unwrap();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, "Ball (USA).zip");
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Ball (USA) (Canada)"), GameStatus::Complete);
}

#[test]
pub(crate) fn a_renamed_game_is_left_when_its_track_is_the_last_copy_of_one_the_dat_pins_more_closely()
 {
    let env = renamed_with_a_shared_track(true);
    let before = env.listing();

    let plan = env.plan();

    let left = item(&plan, "game:Ball (USA) (Canada)");
    assert_eq!(left.chosen, RepairChoice::Leave, "{left:?}");
    assert_eq!(
        left.note.as_deref(),
        Some(
            "left as it is: it would set aside the only copy of a ROM no repair in this plan writes"
        )
    );
    env.approve(&plan);
    assert_eq!(env.listing()[1..], before[..], "only the marker is new");
}

#[test]
pub(crate) fn a_game_whose_track_is_only_inside_another_games_zip_is_filled_from_it() {
    let ball = disc("Ball (USA)", 2, 9_000, 40);
    let mut wrestle = disc("Wrestle (Europe)", 2, 9_000, 50);
    wrestle[2].payload = ball[2].payload.clone();
    // Ball's ZIP holds its tracks under an old title, so each counts towards every Game its payload matches.
    let members: Vec<(String, Vec<u8>)> = ball
        .iter()
        .map(|r| (r.name.replace("Ball", "Old Ball"), r.payload.clone()))
        .collect();
    let (cue, track_1) = (wrestle[0].payload.clone(), wrestle[1].payload.clone());
    let env = Env::with(
        "Redump",
        &[("Ball (USA)", ball), ("Wrestle (Europe)", wrestle)],
    );
    set_disc_policy(&env, StorageFormat::TorrentZip, false);
    let members: Vec<(&str, &[u8])> = members
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_slice()))
        .collect();
    write_zip(&env.set().join("Ball (USA).zip"), &members);
    env.put("Wrestle (Europe).cue", &cue);
    env.put("Wrestle (Europe) (Track 1).bin", &track_1);
    env.audit(AuditEvidence::Full);
    let report = env.latest_report();
    let before = report
        .games
        .iter()
        .find(|g| g.name == "Wrestle (Europe)")
        .unwrap();
    assert_eq!(before.status, GameStatus::Incomplete);
    assert_eq!(before.available_elsewhere[0].game, "Ball (USA)");

    let plan = env.plan();
    let fill = item(&plan, "game:Wrestle (Europe)");
    assert_eq!(fill.chosen, RepairChoice::Apply, "{fill:?}");
    let done = env.approve(&plan);

    assert!(is_torrentzip(&env.set().join("Wrestle (Europe).zip")));
    env.run_queued_audit(&done);
    assert_eq!(status_of(&env, "Wrestle (Europe)"), GameStatus::Complete);
    assert_eq!(status_of(&env, "Ball (USA)"), GameStatus::Complete);
}

type Tracks = Vec<(&'static str, Vec<u8>)>;

/// One disc Game per 7z method, solid and not: three tracks each, which no other Game shares.
fn sevenz_discs() -> Vec<(sevenz_fixtures::Method, bool, &'static str, Tracks)> {
    let mut discs = Vec::new();
    for (m, method) in sevenz_fixtures::Method::ALL.into_iter().enumerate() {
        for solid in [true, false] {
            let game: &'static str = format!("Disc {method:?} {solid} (USA)").leak();
            let seed = (m * 2 + usize::from(solid)) as u64 * 10;
            let tracks = vec![
                ("Track 01.bin", noise(seed + 1, 40_000)),
                ("Track 02.bin", noise(seed + 2, 3_000)),
                (
                    "Game.cue",
                    format!("FILE \"Track 01.bin\" BINARY {seed}").into_bytes(),
                ),
            ];
            discs.push((method, solid, game, tracks));
        }
    }
    discs
}

#[test]
fn missing_games_are_filled_from_7z_ingest_items_of_every_method_solid_or_not_in_nested_folders() {
    let discs = sevenz_discs();
    let games: Vec<(&str, Vec<RomSpec>)> = discs
        .iter()
        .map(|(_, _, game, tracks)| {
            let roms = tracks
                .iter()
                .map(|(name, bytes)| {
                    let name: &'static str = format!("{game} {name}").leak();
                    rom(name, bytes)
                })
                .collect();
            (*game, roms)
        })
        .collect();
    let env = Env::with("No-Intro", &games);
    env.audit(AuditEvidence::Full);
    for (method, solid, game, tracks) in &discs {
        let members: Vec<(String, &[u8])> = tracks
            .iter()
            .map(|(name, bytes)| (format!("{game}/Disc 1/{name}"), bytes.as_slice()))
            .collect();
        let members: Vec<(&str, &[u8])> = members.iter().map(|(n, b)| (n.as_str(), *b)).collect();
        env.ingest(&format!("{method:?}-{solid}.7z"), |p| {
            sevenz_fixtures::write_7z(p, &members, *method, *solid)
        });
    }

    let plan = env.plan();
    for (_, _, game, _) in &discs {
        assert_eq!(
            item(&plan, &format!("game:{game}")).kind,
            RepairKind::Fill,
            "{game}"
        );
    }
    let done = env.approve(&plan);

    // Members that waited in scratch for their turn in a repack leave nothing behind.
    let scratch: Vec<_> = std::fs::read_dir(env.store.dir().join("tmp"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().starts_with("7z-"))
        .collect();
    assert!(scratch.is_empty(), "{scratch:?}");
    let mut want: Vec<String> = discs
        .iter()
        .map(|(_, _, game, _)| format!("{game}.zip"))
        .collect();
    want.push(".stage-select/marker".into());
    want.sort();
    assert_eq!(env.listing(), want);
    for (_, _, game, _) in &discs {
        assert!(
            is_torrentzip(&env.set().join(format!("{game}.zip"))),
            "{game}"
        );
    }
    // Each 7z is kept in the Ingest Folder; none is written into the Source Set.
    assert_eq!(
        env.store.ingest_kept_files("in").unwrap().len(),
        discs.len()
    );
    env.run_queued_audit(&done);
    let report = env.latest_report();
    for (_, _, game, _) in &discs {
        let found = report.games.iter().find(|g| g.name == *game);
        assert_eq!(found.unwrap().status, GameStatus::Complete, "{game}");
    }
}

#[test]
fn a_game_filled_from_a_7z_into_a_loose_source_set_is_stored_loose() {
    let env = Env::new();
    set_source_policy(&env, StorageFormat::Loose, false);
    env.audit(AuditEvidence::Full);
    env.ingest("pong.7z", |p| {
        sevenz_fixtures::write_7z(
            p,
            &[("Atari/Pong (USA).a26", b"pong")],
            sevenz_fixtures::Method::Lzma2,
            true,
        )
    });

    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Fill);
    env.approve(&plan);

    assert_eq!(env.listing(), [".stage-select/marker", "Pong (USA).a26"]);
    assert_eq!(
        std::fs::read(env.set().join("Pong (USA).a26")).unwrap(),
        b"pong"
    );
}

/// Quest, one Game of eight tracks stored as a loose folder in Alpha, missing there, and a solid 7z of every one of
/// its tracks in the Ingest Folder; with the plan that fills it, one Fill step and one move per track.
fn quest_from_a_solid_7z() -> (Env, Vec<(String, Vec<u8>)>, RepairPlan) {
    let tracks: Vec<(String, Vec<u8>)> = (1..=8u64)
        .map(|n| {
            let name = format!("Quest (USA) (Track {n:02}).bin");
            (name, noise(n, 20_000 + n as usize * 1_000))
        })
        .collect();
    let roms = tracks
        .iter()
        .map(|(name, bytes)| rom(name.clone().leak(), bytes))
        .collect();
    let env = Env::with("No-Intro", &[("Quest (USA)", roms)]);
    set_source_policy(&env, StorageFormat::LooseFolder, false);
    env.audit(AuditEvidence::Full);
    let members: Vec<(&str, &[u8])> = tracks
        .iter()
        .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
        .collect();
    env.ingest("Quest (USA).7z", |p| {
        sevenz_fixtures::write_7z(p, &members, sevenz_fixtures::Method::Lzma2, true)
    });
    let plan = env.plan();
    let fills = plan
        .content
        .steps
        .iter()
        .filter(|s| matches!(s.step, RepairStep::Fill { .. }))
        .count();
    assert_eq!(fills, tracks.len(), "{:#?}", plan.content.steps);
    (env, tracks, plan)
}

/// The scratch 7z archives were unpacked into in the store's tmp.
fn sevenz_scratch(env: &Env) -> Vec<std::ffi::OsString> {
    std::fs::read_dir(env.store.dir().join("tmp"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().starts_with("7z-"))
        .collect()
}

#[test]
fn a_plan_moving_every_member_of_a_solid_7z_hashes_it_once_and_decodes_its_block_once() {
    let (env, tracks, plan) = quest_from_a_solid_7z();
    let archive = std::fs::metadata(env.tmp.path().join("in/Quest (USA).7z"))
        .unwrap()
        .len();
    let gate = env.store.archive_gate_seam();
    let (blocks, ingest) = (gate.blocks_decoded(), env.store.meter().root("in"));

    env.approve(&plan);

    assert_eq!(gate.blocks_decoded() - blocks, 1, "blocks decoded");
    let ingest = env.store.meter().root("in") - ingest;
    assert_eq!(ingest.files_read, 1, "archive hashes");
    assert_eq!(ingest.read, archive, "bytes read from the archive");
    for (name, bytes) in &tracks {
        let path = env.set().join("Quest (USA)").join(name);
        assert_eq!(&std::fs::read(&path).unwrap(), bytes, "{name}");
    }
    assert!(
        sevenz_scratch(&env).is_empty(),
        "{:?}",
        sevenz_scratch(&env)
    );
}

/// A Repair filling a Game loose from a solid 7z, which several Fills read and the first unpacks whole, waits at the
/// archive gate only until the Operator cancels it, as every other 7z read does: the Fill is skipped, having changed
/// nothing, the Game's other Fills with it, and the Job ends cancelled holding no permit.
#[test]
fn a_repair_unpacking_a_solid_7z_you_cancel_while_it_waits_at_the_archive_gate_ends_at_once() {
    let (env, _, plan) = quest_from_a_solid_7z();
    let mut before = env.listing();
    // The marker, written as the repair starts, is all it may add.
    before.insert(0, ".stage-select/marker".to_owned());
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    let gate = env.store.archive_gate_seam();
    let blocks = gate.blocks_decoded();

    let ended = std::thread::scope(|scope| {
        let release = sevenz_fixtures::hold_every_permit(scope, gate);
        let running = scope.spawn(|| env.run_repair_job(&approved));
        sevenz_fixtures::until_waiting(gate);
        env.store.cancel_job(job).unwrap();
        let finished = sevenz_fixtures::finishes(&running);
        assert_eq!(gate.waiting(), 0, "it still waits for the gate");
        drop(release);
        let ended = running.join().unwrap();
        assert!(finished, "the cancel did not end its wait for the gate");
        ended
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert!(
        ended.error.as_deref().unwrap().contains("cancelled"),
        "{ended:?}"
    );
    assert_eq!(gate.blocks_decoded(), blocks, "a block was decoded");
    assert_eq!(env.listing(), before, "the cancel changed the game");
    assert_eq!(env.ingest_listing(), ["Quest (USA).7z"]);
    assert!(
        sevenz_scratch(&env).is_empty(),
        "{:?}",
        sevenz_scratch(&env)
    );
    let done = env.store.repair_plan(plan.id).unwrap();
    for outcome in &done.outcomes {
        assert!(
            !outcome.done && outcome.error.as_deref().unwrap().contains("cancelled"),
            "{outcome:?}"
        );
    }
}

/// The archive is hashed once for the plan only while it holds still: one written to after the first track is moved
/// from it is never moved from again, though its bytes are the same and its tracks are unpacked already.
#[test]
fn a_solid_7z_written_to_between_its_moves_is_never_moved_from_again() {
    let (env, tracks, plan) = quest_from_a_solid_7z();
    let first = step_seq(&plan, |s| matches!(s, RepairStep::Fill { .. }));
    let archive = env.tmp.path().join("in/Quest (USA).7z");
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::RepairStepDone(first) {
            let bytes = std::fs::read(&archive).unwrap();
            std::fs::write(&archive, bytes).unwrap();
        }
    })));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);
    env.store.hook_faults(None);

    let moved: Vec<String> = Env::files(&env.set().join("Quest (USA)"));
    assert_eq!(moved, [tracks[0].0.clone()]);
    let done = env.store.repair_plan(plan.id).unwrap();
    let outcome = item_outcome(&done, "game:Quest (USA)");
    assert!(!outcome.done, "{outcome:?}");
    assert!(
        outcome
            .error
            .as_deref()
            .is_some_and(|why| why.contains("no longer the file the plan was made for")),
        "{outcome:?}"
    );
    assert!(env.tmp.path().join("in/Quest (USA).7z").exists());
    assert!(
        sevenz_scratch(&env).is_empty(),
        "{:?}",
        sevenz_scratch(&env)
    );
}

#[test]
fn a_repair_you_cancel_while_its_7z_waits_at_the_archive_gate_ends_at_once_holding_nothing() {
    // Written as a TorrentZip, repacked from the 7z, and loose, its one member written out.
    for loose in [false, true] {
        let env = Env::new();
        if loose {
            set_source_policy(&env, StorageFormat::Loose, false);
        }
        env.audit(AuditEvidence::Full);
        env.ingest("pong.7z", |p| {
            sevenz_fixtures::write_7z(
                p,
                &[("Pong (USA).a26", b"pong")],
                sevenz_fixtures::Method::Lzma2,
                true,
            )
        });
        let plan = env.plan();
        assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Fill);
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let job = approved.job.unwrap();
        let gate = env.store.archive_gate_seam();
        let readers = env.store.meter().job(job).tally(Some("in"));

        let ended = std::thread::scope(|scope| {
            let release = sevenz_fixtures::hold_every_permit(scope, gate);
            let running = scope.spawn(|| env.run_repair_job(&approved));
            sevenz_fixtures::until_waiting(gate);
            assert!(
                readers.readers().is_none_or(|r| r.taken() == 0),
                "it holds a reader while it waits for the gate"
            );
            env.store.cancel_job(job).unwrap();
            let finished = sevenz_fixtures::finishes(&running);
            assert_eq!(gate.waiting(), 0, "it still waits for the gate");
            drop(release);
            let ended = running.join().unwrap();
            assert!(finished, "the cancel did not end its wait for the gate");
            ended
        });

        assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
        assert!(
            ended.error.as_deref().unwrap().contains("cancelled"),
            "{ended:?}"
        );
        assert!(
            readers.readers().is_none_or(|r| r.taken() == 0),
            "a reader outlived the job"
        );
        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{done:?}");
        assert!(
            done.outcomes.iter().all(|o| !o.done),
            "{:#?}",
            done.outcomes
        );
        // Nothing written into the Source Set, nor left staged; the 7z left where it was.
        assert_eq!(env.listing(), [".stage-select/marker"], "loose: {loose}");
        assert_eq!(env.ingest_listing(), ["pong.7z"], "loose: {loose}");
    }
}

/// A Fill that ended only because its wait at the gate was cancelled changed nothing, so it commits its Game to
/// nothing: the Game's next Fill, from a loose track, is skipped too.
#[test]
fn a_fill_whose_7z_a_cancel_stopped_at_the_archive_gate_leaves_its_games_other_fills_skipped() {
    let env = Env::with("Redump", &disc_games());
    let quest = disc_of("Quest (USA)");
    write_loose_folder(&env.set(), "Quest (USA)", &quest[..2]);
    env.audit(AuditEvidence::Full);
    env.ingest("track 2.7z", |p| {
        sevenz_fixtures::write_7z(
            p,
            &[(quest[2].name, &quest[2].payload)],
            sevenz_fixtures::Method::Lzma2,
            true,
        )
    });
    env.ingest("track 3.bin", |p| write_file(p, &quest[3].payload));
    let plan = env.plan();
    let fills: Vec<&str> = (plan.content.steps.iter())
        .filter_map(|s| match &s.step {
            RepairStep::Fill { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(fills, ["track 2.7z", "track 3.bin"], "the 7z's Fill first");
    let mut before = env.listing();
    // The marker, written as the repair starts, is all it may add.
    before.insert(0, ".stage-select/marker".to_owned());
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let job = approved.job.unwrap();
    let gate = env.store.archive_gate_seam();

    let ended = std::thread::scope(|scope| {
        let release = sevenz_fixtures::hold_every_permit(scope, gate);
        let running = scope.spawn(|| env.run_repair_job(&approved));
        sevenz_fixtures::until_waiting(gate);
        env.store.cancel_job(job).unwrap();
        let finished = sevenz_fixtures::finishes(&running);
        drop(release);
        let ended = running.join().unwrap();
        assert!(finished, "the cancel did not end its wait for the gate");
        ended
    });

    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    assert_eq!(env.listing(), before, "the cancel changed the game");
    assert_eq!(env.ingest_listing(), ["track 2.7z", "track 3.bin"]);
    let done = env.store.repair_plan(plan.id).unwrap();
    for outcome in &done.outcomes {
        assert!(
            !outcome.done && outcome.error.as_deref().unwrap().contains("cancelled"),
            "{outcome:?}"
        );
    }
}

#[test]
fn a_repair_you_cancel_while_a_capped_build_reads_stops_at_once_and_changes_nothing() {
    let big: Vec<u8> = (0..4u32 << 20)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    let env = Env::with(
        "No-Intro",
        &[("Big (USA)", vec![rom("Big (USA).bin", &big)])],
    );
    env.put("Big (Anthology).bin", &big);
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert!(
        plan.content
            .steps
            .iter()
            .any(|s| matches!(s.step, RepairStep::Build { .. })),
        "{:#?}",
        plan.content.steps
    );
    // Half of 1 MiB/s under the default pace: the 4 MiB original alone takes 8 s to read.
    use stage_select_api::settings::{CeilingsUpdate, RootCeilingsUpdate, SettingsUpdate};
    let slow = SettingsUpdate {
        ceilings: Some(CeilingsUpdate {
            roots: [(
                "sets".to_owned(),
                RootCeilingsUpdate {
                    read_mib_per_s: Some(1.into()),
                    ..Default::default()
                },
            )]
            .into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    env.store.update_settings(&slow, "Operator").unwrap();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let before = env.store.meter().root("sets").read;

    let (ended, cancelled) = std::thread::scope(|scope| {
        let running = scope.spawn(|| env.run_repair_job(&approved));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while env.store.meter().root("sets").read < before + (256 << 10) {
            assert!(std::time::Instant::now() < deadline, "the build never read");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        env.store.cancel_job(approved.job.unwrap()).unwrap();
        let cancelled = env.store.meter().root("sets").read;
        (running.join().unwrap(), cancelled)
    });

    // It reads on only to the end of a chunk or two, nowhere near the rest of the original.
    let after = env.store.meter().root("sets").read - cancelled;
    assert!(after <= (1 << 20), "it read {after} bytes once cancelled");
    assert_eq!(ended.state, JobState::Interrupted, "{ended:?}");
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:?}");
    for outcome in &done.outcomes {
        assert!(
            !outcome.done && outcome.error.as_deref().unwrap().contains("cancelled"),
            "{outcome:?}"
        );
    }
    assert_eq!(
        env.listing(),
        [".stage-select/marker", "Big (Anthology).bin"]
    );
}

#[test]
fn a_repair_that_cannot_start_ends_failed_with_why_even_after_a_stop_as_it_is_abandoned() {
    for stopped in [false, true] {
        let env = Env::new();
        env.put("Pong (Anthology).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        // Another folder in its place: no longer the folder the plan was made for.
        let set = env.set();
        std::fs::rename(&set, set.with_file_name("Alpha.old")).unwrap();
        std::fs::create_dir(&set).unwrap();
        let states = || -> Vec<String> {
            let db =
                rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
            let mut stmt = db
                .prepare("SELECT state FROM repair_steps WHERE plan_id = ?1 ORDER BY seq")
                .unwrap();
            stmt.query_map([plan.id], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap()
        };
        let mut job = approved.job;
        if stopped {
            env.store.inject_fault(Some(Fault::RepairAbandoning));
            let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                env.run_repair_job(&approved)
            }));
            assert!(ran.is_err(), "{ran:?}");
            env.store.inject_fault(None);
            assert_eq!(states(), ["pending"; 3]);
            let unfinished = env.store.repair_plan(plan.id).unwrap();
            assert!(unfinished.finished_at.is_none(), "{unfinished:#?}");

            let recovered = env.store.recover_jobs(WORKERS).unwrap();

            assert_eq!(recovered.len(), 1, "{recovered:?}");
            assert_eq!(recovered[0].job.state, JobState::Interrupted);
            let requeued = recovered[0].requeued.clone().expect("a repair runs on");
            assert_eq!(requeued.repair, Some(plan.id));
            assert!(env.store.recover_repairs().unwrap().is_empty());
            assert_eq!(states(), ["pending"; 3]);
            job = Some(requeued.id);
        }

        let ended = env.run_repair_job(&env.store.repair_plan(plan.id).unwrap());

        assert_eq!(Some(ended.id), job, "{stopped}");
        assert_eq!(ended.state, JobState::Failed, "{stopped}: {ended:?}");
        let why = ended.error.clone().unwrap();
        assert!(
            why.contains("is no longer the folder the plan was made for"),
            "{stopped}: {why}"
        );
        assert_eq!(env.store.failed_jobs().unwrap(), [ended], "{stopped}");
        assert_eq!(states(), ["failed"; 3], "{stopped}");
        let done = env.store.repair_plan(plan.id).unwrap();
        assert!(done.finished_at.is_some(), "{stopped}: {done:#?}");
        assert!(!done.audit_owed, "{stopped}: {done:#?}");
        assert_eq!(done.audit_job, None, "{stopped}: {done:#?}");
        assert!(
            !done.outcomes.is_empty()
                && done
                    .outcomes
                    .iter()
                    .all(|o| !o.done && o.error.as_deref() == Some(why.as_str())),
            "{stopped}: {:#?}",
            done.outcomes
        );
        assert!(
            env.store.fulfil_repair_audits().unwrap().queued.is_empty(),
            "{stopped}"
        );
        assert!(
            env.store.recover_jobs(WORKERS).unwrap().is_empty(),
            "{stopped}"
        );
        assert!(env.store.recover_repairs().unwrap().is_empty(), "{stopped}");
        assert!(env.listing().is_empty(), "{stopped}: {:?}", env.listing());
    }
}

/// An approved repair, not started, is voided when its source set's folder is taken out of its Root's writable paths:
/// it ends having changed nothing. While it is approved, the Root's path can't change.
#[test]
fn an_approved_fill_holds_the_root_of_the_ingest_folder_it_moves_from() {
    let env = Env::new();
    env.audit(AuditEvidence::Full);
    env.ingest("pong.a26", |p| write_file(p, b"pong"));
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Fill);
    env.store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    let moved = env.store.edit_root(
        "in",
        &RootSpec::new("in", env.tmp.path().join("dats")).of_kind(RootKind::Ingest),
        "Operator",
    );
    assert!(
        matches!(&moved, Err(Error::Conflict(why)) if why.contains(&format!("repair plan {}", plan.id))),
        "{moved:?}"
    );
    assert!(env.tmp.path().join("in/pong.a26").is_file());
}

#[test]
fn a_sources_root_keeps_its_path_and_writable_paths_while_an_approved_repair_writes_to_it() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let job = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap()
        .job
        .unwrap();
    let sets = env.tmp.path().join("roots/sets");

    let moved = env.store.edit_root(
        "sets",
        &RootSpec::new("sets", env.tmp.path().join("dats")),
        "Operator",
    );
    assert!(
        matches!(&moved, Err(Error::Conflict(why)) if why.contains(&format!("repair plan {}", plan.id))),
        "{moved:?}"
    );

    let edited = env
        .store
        .edit_root(
            "sets",
            &RootSpec {
                readers: Some(2),
                ..RootSpec::new("sets", &sets)
            },
            "Operator",
        )
        .unwrap();
    assert!(edited.voided.is_empty(), "{:?}", edited.voided);
    assert_eq!(edited.root.writable_paths, ["Alpha"]);
    assert_eq!(env.store.job(job).unwrap().state, JobState::Queued);
}

/// A source set registered in the read-only root `ro` as `may_change` says, holding a misnamed copy of Pong.
fn delta(env: &Env, may_change: bool) -> stage_select_api::SourceSetRecord {
    std::fs::create_dir_all(env.tmp.path().join("roots/ro/Delta")).unwrap();
    write_file(
        &env.tmp.path().join("roots/ro/Delta/Pong (Anthology).a26"),
        b"pong",
    );
    let set = env
        .store
        .register_source_set(
            "ro",
            "Delta",
            "No-Intro/Test - System",
            None,
            Some(may_change),
            false,
            "Operator",
        )
        .unwrap();
    env.store
        .audit_source_set("Delta", None, AuditEvidence::Full)
        .unwrap();
    set
}

#[test]
fn a_source_set_registered_for_stage_select_to_change_has_its_first_repair_write() {
    let env = Env::new();
    let set = delta(&env, true);
    assert!(set.repairs_may_change);
    assert_eq!(
        env.store.roots().root("ro").unwrap().writable_paths,
        ["Delta"]
    );
    let changes = env.store.root_changes("ro").unwrap();
    assert_eq!(changes.last().unwrap().changed_by, "Operator");

    let plan = env
        .store
        .plan_repair("Delta", &PlanRepair::default())
        .unwrap();
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let ended = env.run_repair_job(&approved);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        !env.tmp
            .path()
            .join("roots/ro/Delta/Pong (Anthology).a26")
            .exists(),
        "the repair renamed it"
    );
}

#[test]
fn a_source_set_registered_read_only_is_refused_a_repair() {
    let env = Env::new();
    let set = delta(&env, false);
    assert!(!set.repairs_may_change);
    assert!(
        env.store
            .roots()
            .root("ro")
            .unwrap()
            .writable_paths
            .is_empty()
    );
    assert!(!env.store.source_set("Gamma").unwrap().repairs_may_change);
    assert!(env.store.source_set("Alpha").unwrap().repairs_may_change);

    match env.store.plan_repair("Delta", &PlanRepair::default()) {
        Err(Error::Refused(why)) => {
            assert!(why.contains("may not change source set Delta"), "{why}")
        }
        other => panic!("{other:?}"),
    }
}

/// Registers `rel` in the read-only Root `ro` as a Source Set bound to the test DAT, creating its folder.
fn create_set(
    env: &Env,
    rel: &str,
    may_change: Option<bool>,
) -> Result<stage_select_api::SourceSetRecord, Error> {
    env.store.register_source_set(
        "ro",
        rel,
        "No-Intro/Test - System",
        None,
        may_change,
        true,
        "Operator",
    )
}

#[test]
fn an_empty_source_set_created_for_ingest_to_fill_is_filled_by_a_repair() {
    let env = Env::new();
    let set = create_set(&env, "Shelf/Delta", Some(true)).unwrap();
    let created = set.folder_created.expect("its folder was created");
    assert_eq!(created.by, "Operator");
    assert_eq!(
        env.store.source_set("Delta").unwrap().folder_created,
        Some(created)
    );
    let folder = env.tmp.path().join("roots/ro/Shelf/Delta");
    assert!(folder.is_dir());
    assert!(Env::files(&folder).is_empty());

    env.store
        .audit_source_set("Delta", None, AuditEvidence::Full)
        .unwrap();
    let report = |env: &Env| {
        let latest = &env.store.history("Delta").unwrap()[0];
        env.store.report(latest.id).unwrap()
    };
    assert!(
        report(&env)
            .games
            .iter()
            .all(|g| g.status == GameStatus::Missing),
        "an empty source set misses every game"
    );

    env.ingest("pong.a26", |p| write_file(p, b"pong"));
    let plan = env
        .store
        .plan_repair("Delta", &PlanRepair::default())
        .unwrap();
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Fill);
    let done = env.approve(&plan);
    env.run_queued_audit(&done);

    assert_eq!(
        Env::files(&folder),
        [".stage-select/marker", "Pong (USA).zip"]
    );
    assert!(env.ingest_listing().is_empty());
    let pong = report(&env);
    let pong = pong.games.iter().find(|g| g.name == "Pong (USA)").unwrap();
    assert_eq!(pong.status, GameStatus::Complete);
}

#[test]
fn a_source_set_folder_that_is_there_isnt_marked_created() {
    let env = Env::new();
    std::fs::create_dir_all(env.tmp.path().join("roots/ro/Delta")).unwrap();
    let set = create_set(&env, "Delta", Some(true)).unwrap();
    assert_eq!(set.folder_created, None);
}

#[test]
fn a_source_set_folder_is_created_only_where_stage_select_may_change_it_inside_its_root() {
    let env = Env::new();
    let ro = env.tmp.path().join("roots/ro");
    let elsewhere = env.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, ro.join("out")).unwrap();
    write_file(&ro.join("file"), b"in the way");
    let refusal = |rel: &str, may_change: Option<bool>| match create_set(&env, rel, may_change) {
        Err(Error::Refused(why)) => why,
        other => panic!("{rel}: {other:?}"),
    };

    for may_change in [Some(false), None] {
        let why = refusal("Delta", may_change);
        assert!(
            why.contains("Stage Select may change this source set"),
            "{why}"
        );
    }
    let why = refusal("out/Delta", Some(true));
    assert!(why.contains("out in root ro is a symlink"), "{why}");
    let why = refusal("Gamma/Delta", Some(true));
    assert!(why.contains("source sets never nest"), "{why}");
    let why = refusal("file/Delta", Some(true));
    assert!(why.contains("a file is in the way"), "{why}");
    let why = refusal("Alpha", Some(true));
    assert!(why.contains("already uses that name"), "{why}");

    let without = env.store.register_source_set(
        "ro",
        "Delta",
        "No-Intro/Test - System",
        None,
        Some(true),
        false,
        "Operator",
    );
    assert!(
        matches!(&without, Err(Error::Refused(why)) if why.contains("there is no folder at")),
        "{without:?}"
    );

    assert!(!ro.join("Delta").exists());
    assert!(!ro.join("Gamma/Delta").exists());
    assert!(!ro.join("Alpha").exists());
    assert!(Env::files(&elsewhere).is_empty() && !elsewhere.join("Delta").exists());
    assert!(env.store.source_set("Delta").is_err());
    assert!(
        env.store
            .roots()
            .root("ro")
            .unwrap()
            .writable_paths
            .is_empty()
    );
}

#[test]
fn a_source_set_folder_is_never_created_through_a_folder_swapped_for_a_symlink() {
    let env = Env::new();
    let ro = env.tmp.path().join("roots/ro");
    let shelf = ro.join("Shelf");
    std::fs::create_dir_all(&shelf).unwrap();
    let elsewhere = env.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (swapped, to) = (shelf.clone(), elsewhere.clone());
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::CreatingFolder {
            std::fs::remove_dir(&swapped).unwrap();
            std::os::unix::fs::symlink(&to, &swapped).unwrap();
        }
    })));

    let refused = create_set(&env, "Shelf/Delta", Some(true));

    env.store.hook_faults(None);
    assert!(
        matches!(&refused, Err(Error::Refused(why)) if why.contains("is a symbolic link")),
        "{refused:?}"
    );
    assert!(!elsewhere.join("Delta").exists());
    assert!(env.store.source_set("Delta").is_err());
}

#[test]
fn a_source_set_folder_is_never_created_through_a_root_swapped_for_a_symlink() {
    let env = Env::new();
    let ro = env.tmp.path().join("roots/ro");
    let moved = env.tmp.path().join("roots/ro-moved");
    let elsewhere = env.tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (from, aside, to) = (ro.clone(), moved.clone(), elsewhere.clone());
    env.store.hook_faults(Some(std::sync::Arc::new(move |at| {
        if at == Fault::CreatingFolder {
            std::fs::rename(&from, &aside).unwrap();
            std::os::unix::fs::symlink(&to, &from).unwrap();
        }
    })));

    let refused = create_set(&env, "Delta", Some(true));

    env.store.hook_faults(None);
    assert!(refused.is_err(), "{refused:?}");
    assert!(!elsewhere.join("Delta").exists());
    assert!(
        !moved.join("Delta").exists(),
        "what it made in the pinned root is removed"
    );
    assert!(env.store.source_set("Delta").is_err());
}

#[test]
fn a_source_set_folder_the_service_may_not_create_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let ro = env.tmp.path().join("roots/ro");
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    if rustix::fs::access(&ro, rustix::fs::Access::WRITE_OK).is_ok() {
        eprintln!("skipped: this user writes to read-only folders");
        return;
    }
    let refused = create_set(&env, "Delta", Some(true));
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(&refused, Err(Error::Refused(why)) if why.contains("may not write")),
        "{refused:?}"
    );
    assert!(env.store.source_set("Delta").is_err());
    assert!(
        env.store
            .roots()
            .root("ro")
            .unwrap()
            .writable_paths
            .is_empty()
    );
}

#[test]
fn a_registration_refused_leaves_its_roots_writable_paths_as_they_were() {
    let env = Env::new();
    let refused = env.store.register_source_set(
        "ro",
        "Gamma",
        "No-Intro/Test - System",
        None,
        Some(true),
        false,
        "Operator",
    );
    assert!(refused.is_err(), "{refused:?}");
    assert!(
        env.store
            .roots()
            .root("ro")
            .unwrap()
            .writable_paths
            .is_empty()
    );
    assert!(!env.store.source_set("Gamma").unwrap().repairs_may_change);
}

#[test]
fn stopping_stage_select_changing_a_source_set_voids_the_approved_repair_waiting_on_it() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let before = env.listing();
    let plan = env.plan();
    let job = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap()
        .job
        .unwrap();

    let changed = env
        .store
        .set_repairs_may_change("Alpha", false, "Operator")
        .unwrap();
    assert!(!changed.source_set.repairs_may_change);
    assert_eq!(
        changed.voided,
        [stage_select_api::roots::VoidedPlan {
            kind: stage_select_api::roots::VoidedPlanKind::Repair,
            plan: plan.id,
            job,
            writes_to: "source set Alpha".into(),
        }]
    );
    assert!(
        env.store
            .roots()
            .root("sets")
            .unwrap()
            .writable_paths
            .is_empty()
    );
    let ended = env.store.job(job).unwrap();
    assert_eq!(ended.state, JobState::Failed);
    assert!(
        ended
            .error
            .as_deref()
            .is_some_and(|e| e.contains("you stopped Stage Select changing source set Alpha")),
        "{ended:?}"
    );
    assert_eq!(env.listing(), before, "nothing was changed");

    let again = env
        .store
        .set_repairs_may_change("Alpha", true, "Operator")
        .unwrap();
    assert!(again.source_set.repairs_may_change && again.voided.is_empty());
    assert_eq!(
        env.store.roots().root("sets").unwrap().writable_paths,
        ["Alpha"]
    );
}

#[test]
fn whether_stage_select_may_change_a_source_set_cant_change_while_its_repair_runs() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    env.store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.claim_job().unwrap().unwrap();

    let refused = env.store.set_repairs_may_change("Alpha", false, "Operator");
    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains("source set Alpha")),
        "{refused:?}"
    );
    assert_eq!(
        env.store.roots().root("sets").unwrap().writable_paths,
        ["Alpha"]
    );
    assert!(
        env.store
            .set_repairs_may_change("Alpha", true, "Operator")
            .unwrap()
            .voided
            .is_empty(),
        "letting it change what it may already is nothing to do"
    );
}

#[test]
fn a_repair_plan_counts_the_files_it_walks_then_each_game_it_plans() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.put("Combat (USA).a26", b"combat");
    env.audit(AuditEvidence::Full);
    let meter = stage_select_store::PlanMeter::default();

    let metered = env
        .store
        .plan_repair_metered("Alpha", &PlanRepair::default(), &meter)
        .unwrap();

    use stage_select_api::planning::{PlanProgress, PlanStep};
    let step = |step, done, total| PlanProgress { step, done, total };
    assert_eq!(
        meter.ended(),
        [
            step(PlanStep::Reading, 0, 0),
            step(PlanStep::Walking, 2, 2),
            step(PlanStep::Planning, 4, 4),
        ]
    );
    assert_eq!(meter.progress(), step(PlanStep::Finishing, 0, 0));
    assert_eq!(
        metered.digest,
        env.plan().digest,
        "counting changes nothing planned"
    );
}

#[cfg(unix)]
#[test]
fn a_stage_select_folder_stage_select_can_write_and_others_cannot_lets_a_repair_run() {
    use crate::builds::{USABLE, make_usable, mode_of};
    for case in USABLE {
        let env = Env::new();
        env.put("Pong (Anthology).a26", b"pong");
        env.audit(AuditEvidence::Full);
        let first = env.approve(&env.plan());
        let state = env.set().join(".stage-select");
        make_usable(&state, case);
        let mode = mode_of(&state);
        env.put("Combat (Anthology).a26", b"combat");
        env.run_queued_audit(&first);

        let plan = env.plan();
        assert_eq!(
            item(&plan, "game:Combat (USA)").kind,
            RepairKind::Rename,
            "{case}"
        );
        env.approve(&plan);

        assert!(
            env.listing().contains(&"Combat (USA).zip".to_owned()),
            "{case}: {:?}",
            env.listing()
        );
        assert_eq!(
            env.store.source_kept_files("Alpha").unwrap().len(),
            2,
            "{case}"
        );
        assert_eq!(mode_of(&state), mode, "{case}: left as it is");
        assert!(
            plan.content.notes.is_empty(),
            "{case}: {:?}",
            plan.content.notes
        );
        stage_select_store::pretend_owner(&state, None).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_stage_select_folder_open_to_others_that_stage_select_owns_is_closed_and_the_repair_plan_says_so()
 {
    use crate::builds::{mode_of, set_mode};
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    let first = env.approve(&env.plan());
    let state = env.set().join(".stage-select");
    set_mode(&state, 0o777);
    env.put("Combat (Anthology).a26", b"combat");
    env.run_queued_audit(&first);

    let plan = env.plan();

    assert_eq!(
        mode_of(&state),
        0o770,
        "others' access removed, the group's kept"
    );
    assert!(
        plan.content.notes.contains(&format!(
            "Others had access to {} (its permissions were 777), so Stage Select removed their access: its \
             permissions are now 770.",
            state.display()
        )),
        "{:?}",
        plan.content.notes
    );
    env.approve(&plan);
    assert!(env.listing().contains(&"Combat (USA).zip".to_owned()));
}

/// A file a Repair moved into the Source Set's Kept Files is recorded kept only where the record says it is: one whose
/// retention area was moved meanwhile, as anyone in the folder's group may, is not recorded, and the step says where
/// to look.
#[test]
fn a_kept_files_folder_moved_while_a_repair_keeps_a_file_aside_is_never_recorded_as_the_files_place()
 {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    let keep = plan
        .content
        .steps
        .iter()
        .position(|s| matches!(s.step, RepairStep::Keep { .. }))
        .unwrap() as u32;
    let area = env.set().join(".stage-select/retained");
    let moved = env.set().join(".stage-select/retained-moved");
    let (from, to) = (area.clone(), moved.clone());
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |fault| {
            if fault == Fault::RepairMoved(keep) && from.exists() && !to.exists() {
                std::fs::rename(&from, &to).unwrap();
            }
        })));
    let approved = env
        .store
        .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.run_repair_job(&approved);
    env.store.hook_faults(None);

    let aside: Vec<String> = Env::files(&moved)
        .into_iter()
        .filter_map(|f| {
            f.rsplit('/')
                .next()?
                .strip_suffix(".kept")
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    let recorded = env.store.source_kept_files("Alpha").unwrap();
    assert!(
        recorded.iter().all(|k| k.name != aside[0]),
        "recorded where it is not: {recorded:?}"
    );
    let done = env.store.repair_plan(plan.id).unwrap();
    assert!(
        done.outcomes.iter().any(|o| o
            .error
            .as_deref()
            .is_some_and(|e| e.contains("was moved before it was recorded, so it is not at"))),
        "{:#?}",
        done.outcomes
    );
}

/// The first marker is never published open to others, whichever way its temporary file came to be: as it was being
/// written, or as a stop left it before the next repair took it up again.
#[cfg(unix)]
#[test]
fn a_first_marker_open_to_others_is_closed_before_it_is_published() {
    use crate::builds::{mode_of, set_mode};
    for case in ["as it is written", "after a stop"] {
        let env = Env::new();
        env.put("readme.txt", b"hello");
        env.audit(AuditEvidence::Full);
        let plan = env.plan();
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let temp = env.set().join(".stage-select/marker.new");
        let ended = match case {
            "as it is written" => {
                let at = temp.clone();
                env.store
                    .hook_faults(Some(std::sync::Arc::new(move |fault| {
                        if fault == Fault::RepairMarkerWritten {
                            set_mode(&at, 0o666);
                        }
                    })));
                let ended = env.run_repair_job(&approved);
                env.store.hook_faults(None);
                ended
            }
            _ => {
                env.store.inject_fault(Some(Fault::RepairMarkerChecked));
                let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    env.run_repair_job(&approved)
                }));
                assert!(ran.is_err(), "{ran:?}");
                env.store.inject_fault(None);
                set_mode(&temp, 0o666);
                env.store.recover_jobs(WORKERS).unwrap();
                env.run_repair_job(&env.store.repair_plan(plan.id).unwrap())
            }
        };

        assert_eq!(ended.state, JobState::Succeeded, "{case}: {ended:?}");
        let marker = env.set().join(".stage-select/marker");
        assert_eq!(mode_of(&marker), 0o660, "{case}");
        assert!(!temp.exists(), "{case}");
    }
}

#[test]
fn a_file_whose_permissions_alone_changed_since_the_audit_is_read_again_and_repaired() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.audit(AuditEvidence::Full);
    crate::placed_recovery::chmod(&env.set().join("Pong (Anthology).a26"));
    crate::placed_recovery::chmod(&env.set().join("Combat (USA).zip"));

    let plan = env.plan();

    assert!(plan.content.notes.is_empty(), "{:#?}", plan.content.notes);
    assert_eq!(item(&plan, "game:Pong (USA)").kind, RepairKind::Rename);
    assert_eq!(item(&plan, "game:Combat (USA)").kind, RepairKind::Repack);
    let walk = env.store.enqueue_stat_walk("Alpha", "Operator").unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, walk.id);
    env.store.run_stat_walk_job(walk.id).unwrap();
    let alpha = env.store.source_set("Alpha").unwrap();
    assert_eq!(
        (alpha.stale, alpha.unconfirmed),
        (vec![], 0),
        "the re-read recorded their new stamps"
    );
    let done = env.approve(&plan);
    env.run_queued_audit(&done);
    let pong = env.latest_report();
    let pong = pong.games.iter().find(|g| g.name == "Pong (USA)").unwrap();
    assert_eq!(pong.status, GameStatus::Complete);
}

#[test]
fn a_file_rewritten_unnoticed_since_the_audit_is_found_changed_by_its_re_read() {
    let env = Env::new();
    env.put("Pong (Anthology).a26", b"pong");
    env.audit(AuditEvidence::Full);
    rewrite_unnoticed(&env.set().join("Pong (Anthology).a26"), b"gnop");
    let job = env.store.enqueue_stat_walk("Alpha", "Operator").unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    env.store.run_stat_walk_job(job.id).unwrap();
    assert_eq!(env.store.source_set("Alpha").unwrap().unconfirmed, 1);

    let plan = env.plan();

    assert!(
        plan.content.notes.iter().any(|n| n
            == "Pong (Anthology).a26 changed since the audit read it, so it is left as it is; audit again to \
                repair it"),
        "{:#?}",
        plan.content.notes
    );
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.key != "game:Pong (USA)" || i.kind != RepairKind::Rename),
        "{:#?}",
        plan.content.items
    );
    // The re-read proved it changed: the source set is Stale, and no copy says only its permissions changed.
    let set = env.store.source_set("Alpha").unwrap();
    assert_eq!(set.unconfirmed, 0, "{set:?}");
    assert!(
        set.stale.iter().any(|s| matches!(
            s,
            stage_select_api::SourceSetStale::FilesChanged { changed: 1, .. }
        )),
        "{:?}",
        set.stale
    );
}
