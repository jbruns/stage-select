//! Deleting and restoring kept files of several places from one request (#465): one plan per place, then one Kept
//! Files Job that approves and carries out each place's plan with that place's own locks.

use super::{Env, WORKERS, item};
use stage_select_api::build::PlanKeptRestore;
use stage_select_api::ingest::{IngestAction, PlanIngest};
use stage_select_api::kept::{
    ApproveKept, KeptApproval, KeptApprove, KeptOperation, KeptPick, KeptPlace, KeptPlaceState,
};
use stage_select_api::repair::RepairKind;
use stage_select_api::{AuditEvidence, Job, JobKind, JobState};
use stage_select_engine::Progress;
use stage_select_store::Error;

/// Keeps `names`, files no Game needs, aside from Alpha by a repair, and runs the audit it owes.
fn kept_in_alpha(env: &Env, names: &[&str]) {
    for name in names {
        env.put(name, name.as_bytes());
    }
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
}

/// Drops `name` into the Ingest Folder `in` and discards it, keeping it aside.
fn kept_in_ingest(env: &Env, name: &str) {
    env.ingest(name, |path| std::fs::write(path, name.as_bytes()).unwrap());
    let item = env
        .store
        .ingest_items("in")
        .unwrap()
        .into_iter()
        .find(|i| i.name == name)
        .unwrap();
    let plan = env
        .store
        .plan_ingest(
            "in",
            &PlanIngest {
                action: IngestAction::Discard,
                items: vec![item.id],
                additions: Default::default(),
            },
        )
        .unwrap();
    let applied = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes.iter().all(|o| o.moved), "{applied:#?}");
}

fn alpha_id(env: &Env) -> i64 {
    env.store.source_kept_files("Alpha").unwrap()[0].source_set
}

fn ingest_id(env: &Env) -> i64 {
    env.store.ingest_folder("in").unwrap().id.unwrap()
}

fn alpha_kept(env: &Env) -> Vec<i64> {
    let mut ids: Vec<i64> = (env.store.source_kept_files("Alpha").unwrap().iter())
        .map(|k| k.id)
        .collect();
    ids.sort();
    ids
}

fn ingest_kept(env: &Env) -> Vec<i64> {
    (env.store.ingest_kept_files("in").unwrap().iter())
        .map(|k| k.id)
        .collect()
}

/// Plans `operation` of `ids` in one place, and the approval of that plan as reviewed.
fn planned(
    env: &Env,
    (operation, place, id): (KeptOperation, KeptPlace, i64),
    ids: Vec<i64>,
) -> KeptApprove {
    let plan = env
        .store
        .plan_kept_pick(&KeptPick {
            operation,
            place,
            id,
            ids,
            all: false,
        })
        .unwrap();
    let digest = match (operation, place) {
        (KeptOperation::Delete, KeptPlace::SourceSet) => {
            env.store.source_kept_deletion(plan).unwrap().digest
        }
        (KeptOperation::Delete, KeptPlace::IngestFolder) => {
            env.store.ingest_kept_deletion(plan).unwrap().digest
        }
        (KeptOperation::Restore, KeptPlace::SourceSet) => {
            env.store.source_kept_restore(plan).unwrap().digest
        }
        (KeptOperation::Restore, KeptPlace::IngestFolder) => {
            env.store.ingest_kept_restore(plan).unwrap().digest
        }
        _ => unreachable!(),
    };
    KeptApprove {
        operation,
        place,
        id,
        plan,
        digest,
    }
}

fn enqueue(env: &Env, plans: Vec<KeptApprove>) -> Job {
    let job = env
        .store
        .enqueue_kept_files_job(&ApproveKept { plans }, "Operator")
        .unwrap();
    assert_eq!(job.kind, JobKind::KeptFiles);
    assert_eq!(job.state, JobState::Queued);
    let claimed = env.store.claim_job().unwrap().unwrap();
    assert_eq!(claimed.id, job.id);
    claimed
}

fn run(env: &Env, job: &Job) -> (Job, KeptApproval) {
    let ended = env.store.run_kept_files_job(job.id, None).unwrap();
    (ended, env.store.kept_approval(job.id).unwrap())
}

