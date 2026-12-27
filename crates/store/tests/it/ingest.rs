//! Ingest Folders: scans, the state of each item, assessment against every Source Set, and the plans that move items
//! out, from synthetic DATs, Source Sets and files.

use stage_select_api::roots::{RootKind, RootSpec};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::common::*;
use crate::sevenz_fixtures;
use stage_select_api::build::PlanKeptDeletion;
use stage_select_api::ingest::{IngestAction, IngestItem, ItemState, Need, PlanIngest, Proposal};
use stage_select_api::support::{SupportFileKind, SupportFileOrigin};
use stage_select_api::{AuditEvidence, JobKind};
use stage_select_store::{Error, Fault, Store, Workers};

mod restore;
mod unfinished;

pub(super) const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};

/// Writes a DAT named `name` holding `games`.
fn write_named_dat(
    dir: &Path,
    file: &str,
    name: &str,
    version: &str,
    games: &[(&str, Vec<RomSpec>)],
) -> PathBuf {
    write_named_dat_from(dir, file, name, version, "No-Intro", games)
}

/// As [`write_named_dat`], from `provider` as [`write_dat_from`] names it.
fn write_named_dat_from(
    dir: &Path,
    file: &str,
    name: &str,
    version: &str,
    provider: &str,
    games: &[(&str, Vec<RomSpec>)],
) -> PathBuf {
    let dat = Dat {
        file,
        name,
        version,
        provider,
        header_rule: None,
    };
    write_dat_as(dir, &dat, games)
}

fn alpha_games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
        ("Yars (USA)", vec![rom("Yars (USA).a26", b"yars")]),
    ]
}

fn beta_games() -> Vec<(&'static str, Vec<RomSpec>)> {
    vec![
        ("Pong (Beta)", vec![rom("Pong (Beta).bin", b"pong")]),
        ("Zap (Beta)", vec![rom("Zap (Beta).bin", b"zap")]),
    ]
}

/// A store with two Source Sets in the read-only Root `sets`: Alpha, which holds Pong and Combat, and Beta, which
/// holds nothing; both audited. `in` is an Ingest Folder that settles at once, `slow` one that never settles within
/// a test.
struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let sets = tmp.path().join("roots/sets");
        for dir in ["Alpha", "Beta"] {
            std::fs::create_dir_all(sets.join(dir)).unwrap();
        }
        for dir in ["in", "slow", "dats"] {
            std::fs::create_dir_all(tmp.path().join(dir)).unwrap();
        }
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(
            &store,
            &[
                RootSpec::new("sets", &sets),
                RootSpec::new("in", tmp.path().join("in")).of_kind(RootKind::Ingest),
                RootSpec::new("slow", tmp.path().join("slow")).of_kind(RootKind::Ingest),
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
        let dats = tmp.path().join("dats");
        let alpha = write_named_dat(&dats, "alpha.dat", "Alpha System", "1", &alpha_games());
        let beta = write_named_dat(&dats, "beta.dat", "Beta System", "1", &beta_games());
        store.import_dat(&alpha, None).unwrap();
        store.import_dat(&beta, None).unwrap();
        store
            .add_source_set("sets", "Alpha", "No-Intro/Alpha System")
            .unwrap();
        store
            .add_source_set("sets", "Beta", "No-Intro/Beta System")
            .unwrap();
        write_file(&sets.join("Alpha/Pong (USA).a26"), b"pong");
        write_file(&sets.join("Alpha/Combat (USA).a26"), b"combat");
        for set in ["Alpha", "Beta"] {
            store
                .audit_source_set(set, None, AuditEvidence::Full)
                .unwrap();
        }
        let env = Env { tmp, store };
        env.store.register_ingest_folder("in").unwrap();
        env.store.register_ingest_folder("slow").unwrap();
        env
    }

    fn dir(&self, root: &str) -> PathBuf {
        self.tmp.path().join(root)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir("in").join(name);
        write_file(&path, bytes);
        path
    }

    /// Queues, claims and runs a scan of `root`, and returns its Job as it ended.
    fn scan_root(&self, root: &str) -> stage_select_api::Job {
        let job = self.store.enqueue_ingest_scan(root, "Operator").unwrap();
        assert_eq!(job.kind, JobKind::IngestScan);
        assert_eq!(job.ingest_folder.as_deref(), Some(root));
        let claimed = self.store.claim_job().unwrap().unwrap();
        assert_eq!(claimed.id, job.id);
        let ended = self.store.run_ingest_scan_job(job.id).unwrap();
        assert_eq!(
            ended.state,
            stage_select_api::JobState::Succeeded,
            "{ended:?}"
        );
        ended
    }

    fn scan(&self) -> stage_select_api::Job {
        self.scan_root("in")
    }

    fn items(&self) -> Vec<IngestItem> {
        self.store.ingest_items("in").unwrap()
    }

    fn item(&self, name: &str) -> IngestItem {
        self.items()
            .into_iter()
            .filter(|i| i.name == name)
            .max_by_key(|i| i.id)
            .unwrap_or_else(|| panic!("no item {name}"))
    }

    fn state(&self, name: &str) -> ItemState {
        self.item(name).state
    }

    /// Everything in the Ingest Folder `in` but the marker, as paths relative to it.
    fn listing(&self) -> Vec<String> {
        let base = self.dir("in");
        let mut found: Vec<String> = walkdir::WalkDir::new(&base)
            .min_depth(1)
            .into_iter()
            .map(|e| e.unwrap())
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                e.path()
                    .strip_prefix(&base)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .filter(|p| p != ".stage-select/marker")
            .collect();
        found.sort();
        found
    }

    fn plan(&self, action: IngestAction, items: &[&str]) -> stage_select_api::ingest::IngestPlan {
        let ids = items.iter().map(|name| self.item(name).id).collect();
        self.store
            .plan_ingest(
                "in",
                &PlanIngest {
                    action,
                    items: ids,
                    additions: Default::default(),
                },
            )
            .unwrap()
    }
}

#[test]
fn an_item_arrives_settles_is_assessed_goes_stale_when_changed_and_gone_when_removed() {
    let env = Env::new();
    env.put("pong.a26", b"pong");

    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Arriving);

    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Assessed);

    env.put("pong.a26", b"pong, changed");
    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Stale);
    env.scan();
    let item = env.item("pong.a26");
    assert_eq!(item.state, ItemState::Assessed);
    assert!(item.assessment.matches.is_empty(), "{item:?}");

    std::fs::remove_file(env.dir("in").join("pong.a26")).unwrap();
    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Gone);

    env.put("pong.a26", b"pong");
    env.scan();
    let again = env.item("pong.a26");
    assert_eq!(again.state, ItemState::Arriving);
    assert_ne!(again.id, item.id, "a new item, not the gone one");
}

#[test]
fn an_item_still_changing_stays_arriving_and_partial_downloads_and_dotfiles_are_ignored() {
    let env = Env::new();
    env.put("pong.a26", b"po");
    env.scan();
    env.put("pong.a26", b"pong");
    env.scan();
    assert_eq!(
        env.state("pong.a26"),
        ItemState::Arriving,
        "it changed since the last scan"
    );
    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Assessed);

    for name in [
        "big.zip.part",
        "big.zip.!qB",
        "big.zip.crdownload",
        "big.zip.tmp",
        ".hidden",
    ] {
        env.put(name, b"pong");
    }
    env.scan();
    env.scan();
    let names: Vec<String> = env.items().into_iter().map(|i| i.name).collect();
    assert_eq!(names, ["pong.a26"]);

    write_file(&env.dir("slow").join("pong.a26"), b"pong");
    env.scan_root("slow");
    env.scan_root("slow");
    let slow = env.store.ingest_items("slow").unwrap();
    assert_eq!(
        slow[0].state,
        ItemState::Arriving,
        "within the settle interval"
    );
}

