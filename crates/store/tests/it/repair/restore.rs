//! Restoring kept files of a Source Set: each goes back to where it was, in place of what the repair wrote, only while
//! that name is free, through a plan you approve; the Source Set is then Stale until its next Audit.

use super::{Env, item};
use stage_select_api::build::PlanKeptRestore;
use stage_select_api::repair::{RepairKind, RepairPlan, SourceKeptRestore};
use stage_select_api::{AuditEvidence, SourceSetStale};
use stage_select_store::{Error, Fault};

/// Converts Yars, a loose file, to TorrentZip, keeping its original, and runs the audit the repair owes.
fn converted(env: &Env) -> RepairPlan {
    env.put("Yars (USA).a26", b"yars");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Yars (USA)").kind, RepairKind::Convert);
    let done = env.approve(&plan);
    env.run_queued_audit(&done);
    done
}

fn kept_id(env: &Env, name: &str) -> i64 {
    let kept = env.store.source_kept_files("Alpha").unwrap();
    kept.iter()
        .find(|k| k.name == name)
        .unwrap_or_else(|| panic!("no kept {name} in {kept:#?}"))
        .id
}

fn plan(env: &Env, ids: Vec<i64>) -> Result<SourceKeptRestore, Error> {
    env.store
        .plan_source_kept_restore("Alpha", &PlanKeptRestore { ids })
}

fn approve(env: &Env, restore: &SourceKeptRestore) -> Result<SourceKeptRestore, Error> {
    env.store.approve_source_kept_restore(
        restore.id,
        restore.content.source_set,
        &restore.digest,
        "Operator",
    )
}

fn restored_stale(env: &Env) -> Option<u64> {
    env.store
        .source_set("Alpha")
        .unwrap()
        .stale
        .into_iter()
        .find_map(|s| match s {
            SourceSetStale::KeptFilesRestored { files, .. } => Some(files),
            _ => None,
        })
}

#[test]
fn a_conversions_kept_original_goes_back_and_the_source_set_is_stale_until_its_next_audit() {
    let env = Env::new();
    converted(&env);
    assert_eq!(env.store.source_set("Alpha").unwrap().stale, []);
    let id = kept_id(&env, "Yars (USA).a26");
    let before = env.listing();

    let restore = plan(&env, vec![id]).unwrap();
    assert_eq!(env.listing(), before, "planning changes nothing");
    let done = approve(&env, &restore).unwrap();

    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes
            .iter()
            .all(|o| o.restored && o.detail.is_none()),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(
        env.listing(),
        [".stage-select/marker", "Yars (USA).a26", "Yars (USA).zip"]
    );
    assert_eq!(
        std::fs::read(env.set().join("Yars (USA).a26")).unwrap(),
        b"yars"
    );
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    assert_eq!(restored_stale(&env), Some(1));

    env.audit(AuditEvidence::Incremental);

    assert_eq!(env.store.source_set("Alpha").unwrap().stale, []);
    let report = env.latest_report();
    assert!(
        report.entries.iter().any(|e| e.path == "Yars (USA).a26"),
        "the audit reads it: {:#?}",
        report.entries
    );
}

#[test]
fn planning_and_approving_a_restore_read_no_kept_file() {
    let env = Env::new();
    converted(&env);
    let id = kept_id(&env, "Yars (USA).a26");
    env.store.meter_outside_jobs(Some(-463));
    let hashed = stage_select_store::payload_read();

    let done = approve(&env, &plan(&env, vec![id]).unwrap()).unwrap();

    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    let read = env.store.meter().so_far(-463).unwrap().counted;
    assert_eq!((read.read, read.files_read), (0, 0), "{read:?}");
    assert_eq!(
        stage_select_store::payload_read() - hashed,
        0,
        "bytes of kept files read to plan and approve; the next audit reads each once"
    );
}

#[test]
fn a_restore_onto_a_taken_name_changes_nothing_and_says_why() {
    let env = Env::new();
    // A repack keeps the original under the name its TorrentZip now has.
    env.put("Yars (USA).a26", b"yars");
    super::write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
    let before = env.listing();

    let combat = kept_id(&env, "Combat (USA).zip");
    let refused = plan(&env, vec![combat]).unwrap();

    assert!(
        matches!(&refused.content.refused[..], [r] if r.id == combat
            && r.why.contains("Combat (USA).zip") && r.why.contains("taken")),
        "a taken name refuses that file, in the plan: {refused:#?}"
    );
    let done = approve(&env, &refused).unwrap();
    assert!(
        done.outcomes
            .iter()
            .all(|o| !o.restored
                && o.detail.as_deref() == Some(refused.content.refused[0].why.as_str())),
        "{done:#?}"
    );
    assert_eq!(env.listing(), before);
    assert_eq!(restored_stale(&env), None, "nothing was restored");

    // Taken between plan and approval.
    let restore = plan(&env, vec![kept_id(&env, "Yars (USA).a26")]).unwrap();
    env.put("Yars (USA).a26", b"other");

    let done = approve(&env, &restore).unwrap();

    let outcome = &done.outcomes[0];
    assert!(!outcome.restored, "{outcome:#?}");
    assert!(
        outcome
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("Yars (USA).a26") && d.contains("taken")),
        "{outcome:#?}"
    );
    assert_eq!(
        std::fs::read(env.set().join("Yars (USA).a26")).unwrap(),
        b"other"
    );
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 2);
    assert_eq!(restored_stale(&env), None, "nothing was restored");
}

