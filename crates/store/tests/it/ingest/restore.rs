//! Restoring kept files of an Ingest Folder: each item a plan kept aside goes back into the folder, only while its name
//! is free, through a restore you approve, and the next scan assesses it again.

use super::{Env, WORKERS};
use stage_select_api::build::{PlanKeptDeletion, PlanKeptRestore};
use stage_select_api::ingest::{IngestAction, ItemState};
use stage_select_api::repair::SourceKeptRestore;
use stage_select_store::{Error, Fault};

/// Scans `names` into the Ingest Folder `in` until they are assessed, then discards them, keeping each aside.
fn discarded(env: &Env, names: &[(&str, &[u8])]) {
    for (name, bytes) in names {
        env.put(name, bytes);
    }
    env.scan();
    env.scan();
    let names: Vec<&str> = names.iter().map(|(n, _)| *n).collect();
    let plan = env.plan(IngestAction::Discard, &names);
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes.iter().all(|o| o.moved), "{applied:#?}");
}

/// The id of the kept file `name` that `restore` covers.
fn kept_id_of(restore: &SourceKeptRestore, name: &str) -> i64 {
    restore
        .content
        .files
        .iter()
        .find(|f| f.name == name)
        .unwrap()
        .id
}

fn kept_id(env: &Env, name: &str) -> i64 {
    let kept = env.store.ingest_kept_files("in").unwrap();
    kept.iter()
        .find(|k| k.name == name)
        .unwrap_or_else(|| panic!("no kept {name} in {kept:#?}"))
        .id
}

fn plan(env: &Env, ids: Vec<i64>) -> Result<SourceKeptRestore, Error> {
    env.store
        .plan_ingest_kept_restore("in", &PlanKeptRestore { ids })
}

fn approve(env: &Env, restore: &SourceKeptRestore) -> Result<SourceKeptRestore, Error> {
    env.store.approve_ingest_kept_restore(
        restore.id,
        restore.content.source_set,
        &restore.digest,
        "Operator",
    )
}

#[test]
fn a_discarded_item_goes_back_into_the_ingest_folder_and_the_next_scan_assesses_it_again() {
    let env = Env::new();
    discarded(&env, &[("Yars (USA).a26", b"yars")]);
    let moved = env.item("Yars (USA).a26");
    assert_eq!(moved.state, ItemState::Moved);
    let id = kept_id(&env, "Yars (USA).a26");
    let before = env.listing();

    let restore = plan(&env, vec![id]).unwrap();
    assert_eq!(restore.owner.as_deref(), Some("in"));
    assert_eq!(env.listing(), before, "planning changes nothing");
    let done = approve(&env, &restore).unwrap();

    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes
            .iter()
            .all(|o| o.restored && o.detail.is_none() && o.name == "Yars (USA).a26"),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(env.listing(), ["Yars (USA).a26"]);
    assert_eq!(
        std::fs::read(env.dir("in").join("Yars (USA).a26")).unwrap(),
        b"yars"
    );
    assert!(env.store.ingest_kept_files("in").unwrap().is_empty());
    assert_eq!(env.store.ingest_kept_restore(restore.id).unwrap(), done);

    env.scan();
    let back = env.item("Yars (USA).a26");
    assert_ne!(back.id, moved.id, "it is a new item");
    assert_eq!(back.state, ItemState::Arriving);
    env.scan();
    let back = env.item("Yars (USA).a26");
    assert_eq!(back.state, ItemState::Assessed, "{back:#?}");
    assert!(
        back.assessment
            .matches
            .iter()
            .any(|m| m.source_set == "Alpha"),
        "assessed again against every source set: {back:#?}"
    );
}

#[test]
fn planning_and_approving_a_restore_read_no_kept_item() {
    let env = Env::new();
    discarded(&env, &[("mystery.a26", b"homebrew")]);
    let id = kept_id(&env, "mystery.a26");
    env.store.meter_outside_jobs(Some(-464));
    let hashed = stage_select_store::payload_read();

    let done = approve(&env, &plan(&env, vec![id]).unwrap()).unwrap();

    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    let read = env.store.meter().so_far(-464).unwrap().counted;
    assert_eq!((read.read, read.files_read), (0, 0), "{read:?}");
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        0,
        "bytes of kept files read to plan and approve; the next scan reads each once"
    );
}

