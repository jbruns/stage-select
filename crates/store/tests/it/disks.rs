//! A MAME Source Set's Disks (ADR 0026): CHDs in their family's folder, `<parent>/<disk>.chd`. An Audit proves one by
//! reading every hunk of it with Stage Select's own reader (ADR 0035), and an incremental one reuses that; an Ingest
//! Folder's folder named for a Game, holding only CHDs, is assessed CHD by CHD, each verified before a repair files it
//! into its family's folder; and a repair never sets a Disk aside, nor writes one into a ZIP. None of it runs chdman.
//!
//! chdman makes the CHDs of these tests. It is found as the store finds it: `STAGE_SELECT_CHDMAN`, else `chdman` on the
//! `PATH`. Where it is missing those tests are skipped, except in CI, where they fail.

use std::path::{Path, PathBuf};

use crate::common::*;
use stage_select_api::ingest::{ItemState, Need, Proposal};
use stage_select_api::repair::{Fill, LackedRom, PlanRepair, RepairChoice, RepairKind, RepairPlan};
use stage_select_api::roots::{RootKind, RootSpec};
use stage_select_api::storage::{SetLayout, StoragePolicy, SystemStorage};
use stage_select_api::{AuditEvidence, EvidenceLevel, Finding, GameStatus, JobState, Reuse};
use stage_select_store::{Store, Workers};

const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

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

/// Makes a CHD of 64 KiB of noise from `seed` at `path` with chdman, with `extra` arguments, such as a parent to make
/// it a delta CHD against; returns its combined SHA-1.
fn make_chd(chdman: &Path, path: &Path, seed: u64, extra: &[&std::ffi::OsStr]) -> String {
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let raw = scratch.path().join("disk.raw");
    std::fs::write(&raw, noise(seed, 64 * 1024)).unwrap();
    let out = std::process::Command::new(chdman)
        .args(["createraw", "-hs", "4096", "-us", "512", "-i"])
        .arg(&raw)
        .arg("-o")
        .arg(path)
        .args(extra)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    stage_select_engine::chd::header(&std::fs::File::open(path).unwrap())
        .unwrap()
        .sha1
}

/// A store with the MAME Source Set `mame` in the Root `sets`, which a repair may write, and the Ingest Folder `in`,
/// which settles at once, both found with chdman `chdman`.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    /// The DAT is a ListXML of `machines`, each `(name, attributes, body)`.
    fn new(chdman: PathBuf, machines: &[(&str, &str, String)]) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        for dir in ["roots/sets/mame", "in"] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let store = Store::open(&tmp.path().join("store")).unwrap();
        store.use_chdman(Some(chdman));
        crate::register(
            &store,
            &[
                RootSpec::new("sets", tmp.path().join("roots/sets")),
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
            .import_dat_bytes(listxml(machines).as_bytes(), "mame.xml", None)
            .unwrap();
        store.add_source_set("sets", "mame", &revision.dat).unwrap();
        crate::let_change(&store, "mame");
        store.register_ingest_folder("in").unwrap();
        Env { tmp, store }
    }

    fn set(&self) -> PathBuf {
        self.tmp.path().join("roots/sets/mame")
    }

    fn ingest_dir(&self) -> PathBuf {
        self.tmp.path().join("in")
    }

    fn audit(&self, evidence: AuditEvidence) -> stage_select_api::Report {
        self.store
            .audit_source_set("mame", None, evidence)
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

    fn item(&self, name: &str) -> stage_select_api::ingest::IngestItem {
        let items = self.store.ingest_items("in").unwrap();
        items
            .iter()
            .find(|i| i.name == name)
            .cloned()
            .unwrap_or_else(|| panic!("no item {name} in {items:#?}"))
    }

    fn plan(&self) -> RepairPlan {
        self.store
            .plan_repair("mame", &PlanRepair::default())
            .unwrap()
    }

    /// Approves `plan`, runs its Repair Job, then the Audit it owes.
    fn approve(&self, plan: &RepairPlan) -> stage_select_api::Report {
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
        let latest = &self.store.history("mame").unwrap()[0];
        self.store.report(latest.id).unwrap()
    }
}

/// Every file under `dir`, as paths relative to it, but a marker.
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
        .filter(|p| p != ".stage-select/marker")
        .collect();
    found.sort();
    found
}

fn disk(name: &str, sha1: &str) -> String {
    format!(r#"    <disk name="{name}" sha1="{sha1}" region="ide:0:hdd" index="0" writable="no"/>"#)
}

fn status(report: &stage_select_api::Report, game: &str) -> GameStatus {
    report.games.iter().find(|g| g.name == game).unwrap().status
}

fn entry<'r>(report: &'r stage_select_api::Report, path: &str) -> &'r stage_select_api::Entry {
    report
        .entries
        .iter()
        .find(|e| e.path == path)
        .unwrap_or_else(|| panic!("no entry {path} in {:#?}", report.entries))
}

#[test]
fn a_disk_verified_by_a_full_audit_is_reused_by_the_next_incremental_audit() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let env = Env::new(chdman, &[("blaster", "", disk("blaster", &sha1))]);
    std::fs::create_dir_all(env.set().join("blaster")).unwrap();
    std::fs::copy(
        scratch.path().join("blaster.chd"),
        env.set().join("blaster/blaster.chd"),
    )
    .unwrap();

    let full = env.audit(AuditEvidence::Full);
    let incremental = env.audit(AuditEvidence::Incremental);

    for report in [&full, &incremental] {
        let e = entry(report, "blaster/blaster.chd");
        assert_eq!(e.finding, Finding::Matched);
        assert_eq!(e.evidence.as_ref().unwrap().level, EvidenceLevel::Payload);
        assert_eq!(status(report, "blaster"), GameStatus::Complete);
    }
    let full = entry(&full, "blaster/blaster.chd")
        .evidence
        .clone()
        .unwrap();
    let reused = entry(&incremental, "blaster/blaster.chd")
        .evidence
        .clone()
        .unwrap();
    assert_eq!(full.reused, None);
    assert_eq!(reused.reused, Some(Reuse::UnchangedFileHeuristic));
    assert_eq!(reused.read_at, full.read_at);
}