#[test]
fn a_follow_up_is_due_once_the_earliest_arriving_item_could_have_settled() {
    let env = Env::new();
    let slow = env.dir("slow");
    assert_eq!(env.store.ingest_follow_up_at("slow").unwrap(), None);

    let before = jiff::Timestamp::now();
    write_file(&slow.join("pong.a26"), b"pong");
    env.scan_root("slow");
    let after = jiff::Timestamp::now();
    let due = env
        .store
        .ingest_follow_up_at("slow")
        .unwrap()
        .expect("an item is arriving");
    let settle = jiff::SignedDuration::from_secs(60);
    assert!(due >= before + settle && due <= after + settle, "{due}");

    // A later arrival, or the same one changing again, doesn't bring the earliest forward.
    write_file(&slow.join("combat.a26"), b"combat");
    env.scan_root("slow");
    assert_eq!(env.store.ingest_follow_up_at("slow").unwrap(), Some(due));
    write_file(&slow.join("pong.a26"), b"pong, again");
    env.scan_root("slow");
    let later = env.store.ingest_follow_up_at("slow").unwrap().unwrap();
    assert!(
        later > due,
        "pong restarted, combat is the earliest now: {later}"
    );

    // Nothing arriving, nothing due: every item in `in` settles at once.
    env.put("pong.a26", b"pong");
    env.scan();
    env.scan();
    assert_eq!(env.state("pong.a26"), ItemState::Assessed);
    assert_eq!(env.store.ingest_follow_up_at("in").unwrap(), None);
}

#[test]
fn a_scan_records_how_many_items_it_left_settling_and_when_the_earliest_could_settle() {
    let env = Env::new();
    let slow = env.dir("slow");
    let settle = jiff::SignedDuration::from_secs(60);
    let before = jiff::Timestamp::now();
    write_file(&slow.join("pong.a26"), b"pong");
    env.scan_root("slow");
    let between = jiff::Timestamp::now();
    write_file(&slow.join("combat.a26"), b"combat");
    let ended = env.scan_root("slow");
    let settling = ended.settling.expect("two items are settling");
    assert_eq!(settling.items, 2);
    let at: jiff::Timestamp = settling.settles_at.parse().unwrap();
    assert!(
        at >= before + settle && at <= between + settle,
        "pong, seen first, is the earliest: {at}"
    );
    let listed = env.store.job(ended.id).unwrap();
    assert_eq!(listed.settling, Some(settling), "it is kept with the job");

    // A scan that leaves nothing settling records nothing: `in` settles at once, so its second scan assesses what
    // its first saw arrive.
    env.put("pong.a26", b"pong");
    assert_eq!(env.scan().settling.map(|s| s.items), Some(1));
    assert_eq!(env.scan().settling, None);
}

#[test]
fn the_soonest_a_settling_item_could_be_assessed_is_never_before_its_scan_ended() {
    let env = Env::new();
    // `in` settles at once, so what its scan saw arrive could have settled as the scan began.
    env.put("pong.a26", b"pong");
    let ended = env.scan();
    let at: jiff::Timestamp = ended
        .settling
        .expect("pong is settling")
        .settles_at
        .parse()
        .unwrap();
    let finished: jiff::Timestamp = ended.finished_at.unwrap().parse().unwrap();
    assert!(
        at >= finished,
        "{at} is before the scan ended at {finished}"
    );
}

#[test]
fn an_item_is_matched_against_every_source_set_and_proposed_for_the_one_that_needs_it() {
    let env = Env::new();
    env.put("pong.a26", b"pong");
    env.put("combat.a26", b"combat");
    env.put("game.zip", b"");
    write_zip(
        &env.dir("in").join("game.zip"),
        &[("Yars (USA).a26", b"yars")],
    );
    env.scan();
    env.scan();

    let pong = env.item("pong.a26");
    assert_eq!(pong.state, ItemState::Assessed);
    let mut sets: Vec<(&str, Need)> = pong
        .assessment
        .matches
        .iter()
        .map(|m| (m.source_set.as_str(), m.need))
        .collect();
    sets.sort();
    assert_eq!(sets, [("Alpha", Need::Held), ("Beta", Need::Missing)]);
    assert_eq!(
        pong.assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Beta".into(),
            game: "Pong (Beta)".into(),
            need: Need::Missing,
        })
    );

    assert_eq!(env.state("combat.a26"), ItemState::AlreadyHeld);

    let yars = env.item("game.zip");
    assert_eq!(yars.state, ItemState::Assessed);
    assert!(yars.assessment.zip);
    assert_eq!(
        yars.assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Alpha".into(),
            game: "Yars (USA)".into(),
            need: Need::Missing,
        })
    );
    assert_eq!(
        yars.assessment.matches[0].roms[0].member.as_deref(),
        Some("Yars (USA).a26")
    );
}

/// A DAT Revision imported before revisions had an Ingest index is indexed from its kept file as the store opens,
/// and a scan matches against it.
#[test]
fn a_revision_imported_before_ingest_indexes_is_indexed_as_the_store_opens_and_matched() {
    let Env { tmp, store } = Env::new();
    let path = store.dir().to_path_buf();
    drop(store);
    let db = rusqlite::Connection::open(path.join(stage_select_store::DATABASE)).unwrap();
    db.execute_batch(
        "DELETE FROM ingest_index_extensions; DELETE FROM ingest_index_roms; DELETE FROM ingest_index_games;
         DELETE FROM ingest_indexes;",
    )
    .unwrap();
    drop(db);
    let env = Env {
        store: Store::open(&path).unwrap(),
        tmp,
    };
    env.put("yars.a26", b"yars");

    env.scan();
    env.scan();

    assert_eq!(
        env.item("yars.a26").assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Alpha".into(),
            game: "Yars (USA)".into(),
            need: Need::Missing,
        })
    );
}

#[test]
fn an_unmatched_item_is_a_candidate_addition_with_the_system_its_extension_suggests() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.put("mystery.bin", b"homebrew");
    env.put("mystery.xyz", b"homebrew");
    env.scan();
    env.scan();

    let proposal = |name| env.item(name).assessment.proposal;
    assert_eq!(
        proposal("mystery.a26"),
        Some(Proposal::Addition {
            system: Some("No-Intro/Alpha System".into())
        })
    );
    assert_eq!(
        proposal("mystery.bin"),
        Some(Proposal::Addition {
            system: Some("No-Intro/Beta System".into())
        })
    );
    assert_eq!(
        proposal("mystery.xyz"),
        Some(Proposal::Addition { system: None })
    );
}

#[test]
fn an_unsupported_archive_is_never_opened_and_a_damaged_zip_is_unreadable() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let path = env.put("set.rar", b"not an archive Stage Select reads");
    // Opening it would fail, and make it Failed.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
    write_zip(
        &env.dir("in").join("nested.zip"),
        &[("inner.zip", b"PK"), ("Pong (USA).a26", b"pong")],
    );
    write_zip(
        &env.dir("in").join("whole-set.zip"),
        &[("Pong (USA).a26", b"pong"), ("Yars (USA).a26", b"yars")],
    );
    std::fs::create_dir(env.dir("in").join("a folder")).unwrap();
    env.put("damaged.zip", b"PK\x03\x04 not really");
    env.scan();
    env.scan();

    for name in ["set.rar", "nested.zip", "whole-set.zip", "a folder"] {
        let item = env.item(name);
        assert_eq!(item.state, ItemState::Unsupported, "{item:?}");
        assert!(item.reason.is_some());
        assert!(item.assessment.payloads.is_empty(), "{item:?}");
    }
    assert_eq!(env.state("damaged.zip"), ItemState::Unreadable);
}