#[test]
fn kept_files_of_two_places_are_deleted_from_one_request_with_a_plan_and_outcomes_each() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    kept_in_ingest(&env, "junk.bin");
    let (alpha, ingest) = (alpha_id(&env), ingest_id(&env));
    let source = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha),
        alpha_kept(&env),
    );
    let dropped = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::IngestFolder, ingest),
        ingest_kept(&env),
    );
    assert_ne!(
        (source.place, source.plan),
        (dropped.place, dropped.plan),
        "one plan per place"
    );
    let job = enqueue(&env, vec![source.clone(), dropped.clone()]);
    let waiting = env.store.kept_approval(job.id).unwrap();
    assert!(
        (waiting.places.iter()).all(|p| p.state == KeptPlaceState::Waiting),
        "{waiting:#?}"
    );

    let (ended, approval) = run(&env, &job);

    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");
    assert_eq!(approval.places.len(), 2);
    for (place, asked) in approval.places.iter().zip([&source, &dropped]) {
        assert_eq!((place.place, place.plan), (asked.place, asked.plan));
        assert_eq!(place.state, KeptPlaceState::Finished, "{place:#?}");
        assert!(
            !place.outcomes.is_empty() && place.outcomes.iter().all(|o| o.done),
            "{place:#?}"
        );
    }
    assert!(alpha_kept(&env).is_empty());
    assert!(ingest_kept(&env).is_empty());
    assert_eq!(env.listing(), [".stage-select/marker"]);
    // Each place's own plan records its approval and outcomes, as approving it on its own does.
    let own = env.store.source_kept_deletion(source.plan).unwrap();
    assert!(
        own.approval.is_some() && own.finished_at.is_some(),
        "{own:#?}"
    );
}

#[test]
fn a_place_under_a_repairs_lock_is_refused_with_why_while_the_other_place_completes() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    kept_in_ingest(&env, "junk.bin");
    let (alpha, ingest) = (alpha_id(&env), ingest_id(&env));
    let source = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha),
        alpha_kept(&env),
    );
    let dropped = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::IngestFolder, ingest),
        ingest_kept(&env),
    );
    let job = enqueue(&env, vec![source, dropped]);
    // A repair of Alpha approved, its Job queued behind this one: Alpha is locked until it finishes.
    env.put("notes.txt", b"notes");
    env.audit(AuditEvidence::Full);
    let repair = env.plan();
    env.store
        .approve_repair(repair.id, &repair.digest, "Operator", WORKERS)
        .unwrap();

    let (ended, approval) = run(&env, &job);

    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");
    let [locked, done] = &approval.places[..] else {
        panic!("{approval:#?}")
    };
    assert_eq!(locked.state, KeptPlaceState::Refused, "{locked:#?}");
    assert!(
        locked
            .why
            .as_deref()
            .is_some_and(|why| why.contains(&format!("repair {}", repair.id))),
        "{locked:#?}"
    );
    assert!(locked.outcomes.is_empty());
    assert_eq!(done.state, KeptPlaceState::Finished, "{done:#?}");
    assert!(done.outcomes.iter().all(|o| o.done), "{done:#?}");
    assert_eq!(alpha_kept(&env).len(), 1, "nothing of Alpha changed");
    assert!(ingest_kept(&env).is_empty());
}

#[test]
fn cancelling_the_job_stops_it_between_files_and_reports_what_was_done() {
    let env = Env::new();
    kept_in_alpha(&env, &["notes.txt", "readme.txt"]);
    kept_in_ingest(&env, "junk.bin");
    let (alpha, ingest) = (alpha_id(&env), ingest_id(&env));
    let source = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha),
        alpha_kept(&env),
    );
    let dropped = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::IngestFolder, ingest),
        ingest_kept(&env),
    );
    let job = enqueue(&env, vec![source, dropped]);
    let seen = std::sync::Mutex::new(Vec::new());
    // Cancelled once the first file is settled.
    let progress = |p: Progress| {
        seen.lock().unwrap().push((p.files_done, p.files_total));
        if p.files_done == 1 {
            env.store.cancel_job(job.id).unwrap();
        }
    };

    let ended = env
        .store
        .run_kept_files_job(job.id, Some(&progress))
        .unwrap();
    let approval = env.store.kept_approval(job.id).unwrap();

    assert_eq!(ended.state, JobState::Interrupted, "{ended:#?}");
    assert!(
        ended
            .error
            .as_deref()
            .is_some_and(|e| e.contains("cancelled")),
        "{ended:#?}"
    );
    assert_eq!(*seen.lock().unwrap(), [(0, 3), (1, 3)]);
    let [stopped, never] = &approval.places[..] else {
        panic!("{approval:#?}")
    };
    assert_eq!(stopped.state, KeptPlaceState::Finished, "{stopped:#?}");
    let [first, second] = &stopped.outcomes[..] else {
        panic!("{stopped:#?}")
    };
    assert!(first.done && first.detail.is_none(), "{first:#?}");
    assert!(!second.done, "{second:#?}");
    assert!(
        second
            .detail
            .as_deref()
            .is_some_and(|d| d.contains("cancelled")),
        "{second:#?}"
    );
    assert_eq!(never.state, KeptPlaceState::NotReached, "{never:#?}");
    assert!(
        never
            .why
            .as_deref()
            .is_some_and(|w| w.contains("cancelled")),
        "{never:#?}"
    );
    assert_eq!(
        alpha_kept(&env),
        [second.id],
        "the file it hadn't reached stays kept"
    );
    assert_eq!(ingest_kept(&env).len(), 1);
    // What stayed kept can be planned and deleted again.
    let again = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha),
        vec![second.id],
    );
    let (ended, _) = run(&env, &enqueue(&env, vec![again]));
    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");
    assert!(alpha_kept(&env).is_empty());
}