#[test]
fn an_ingest_folder_of_a_familys_chds_is_assessed_verified_and_filed_into_the_parents_folder() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let incoming = scratch.path().join("blasterj");
    let parent_sha1 = make_chd(&chdman, &incoming.join("blaster.chd"), 1, &[]);
    let clone_sha1 = make_chd(&chdman, &incoming.join("blasterj.chd"), 2, &[]);
    // The folder is named for the clone, and holds its parent's Disk too: both are the family's.
    let env = Env::new(
        chdman,
        &[
            ("blaster", "", disk("blaster", &parent_sha1)),
            (
                "blasterj",
                r#"cloneof="blaster" romof="blaster""#,
                format!(
                    "{}\n{}",
                    disk("blaster", &parent_sha1).replace("<disk ", r#"<disk merge="blaster" "#),
                    disk("blasterj", &clone_sha1)
                ),
            ),
        ],
    );
    copy_dir(&incoming, &env.ingest_dir().join("blasterj"));
    let before = env.audit(AuditEvidence::Full);
    assert_eq!(status(&before, "blasterj"), GameStatus::Missing);

    env.scan();

    for (name, game) in [
        ("blasterj/blaster.chd", "blaster"),
        ("blasterj/blasterj.chd", "blasterj"),
    ] {
        let item = env.item(name);
        assert_eq!(item.state, ItemState::Assessed, "{item:#?}");
        assert!(
            item.assessment.matches.iter().any(|m| m.game == game),
            "{item:#?}"
        );
        assert!(matches!(
            item.assessment.proposal,
            Some(Proposal::SourceSet {
                need: Need::Missing,
                ..
            })
        ));
    }
    let plan = env.plan();
    for target in ["blaster/blaster.chd", "blaster/blasterj.chd"] {
        let item = plan
            .content
            .items
            .iter()
            .find(|i| i.key == format!("disk:{target}"))
            .unwrap_or_else(|| panic!("no disk item {target} in {:#?}", plan.content.items));
        assert_eq!(item.kind, RepairKind::Fill);
        assert_eq!(item.default, RepairChoice::Apply);
    }
    assert_eq!(plan.content.items.len(), 2, "{:#?}", plan.content.items);

    let after = env.approve(&plan);

    assert_eq!(
        files(&env.set()),
        ["blaster/blaster.chd", "blaster/blasterj.chd"]
    );
    assert!(
        files(&env.ingest_dir()).is_empty(),
        "{:?}",
        files(&env.ingest_dir())
    );
    for game in ["blaster", "blasterj"] {
        assert_eq!(status(&after, game), GameStatus::Complete, "{game}");
    }
    let filed = entry(&after, "blaster/blasterj.chd");
    assert_eq!(filed.finding, Finding::Matched);
    assert_eq!(
        filed.evidence.as_ref().unwrap().level,
        EvidenceLevel::Payload
    );
}

#[test]
fn a_disk_a_game_shares_with_its_bios_is_filed_into_the_bioss_folder_under_its_name() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("drv/drvdisk.chd"), 1, &[]);
    let env = Env::new(
        chdman,
        &[
            ("sysbios", r#"isbios="yes""#, disk("biosdisk", &sha1)),
            (
                "drv",
                r#"romof="sysbios""#,
                disk("drvdisk", &sha1).replace("<disk ", r#"<disk merge="biosdisk" "#),
            ),
        ],
    );
    copy_dir(&scratch.path().join("drv"), &env.ingest_dir().join("drv"));
    env.audit(AuditEvidence::Full);
    env.scan();

    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .any(|i| i.key == "disk:sysbios/biosdisk.chd"),
        "{:#?}",
        plan.content.items
    );
    let after = env.approve(&plan);
    assert_eq!(files(&env.set()), ["sysbios/biosdisk.chd"]);
    assert_eq!(status(&after, "drv"), GameStatus::Complete);
}

#[test]
fn a_chd_in_an_ingest_folder_that_doesnt_verify_or_is_a_delta_stays_put_with_why() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let parent = scratch.path().join("blaster.chd");
    let parent_sha1 = make_chd(&chdman, &parent, 1, &[]);
    let delta_sha1 = make_chd(
        &chdman,
        &scratch.path().join("blasterj.chd"),
        2,
        &["-op".as_ref(), parent.as_os_str()],
    );
    let raw_sha1 = make_chd(
        &chdman,
        &scratch.path().join("raw.chd"),
        3,
        &["-c".as_ref(), "none".as_ref()],
    );
    let env = Env::new(
        chdman,
        &[
            ("blaster", "", disk("blaster", &parent_sha1)),
            (
                "blasterj",
                r#"cloneof="blaster" romof="blaster""#,
                format!(
                    "{}\n{}",
                    disk("blasterj", &delta_sha1),
                    disk("raw", &raw_sha1)
                ),
            ),
        ],
    );
    let incoming = env.ingest_dir().join("blaster");
    std::fs::create_dir_all(&incoming).unwrap();
    std::fs::copy(
        scratch.path().join("blasterj.chd"),
        incoming.join("blasterj.chd"),
    )
    .unwrap();
    std::fs::copy(scratch.path().join("raw.chd"), incoming.join("raw.chd")).unwrap();
    write_file(&env.ingest_dir().join("blasterj/readme.txt"), b"notes");
    // A hidden file beside the CHDs is passed over: the folder is still a folder of disks.
    write_file(&incoming.join(".DS_Store"), b"finder");
    env.audit(AuditEvidence::Full);

    env.scan();

    let delta = env.item("blaster/blasterj.chd");
    assert_eq!(delta.state, ItemState::Unsupported);
    let why = delta.reason.unwrap();
    assert!(why.contains("delta CHD"), "{why}");
    assert!(why.contains("blaster.chd of blaster"), "{why}");
    let raw = env.item("blaster/raw.chd");
    assert_eq!(raw.state, ItemState::Unreadable, "{raw:#?}");
    let why = raw.reason.unwrap();
    assert!(why.contains("records no SHA-1"), "{why}");
    assert!(why.contains("uncompressed"), "{why}");
    let mixed = env.item("blasterj");
    assert_eq!(mixed.state, ItemState::Unsupported);
    assert!(
        mixed
            .reason
            .unwrap()
            .contains("readme.txt in it is not a CHD")
    );
    let plan = env.plan();
    assert!(
        plan.content
            .items
            .iter()
            .all(|i| !i.key.starts_with("disk:")),
        "{:#?}",
        plan.content.items
    );
}