#[test]
fn an_unchanged_item_is_not_read_again_but_matched_again() {
    let env = Env::new();
    env.put("pong.a26", b"pong");
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    env.store.hook_faults(Some(Arc::new(move |fault| {
        if fault == Fault::IngestRead {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    })));
    env.scan();
    env.scan();
    env.scan();
    assert_eq!(reads.load(Ordering::SeqCst), 1);

    // Beta gains Pong: the item, read once, is now held by every Source Set it matches.
    write_file(&env.dir("roots/sets/Beta/Pong (Beta).bin"), b"pong");
    env.store
        .audit_source_set("Beta", None, AuditEvidence::Full)
        .unwrap();
    env.scan();
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(env.state("pong.a26"), ItemState::AlreadyHeld);
}

#[test]
fn a_dismissed_item_stays_dismissed_until_it_changes() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let id = env.item("mystery.a26").id;

    env.store.dismiss_ingest_item(id).unwrap();
    env.scan();
    assert_eq!(env.state("mystery.a26"), ItemState::Dismissed);

    env.put("mystery.a26", b"homebrew, version 2");
    env.scan();
    assert_eq!(env.state("mystery.a26"), ItemState::Stale);
}

#[test]
fn several_items_are_dismissed_at_once_or_none_are() {
    let env = Env::new();
    env.put("one.a26", b"one");
    env.put("two.a26", b"two");
    env.put("three.a26", b"three");
    env.scan();
    env.scan();
    let (one, two) = (env.item("one.a26").id, env.item("two.a26").id);

    let dismissed = env.store.dismiss_ingest_items("in", &[one, two]).unwrap();
    assert!(
        dismissed.iter().all(|i| i.state == ItemState::Dismissed),
        "{dismissed:?}"
    );
    assert_eq!(env.state("three.a26"), ItemState::Assessed);
    let listing = env.listing();
    assert_eq!(
        listing,
        ["one.a26", "three.a26", "two.a26"],
        "nothing moves"
    );

    let three = env.item("three.a26").id;
    let elsewhere = env.store.dismiss_ingest_items("slow", &[three]);
    assert!(matches!(elsewhere, Err(Error::Refused(_))), "{elsewhere:?}");
    let unknown = env.store.dismiss_ingest_items("in", &[three, 9999]);
    assert!(unknown.is_err(), "{unknown:?}");
    assert_eq!(
        env.state("three.a26"),
        ItemState::Assessed,
        "none is dismissed when one can't be"
    );
    let none = env.store.dismiss_ingest_items("in", &[]);
    assert!(matches!(none, Err(Error::Refused(_))), "{none:?}");
}

#[test]
fn a_plan_marks_a_dat_file_whatever_it_does_with_it_and_not_a_game_file() {
    let env = Env::new();
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &alpha_games(),
    );
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let plan = env.plan(
        IngestAction::Discard,
        &["Alpha System (2).dat", "mystery.a26"],
    );
    let item = |name: &str| {
        plan.content
            .items
            .iter()
            .find(|i| i.name == name)
            .unwrap()
            .clone()
    };
    let dat = item("Alpha System (2).dat");
    assert!(dat.dat_file && dat.dat.is_none(), "{dat:?}");
    assert!(dat.sha256.is_some(), "approval still checks it");
    assert!(!item("mystery.a26").dat_file);
    let import = env.plan(IngestAction::DatImport, &["Alpha System (2).dat"]);
    assert!(import.content.items[0].dat_file);
}

#[test]
fn a_discard_changes_nothing_until_approved_then_keeps_the_item() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.put("other.a26", b"other");
    env.scan();
    env.scan();
    let before = env.listing();

    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);
    assert_eq!(plan.content.items.len(), 1);
    assert_eq!(
        plan.content.items[0].destination,
        ".stage-select/retained/1/mystery.a26.kept"
    );
    assert_eq!(env.listing(), before, "planning changes nothing");

    let wrong = env
        .store
        .approve_ingest_plan(plan.id, "0000", "Operator", WORKERS);
    assert!(matches!(wrong, Err(Error::Conflict(_))), "{wrong:?}");
    assert_eq!(env.listing(), before);

    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes.iter().all(|o| o.moved), "{applied:?}");
    assert_eq!(
        env.listing(),
        [".stage-select/retained/1/mystery.a26.kept", "other.a26"]
    );
    assert_eq!(env.state("mystery.a26"), ItemState::Moved);
    let moved = env.item("mystery.a26").last_move.unwrap();
    assert!(!moved.under_way && moved.error.is_none(), "{moved:?}");
    assert_eq!(
        (moved.plan, moved.job),
        (Some(plan.id), None),
        "a discard is carried out by its approval"
    );
    assert!(env.item("other.a26").last_move.is_none());
    let kept = env.store.ingest_kept_files("in").unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].kept_name, "mystery.a26.kept");

    let again = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(again.is_err(), "a plan is carried out once");
}

#[test]
fn a_kept_file_of_an_ingest_folder_is_deleted_only_once_you_approve_its_deletion() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.put("other.a26", b"other");
    env.scan();
    env.scan();
    let plan = env.plan(IngestAction::Discard, &["mystery.a26", "other.a26"]);
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let kept = env.store.ingest_kept_files("in").unwrap();
    let mystery = kept.iter().find(|k| k.name == "mystery.a26").unwrap().id;
    let before = env.listing();

    let deletion = env
        .store
        .plan_ingest_kept_deletion(
            "in",
            &PlanKeptDeletion {
                ids: vec![mystery],
                all: false,
            },
        )
        .unwrap();
    assert_eq!(deletion.content.files.len(), 1);
    assert_eq!(deletion.content.files[0].id, mystery);
    assert_eq!(env.listing(), before, "planning deletes nothing");
    let wrong = env.store.approve_ingest_kept_deletion(
        deletion.id,
        deletion.content.source_set,
        "0000",
        "Operator",
    );
    assert!(matches!(wrong, Err(Error::Conflict(_))), "{wrong:?}");
    assert_eq!(env.listing(), before);
    let elsewhere = env.store.approve_ingest_kept_deletion(
        deletion.id,
        deletion.content.source_set + 1,
        &deletion.digest,
        "Operator",
    );
    assert!(
        matches!(&elsewhere, Err(Error::Conflict(m)) if m.contains("another ingest folder")),
        "a deletion is approved only as the kept files of the folder you reviewed it under: {elsewhere:?}"
    );
    assert_eq!(env.listing(), before);

    let done = env
        .store
        .approve_ingest_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
        .unwrap();
    assert!(done.finished_at.is_some(), "{done:?}");
    assert_eq!(done.outcomes.len(), 1);
    assert!(done.outcomes[0].deleted, "{:?}", done.outcomes);
    assert_eq!(env.listing(), [".stage-select/retained/1/other.a26.kept"]);
    let left: Vec<String> = env
        .store
        .ingest_kept_files("in")
        .unwrap()
        .into_iter()
        .map(|k| k.name)
        .collect();
    assert_eq!(left, ["other.a26"]);
    assert_eq!(env.store.ingest_kept_deletion(deletion.id).unwrap(), done);
    assert!(
        env.store
            .approve_ingest_kept_deletion(
                deletion.id,
                deletion.content.source_set,
                &deletion.digest,
                "Operator"
            )
            .is_err(),
        "a deletion is carried out once"
    );
    let gone = env.store.plan_ingest_kept_deletion(
        "in",
        &PlanKeptDeletion {
            ids: vec![mystery],
            all: false,
        },
    );
    assert!(matches!(gone, Err(Error::Refused(_))), "{gone:?}");
}