#[test]
fn a_restore_onto_a_taken_name_refuses_that_item_says_why_and_puts_back_the_rest() {
    let env = Env::new();
    discarded(
        &env,
        &[
            ("mystery.a26", b"homebrew"),
            ("other.a26", b"other"),
            ("spare.a26", b"spare"),
        ],
    );
    env.put("mystery.a26", b"newcomer");
    let mystery = kept_id(&env, "mystery.a26");
    let before = env.listing();

    let restore = plan(&env, vec![mystery, kept_id(&env, "spare.a26")]).unwrap();

    assert_eq!(env.listing(), before, "planning changes nothing");
    assert_eq!(restore.content.files.len(), 2);
    assert_eq!(restore.content.reviewed.len(), 1, "only spare is put back");
    assert!(
        matches!(&restore.content.refused[..], [r] if r.id == mystery
            && r.why.contains("mystery.a26") && r.why.contains("taken in the ingest folder")),
        "{:#?}",
        restore.content.refused
    );
    let done = approve(&env, &restore).unwrap();
    let outcome = |id: i64| done.outcomes.iter().find(|o| o.id == id).unwrap();
    assert!(!outcome(mystery).restored, "{done:#?}");
    assert_eq!(
        outcome(mystery).detail.as_deref(),
        Some(restore.content.refused[0].why.as_str())
    );
    assert!(
        outcome(kept_id_of(&restore, "spare.a26")).restored,
        "{done:#?}"
    );
    assert_eq!(
        std::fs::read(env.dir("in").join("mystery.a26")).unwrap(),
        b"newcomer"
    );
    assert_eq!(
        std::fs::read(env.dir("in").join("spare.a26")).unwrap(),
        b"spare"
    );
    let left: Vec<String> = (env.store.ingest_kept_files("in").unwrap().into_iter())
        .map(|k| k.name)
        .collect();
    assert_eq!(left.len(), 2, "mystery and other stay kept: {left:?}");

    // Taken between plan and approval.
    let restore = plan(&env, vec![kept_id(&env, "other.a26")]).unwrap();
    env.put("other.a26", b"another");
    let before = env.listing();

    let done = approve(&env, &restore).unwrap();

    let outcome = &done.outcomes[0];
    assert!(!outcome.restored, "{outcome:#?}");
    assert!(
        outcome
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("other.a26") && d.contains("taken")),
        "{outcome:#?}"
    );
    assert_eq!(env.listing(), before, "nothing changed");
    assert_eq!(
        std::fs::read(env.dir("in").join("other.a26")).unwrap(),
        b"another"
    );
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 2);
}

#[test]
fn a_restore_is_refused_once_its_digest_its_folder_or_its_kept_item_changed() {
    let env = Env::new();
    discarded(&env, &[("mystery.a26", b"homebrew")]);
    let id = kept_id(&env, "mystery.a26");
    let restore = plan(&env, vec![id]).unwrap();

    let wrong_digest = env.store.approve_ingest_kept_restore(
        restore.id,
        restore.content.source_set,
        "0000",
        "Operator",
    );
    let elsewhere = env.store.approve_ingest_kept_restore(
        restore.id,
        restore.content.source_set + 1,
        &restore.digest,
        "Operator",
    );
    let unknown = plan(&env, vec![id + 100]);
    let none = plan(&env, vec![]);
    let source = env.store.source_kept_restore(restore.id);

    assert!(
        matches!(wrong_digest, Err(Error::Conflict(_))),
        "{wrong_digest:?}"
    );
    assert!(
        matches!(&elsewhere, Err(Error::Conflict(m)) if m.contains("another ingest folder")),
        "{elsewhere:?}"
    );
    assert!(matches!(unknown, Err(Error::Refused(_))), "{unknown:?}");
    assert!(matches!(none, Err(Error::Refused(_))), "{none:?}");
    assert!(
        matches!(source, Err(Error::NotFound(_))),
        "a restore of an ingest folder is not one of a source set: {source:?}"
    );

    // Rewritten in the retention area since you reviewed it: left kept.
    let kept = env
        .dir("in")
        .join(".stage-select/retained/1/mystery.a26.kept");
    std::thread::sleep(std::time::Duration::from_millis(20));
    rewrite_unnoticed(&kept, b"homebrex");

    let done = approve(&env, &restore).unwrap();

    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("changed since you reviewed"))),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(env.listing(), [".stage-select/retained/1/mystery.a26.kept"]);
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 1);
    let again = approve(&env, &restore);
    assert!(matches!(again, Err(Error::Conflict(_))), "{again:?}");
}