#[test]
fn a_repair_leaves_a_complete_games_disk_where_it_is_and_never_writes_it_into_its_zip() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let rom = format!(
        r#"    <rom name="prog.u1" size="7" crc="{:08x}"/>"#,
        crc32fast::hash(b"program")
    );
    let env = Env::new(
        chdman,
        &[("blaster", "", format!("{rom}\n{}", disk("blaster", &sha1)))],
    );
    // Its ROM is loose, so a repair repacks it into its ZIP, without its Disk.
    write_file(&env.set().join("prog.u1"), b"program");
    std::fs::create_dir_all(env.set().join("blaster")).unwrap();
    std::fs::copy(
        scratch.path().join("blaster.chd"),
        env.set().join("blaster/blaster.chd"),
    )
    .unwrap();
    env.audit(AuditEvidence::Full);

    let plan = env.plan();

    assert!(
        plan.content
            .items
            .iter()
            .all(|i| i.path.as_deref() != Some("blaster/blaster.chd")),
        "{:#?}",
        plan.content.items
    );
    let after = env.approve(&plan);
    assert_eq!(
        files(&env.set()),
        [
            ".stage-select/retained/1/prog.u1.kept",
            "blaster.zip",
            "blaster/blaster.chd"
        ]
    );
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
}

#[test]
fn a_family_repacked_into_any_set_layout_leaves_its_disk_in_its_parents_folder() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let rom = |name: &str, payload: &[u8]| {
        format!(
            r#"    <rom name="{name}" size="{}" crc="{:08x}"/>"#,
            payload.len(),
            crc32fast::hash(payload)
        )
    };
    let shared = format!(
        r#"    <disk name="blaster" merge="blaster" sha1="{sha1}" region="ide:0:hdd" index="0" writable="no"/>"#
    );
    for layout in SetLayout::ALL {
        let env = Env::new(
            chdman.clone(),
            &[
                (
                    "blaster",
                    "",
                    format!("{}\n{}", rom("prog.u1", b"program"), disk("blaster", &sha1)),
                ),
                (
                    "blasterj",
                    r#"cloneof="blaster" romof="blaster""#,
                    format!("{}\n{shared}", rom("progj.u1", b"program j")),
                ),
            ],
        );
        // Its ROMs are loose, so a repair writes each Game's ZIP as the Set Layout gives it.
        write_file(&env.set().join("prog.u1"), b"program");
        write_file(&env.set().join("progj.u1"), b"program j");
        std::fs::create_dir_all(env.set().join("blaster")).unwrap();
        std::fs::copy(
            scratch.path().join("blaster.chd"),
            env.set().join("blaster/blaster.chd"),
        )
        .unwrap();
        let mut policy = StoragePolicy::default();
        policy.source_sets.systems.insert(
            "MAME/MAME".into(),
            SystemStorage {
                set_layout: Some(layout),
                ..SystemStorage::default()
            },
        );
        env.store.set_storage_policy(&policy, "Operator").unwrap();
        env.audit(AuditEvidence::Full);

        let plan = env.plan();

        assert!(
            (plan.content.items.iter()).all(|i| i.path.as_deref() != Some("blaster/blaster.chd")),
            "{layout:?}: {:#?}",
            plan.content.items
        );
        let after = env.approve(&plan);
        let zips = match layout {
            SetLayout::Merged => vec!["blaster.zip"],
            _ => vec!["blaster.zip", "blasterj.zip"],
        };
        let files = files(&env.set());
        assert!(
            files.contains(&"blaster/blaster.chd".to_owned()),
            "{layout:?}: {files:?}"
        );
        for zip in zips {
            assert!(files.contains(&zip.to_owned()), "{layout:?}: {files:?}");
        }
        assert!(
            !files.iter().any(|f| f.ends_with(".chd.kept")),
            "{layout:?}: {files:?}"
        );
        for game in ["blaster", "blasterj"] {
            assert_eq!(
                status(&after, game),
                GameStatus::Complete,
                "{layout:?}: {game}"
            );
        }
    }
}

#[test]
fn a_game_whose_disk_no_ingest_folder_holds_is_left_incomplete_naming_the_disk() {
    // No CHD is made or read, so chdman need not be there.
    let scratch = tempfile::tempdir().unwrap();
    let rom = format!(
        r#"    <rom name="prog.u1" size="7" crc="{:08x}"/>"#,
        crc32fast::hash(b"program")
    );
    let sha1 = "0123456789abcdef0123456789abcdef01234567";
    let env = Env::new(
        scratch.path().join("no-chdman"),
        &[("blaster", "", format!("{rom}\n{}", disk("blaster", sha1)))],
    );
    write_zip(&env.set().join("blaster.zip"), &[("prog.u1", b"program")]);
    let report = env.audit(AuditEvidence::Full);
    assert_eq!(status(&report, "blaster"), GameStatus::Incomplete);

    let plan = env.plan();
    // The source set's summary says the same before you plan, naming no item.
    assert_eq!(
        &env.store.unfillable_games("mame").unwrap(),
        &plan.content.left_incomplete
    );

    let left = &plan.content.left_incomplete;
    assert_eq!(left.len(), 1, "{left:#?}");
    assert_eq!(left[0].game, "blaster");
    assert_eq!(
        left[0].lacks,
        [LackedRom {
            name: "blaster.chd".into(),
            fill: Fill::IngestDisk
        }]
    );
    assert_eq!(left[0].ingest_folders, ["in"]);
}

#[test]
fn a_disk_filed_from_an_ingest_folder_replaces_an_older_chd_which_is_kept_aside() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster/blaster.chd"), 1, &[]);
    let env = Env::new(chdman, &[("blaster", "", disk("blaster", &sha1))]);
    copy_dir(
        &scratch.path().join("blaster"),
        &env.ingest_dir().join("blaster"),
    );
    // A version 3 CHD's header: its tag, length and version, and nothing a disk can match.
    let mut old = b"MComprHD".to_vec();
    old.extend_from_slice(&120u32.to_be_bytes());
    old.extend_from_slice(&3u32.to_be_bytes());
    old.resize(120, 0);
    write_file(&env.set().join("blaster/blaster.chd"), &old);
    let before = env.audit(AuditEvidence::Full);
    assert_eq!(
        entry(&before, "blaster/blaster.chd").finding,
        Finding::Unmatched
    );
    env.scan();

    let plan = env.plan();

    let item = plan
        .content
        .items
        .iter()
        .find(|i| i.key == "disk:blaster/blaster.chd")
        .unwrap_or_else(|| panic!("{:#?}", plan.content.items));
    assert_eq!(item.kind, RepairKind::Replace);
    let after = env.approve(&plan);
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
    let kept: Vec<String> = files(&env.set())
        .into_iter()
        .filter(|f| f.starts_with(".stage-select/retained/"))
        .collect();
    assert_eq!(kept.len(), 1, "{:?}", files(&env.set()));
    assert!(kept[0].ends_with("blaster.chd.kept"), "{kept:?}");
}