#[test]
fn a_restore_and_a_deletion_of_two_places_go_through_one_request() {
    let env = Env::new();
    env.put("Yars (USA).a26", b"yars");
    env.audit(AuditEvidence::Full);
    let plan = env.plan();
    assert_eq!(item(&plan, "game:Yars (USA)").kind, RepairKind::Convert);
    let done = env.approve(&plan);
    env.run_queued_audit(&done);
    kept_in_ingest(&env, "junk.bin");
    let (alpha, ingest) = (alpha_id(&env), ingest_id(&env));
    let restore = planned(
        &env,
        (KeptOperation::Restore, KeptPlace::SourceSet, alpha),
        alpha_kept(&env),
    );
    let dropped = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::IngestFolder, ingest),
        ingest_kept(&env),
    );

    let (ended, approval) = run(&env, &enqueue(&env, vec![restore, dropped]));

    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");
    assert!(
        (approval.places.iter())
            .all(|p| p.state == KeptPlaceState::Finished && p.outcomes.iter().all(|o| o.done)),
        "{approval:#?}"
    );
    assert_eq!(
        std::fs::read(env.set().join("Yars (USA).a26")).unwrap(),
        b"yars"
    );
    assert!(ingest_kept(&env).is_empty());
}

#[test]
fn a_request_is_refused_for_no_plan_a_plan_named_twice_or_a_restore_of_a_place_without_them() {
    let env = Env::new();
    let refused = |plans: Vec<KeptApprove>| {
        env.store
            .enqueue_kept_files_job(&ApproveKept { plans }, "Operator")
    };
    let delete = KeptApprove {
        operation: KeptOperation::Delete,
        place: KeptPlace::LibraryFolder,
        id: 1,
        plan: 1,
        digest: "0".into(),
    };
    assert!(matches!(refused(vec![]), Err(Error::Refused(_))));
    assert!(matches!(
        refused(vec![delete.clone(), delete.clone()]),
        Err(Error::Refused(why)) if why.contains("more than once")
    ));
    let restore = KeptApprove {
        operation: KeptOperation::Restore,
        ..delete
    };
    assert!(matches!(
        refused(vec![restore]),
        Err(Error::Refused(why)) if why.contains("can't be restored")
    ));
    let pick = env.store.plan_kept_pick(&KeptPick {
        operation: KeptOperation::Restore,
        place: KeptPlace::AdditionsSet,
        id: 1,
        ids: vec![1],
        all: false,
    });
    assert!(matches!(pick, Err(Error::Refused(_))), "{pick:?}");
}

#[test]
fn a_place_whose_plan_changed_is_refused_and_a_queued_job_you_cancel_ends_at_once() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    let alpha = alpha_id(&env);
    let mut stale = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha),
        alpha_kept(&env),
    );
    stale.digest = "0000".into();
    let (ended, approval) = run(&env, &enqueue(&env, vec![stale.clone()]));
    assert_eq!(ended.state, JobState::Failed, "{ended:#?}");
    assert_eq!(approval.places[0].state, KeptPlaceState::Refused);
    assert!(
        (approval.places[0].why.as_deref()).is_some_and(|w| w.contains("different version")),
        "{approval:#?}"
    );

    let queued = env
        .store
        .enqueue_kept_files_job(&ApproveKept { plans: vec![stale] }, "Operator")
        .unwrap();
    let cancelled = env.store.cancel_job(queued.id).unwrap();
    assert_eq!(cancelled.state, JobState::Interrupted, "{cancelled:#?}");
    assert_eq!(
        env.store.kept_approval(queued.id).unwrap().places[0].state,
        KeptPlaceState::NotReached
    );
    assert_eq!(alpha_kept(&env).len(), 1);
}