#[test]
fn a_stopped_restore_holds_off_the_folders_plans_and_unregistering_it_until_the_next_start_finishes_it()
 {
    let env = Env::new();
    discarded(
        &env,
        &[("mystery.a26", b"homebrew"), ("spare.a26", b"spare")],
    );
    env.put("other.a26", b"other");
    env.scan();
    env.scan();
    let deletion = env
        .store
        .plan_ingest_kept_deletion(
            "in",
            &PlanKeptDeletion {
                ids: vec![kept_id(&env, "spare.a26")],
                all: false,
            },
        )
        .unwrap();
    let id = kept_id(&env, "mystery.a26");
    let restore = plan(&env, vec![id]).unwrap();
    env.store
        .inject_fault(Some(Fault::IngestKeptRestoreMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| approve(&env, &restore)));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    // Planned once the item is back, so only the unfinished restore stands in its way.
    let pending = env.plan(IngestAction::Discard, &["other.a26"]);

    let applied = env
        .store
        .approve_ingest_plan(pending.id, &pending.digest, "Operator", WORKERS)
        .map(|_| ());
    let deleted = env
        .store
        .approve_ingest_kept_deletion(
            deletion.id,
            deletion.content.source_set,
            &deletion.digest,
            "Operator",
        )
        .map(|_| ());
    let unregistered = env.store.unregister_ingest_folder("in").map(|_| ());
    for refused in [applied, deleted, unregistered] {
        assert!(
            matches!(&refused, Err(Error::Conflict(why)) if why.contains("restore")),
            "{refused:?}"
        );
    }

    assert!(env.store.recover_kept_restores().unwrap().is_empty());

    let done = env.store.ingest_kept_restore(restore.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    assert!(env.listing().iter().any(|p| p == "mystery.a26"));
    assert_eq!(env.store.ingest_kept_files("in").unwrap().len(), 1);
    let deleted = env.store.approve_ingest_kept_deletion(
        deletion.id,
        deletion.content.source_set,
        &deletion.digest,
        "Operator",
    );
    assert!(deleted.is_ok(), "{deleted:?}");
}

#[test]
fn a_restore_stopped_and_then_taken_is_settled_on_restart_without_stopping_the_service() {
    let env = Env::new();
    discarded(&env, &[("mystery.a26", b"homebrew")]);
    let id = kept_id(&env, "mystery.a26");
    let restore = plan(&env, vec![id]).unwrap();
    env.store
        .inject_fault(Some(Fault::IngestKeptRestoreMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| approve(&env, &restore)));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    // What came back is moved away, and something else put in its place.
    std::fs::rename(
        env.dir("in").join("mystery.a26"),
        env.tmp.path().join("moved-away"),
    )
    .unwrap();
    env.put("mystery.a26", b"newcomer");

    let left = env.store.recover_kept_restores().unwrap();

    assert!(left.is_empty(), "{left:?}");
    let done = env.store.ingest_kept_restore(restore.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("mystery.a26"))),
        "{done:#?}"
    );
    assert_eq!(
        std::fs::read(env.dir("in").join("mystery.a26")).unwrap(),
        b"newcomer"
    );
}

/// Rewrites `path` with `bytes`, the same length, putting its mtime back.
fn rewrite_unnoticed(path: &std::path::Path, bytes: &[u8]) {
    use std::io::Write;
    let mtime = std::fs::metadata(path).unwrap().modified().unwrap();
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    assert_eq!(file.metadata().unwrap().len(), bytes.len() as u64);
    file.write_all(bytes).unwrap();
    file.set_modified(mtime).unwrap();
}