#[test]
fn a_games_zip_of_its_roms_and_a_folder_of_its_disk_fill_it_together() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("chds/blaster.chd"), 1, &[]);
    let rom = format!(
        r#"    <rom name="prog.u1" size="7" crc="{:08x}"/>"#,
        crc32fast::hash(b"program")
    );
    let env = Env::new(
        chdman,
        &[("blaster", "", format!("{rom}\n{}", disk("blaster", &sha1)))],
    );
    // The ZIP holds every ROM the Game needs but its Disk, which is a CHD of its own.
    write_zip(
        &env.ingest_dir().join("blaster.zip"),
        &[("prog.u1", b"program")],
    );
    copy_dir(
        &scratch.path().join("chds"),
        &env.ingest_dir().join("blaster"),
    );
    env.audit(AuditEvidence::Full);
    env.scan();

    let zip = env.item("blaster.zip");
    assert_eq!(zip.state, ItemState::Assessed, "{zip:#?}");
    let matched = zip
        .assessment
        .matches
        .iter()
        .find(|m| m.game == "blaster")
        .unwrap_or_else(|| panic!("{zip:#?}"));
    assert!(matched.complete, "{zip:#?}");
    assert_eq!(matched.need, Need::Missing);
    let plan = env.plan();
    for key in ["game:blaster", "disk:blaster/blaster.chd"] {
        let item = plan
            .content
            .items
            .iter()
            .find(|i| i.key == key)
            .unwrap_or_else(|| panic!("no item {key} in {:#?}", plan.content.items));
        assert_eq!(item.kind, RepairKind::Fill, "{item:#?}");
    }

    let after = env.approve(&plan);

    assert_eq!(files(&env.set()), ["blaster.zip", "blaster/blaster.chd"]);
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
}

/// How the Games `blasterj` and `blasteru` of [`two_disks_of_one_chd`] are of one family with `blaster`.
#[derive(Debug, Clone, Copy)]
enum Kin {
    /// Clones of `blaster`: both Disks are in its folder, where each counts for both Games.
    Clones,
    /// Parents of their own whose BIOS is `blaster`: each Disk is in its own Game's folder.
    Bios,
}

impl Kin {
    /// Where the Disk `disk` of Game `game` goes.
    fn target(self, game: &str, disk: &str) -> String {
        match self {
            Kin::Clones => format!("blaster/{disk}.chd"),
            Kin::Bios => format!("{game}/{disk}.chd"),
        }
    }
}

/// A ROM named `name`, whose bytes are its name.
fn named_rom(name: &str) -> String {
    format!(
        r#"    <rom name="{name}" size="{}" crc="{:08x}"/>"#,
        name.len(),
        crc32fast::hash(name.as_bytes())
    )
}