#[test]
fn a_restore_waits_for_the_audit_its_repair_owes_and_holds_off_audits_until_it_ends() {
    let env = Env::new();
    env.put("Yars (USA).a26", b"yars");
    env.audit(AuditEvidence::Full);
    let repaired = env.approve(&env.plan());
    let id = kept_id(&env, "Yars (USA).a26");
    let restore = plan(&env, vec![id]).unwrap();

    let refused = approve(&env, &restore);

    assert!(
        matches!(&refused, Err(Error::Conflict(why)) if why.contains("audit")),
        "{refused:?}"
    );
    assert!(env.listing().iter().all(|p| p != "Yars (USA).a26"));

    env.run_queued_audit(&repaired);
    // Stopped once it moved the file: until it is finished, nothing reads the source set.
    env.store
        .inject_fault(Some(Fault::SourceKeptRestoreMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| approve(&env, &restore)));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    let audit = env
        .store
        .audit_source_set("Alpha", None, AuditEvidence::Incremental);
    assert!(matches!(audit, Err(Error::Conflict(_))), "{audit:?}");

    assert!(env.store.recover_kept_restores().unwrap().is_empty());

    let done = env.store.source_kept_restore(restore.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    assert!(env.listing().iter().any(|p| p == "Yars (USA).a26"));
    assert!(env.store.source_kept_files("Alpha").unwrap().is_empty());
    assert_eq!(restored_stale(&env), Some(1));
    env.audit(AuditEvidence::Incremental);
}

#[test]
fn a_restore_is_refused_when_stage_select_may_not_change_the_source_set() {
    let env = Env::new();
    converted(&env);
    let id = kept_id(&env, "Yars (USA).a26");
    let restore = plan(&env, vec![id]).unwrap();
    env.store
        .set_repairs_may_change("Alpha", false, "Operator")
        .unwrap();
    let before = env.listing();

    let planned = plan(&env, vec![id]);
    let approved = approve(&env, &restore);

    for refused in [planned.map(|_| ()), approved.map(|_| ())] {
        match refused {
            Err(Error::Refused(why)) => assert!(
                why.contains("Stage Select may change this source set"),
                "{why}"
            ),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(env.listing(), before);
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
}

#[test]
fn a_restore_is_refused_once_its_digest_its_source_set_or_its_kept_file_changed() {
    let env = Env::new();
    converted(&env);
    let id = kept_id(&env, "Yars (USA).a26");
    let restore = plan(&env, vec![id]).unwrap();

    let wrong_digest = env.store.approve_source_kept_restore(
        restore.id,
        restore.content.source_set,
        "0000",
        "Operator",
    );
    let wrong_set = env.store.approve_source_kept_restore(
        restore.id,
        restore.content.source_set + 1,
        &restore.digest,
        "Operator",
    );
    let unknown = plan(&env, vec![id + 100]);
    let none = plan(&env, vec![]);

    assert!(
        matches!(wrong_digest, Err(Error::Conflict(_))),
        "{wrong_digest:?}"
    );
    assert!(
        matches!(wrong_set, Err(Error::Conflict(_))),
        "{wrong_set:?}"
    );
    assert!(matches!(unknown, Err(Error::Refused(_))), "{unknown:?}");
    assert!(matches!(none, Err(Error::Refused(_))), "{none:?}");

    // Rewritten in the retention area since you reviewed it: left kept.
    let kept = env
        .set()
        .join(".stage-select/retained/1/Yars (USA).a26.kept");
    std::thread::sleep(std::time::Duration::from_millis(20));
    super::rewrite_unnoticed(&kept, b"yarz");

    let done = approve(&env, &restore).unwrap();

    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("changed since you reviewed"))),
        "{:#?}",
        done.outcomes
    );
    assert!(env.listing().iter().all(|p| p != "Yars (USA).a26"));
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
    let again = approve(&env, &restore);
    assert!(matches!(again, Err(Error::Conflict(_))), "{again:?}");
}