#[test]
fn approving_a_restore_ignores_what_became_of_a_file_planning_refused() {
    let env = Env::new();
    // A repack keeps the original under the name its TorrentZip now has; a conversion keeps Yars's.
    env.put("Yars (USA).a26", b"yars");
    super::write_zip(
        &env.set().join("Combat (USA).zip"),
        &[("Combat (USA).a26", b"combat")],
    );
    env.audit(AuditEvidence::Full);
    let done = env.approve(&env.plan());
    env.run_queued_audit(&done);
    let kept = env.store.source_kept_files("Alpha").unwrap();
    let id = |name: &str| kept.iter().find(|k| k.name == name).unwrap().id;
    let (combat, yars) = (id("Combat (USA).zip"), id("Yars (USA).a26"));
    let restore = env
        .store
        .plan_source_kept_restore(
            "Alpha",
            &PlanKeptRestore {
                ids: vec![combat, yars],
            },
        )
        .unwrap();
    assert_eq!(restore.content.refused.len(), 1, "{restore:#?}");
    // The file it refused is deleted before you approve the restore.
    let deletion = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha_id(&env)),
        vec![combat],
    );
    let (ended, _) = run(&env, &enqueue(&env, vec![deletion]));
    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");

    let done = env
        .store
        .approve_source_kept_restore(
            restore.id,
            restore.content.source_set,
            &restore.digest,
            "Operator",
        )
        .unwrap();

    let outcome = |id: i64| done.outcomes.iter().find(|o| o.id == id).unwrap();
    assert!(outcome(yars).restored, "{done:#?}");
    assert!(!outcome(combat).restored, "{done:#?}");
}

#[test]
fn a_deletion_recovery_cant_finish_stays_with_that_deletion_and_the_service_starts() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    let id = alpha_kept(&env)[0];
    let deletion = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha_id(&env)),
        vec![id],
    );
    env.store
        .inject_fault(Some(stage_select_store::Fault::SourceKeptMoved(id)));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(&env, &enqueue(&env, vec![deletion.clone()]))
    }));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    // What is in its slot is no longer the kept file, and the folder it came from is gone: it can't be put back.
    let slot = (env.listing().into_iter())
        .find(|p| p.starts_with(".stage-select/retained/.deleting/"))
        .unwrap();
    std::fs::write(env.set().join(&slot), b"something else").unwrap();
    std::fs::remove_dir(env.set().join(".stage-select/retained/1")).unwrap();

    let left = env.store.recover_source_kept_deletions().unwrap();

    assert!(
        matches!(&left[..], [(d, why)] if *d == deletion.plan && why.contains("moved back")),
        "{left:?}"
    );
    let own = env.store.source_kept_deletion(deletion.plan).unwrap();
    assert!(own.finished_at.is_none(), "{own:#?}");
    assert!(own.recovery_error.is_some(), "{own:#?}");
}

#[test]
fn cancelling_a_restore_stops_it_between_files_and_leaves_the_rest_kept() {
    let env = Env::new();
    kept_in_alpha(&env, &["notes.txt", "readme.txt"]);
    let restore = planned(
        &env,
        (KeptOperation::Restore, KeptPlace::SourceSet, alpha_id(&env)),
        alpha_kept(&env),
    );
    let job = enqueue(&env, vec![restore]);
    let progress = |p: Progress| {
        if p.files_done == 1 {
            env.store.cancel_job(job.id).unwrap();
        }
    };

    let ended = env
        .store
        .run_kept_files_job(job.id, Some(&progress))
        .unwrap();
    let approval = env.store.kept_approval(job.id).unwrap();

    assert_eq!(ended.state, JobState::Interrupted, "{ended:#?}");
    let [first, second] = &approval.places[0].outcomes[..] else {
        panic!("{approval:#?}")
    };
    assert!(first.done, "{first:#?}");
    assert!(
        !second.done
            && second
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("cancelled")),
        "{second:#?}"
    );
    assert_eq!(alpha_kept(&env), [second.id]);
}