/// A store whose Games `blasterj` and `blasteru`, Incomplete, of one family with `blaster` as `kin` says, each list a
/// Disk of one SHA-1 that `blaster` lists none of, under names of their own, `discj` and `discu`, both missing, and
/// whose Ingest Folder holds one CHD of it, `blaster/disc.chd`: one item that fills both.
fn two_disks_of_one_chd(chdman: PathBuf, kin: Kin) -> Env {
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("chds/disc.chd"), 1, &[]);
    let (parent, child) = match kin {
        Kin::Clones => ("", r#"cloneof="blaster" romof="blaster""#),
        Kin::Bios => (r#"isbios="yes""#, r#"romof="blaster""#),
    };
    let env = Env::new(
        chdman,
        &[
            ("blaster", parent, named_rom("prog.u1")),
            (
                "blasterj",
                child,
                format!("{}\n{}", named_rom("progj.u1"), disk("discj", &sha1)),
            ),
            (
                "blasteru",
                child,
                format!("{}\n{}", named_rom("progu.u1"), disk("discu", &sha1)),
            ),
        ],
    );
    write_zip(&env.set().join("blaster.zip"), &[("prog.u1", b"prog.u1")]);
    for (game, rom) in [("blasterj", "progj.u1"), ("blasteru", "progu.u1")] {
        // A non-merged ZIP holds its BIOS's ROMs too.
        let mut roms: Vec<(&str, &[u8])> = vec![(rom, rom.as_bytes())];
        if let Kin::Bios = kin {
            roms.push(("prog.u1", b"prog.u1"));
        }
        write_zip(&env.set().join(format!("{game}.zip")), &roms);
    }
    copy_dir(
        &scratch.path().join("chds"),
        &env.ingest_dir().join("blaster"),
    );
    let report = env.audit(AuditEvidence::Full);
    for game in ["blasterj", "blasteru"] {
        assert_eq!(
            status(&report, game),
            GameStatus::Incomplete,
            "{kin:?}: {game}"
        );
    }
    env.scan();
    let item = env.item("blaster/disc.chd");
    assert_eq!(item.state, ItemState::Assessed, "{item:#?}");
    env
}

/// Every CHD under `dir`, as paths relative to it.
fn chds(dir: &Path) -> Vec<String> {
    let mut found = files(dir);
    found.retain(|f| f.ends_with(".chd"));
    found
}

/// The plan for `env` with each item of `left` left.
fn plan_leaving(env: &Env, left: &[&str]) -> RepairPlan {
    let choices = (left.iter())
        .map(|key| (key.to_string(), RepairChoice::Leave))
        .collect();
    env.store
        .plan_repair(
            "mame",
            &PlanRepair {
                choices,
                ..Default::default()
            },
        )
        .unwrap()
}

/// Asserts that `plan` fills each of `keys`, and leaves no Game Incomplete, as the Source Set's summary says too.
fn assert_fills(env: &Env, plan: &RepairPlan, keys: &[&str]) {
    for key in keys {
        let item = (plan.content.items.iter())
            .find(|i| i.key == *key)
            .unwrap_or_else(|| panic!("no item {key} in {:#?}", plan.content.items));
        assert!(
            matches!(item.kind, RepairKind::Fill | RepairKind::Replace),
            "{item:#?}"
        );
        assert_eq!(item.chosen, RepairChoice::Apply, "{item:#?}");
    }
    assert_eq!(plan.content.left_incomplete, [], "{plan:#?}");
    assert_eq!(
        &env.store.unfillable_games("mame").unwrap(),
        &plan.content.left_incomplete
    );
}

#[test]
fn one_ingest_item_holding_two_missing_disks_of_a_family_fills_both_in_one_repair() {
    for kin in [Kin::Clones, Kin::Bios] {
        let Some(chdman) = chdman() else { return };
        let env = two_disks_of_one_chd(chdman, kin);
        let (j, u) = (
            kin.target("blasterj", "discj"),
            kin.target("blasteru", "discu"),
        );

        let plan = env.plan();
        assert_fills(&env, &plan, &[&format!("disk:{j}"), &format!("disk:{u}")]);
        let after = env.approve(&plan);

        let mut both = vec![j.clone(), u.clone()];
        both.sort();
        assert_eq!(chds(&env.set()), both, "{kin:?}");
        for game in ["blasterj", "blasteru"] {
            assert_eq!(
                status(&after, game),
                GameStatus::Complete,
                "{kin:?}: {game}"
            );
        }
        // The last fill moved the item out of the Ingest Folder.
        assert_eq!(files(&env.ingest_dir()), Vec::<String>::new(), "{kin:?}");
    }
}

#[test]
fn leaving_one_disk_an_ingest_item_fills_copies_it_into_the_other_and_keeps_it_for_the_next_repair()
{
    for (left_game, left_disk, other_game, other_disk) in [
        ("blasterj", "discj", "blasteru", "discu"),
        ("blasteru", "discu", "blasterj", "discj"),
    ] {
        let Some(chdman) = chdman() else { return };
        let env = two_disks_of_one_chd(chdman, Kin::Bios);
        let left = Kin::Bios.target(left_game, left_disk);
        let filled = Kin::Bios.target(other_game, other_disk);

        let plan = plan_leaving(&env, &[&format!("disk:{left}")]);
        let after = env.approve(&plan);

        assert_eq!(chds(&env.set()), [filled], "leaving {left}");
        assert_eq!(status(&after, other_game), GameStatus::Complete);
        assert_eq!(status(&after, left_game), GameStatus::Incomplete);
        // A fill from it was left, so the item stays for it.
        assert_eq!(
            files(&env.ingest_dir()),
            ["blaster/disc.chd"],
            "leaving {left}"
        );

        // The next repair fills the Disk the Operator left from it.
        let next = env.plan();
        assert_fills(&env, &next, &[&format!("disk:{left}")]);
        let after = env.approve(&next);
        assert_eq!(status(&after, left_game), GameStatus::Complete);
        assert_eq!(
            files(&env.ingest_dir()),
            Vec::<String>::new(),
            "leaving {left}"
        );
    }
}

#[test]
fn a_disk_whose_copy_fails_leaves_the_item_for_the_next_repair_while_the_other_is_filled() {
    for kin in [Kin::Clones, Kin::Bios] {
        let Some(chdman) = chdman() else { return };
        let env = two_disks_of_one_chd(chdman, kin);
        let (j, u) = (
            kin.target("blasterj", "discj"),
            kin.target("blasteru", "discu"),
        );
        let plan = env.plan();
        let approved = env
            .store
            .approve_repair(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();
        let job = approved.job.expect("an approved repair has a job");
        // A file put in the first fill's place since the Operator approved it, which a fill never replaces.
        write_file(&env.set().join(&j), b"in the way");
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, job);
        env.store.run_repair_job(job, None).unwrap();

        let done = env.store.repair_plan(plan.id).unwrap();
        let outcome = |key: &str| {
            (done.outcomes.iter())
                .find(|o| o.item == key)
                .unwrap_or_else(|| panic!("no outcome {key} in {:#?}", done.outcomes))
        };
        assert!(!outcome(&format!("disk:{j}")).done, "{done:#?}");
        assert!(outcome(&format!("disk:{u}")).done, "{done:#?}");
        assert_eq!(std::fs::read(env.set().join(&j)).unwrap(), b"in the way");
        // The fill that would have moved it copied it, as the first didn't.
        assert_eq!(files(&env.ingest_dir()), ["blaster/disc.chd"], "{kin:?}");

        // The Audit the repair owes.
        env.store.fulfil_repair_audits().unwrap();
        let audit = (env.store.repair_plan(plan.id).unwrap())
            .audit_job
            .expect("a repair queues an audit");
        assert_eq!(env.store.claim_job().unwrap().unwrap().id, audit);
        env.store.run_audit_job(audit, None).unwrap();
        let next = env.plan();
        match kin {
            // A clone's Disk counts from its parent's folder under any name of the family (ADR 0025), so the CHD the
            // other fill wrote is blasterj's too: nothing is missing, and the next repair fills nothing.
            Kin::Clones => {
                let report = env.audit(AuditEvidence::Incremental);
                for game in ["blasterj", "blasteru"] {
                    assert_eq!(status(&report, game), GameStatus::Complete, "{game}");
                }
                assert!(
                    !next
                        .content
                        .items
                        .iter()
                        .any(|i| i.key.starts_with("disk:")),
                    "{:#?}",
                    next.content.items
                );
            }
            // In its own Game's folder, it is filled from the item that stayed, the file in its way kept aside.
            Kin::Bios => {
                assert_fills(&env, &next, &[&format!("disk:{j}")]);
                let after = env.approve(&next);
                assert_eq!(status(&after, "blasterj"), GameStatus::Complete);
                assert_eq!(files(&env.ingest_dir()), Vec::<String>::new());
            }
        }
    }
}

#[test]
fn one_ingest_item_fills_two_disks_of_one_sha1_a_game_lists_under_two_names() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("chds/disc.chd"), 1, &[]);
    let env = Env::new(
        chdman,
        &[(
            "blaster",
            "",
            format!(
                "{}\n{}\n{}",
                named_rom("prog.u1"),
                disk("disc1", &sha1),
                disk("disc2", &sha1)
            ),
        )],
    );
    write_zip(&env.set().join("blaster.zip"), &[("prog.u1", b"prog.u1")]);
    copy_dir(
        &scratch.path().join("chds"),
        &env.ingest_dir().join("blaster"),
    );
    env.audit(AuditEvidence::Full);
    env.scan();

    let plan = env.plan();
    assert_fills(
        &env,
        &plan,
        &["disk:blaster/disc1.chd", "disk:blaster/disc2.chd"],
    );
    let after = env.approve(&plan);

    assert_eq!(chds(&env.set()), ["blaster/disc1.chd", "blaster/disc2.chd"]);
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
    assert_eq!(files(&env.ingest_dir()), Vec::<String>::new());
}