#[test]
fn a_kept_file_of_an_ingest_folder_rewritten_after_you_review_its_deletion_is_never_deleted() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let deletion = env
        .store
        .plan_ingest_kept_deletion(
            "in",
            &PlanKeptDeletion {
                ids: vec![],
                all: true,
            },
        )
        .unwrap();
    let kept = env
        .dir("in")
        .join(".stage-select/retained/1/mystery.a26.kept");
    // Rewritten through a descriptor, the same length, with its mtime put back.
    let mtime = std::fs::metadata(&kept).unwrap().modified().unwrap();
    let rewritten: Vec<u8> = std::fs::read(&kept).unwrap().iter().map(|b| !b).collect();
    {
        use std::io::Write;
        let mut file = std::fs::File::options().write(true).open(&kept).unwrap();
        file.write_all(&rewritten).unwrap();
        file.set_modified(mtime).unwrap();
        file.sync_all().unwrap();
    }

    let done = env
        .store
        .approve_ingest_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
        .unwrap();

    assert!(!done.outcomes[0].deleted, "{:?}", done.outcomes);
    assert_eq!(std::fs::read(&kept).unwrap(), rewritten);
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 1);
}

#[test]
fn approval_is_refused_once_anything_in_the_folder_changed_since_the_plan() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);

    env.put("new arrival.a26", b"new");
    let before = env.listing();
    let refused = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS);

    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
    assert_eq!(env.listing(), before);
}

#[test]
fn a_dat_import_imports_the_revision_queues_audits_of_its_source_sets_and_keeps_the_file() {
    let env = Env::new();
    let mut games = alpha_games();
    games.push(("Adventure (USA)", vec![rom("Adventure (USA).a26", b"adv")]));
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &games,
    );
    env.scan();
    env.scan();
    let item = env.item("Alpha System (2).dat");
    assert_eq!(item.state, ItemState::Assessed);
    let dat = item.assessment.dat.clone().unwrap();
    assert_eq!(dat.name, "Alpha System");
    assert_eq!(dat.dat, "No-Intro/Alpha System");
    assert_eq!(dat.provider.as_deref(), Some("No-Intro"));
    assert!(dat.known && !dat.imported);
    assert_eq!(item.assessment.proposal, Some(Proposal::DatImport));
    let revisions = env.store.dat_revisions().unwrap().len();

    let plan = env.plan(IngestAction::DatImport, &["Alpha System (2).dat"]);
    assert_eq!(
        env.store.dat_revisions().unwrap().len(),
        revisions,
        "nothing until approved"
    );
    assert!(env.store.source_set_ingests("Alpha").unwrap().is_empty());
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    assert!(applied.outcomes[0].moved, "{applied:?}");
    assert_eq!(env.store.dat_revisions().unwrap().len(), revisions + 1);
    assert_eq!(
        applied.outcomes[0].dat_revision, plan.content.items[0].sha256,
        "the outcome names the revision it imported"
    );
    let jobs = env.store.jobs(10).unwrap();
    let audits: Vec<&str> = jobs
        .iter()
        .filter(|j| j.kind == JobKind::Audit && j.state == stage_select_api::JobState::Queued)
        .map(|j| j.source_set.as_str())
        .collect();
    assert_eq!(audits, ["Alpha"]);
    assert_eq!(
        env.listing(),
        [".stage-select/retained/1/Alpha System (2).dat.kept"]
    );
    let changed = |set: &str| -> Vec<i64> {
        let plans = env.store.source_set_ingests(set).unwrap();
        plans.iter().map(|p| p.id).collect()
    };
    assert_eq!(changed("Alpha"), [plan.id], "the import is in its history");
    assert!(changed("Beta").is_empty(), "another DAT's set is untouched");
}

/// A MAME support file as progetto-SNAPS publishes it, its header naming `file` and MAME 0.289.
fn support_ini(file: &str) -> Vec<u8> {
    format!(
        "[FOLDER_SETTINGS]\r\nRootFolderIcon mame\r\n\r\n;; {file} 0.289 / 21-Aug-26 / MAME 0.289 ;;\r\n\r\n\
         [Category]\r\npong=Sports / Tennis\r\n"
    )
    .into_bytes()
}

#[test]
fn a_dropped_in_support_file_is_known_by_its_header_imported_and_kept_and_another_ini_is_no_game() {
    let env = Env::new();
    write_file(
        &env.dir("in").join("categories.ini"),
        &support_ini("catver.ini"),
    );
    write_file(
        &env.dir("in").join("mame.ini"),
        b"[core]\r\nrompath roms\r\n",
    );
    env.scan();
    env.scan();

    let item = env.item("categories.ini");
    assert_eq!(item.state, ItemState::Assessed, "{item:?}");
    assert_eq!(item.assessment.proposal, Some(Proposal::SupportFileImport));
    let found = item.assessment.support_file.clone().unwrap();
    assert_eq!(
        (found.kind, found.mame_version.as_str(), found.imported),
        (SupportFileKind::Catver, "0.289", false),
        "known by its header, not its file name"
    );
    let other = env.item("mame.ini");
    assert_eq!(other.state, ItemState::Unsupported, "{other:?}");
    assert_eq!(other.assessment.proposal, None, "never proposed as a game");
    assert!(
        other
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("not a MAME support file")),
        "{other:?}"
    );

    let plan = env.plan(IngestAction::DatImport, &["categories.ini"]);
    assert!(
        env.store.support_files().unwrap().is_empty(),
        "nothing until approved"
    );
    assert!(
        env.store
            .plan_ingest(
                "in",
                &PlanIngest {
                    action: IngestAction::DatImport,
                    items: vec![other.id],
                    additions: Default::default(),
                },
            )
            .is_err()
    );
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes[0].moved, "{applied:?}");
    let kept = env.store.support_files().unwrap();
    assert_eq!(
        kept.iter()
            .map(|f| (f.kind, f.mame_version.as_str(), f.origin, f.file.as_str()))
            .collect::<Vec<_>>(),
        [(
            SupportFileKind::Catver,
            "0.289",
            SupportFileOrigin::Import,
            "categories.ini"
        )]
    );
    assert_eq!(
        env.listing(),
        [".stage-select/retained/1/categories.ini.kept", "mame.ini"]
    );

    // The same file dropped in again is already held.
    write_file(
        &env.dir("in").join("catver.ini"),
        &support_ini("catver.ini"),
    );
    env.scan();
    env.scan();
    let again = env.item("catver.ini");
    assert_eq!(again.state, ItemState::AlreadyHeld, "{again:?}");
    assert!(again.assessment.support_file.unwrap().imported);
}

/// The only way a No-Intro DAT Revision arrives: the Operator drops it in, and it is recognized from its header.
#[test]
fn a_dropped_in_dat_is_recognized_as_a_newer_revision_and_makes_the_following_source_set_stale() {
    let env = Env::new();
    env.store.set_follow("Alpha", true).unwrap();
    assert_eq!(env.store.source_set("Alpha").unwrap().stale, []);
    write_named_dat(
        &env.dir("in"),
        "whatever I downloaded.dat",
        "Alpha System",
        "2",
        &alpha_games(),
    );
    env.scan();
    env.scan();
    let dat = env
        .item("whatever I downloaded.dat")
        .assessment
        .dat
        .unwrap();
    assert_eq!(
        (dat.dat.as_str(), dat.known, dat.imported),
        ("No-Intro/Alpha System", true, false),
        "recognized from its header, not its file name"
    );

    let plan = env.plan(IngestAction::DatImport, &["whatever I downloaded.dat"]);
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    let stale = env.store.source_set("Alpha").unwrap().stale;
    assert!(
        matches!(&stale[..], [stage_select_api::SourceSetStale::NewerRevision { version, .. }] if version == "2"),
        "{stale:?}"
    );
    assert_eq!(env.store.source_set("Beta").unwrap().stale, []);
}