#[test]
fn a_kept_file_from_a_folder_goes_back_into_it_made_again() {
    let env = Env::new();
    env.put("misc/readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
    assert!(
        env.listing().iter().all(|p| !p.starts_with("misc/")),
        "{:?}",
        env.listing()
    );
    let _ = std::fs::remove_dir(env.set().join("misc"));

    let done = approve(
        &env,
        &plan(&env, vec![kept_id(&env, "misc/readme.txt")]).unwrap(),
    )
    .unwrap();

    assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    assert_eq!(
        std::fs::read(env.set().join("misc/readme.txt")).unwrap(),
        b"hello"
    );
}

#[test]
fn every_restore_since_the_latest_audit_counts_toward_why_the_source_set_is_stale() {
    let env = Env::new();
    env.put("Yars (USA).a26", b"yars");
    env.put("readme.txt", b"hello");
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);

    for name in ["Yars (USA).a26", "readme.txt"] {
        let done = approve(&env, &plan(&env, vec![kept_id(&env, name)]).unwrap()).unwrap();
        assert!(done.outcomes.iter().all(|o| o.restored), "{done:#?}");
    }

    assert_eq!(restored_stale(&env), Some(2));
    env.audit(AuditEvidence::Incremental);
    assert_eq!(restored_stale(&env), None);
}

/// Sets `rel` aside as a kept file, with nothing a game needs, and runs the audit the repair owes.
fn kept_aside(env: &Env, rel: &str) -> i64 {
    env.put(rel, b"hello");
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
    kept_id(env, rel)
}

#[test]
fn a_kept_file_two_folders_deep_goes_back_whether_its_folders_are_there_or_not() {
    for folders_there in [true, false] {
        let env = Env::new();
        let id = kept_aside(&env, "Game/disc/readme.txt");
        let game = env.set().join("Game");
        let _ = std::fs::remove_dir(game.join("disc"));
        let _ = std::fs::remove_dir(&game);
        if folders_there {
            std::fs::create_dir_all(game.join("disc")).unwrap();
        }

        let done = approve(&env, &plan(&env, vec![id]).unwrap()).unwrap();

        assert!(
            done.outcomes.iter().all(|o| o.restored),
            "folders there {folders_there}: {done:#?}"
        );
        assert_eq!(
            std::fs::read(game.join("disc/readme.txt")).unwrap(),
            b"hello"
        );
    }
}

/// Puts a file where the folder `extras` of the source set was.
fn block_extras(env: &Env) {
    let extras = env.set().join("extras");
    let _ = std::fs::remove_dir_all(&extras);
    std::fs::write(&extras, b"in the way").unwrap();
}

#[test]
fn a_file_in_the_way_of_its_folder_refuses_the_restore_or_leaves_it_kept_and_holds_nothing_up() {
    let env = Env::new();
    let id = kept_aside(&env, "extras/readme.txt");
    block_extras(&env);

    let refused = plan(&env, vec![id]).unwrap();

    assert!(
        matches!(&refused.content.refused[..], [r] if r.id == id
            && r.why.contains("extras") && r.why.contains("blocked by a file")),
        "{refused:#?}"
    );
    assert!(refused.content.reviewed.is_empty(), "{refused:#?}");

    // Blocked between plan and approval.
    std::fs::remove_file(env.set().join("extras")).unwrap();
    let restore = plan(&env, vec![id]).unwrap();
    block_extras(&env);

    let done = approve(&env, &restore).unwrap();

    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(
        done.outcomes.iter().all(|o| !o.restored
            && o.detail
                .as_deref()
                .is_some_and(|d| d.contains("blocked by a file"))),
        "{:#?}",
        done.outcomes
    );
    assert_eq!(env.store.source_kept_files("Alpha").unwrap().len(), 1);
    env.audit(AuditEvidence::Incremental);
}

#[test]
fn a_restore_stopped_and_then_blocked_is_settled_on_restart_without_stopping_the_service() {
    let env = Env::new();
    let id = kept_aside(&env, "extras/readme.txt");
    let restore = plan(&env, vec![id]).unwrap();
    env.store
        .inject_fault(Some(Fault::SourceKeptRestoreMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| approve(&env, &restore)));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    // What came back is moved away, and a file put where its folder was.
    std::fs::rename(
        env.set().join("extras/readme.txt"),
        env.tmp.path().join("moved-away"),
    )
    .unwrap();
    block_extras(&env);

    let left = env.store.recover_kept_restores().unwrap();

    assert!(left.is_empty(), "{left:?}");
    let done = env.store.source_kept_restore(restore.id).unwrap();
    assert!(done.finished_at.is_some(), "{done:#?}");
    assert!(done.outcomes.iter().all(|o| !o.restored), "{done:#?}");
    env.audit(AuditEvidence::Incremental);
}