#[test]
fn a_disk_whose_chd_is_only_in_a_zip_in_an_ingest_folder_says_to_extract_it() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("disc.chd"), 1, &[]);
    let env = Env::new(
        chdman,
        &[(
            "blaster",
            "",
            format!("{}\n{}", named_rom("prog.u1"), disk("disc", &sha1)),
        )],
    );
    write_zip(&env.set().join("blaster.zip"), &[("prog.u1", b"prog.u1")]);
    let chd = std::fs::read(scratch.path().join("disc.chd")).unwrap();
    write_zip(&env.ingest_dir().join("blaster.zip"), &[("disc.chd", &chd)]);
    env.audit(AuditEvidence::Full);
    env.scan();

    let plan = env.plan();

    let left = &plan.content.left_incomplete;
    assert_eq!(left.len(), 1, "{left:#?}");
    assert_eq!(
        left[0].lacks,
        [LackedRom {
            name: "disc.chd".into(),
            fill: Fill::IngestDisk
        }]
    );
    assert!(
        left[0]
            .fill_line(Fill::IngestDisk)
            .contains("Put the CHD itself in the folder, extracted from any ZIP or 7z"),
        "{left:#?}"
    );
}

#[test]
fn a_folder_of_a_games_two_chds_fills_both_its_disks() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let one = make_chd(&chdman, &scratch.path().join("chds/disc1.chd"), 1, &[]);
    let two = make_chd(&chdman, &scratch.path().join("chds/disc2.chd"), 2, &[]);
    let env = Env::new(
        chdman,
        &[(
            "blaster",
            "",
            format!(
                "{}\n{}\n{}",
                named_rom("prog.u1"),
                disk("disc1", &one),
                disk("disc2", &two)
            ),
        )],
    );
    write_zip(&env.set().join("blaster.zip"), &[("prog.u1", b"prog.u1")]);
    copy_dir(
        &scratch.path().join("chds"),
        &env.ingest_dir().join("blaster"),
    );
    env.audit(AuditEvidence::Full);
    env.scan();

    let plan = env.plan();
    assert_fills(
        &env,
        &plan,
        &["disk:blaster/disc1.chd", "disk:blaster/disc2.chd"],
    );
    let after = env.approve(&plan);

    assert_eq!(chds(&env.set()), ["blaster/disc1.chd", "blaster/disc2.chd"]);
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
}

/// A chdman that, run, leaves `ran` beside itself and fails: in `dir`, made there.
fn tattling_chdman(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("chdman");
    std::fs::write(
        &path,
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/ran\"\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[test]
fn an_audit_and_a_scan_of_disks_start_no_chdman_and_take_no_archive_gate_permit() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let held = scratch.path().join("held");
    let sha1 = make_chd(&chdman, &held.join("blaster.chd"), 1, &[]);
    let clone_sha1 = make_chd(&chdman, &scratch.path().join("in/blasterj.chd"), 2, &[]);
    let fake = tempfile::tempdir().unwrap();
    let env = Env::new(
        tattling_chdman(fake.path()),
        &[
            ("blaster", "", disk("blaster", &sha1)),
            (
                "blasterj",
                r#"cloneof="blaster" romof="blaster""#,
                disk("blasterj", &clone_sha1),
            ),
        ],
    );
    copy_dir(&held, &env.set().join("blaster"));
    copy_dir(
        &scratch.path().join("in"),
        &env.ingest_dir().join("blasterj"),
    );
    let gate = env.store.archive_gate_seam();

    let full = env.audit(AuditEvidence::Full);
    let incremental = env.audit(AuditEvidence::Incremental);
    env.scan();

    for report in [&full, &incremental] {
        let e = entry(report, "blaster/blaster.chd");
        assert_eq!(e.finding, Finding::Matched, "{e:#?}");
        assert_eq!(e.evidence.as_ref().unwrap().level, EvidenceLevel::Payload);
    }
    let item = env.item("blasterj/blasterj.chd");
    assert_eq!(item.state, ItemState::Assessed, "{item:#?}");
    assert!(!fake.path().join("ran").exists(), "chdman ran for a disk");
    assert_eq!(gate.most_at_once(), 0, "a disk's read took a gate permit");
}

#[test]
fn a_damaged_disk_put_right_is_read_again_by_the_next_incremental_audit() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster/blaster.chd"), 1, &[]);
    let env = Env::new(chdman, &[("blaster", "", disk("blaster", &sha1))]);
    copy_dir(&scratch.path().join("blaster"), &env.set().join("blaster"));
    // Damaged, it is refuted; put right, it is read again, never taken from the earlier read.
    let good = std::fs::read(env.set().join("blaster/blaster.chd")).unwrap();
    let mut bad = good.clone();
    bad[200] ^= 0x5a;
    std::fs::write(env.set().join("blaster/blaster.chd"), &bad).unwrap();
    let unread = env.audit(AuditEvidence::Full);
    let e = entry(&unread, "blaster/blaster.chd");
    assert_eq!(e.finding, Finding::Unreadable);
    assert!(
        e.reason.as_deref().unwrap().contains("its CHD is damaged"),
        "{e:#?}"
    );

    std::fs::write(env.set().join("blaster/blaster.chd"), &good).unwrap();
    let after = env.audit(AuditEvidence::Incremental);

    let e = entry(&after, "blaster/blaster.chd");
    assert_eq!(e.finding, Finding::Matched);
    let evidence = e.evidence.as_ref().unwrap();
    assert_eq!(evidence.level, EvidenceLevel::Payload);
    assert_eq!(evidence.reused, None);
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
}

/// A version 4 CHD of 32 hunks of noise, as chdman before version 5 made them; its bytes and its header's combined
/// SHA-1. chdman makes none any more, so Stage Select's test fixture writes it.
fn v4_chd() -> (Vec<u8>, String) {
    let image: Vec<u8> = (0..32u64).flat_map(|i| noise(i % 5, 4096)).collect();
    let bytes = stage_select_test_fixtures::chd::v4(&image, 4096);
    let scratch = tempfile::tempdir().unwrap();
    let path = scratch.path().join("v4.chd");
    std::fs::write(&path, &bytes).unwrap();
    let sha1 = stage_select_engine::chd::read_header(&std::fs::File::open(&path).unwrap())
        .unwrap()
        .sha1;
    (bytes, sha1)
}