#[test]
fn a_cancel_that_comes_once_every_place_is_done_stops_nothing() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    let deletion = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha_id(&env)),
        alpha_kept(&env),
    );
    let job = enqueue(&env, vec![deletion]);
    let progress = |p: Progress| {
        if p.files_done == p.files_total && p.files_total > 0 {
            env.store.cancel_job(job.id).unwrap();
        }
    };

    let ended = env
        .store
        .run_kept_files_job(job.id, Some(&progress))
        .unwrap();

    assert_eq!(ended.state, JobState::Succeeded, "{ended:#?}");
}

/// Runs `job` until `fault` stops it, as a stop of the service would, then cancels it, as you did just before.
fn stopped_then_cancelled(env: &Env, job: &Job, fault: stage_select_store::Fault) {
    env.store.inject_fault(Some(fault));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.run_kept_files_job(job.id, None)
    }));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");
    env.store.cancel_job(job.id).unwrap();
}

#[test]
fn a_deletion_whose_job_you_cancelled_before_a_stop_is_recovered_only_as_far_as_the_file_in_flight()
{
    let env = Env::new();
    kept_in_alpha(&env, &["notes.txt", "readme.txt"]);
    let ids = alpha_kept(&env);
    let deletion = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha_id(&env)),
        ids.clone(),
    );
    let job = enqueue(&env, vec![deletion.clone()]);
    stopped_then_cancelled(
        &env,
        &job,
        stage_select_store::Fault::SourceKeptMoved(ids[0]),
    );

    let left = env.store.recover_source_kept_deletions().unwrap();

    assert!(left.is_empty(), "{left:?}");
    let own = env.store.source_kept_deletion(deletion.plan).unwrap();
    let [first, second] = &own.outcomes[..] else {
        panic!("{own:#?}")
    };
    // Settled as any stopped deletion's file is: with no SHA-256 recorded to prove it, moved back and left kept.
    assert!(
        (first.detail.as_deref()).is_some_and(|d| d.contains("stopped while deleting it")),
        "{first:#?}"
    );
    assert!(
        !second.deleted
            && second
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("cancelled")),
        "{second:#?}"
    );
    assert_eq!(alpha_kept(&env), ids, "the file not yet touched stays kept");
}

#[test]
fn a_restore_whose_job_you_cancelled_before_a_stop_is_recovered_only_as_far_as_the_file_in_flight()
{
    let env = Env::new();
    kept_in_alpha(&env, &["notes.txt", "readme.txt"]);
    let ids = alpha_kept(&env);
    let restore = planned(
        &env,
        (KeptOperation::Restore, KeptPlace::SourceSet, alpha_id(&env)),
        ids.clone(),
    );
    let job = enqueue(&env, vec![restore.clone()]);
    stopped_then_cancelled(
        &env,
        &job,
        stage_select_store::Fault::SourceKeptRestoreMoved(ids[0]),
    );

    let left = env.store.recover_kept_restores().unwrap();

    assert!(left.is_empty(), "{left:?}");
    let own = env.store.source_kept_restore(restore.plan).unwrap();
    let [first, second] = &own.outcomes[..] else {
        panic!("{own:#?}")
    };
    assert!(first.restored, "the file in flight is settled: {first:#?}");
    assert!(
        !second.restored
            && second
                .detail
                .as_deref()
                .is_some_and(|d| d.contains("cancelled")),
        "{second:#?}"
    );
    assert_eq!(alpha_kept(&env), [ids[1]]);
}

#[test]
fn a_first_deletion_stopped_as_it_made_its_folder_is_finished_at_the_next_start() {
    let env = Env::new();
    kept_in_alpha(&env, &["readme.txt"]);
    let deletion = planned(
        &env,
        (KeptOperation::Delete, KeptPlace::SourceSet, alpha_id(&env)),
        alpha_kept(&env),
    );
    // Stopped once the folder kept files are deleted from is renamed into place, before it is recorded there.
    env.store
        .inject_fault(Some(stage_select_store::Fault::PublishedDir));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store.approve_source_kept_deletion(
            deletion.plan,
            deletion.id,
            &deletion.digest,
            "Operator",
        )
    }));
    env.store.inject_fault(None);
    assert!(ran.is_err(), "{ran:?}");

    let left = env.store.recover_source_kept_deletions().unwrap();

    assert!(left.is_empty(), "{left:?}");
    let own = env.store.source_kept_deletion(deletion.plan).unwrap();
    assert!(own.finished_at.is_some(), "{own:#?}");
    assert!(own.outcomes.iter().all(|o| o.deleted), "{own:#?}");
    assert!(alpha_kept(&env).is_empty());
}