/// Revisions are ordered by their header's version, not by when they arrived.
#[test]
fn an_older_dat_dropped_in_is_recorded_but_never_becomes_the_newest_revision() {
    let env = Env::new();
    env.store.set_follow("Alpha", true).unwrap();
    for (file, version) in [("old.dat", "0.9"), ("older.dat", "0.10-beta")] {
        write_named_dat(
            &env.dir("in"),
            file,
            "Alpha System",
            version,
            &alpha_games(),
        );
    }
    env.scan();
    env.scan();
    let jobs = env.store.jobs(100).unwrap();

    let plan = env.plan(IngestAction::DatImport, &["old.dat", "older.dat"]);
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();

    let alpha: Vec<(String, bool)> = env
        .store
        .dat_revisions()
        .unwrap()
        .into_iter()
        .filter(|r| r.name == "Alpha System")
        .map(|r| (r.version, r.blob_present))
        .collect();
    assert_eq!(
        alpha,
        [
            ("0.9".into(), false),
            ("0.10-beta".into(), false),
            ("1".into(), true)
        ],
        "both are recorded, ordered by version, and only version 1, the newest, is kept as the current revision"
    );
    assert_eq!(env.store.source_set("Alpha").unwrap().stale, []);
    assert_eq!(env.store.followed_revisions("Alpha").unwrap(), []);
    assert_eq!(
        env.store.jobs(100).unwrap(),
        jobs,
        "an older revision queues no audit"
    );
}

#[test]
fn a_dat_import_of_many_keeps_each_dat_under_the_provider_its_header_names_or_as_of_none() {
    let env = Env::new();
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &alpha_games(),
    );
    write_named_dat_from(
        &env.dir("in"),
        "Homebrew.dat",
        "Homebrew",
        "1",
        "Mine",
        &beta_games(),
    );
    env.scan();
    env.scan();
    let ids = ["Alpha System (2).dat", "Homebrew.dat"].map(|n| env.item(n).id);

    let plan = env
        .store
        .plan_ingest(
            "in",
            &PlanIngest {
                action: IngestAction::DatImport,
                items: ids.to_vec(),
                additions: Default::default(),
            },
        )
        .unwrap();

    let mut dats: Vec<(&str, Option<&str>)> = plan
        .content
        .items
        .iter()
        .map(|i| (i.name.as_str(), i.dat.as_deref()))
        .collect();
    dats.sort();
    assert_eq!(
        dats,
        [
            ("Alpha System (2).dat", Some("No-Intro/Alpha System")),
            ("Homebrew.dat", Some("unknown-logiqx/Homebrew")),
        ]
    );
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let homebrew = env
        .store
        .dat_revisions()
        .unwrap()
        .into_iter()
        .find(|r| r.name == "Homebrew")
        .unwrap();
    assert_eq!(
        (homebrew.dat.as_str(), homebrew.provider),
        ("unknown-logiqx/Homebrew", None)
    );
}

#[test]
fn a_dat_import_of_a_file_that_is_not_a_dat_is_refused() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let id = env.item("mystery.a26").id;
    let refused = env.store.plan_ingest(
        "in",
        &PlanIngest {
            action: IngestAction::DatImport,
            items: vec![id],
            additions: Default::default(),
        },
    );
    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
}