#[test]
fn a_version_4_chd_an_earlier_release_refused_in_an_ingest_folder_is_read_again_as_a_disk() {
    let (bytes, sha1) = v4_chd();
    let scratch = tempfile::tempdir().unwrap();
    let env = Env::new(
        scratch.path().join("no-chdman"),
        &[("blaster", "", disk("blaster", &sha1))],
    );
    write_file(&env.ingest_dir().join("blaster/blaster.chd"), &bytes);
    env.audit(AuditEvidence::Full);
    env.scan();
    assert_eq!(env.item("blaster/blaster.chd").state, ItemState::Assessed);
    // As a release before version 4 CHDs were disks left it: read, and refused as no disk, its stamp unchanged since.
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let refused = db
        .execute(
            "UPDATE ingest_items SET probe = json_set(probe, '$.disk', json('{\"no_disk\": {\"why\": \"it is a \
             version 4 CHD, and only a version 5 CHD can match a disk; update it outside Stage Select, with chdman \
             copy, then audit again\"}}')), state = 'unsupported', reason = 'it is a version 4 CHD' \
             WHERE name = 'blaster/blaster.chd'",
            [],
        )
        .unwrap();
    assert_eq!(refused, 1);
    drop(db);

    env.scan();

    let item = env.item("blaster/blaster.chd");
    assert_eq!(item.state, ItemState::Assessed, "{item:#?}");
    assert!(matches!(
        item.assessment.proposal,
        Some(Proposal::SourceSet {
            need: Need::Missing,
            ..
        })
    ));
}

#[test]
fn a_version_4_disk_an_earlier_release_found_unmatched_is_proven_by_the_next_incremental_audit() {
    let (bytes, sha1) = v4_chd();
    let scratch = tempfile::tempdir().unwrap();
    let env = Env::new(
        scratch.path().join("no-chdman"),
        &[("blaster", "", disk("blaster", &sha1))],
    );
    write_file(&env.set().join("blaster/blaster.chd"), &bytes);
    env.audit(AuditEvidence::Full);
    // As a release before version 4 CHDs were disks left it: no read of it kept, only its stamp, as unreadable.
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let forgotten = db
        .execute(
            "DELETE FROM payload_reads WHERE path = 'blaster/blaster.chd'",
            [],
        )
        .unwrap();
    assert_eq!(forgotten, 1);
    db.execute(
        "UPDATE audit_stamps SET unreadable = 1 WHERE path = 'blaster/blaster.chd'",
        [],
    )
    .unwrap();
    drop(db);

    let after = env.audit(AuditEvidence::Incremental);

    let e = entry(&after, "blaster/blaster.chd");
    assert_eq!(e.finding, Finding::Matched, "{e:#?}");
    let evidence = e.evidence.as_ref().unwrap();
    assert_eq!(evidence.level, EvidenceLevel::Payload);
    assert_eq!(evidence.reused, None, "it was read, not carried forward");
    assert_eq!(status(&after, "blaster"), GameStatus::Complete);
}

/// Copies the files of the folder `from` into `to`.
fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

#[test]
fn a_stored_audit_keeps_which_chd_counts_for_each_disk_and_a_delta_chds_parent() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let parent = scratch.path().join("blaster.chd");
    let parent_sha1 = make_chd(&chdman, &parent, 1, &[]);
    let delta_sha1 = make_chd(
        &chdman,
        &scratch.path().join("blasterj.chd"),
        2,
        &["-op".as_ref(), parent.as_os_str()],
    );
    let env = Env::new(
        chdman,
        &[
            ("blaster", "", disk("blaster", &parent_sha1)),
            (
                "blasterj",
                r#"cloneof="blaster" romof="blaster""#,
                format!(
                    "{}\n{}",
                    disk("blasterj", &delta_sha1),
                    disk("blasterj-alt", &parent_sha1)
                ),
            ),
        ],
    );
    std::fs::create_dir_all(env.set().join("blaster")).unwrap();
    for chd in ["blaster.chd", "blasterj.chd"] {
        std::fs::copy(
            scratch.path().join(chd),
            env.set().join("blaster").join(chd),
        )
        .unwrap();
    }

    env.audit(AuditEvidence::Quick);
    let latest = &env.store.history("mame").unwrap()[0];
    let stored = env.store.report(latest.id).unwrap();

    let held = entry(&stored, "blaster/blaster.chd");
    let counted: Vec<(&str, &str)> = held
        .disks
        .iter()
        .map(|r| (r.game.as_str(), r.name.as_str()))
        .collect();
    assert_eq!(
        counted,
        [("blaster", "blaster.chd"), ("blasterj", "blasterj-alt.chd")]
    );
    let delta = entry(&stored, "blaster/blasterj.chd");
    assert_eq!(delta.parent_sha1.as_deref(), Some(parent_sha1.as_str()));
    assert!(delta.disks.is_empty());
    let clone = stored.games.iter().find(|g| g.name == "blasterj").unwrap();
    assert_eq!(clone.disks, ["blasterj.chd", "blasterj-alt.chd"]);
}

/// A store whose Ingest Folder `in` had the disk `blaster/blaster.chd` discarded, with an empty `blaster` folder left
/// behind; with the restore of its kept file to plan.
fn discarded_disk(chdman: PathBuf) -> (Env, stage_select_api::build::PlanKeptRestore, PathBuf) {
    use stage_select_api::ingest::{IngestAction, PlanIngest};
    let scratch = tempfile::tempdir().unwrap();
    let sha1 = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let env = Env::new(chdman, &[("blaster", "", disk("blaster", &sha1))]);
    let family = env.ingest_dir().join("blaster");
    std::fs::create_dir_all(&family).unwrap();
    std::fs::copy(
        scratch.path().join("blaster.chd"),
        family.join("blaster.chd"),
    )
    .unwrap();
    env.scan();
    let plan = env
        .store
        .plan_ingest(
            "in",
            &PlanIngest {
                action: IngestAction::Discard,
                items: vec![env.item("blaster/blaster.chd").id],
                additions: Default::default(),
            },
        )
        .unwrap();
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1, "{kept:#?}");
    let restoring = stage_select_api::build::PlanKeptRestore {
        ids: vec![kept[0].id],
    };
    (env, restoring, family)
}

fn approve_restore(
    env: &Env,
    restore: &stage_select_api::repair::SourceKeptRestore,
) -> stage_select_api::repair::SourceKeptRestore {
    env.store
        .approve_ingest_kept_restore(
            restore.id,
            restore.content.source_set,
            &restore.digest,
            "Operator",
        )
        .unwrap()
}

#[test]
fn a_discarded_disk_goes_back_into_its_family_folder_made_again_unless_a_file_blocks_it() {
    let Some(chdman) = chdman() else { return };
    let (env, restoring, family) = discarded_disk(chdman);
    let _ = std::fs::remove_dir(&family);
    std::fs::write(&family, b"in the way").unwrap();

    let refused = env
        .store
        .plan_ingest_kept_restore("in", &restoring)
        .unwrap();

    assert!(
        matches!(&refused.content.refused[..], [r]
            if r.why.contains("blaster") && r.why.contains("blocked by a file")),
        "{refused:#?}"
    );

    // Blocked between plan and approval: left kept, and the restore still finishes.
    std::fs::remove_file(&family).unwrap();
    let restore = env
        .store
        .plan_ingest_kept_restore("in", &restoring)
        .unwrap();
    std::fs::write(&family, b"in the way").unwrap();
    let approve = |restore| approve_restore(&env, restore);

    let done = approve(&restore);

    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("blocked by a file"))),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 1);

    // With its folder gone, it is made again.
    std::fs::remove_file(&family).unwrap();
    let done = approve(
        &env.store
            .plan_ingest_kept_restore("in", &restoring)
            .unwrap(),
    );

    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    assert_eq!(files(&env.ingest_dir()), ["blaster/blaster.chd"]);
    env.scan();
    let items = env.store.ingest_items("in").unwrap();
    let back = (items.iter().filter(|i| i.name == "blaster/blaster.chd"))
        .max_by_key(|i| i.id)
        .unwrap();
    assert_eq!(
        back.state,
        ItemState::Assessed,
        "the next scan assesses it again: {items:#?}"
    );
}

#[test]
fn a_disk_isnt_restored_into_a_folder_a_scan_would_skip_for_its_other_files() {
    let Some(chdman) = chdman() else { return };
    let (env, restoring, family) = discarded_disk(chdman);
    std::fs::write(family.join("README.txt"), b"notes").unwrap();

    let refused = env
        .store
        .plan_ingest_kept_restore("in", &restoring)
        .unwrap();

    assert!(
        matches!(&refused.content.refused[..], [r]
            if r.why.contains("README.txt") && r.why.contains("a scan would skip")),
        "{refused:#?}"
    );
    let done = approve_restore(&env, &refused);
    assert!(done.outcomes.iter().all(|o| !o.restored), "{done:#?}");
    assert_eq!(
        files(&env.ingest_dir()),
        [
            ".stage-select/retained/1/blaster.chd.kept",
            "blaster/README.txt"
        ]
    );

    // Made mixed between plan and approval: left kept, saying why.
    std::fs::remove_file(family.join("README.txt")).unwrap();
    let restore = env
        .store
        .plan_ingest_kept_restore("in", &restoring)
        .unwrap();
    assert!(restore.content.refused.is_empty(), "{restore:#?}");
    std::fs::write(family.join("README.txt"), b"notes").unwrap();

    let done = approve_restore(&env, &restore);

    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("README.txt") && d.contains("a scan would skip"))),
        "{done:#?}"
    );
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 1);
    assert!(!family.join("blaster.chd").exists());
}

/// A CHD in another Game's folder Counts Towards nothing there, so its Entry lists no Disk (ADR 0017's amendment of
/// 2026-12-07); its payload is still the Disk its read proved. A repair never sets a Disk aside: it leaves the CHD, the
/// only copy of the other Game's Disk, where it is, read in full or by a quick inventory.
#[test]
fn a_chd_in_another_games_folder_is_never_set_aside_as_a_spare() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let blaster = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let rival = make_chd(&chdman, &scratch.path().join("rival.chd"), 2, &[]);
    let env = Env::new(
        chdman,
        &[
            ("blaster", "", disk("blaster", &blaster)),
            ("rival", "", disk("rival", &rival)),
        ],
    );
    std::fs::create_dir_all(env.set().join("blaster")).unwrap();
    for name in ["blaster", "rival"] {
        std::fs::copy(
            scratch.path().join(format!("{name}.chd")),
            env.set().join(format!("blaster/{name}.chd")),
        )
        .unwrap();
    }

    for evidence in [AuditEvidence::Full, AuditEvidence::Quick] {
        let report = env.audit(evidence);
        let held = entry(&report, "blaster/rival.chd");
        assert_eq!(held.finding, Finding::Matched, "{evidence:?}");
        assert!(held.roms.is_empty(), "{evidence:?}: {held:?}");
        assert_eq!(
            status(&report, "rival"),
            GameStatus::Missing,
            "{evidence:?}"
        );
        let elsewhere = &(report.games.iter())
            .find(|g| g.name == "rival")
            .unwrap()
            .available_elsewhere;
        assert_eq!(
            elsewhere
                .iter()
                .map(|a| (a.rom.as_str(), a.game.as_str(), a.other_games))
                .collect::<Vec<_>>(),
            [("rival.chd", "blaster", 0)],
            "{evidence:?}"
        );

        let plan = env.plan();

        assert!(
            plan.content.items.iter().all(|i| {
                i.path.as_deref() != Some("blaster/rival.chd")
                    || i.default != RepairChoice::KeepAside
            }),
            "{evidence:?}: {:#?}",
            plan.content.items
        );
    }
}

/// An Entry listing no ROM whose read is no longer on record holds what nothing tells: never spare, so a repair leaves
/// its file where it is, rather than taking an empty list of what it holds for one other files cover.
#[test]
fn a_file_whose_entry_lists_nothing_and_whose_read_is_gone_is_never_set_aside_as_a_spare() {
    let Some(chdman) = chdman() else { return };
    let scratch = tempfile::tempdir().unwrap();
    let blaster = make_chd(&chdman, &scratch.path().join("blaster.chd"), 1, &[]);
    let rival = make_chd(&chdman, &scratch.path().join("rival.chd"), 2, &[]);
    let env = Env::new(
        chdman,
        &[
            ("blaster", "", disk("blaster", &blaster)),
            ("rival", "", disk("rival", &rival)),
        ],
    );
    std::fs::create_dir_all(env.set().join("blaster")).unwrap();
    for name in ["blaster", "rival"] {
        std::fs::copy(
            scratch.path().join(format!("{name}.chd")),
            env.set().join(format!("blaster/{name}.chd")),
        )
        .unwrap();
    }
    env.audit(AuditEvidence::Full);
    let db =
        rusqlite::Connection::open(env.store.dir().join(stage_select_store::DATABASE)).unwrap();
    db.execute(
        "DELETE FROM payload_reads WHERE path = 'blaster/rival.chd'",
        [],
    )
    .unwrap();
    drop(db);

    let plan = env.plan();

    assert!(
        plan.content.items.iter().all(|i| {
            i.path.as_deref() != Some("blaster/rival.chd") || i.default != RepairChoice::KeepAside
        }),
        "{:#?}",
        plan.content.items
    );
}