#[test]
fn a_dat_with_no_name_is_never_imported_or_proposed_as_an_addition_and_says_why() {
    let env = Env::new();
    env.put(
        "nameless.dat",
        br#"<?xml version="1.0"?><datafile><header><version>1</version><homepage>No-Intro</homepage></header>
            <game name="Pong (USA)"><rom name="Pong (USA).a26" size="4" crc="00000000"/></game></datafile>"#,
    );
    env.put(
        "list.xml",
        br#"<?xml version="1.0"?><softwarelist><software name="pong"><part name="cart" interface="a2600_cart">
            <dataarea name="rom" size="4"><rom name="pong.a26" size="4" crc="00000000"/></dataarea></part>
            </software></softwarelist>"#,
    );
    env.scan();
    env.scan();

    for (name, missing) in [
        ("nameless.dat", "its header has no <name>"),
        ("list.xml", "its <softwarelist> has no name attribute"),
    ] {
        let item = env.item(name);
        assert_eq!(item.state, ItemState::Unsupported, "{name}");
        assert_eq!(item.assessment.proposal, None, "{name}");
        let reason = item.reason.unwrap_or_default();
        assert!(reason.contains(missing), "{name}: {reason}");
        let refused = env.store.plan_ingest(
            "in",
            &PlanIngest {
                action: IngestAction::DatImport,
                items: vec![item.id],
                additions: Default::default(),
            },
        );
        match refused {
            Err(Error::Refused(why)) => assert!(why.contains(missing), "{name}: {why}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn an_hbmame_listxml_is_assessed_as_refused_and_never_planned_for_import_and_says_why() {
    let env = Env::new();
    let built = |build| {
        listxml_built(
            build,
            &[(
                "pong",
                "",
                r#"<rom name="pong.bin" size="4" crc="00000000"/>"#,
            )],
        )
    };
    env.put("hbmame.xml", built("0.289.6x (tag24532)").as_bytes());
    env.put("mame.xml", built("0.289 (mame0289)").as_bytes());
    env.scan();
    env.scan();

    let item = env.item("hbmame.xml");
    assert_eq!(item.state, ItemState::Unsupported);
    assert_eq!(item.assessment.proposal, None);
    let reason = item.reason.unwrap_or_default();
    assert!(reason.contains("HBMAME"), "{reason}");
    let jobs = env.store.jobs(100).unwrap().len();
    let refused = env.store.plan_ingest(
        "in",
        &PlanIngest {
            action: IngestAction::DatImport,
            items: vec![item.id],
            additions: Default::default(),
        },
    );
    match refused {
        Err(Error::Refused(why)) => assert!(why.contains("HBMAME"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        env.store.jobs(100).unwrap().len(),
        jobs,
        "no Audit is queued"
    );

    let mame = env.item("mame.xml");
    assert_eq!(mame.assessment.proposal, Some(Proposal::DatImport));
    assert_eq!(
        mame.assessment.dat.map(|d| d.dat),
        Some("MAME/MAME".to_owned())
    );
}

#[test]
fn a_mame_listxml_built_outside_a_release_is_planned_and_imported_as_its_version_and_keeps_its_build()
 {
    let env = Env::new();
    let listxml = listxml_built(
        "0.289 (unknown)",
        &[(
            "pong",
            "",
            r#"<rom name="pong.bin" size="4" crc="00000000"/>"#,
        )],
    );
    env.put("mame.xml", listxml.as_bytes());
    env.scan();
    env.scan();

    let plan = env.plan(IngestAction::DatImport, &["mame.xml"]);
    assert_eq!(
        plan.content.items[0].reason,
        "imported as a DAT revision of MAME/MAME (0.289), then kept"
    );
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    let detail = applied.outcomes[0].detail.clone().unwrap_or_default();
    assert!(
        detail.contains("imported MAME/MAME revision 0.289"),
        "{detail}"
    );
    assert!(!detail.contains("unknown"), "{detail}");
    let revision = env
        .store
        .dat_revisions()
        .unwrap()
        .into_iter()
        .find(|r| r.dat == "MAME/MAME")
        .unwrap();
    assert_eq!(revision.version, "0.289 (unknown)", "the build as recorded");
}

#[test]
fn an_hbmame_listxml_read_as_a_dat_before_hbmame_was_refused_is_read_again_and_refused() {
    let env = Env::new();
    let hbmame = listxml_built(
        "0.289.6x (tag24532)",
        &[(
            "pong",
            "",
            r#"<rom name="pong.bin" size="4" crc="00000000"/>"#,
        )],
    );
    env.put("hbmame.xml", hbmame.as_bytes());
    env.scan();
    env.scan();
    // As a scan before HBMAME was refused read it: a DAT of MAME/MAME.
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let read = db
        .execute(
            "UPDATE ingest_items SET probe = json_set(json_remove(probe, '$.refused_dat'), '$.dat', \
             json('{\"name\": \"MAME\", \"version\": \"0.289.6x (tag24532)\", \"provider\": \"MAME\"}')) \
             WHERE name = 'hbmame.xml'",
            [],
        )
        .unwrap();
    assert_eq!(read, 1);
    drop(db);

    env.scan();

    let item = env.item("hbmame.xml");
    assert_eq!(item.state, ItemState::Unsupported);
    assert_eq!(item.assessment.proposal, None);
    assert!(
        item.reason.as_deref().is_some_and(|r| r.contains("HBMAME")),
        "{:?}",
        item.reason
    );
}

#[test]
fn without_its_marker_an_ingest_folder_is_never_written_or_scanned() {
    let env = Env::new();
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();
    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);
    std::fs::remove_file(env.dir("in").join(".stage-select/marker")).unwrap();

    let refused = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS);

    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
    assert_eq!(env.listing(), ["mystery.a26"]);
    let job = env.store.enqueue_ingest_scan("in", "Operator").unwrap();
    env.store.claim_job().unwrap();
    let ended = env.store.run_ingest_scan_job(job.id).unwrap();
    assert_eq!(ended.state, stage_select_api::JobState::Failed);
    assert_eq!(
        env.state("mystery.a26"),
        ItemState::Assessed,
        "nothing is marked gone"
    );
}

#[test]
fn only_an_ingest_root_is_registered_and_it_holds_no_library_folder() {
    let env = Env::new();
    let refused = env.store.register_ingest_folder("sets");
    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
    assert!(env.store.enqueue_ingest_scan("sets", "Operator").is_err());

    let folders = env.store.ingest_folders().unwrap();
    let roots: Vec<(&str, bool)> = folders
        .iter()
        .map(|f| (f.root.as_str(), f.id.is_some()))
        .collect();
    assert_eq!(roots, [("in", true), ("slow", true)]);

    let marker = std::fs::read_to_string(env.dir("in").join(".stage-select/marker")).unwrap();
    assert!(marker.contains("ingest_folder"), "{marker}");
    // Registering again is a no-op; a marker of another store is refused.
    env.store.register_ingest_folder("in").unwrap();
    std::fs::write(
        env.dir("in").join(".stage-select/marker"),
        r#"{"store": "another", "ingest_folder": 1}"#,
    )
    .unwrap();
    assert!(env.store.register_ingest_folder("in").is_err());
}

#[test]
fn an_item_still_arriving_cannot_be_planned() {
    let env = Env::new();
    write_file(&env.dir("slow").join("pong.a26"), b"pong");
    env.scan_root("slow");
    let item = &env.store.ingest_items("slow").unwrap()[0];
    assert_eq!(item.state, ItemState::Arriving);

    let refused = env.store.plan_ingest(
        "slow",
        &PlanIngest {
            action: IngestAction::Discard,
            items: vec![item.id],
            additions: Default::default(),
        },
    );

    assert!(matches!(refused, Err(Error::Conflict(_))), "{refused:?}");
}

#[test]
fn an_item_moves_only_once_settled_and_read_whatever_state_it_is_shown_in() {
    let env = Env::new();
    let plan = |root: &str, action: IngestAction, id: i64| {
        env.store.plan_ingest(
            root,
            &PlanIngest {
                action,
                items: vec![id],
                additions: Default::default(),
            },
        )
    };
    let refused = |planned: Result<_, Error>, why: &str| match planned {
        Err(Error::Conflict(message)) => assert!(message.contains(why), "{message}"),
        other => panic!("not refused: {other:?}"),
    };
    // Unsupported at sight, but seen only once.
    write_file(&env.dir("slow").join("set.rar"), b"rar");
    env.scan_root("slow");
    let archive = &env.store.ingest_items("slow").unwrap()[0];
    assert_eq!(archive.state, ItemState::Unsupported);
    refused(
        plan("slow", IngestAction::Discard, archive.id),
        "stopped changing",
    );
    // Dismissed while still arriving.
    env.put("pong.a26", b"pong");
    env.scan();
    let arriving = env.item("pong.a26");
    assert_eq!(arriving.state, ItemState::Arriving);
    env.store.dismiss_ingest_item(arriving.id).unwrap();
    refused(
        plan("in", IngestAction::Discard, arriving.id),
        "stopped changing",
    );
    // Dismissed before it was read: it settles, and may be kept aside, but nothing it was not read as.
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &alpha_games(),
    );
    env.scan();
    let dat = env.item("Alpha System (2).dat");
    env.store.dismiss_ingest_item(dat.id).unwrap();
    env.scan();
    refused(plan("in", IngestAction::DatImport, dat.id), "not read");
    assert!(plan("in", IngestAction::Discard, dat.id).is_ok());
}

#[test]
fn approval_is_refused_after_an_overwrite_that_hides_itself_or_a_new_link_to_the_item() {
    for change in ["overwrite", "link"] {
        let env = Env::new();
        let path = env.put("mystery.a26", b"homebrew");
        env.scan();
        env.scan();
        let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);

        match change {
            "overwrite" => {
                let before = std::fs::metadata(&path).unwrap();
                let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
                std::io::Write::write_all(&mut &file, b"HOMEBREW").unwrap();
                file.set_modified(before.modified().unwrap()).unwrap();
                assert_eq!(std::fs::metadata(&path).unwrap().len(), before.len());
            }
            _ => std::fs::hard_link(&path, env.dir("in").join(".hidden link")).unwrap(),
        }
        let before = env.listing();
        let refused = env
            .store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS);

        assert!(
            matches!(refused, Err(Error::Conflict(_))),
            "{change}: {refused:?}"
        );
        assert_eq!(env.listing(), before, "{change}");
    }
}

#[test]
fn an_item_with_another_link_to_it_cannot_be_planned() {
    let env = Env::new();
    let path = env.put("mystery.a26", b"homebrew");
    std::fs::hard_link(&path, env.dir("in").join(".hidden link")).unwrap();
    env.scan();
    env.scan();
    let id = env.item("mystery.a26").id;

    let refused = env.store.plan_ingest(
        "in",
        &PlanIngest {
            action: IngestAction::Discard,
            items: vec![id],
            additions: Default::default(),
        },
    );

    assert!(matches!(refused, Err(Error::Refused(_))), "{refused:?}");
}

#[test]
fn a_zip_judged_by_its_directory_is_refused_before_any_member_is_hashed() {
    let env = Env::new();
    let mut inner = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut inner));
        zip.start_file("x", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, b"x").unwrap();
        zip.finish().unwrap();
    }
    write_zip(
        &env.dir("in").join("disguised.zip"),
        &[("Pong (USA).a26", b"pong"), ("readme.txt", &inner)],
    );
    let many: Vec<(String, Vec<u8>)> = (0..4097)
        .map(|n| (format!("{n}.bin"), vec![n as u8]))
        .collect();
    let many: Vec<(&str, &[u8])> = many
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    write_zip(&env.dir("in").join("many.zip"), &many);
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    env.store.hook_faults(Some(Arc::new(move |fault| {
        if fault == Fault::IngestRead {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    })));

    env.scan();
    env.scan();
    env.scan();

    for name in ["disguised.zip", "many.zip"] {
        let item = env.item(name);
        assert_eq!(item.state, ItemState::Unsupported, "{item:?}");
        assert!(item.assessment.payloads.is_empty(), "{item:?}");
    }
    assert_eq!(reads.load(Ordering::SeqCst), 2, "each read once");
}

#[test]
fn a_games_zip_holding_a_rom_it_shares_with_other_games_is_that_games_zip() {
    let env = Env::new();
    std::fs::create_dir_all(env.dir("roots/sets/Gamma")).unwrap();
    let dat = write_named_dat(
        &env.dir("dats"),
        "gamma.dat",
        "Gamma System",
        "1",
        &[
            (
                "Pac (USA)",
                vec![rom("pac.a", b"pac usa"), rom("common.b", b"common")],
            ),
            (
                "Pac (Japan)",
                vec![rom("pacj.a", b"pac japan"), rom("common.b", b"common")],
            ),
        ],
    );
    env.store.import_dat(&dat, None).unwrap();
    env.store
        .add_source_set("sets", "Gamma", "No-Intro/Gamma System")
        .unwrap();
    env.store
        .audit_source_set("Gamma", None, AuditEvidence::Full)
        .unwrap();
    write_zip(
        &env.dir("in").join("pac.zip"),
        &[("pac.a", b"pac usa"), ("common.b", b"common")],
    );
    write_zip(
        &env.dir("in").join("both.zip"),
        &[
            ("pac.a", b"pac usa"),
            ("pacj.a", b"pac japan"),
            ("common.b", b"common"),
        ],
    );
    env.scan();
    env.scan();

    let pac = env.item("pac.zip");
    assert_eq!(pac.state, ItemState::Assessed, "{pac:?}");
    assert_eq!(
        pac.assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Gamma".into(),
            game: "Pac (USA)".into(),
            need: Need::Missing,
        })
    );
    assert_eq!(env.state("both.zip"), ItemState::Unsupported);
}

#[test]
fn an_audit_a_dat_import_owes_is_queued_once_the_job_in_its_way_ends_or_on_recovery() {
    for recovered in [false, true] {
        let env = Env::new();
        write_named_dat(
            &env.dir("in"),
            "Alpha System (2).dat",
            "Alpha System",
            "2",
            &alpha_games()[..2],
        );
        env.scan();
        env.scan();
        let plan = env.plan(IngestAction::DatImport, &["Alpha System (2).dat"]);
        let blocking = env
            .store
            .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full)
            .unwrap();

        let applied = env
            .store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();

        let detail = applied.outcomes[0].detail.clone().unwrap();
        assert!(detail.contains("as soon as"), "{detail}");
        let queued = |env: &Env| -> Vec<(i64, Option<AuditEvidence>)> {
            env.store
                .jobs(10)
                .unwrap()
                .into_iter()
                .filter(|j| {
                    j.kind == JobKind::Audit && j.state == stage_select_api::JobState::Queued
                })
                .map(|j| (j.id, j.evidence))
                .collect()
        };
        assert_eq!(queued(&env), [(blocking.id, Some(AuditEvidence::Full))]);
        assert!(
            env.store
                .fulfil_ingest_reaudits()
                .unwrap()
                .queued
                .is_empty()
        );

        env.store.claim_job().unwrap().unwrap();
        env.store.fail_job(blocking.id, "stopped").unwrap();
        match recovered {
            true => assert!(env.store.recover_ingest_moves().unwrap().is_empty()),
            false => assert_eq!(env.store.fulfil_ingest_reaudits().unwrap().queued.len(), 1),
        }

        let owed = queued(&env);
        assert_eq!(owed.len(), 1, "{owed:?}");
        assert_eq!(owed[0].1, Some(AuditEvidence::Incremental));
        assert!(
            env.store
                .fulfil_ingest_reaudits()
                .unwrap()
                .queued
                .is_empty(),
            "queued once"
        );
    }
}

#[test]
fn an_owed_audit_holds_its_revisions_dat_until_its_job_does() {
    let env = Env::new();
    let mut games = alpha_games();
    games.push(("Adventure (USA)", vec![rom("Adventure (USA).a26", b"adv")]));
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &games,
    );
    games.push(("Yars (USA)", vec![rom("Yars (USA).a26", b"yars")]));
    let newest = write_named_dat(&env.dir("dats"), "alpha3.dat", "Alpha System", "3", &games);
    env.scan();
    env.scan();
    let sha = env.item("Alpha System (2).dat").assessment.sha256.unwrap();
    let plan = env.plan(IngestAction::DatImport, &["Alpha System (2).dat"]);
    let blocking = env
        .store
        .enqueue_audit("Alpha", None, "Operator", WORKERS, AuditEvidence::Full)
        .unwrap();
    env.store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    env.store.import_dat(&newest, None).unwrap();

    env.store.retain_blobs().unwrap();

    assert!(
        env.store.blob_path(&sha).exists(),
        "the owed audit holds it"
    );
    env.store.claim_job().unwrap().unwrap();
    env.store.fail_job(blocking.id, "stopped").unwrap();
    let owed = env.store.fulfil_ingest_reaudits().unwrap();
    assert_eq!(owed.queued.len(), 1, "{owed:?}");
    assert!(owed.failed.is_empty(), "{owed:?}");
    env.store.retain_blobs().unwrap();
    assert!(env.store.blob_path(&sha).exists(), "its job holds it now");
}

#[test]
fn an_owed_audit_whose_revision_is_not_imported_yet_stays_owed() {
    let env = Env::new();
    write_named_dat(
        &env.dir("in"),
        "Alpha System (2).dat",
        "Alpha System",
        "2",
        &alpha_games()[..2],
    );
    env.scan();
    env.scan();
    let plan = env.plan(IngestAction::DatImport, &["Alpha System (2).dat"]);
    let (reached, wait) = std::sync::mpsc::channel();
    let (go, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    env.store
        .hook_faults(Some(std::sync::Arc::new(move |at: Fault| {
            if at == Fault::IngestDatOwed {
                reached.send(()).unwrap();
                gate.lock().unwrap().recv().unwrap();
            }
        })));

    let applied = std::thread::scope(|scope| {
        let approving = scope.spawn(|| {
            env.store
                .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
                .unwrap()
        });
        wait.recv().unwrap();
        let meanwhile = env.store.fulfil_ingest_reaudits().unwrap();
        assert!(
            meanwhile.queued.is_empty() && meanwhile.failed.is_empty(),
            "{meanwhile:?}"
        );
        go.send(()).unwrap();
        approving.join().unwrap()
    });

    assert!(applied.outcomes[0].moved, "{applied:?}");
    let audits: Vec<Option<AuditEvidence>> = env
        .store
        .jobs(10)
        .unwrap()
        .into_iter()
        .filter(|j| j.kind == JobKind::Audit && j.state == stage_select_api::JobState::Queued)
        .map(|j| j.evidence)
        .collect();
    assert_eq!(audits, [Some(AuditEvidence::Incremental)]);
}

#[test]
fn a_game_held_only_on_its_claim_is_not_already_held() {
    let env = Env::new();
    let alpha = env.dir("roots/sets/Alpha");
    std::fs::remove_file(alpha.join("Combat (USA).a26")).unwrap();
    write_zip(
        &alpha.join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.store
        .audit_source_set("Alpha", None, AuditEvidence::Quick)
        .unwrap();
    env.put("combat.a26", b"combat");
    env.scan();
    env.scan();

    let combat = env.item("combat.a26");

    assert_eq!(combat.state, ItemState::Assessed);
    assert_eq!(
        combat.assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Alpha".into(),
            game: "Combat (USA)".into(),
            need: Need::Claimed,
        })
    );
    assert!(Need::Claimed.label().contains("never verified"));
}

#[test]
fn a_7z_is_read_by_member_and_one_encrypted_damaged_or_not_a_7z_is_unreadable_with_why() {
    use sevenz_fixtures::{Method, crafted_7z, write_7z};
    let env = Env::new();
    write_7z(
        &env.dir("in").join("yars.7z"),
        &[("Atari/2600/Yars (USA).a26", b"yars")],
        Method::Zstd,
        false,
    );
    crafted_7z(
        &env.dir("in").join("encrypted.7z"),
        &[6, 0xF1, 7, 1],
        &[0; 2],
        "Yars (USA).a26",
        &[0; 16],
        4,
    );
    let damaged = env.dir("in").join("damaged.7z");
    write_7z(
        &damaged,
        &[("Yars (USA).a26", &noise(7, 8192))],
        Method::Lzma2,
        true,
    );
    let mut bytes = std::fs::read(&damaged).unwrap();
    bytes[32 + 100] ^= 0xFF;
    std::fs::write(&damaged, bytes).unwrap();
    env.put("fake.7z", b"not a 7z at all");
    write_7z(
        &env.dir("in").join("nested.7z"),
        &[("Pong (USA).a26", b"pong"), ("inner.zip", b"PK")],
        Method::Lzma,
        true,
    );

    env.scan();
    env.scan();

    let yars = env.item("yars.7z");
    assert_eq!(yars.state, ItemState::Assessed, "{yars:?}");
    assert!(!yars.assessment.zip);
    assert_eq!(
        yars.assessment.payloads[0].member.as_deref(),
        Some("Atari/2600/Yars (USA).a26")
    );
    assert_eq!(
        yars.assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Alpha".into(),
            game: "Yars (USA)".into(),
            need: Need::Missing,
        })
    );
    for (name, why) in [
        ("encrypted.7z", "encrypted"),
        ("damaged.7z", "damaged"),
        ("fake.7z", "it is not a readable 7z archive"),
    ] {
        let item = env.item(name);
        assert_eq!(item.state, ItemState::Unreadable, "{item:?}");
        let reason = item.reason.unwrap_or_default();
        assert!(reason.contains(why), "{name}: {reason}");
    }
    let nested = env.item("nested.7z");
    assert_eq!(nested.state, ItemState::Unsupported, "{nested:?}");
    assert!(nested.reason.unwrap().contains("inner.zip"));
}

#[test]
fn a_7z_over_the_dictionary_limit_is_refused_with_why_and_read_once_the_limit_is_raised() {
    let env = Env::new();
    sevenz_fixtures::write_7z(
        &env.dir("in").join("yars.7z"),
        &[("Yars (USA).a26", b"yars")],
        sevenz_fixtures::Method::Lzma2,
        true,
    );
    let limit = |max_dictionary_mib| {
        env.store
            .update_settings(
                &stage_select_api::settings::SettingsUpdate {
                    archive: Some(stage_select_api::settings::ArchiveLimits { max_dictionary_mib }),
                    ..Default::default()
                },
                "Operator",
            )
            .unwrap();
    };
    limit(1);
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    env.store.hook_faults(Some(Arc::new(move |fault| {
        if fault == Fault::IngestRead {
            counted.fetch_add(1, Ordering::SeqCst);
        }
    })));

    env.scan();
    env.scan();
    env.scan();

    let refused = env.item("yars.7z");
    assert_eq!(refused.state, ItemState::Unsupported, "{refused:?}");
    let reason = refused.reason.unwrap();
    assert!(
        reason.starts_with("this 7z needs a ")
            && reason.ends_with(
                " MiB dictionary, more than max_dictionary_mib (1); unpack it yourself or raise the limit"
            ),
        "{reason}"
    );
    assert_eq!(reads.load(Ordering::SeqCst), 2, "read again on each scan");

    limit(stage_select_api::settings::DEFAULT_MAX_DICTIONARY_MIB);
    env.scan();

    assert_eq!(env.state("yars.7z"), ItemState::Assessed);
}

/// A 7z refused on sight before 7z archives were read, recorded with the old reason, is read on the next scan rather
/// than left refused.
#[test]
fn a_7z_refused_before_7z_archives_were_read_is_read_on_the_next_scan() {
    let env = Env::new();
    sevenz_fixtures::write_7z(
        &env.dir("in").join("yars.7z"),
        &[("Yars (USA).a26", b"yars")],
        sevenz_fixtures::Method::Lzma2,
        true,
    );
    env.scan();
    env.scan();
    assert_eq!(env.state("yars.7z"), ItemState::Assessed);
    let db = rusqlite::Connection::open(env.store.dir().join("stage-select.sqlite")).unwrap();
    let refused = db
        .execute(
            "UPDATE ingest_items SET state = 'unsupported', probe = NULL, assessment = NULL, \
             hashed_dev = NULL, hashed_ino = NULL, hashed_size = NULL, hashed_mtime_ns = NULL, \
             hashed_ctime_ns = NULL, reason = '7z archives are not opened; only loose files and \
             per-game ZIP archives are read' WHERE name = 'yars.7z'",
            [],
        )
        .unwrap();
    assert_eq!(refused, 1);
    drop(db);
    assert_eq!(env.state("yars.7z"), ItemState::Unsupported);

    env.scan();

    assert_eq!(env.state("yars.7z"), ItemState::Assessed);
}

#[test]
fn an_optional_rom_of_a_game_with_nothing_to_check_is_needed_while_absent() {
    let env = Env::new();
    let mut games = beta_games();
    games.push(("Extras (Beta)", vec![rom("Extras (Beta).bin", b"extras")]));
    let dat = write_named_dat(&env.dir("dats"), "beta-2.dat", "Beta System", "2", &games);
    let xml = std::fs::read_to_string(&dat).unwrap().replace(
        r#"<rom name="Extras (Beta).bin""#,
        r#"<rom optional="yes" name="Extras (Beta).bin""#,
    );
    std::fs::write(&dat, xml).unwrap();
    let (revision, _) = env.store.import_dat(&dat, None).unwrap();
    let audit = env
        .store
        .audit_source_set("Beta", Some(&revision.sha256), AuditEvidence::Full)
        .unwrap();
    let report = env.store.report(audit.id).unwrap();
    let extras = report.games.iter().find(|g| g.name == "Extras (Beta)");
    assert_eq!(
        extras.map(|g| g.status),
        Some(stage_select_api::GameStatus::NothingToCheck)
    );
    env.put("extras.bin", b"extras");
    env.scan();
    env.scan();

    assert_eq!(
        env.item("extras.bin").assessment.proposal,
        Some(Proposal::SourceSet {
            source_set: "Beta".into(),
            game: "Extras (Beta)".into(),
            need: Need::Missing,
        })
    );
}

#[cfg(unix)]
#[test]
fn a_stage_select_folder_stage_select_can_write_and_others_cannot_lets_an_ingest_plan_run() {
    use crate::builds::{USABLE, make_usable, mode_of};
    for case in USABLE {
        let env = Env::new();
        let state = env.dir("in").join(".stage-select");
        make_usable(&state, case);
        let mode = mode_of(&state);
        env.put("mystery.a26", b"homebrew");
        env.scan();
        env.scan();

        let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);
        let applied = env
            .store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
            .unwrap();

        assert!(
            applied.outcomes.iter().all(|o| o.moved),
            "{case}: {applied:?}"
        );
        assert_eq!(
            env.listing(),
            [".stage-select/retained/1/mystery.a26.kept"],
            "{case}"
        );
        assert_eq!(mode_of(&state), mode, "{case}: left as it is");
        stage_select_store::pretend_owner(&state, None).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_stage_select_folder_open_to_others_that_stage_select_owns_is_closed_and_the_ingest_plan_says_so()
 {
    use crate::builds::{mode_of, set_mode};
    let env = Env::new();
    let state = env.dir("in").join(".stage-select");
    set_mode(&state, 0o777);
    env.put("mystery.a26", b"homebrew");
    env.scan();
    env.scan();

    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);

    assert_eq!(
        mode_of(&state),
        0o770,
        "others' access removed, the group's kept"
    );
    assert_eq!(
        plan.content.repaired,
        [format!(
            "Others had access to {} (its permissions were 777), so Stage Select removed their access: its \
             permissions are now 770.",
            state.display()
        )]
    );
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes.iter().all(|o| o.moved), "{applied:?}");
}
