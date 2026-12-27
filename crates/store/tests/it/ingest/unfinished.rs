//! An approved ingest plan whose moves a stop cut off (#543): the start that follows doesn't finish them before the
//! Service serves. A Job finishes them, held after an unexpected stop until you queue it again, and queued by itself
//! after a clean one.

use super::{Env, WORKERS};
use stage_select_api::ingest::{IngestAction, IngestPlan, ItemState};
use stage_select_api::{JobKind, JobState};
use stage_select_store::{Error, Fault};

/// Approves a discard of `name`, cut off as a kill would, once its move out of the folder has renamed it: the store as
/// it is left with the plan approved and its move unfinished.
fn cut_off(env: &Env, name: &str) -> IngestPlan {
    let plan = env.plan(IngestAction::Discard, &[name]);
    env.store.hook_faults(Some(std::sync::Arc::new(|fault| {
        if fault == Fault::IngestMoved {
            panic!("killed");
        }
    })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "the approval is cut off");
    env.store.ingest_plan(plan.id).unwrap()
}

/// Scans `names` into the folder until each is assessed.
fn assessed(env: &Env, names: &[&str]) {
    for name in names {
        env.put(name, name.as_bytes());
    }
    env.scan();
    env.scan();
}

/// The Service starts, after a clean stop or an unexpected one: what it does before it serves. Returns the Jobs it
/// queued or left to queue again for unfinished ingest plans.
fn start(env: &Env, cleanly: bool) -> Vec<stage_select_api::Job> {
    match cleanly {
        true => env.store.record_clean_stop().unwrap(),
        false => env.store.record_start().unwrap(),
    }
    let recovered = env.store.recover_jobs(WORKERS).unwrap();
    assert!(env.store.recover_ingest_moves().unwrap().is_empty());
    let mut jobs: Vec<_> = recovered
        .into_iter()
        .flat_map(|i| [Some(i.job), i.requeued])
        .flatten()
        .collect();
    jobs.extend(env.store.recover_ingest_plans().unwrap());
    env.store.record_start().unwrap();
    jobs
}

/// Claims Job `id` and runs it, as the Service's runner does.
fn run(env: &Env, id: i64) -> stage_select_api::Job {
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, id);
    env.store.run_ingest_job(id, None).unwrap()
}

#[test]
fn a_plans_move_an_unexpected_stop_cut_off_waits_for_you_to_queue_it_again() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");

    let jobs = start(&env, false);

    let plan = env.store.ingest_plan(plan.id).unwrap();
    assert_eq!(
        plan.finished_at, None,
        "the start leaves the plan unfinished"
    );
    assert!(env.item("mystery.a26").last_move.unwrap().under_way);
    let [job] = jobs.as_slice() else {
        panic!("one job for the plan: {jobs:#?}")
    };
    assert_eq!(
        (job.kind, job.state, job.queue_again, job.ingest_plan),
        (JobKind::Ingest, JobState::Interrupted, true, Some(plan.id))
    );
    assert_eq!(job.ingest_folder.as_deref(), Some("in"));
    let why = job.error.as_deref().unwrap();
    assert!(
        why.contains("stopped unexpectedly")
            && why.ends_with("Queue it again to finish the move it cut off"),
        "{why}"
    );
    assert_eq!(plan.job.as_ref().map(|j| j.id), Some(job.id));
    assert!(env.store.jobs_held_since().unwrap().is_some());
    assert_eq!(env.store.claim_job().unwrap(), None);

    // Nor does a later start, however the service stopped before it.
    assert!(start(&env, true).is_empty());
    assert!(start(&env, false).is_empty());
    assert_eq!(env.store.ingest_plan(plan.id).unwrap().finished_at, None);

    let (_, again) = env.store.queue_again(job.id, "Operator", WORKERS).unwrap();
    assert_eq!(again.requeued_from, Some(job.id));
    let ended = run(&env, again.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    let plan = env.store.ingest_plan(plan.id).unwrap();
    assert!(plan.finished_at.is_some());
    assert!(plan.outcomes.iter().all(|o| o.moved), "{plan:#?}");
    assert_eq!(env.state("mystery.a26"), ItemState::Moved);
    assert_eq!(env.listing(), [".stage-select/retained/1/mystery.a26.kept"]);
}

#[test]
fn a_plans_move_a_clean_stop_cut_off_is_finished_by_a_job_queued_by_itself() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");

    let jobs = start(&env, true);

    assert_eq!(env.store.ingest_plan(plan.id).unwrap().finished_at, None);
    let [job] = jobs.as_slice() else {
        panic!("one job for the plan: {jobs:#?}")
    };
    assert_eq!(
        (job.kind, job.state, job.ingest_plan),
        (JobKind::Ingest, JobState::Queued, Some(plan.id))
    );
    assert!(env.store.jobs_held_since().unwrap().is_none());
    let ended = run(&env, job.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
    assert_eq!(env.state("mystery.a26"), ItemState::Moved);
}

#[test]
fn a_job_finishing_a_plans_moves_that_a_stop_cut_off_again_is_left_as_a_job_is() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [queued] = start(&env, true).try_into().unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, queued.id);

    // Cut off while it runs, by a kill: held for you, with the memory the service held.
    let jobs = start(&env, false);
    let interrupted = jobs.iter().find(|j| j.id == queued.id).unwrap();
    assert_eq!(
        (interrupted.state, interrupted.queue_again),
        (JobState::Interrupted, true)
    );
    assert_eq!(jobs.len(), 1, "{jobs:#?}");
    assert!(env.store.jobs_held_since().unwrap().is_some());

    // Queued again, then cut off by a clean stop: queued again by itself, its plan still unfinished.
    let (_, again) = env
        .store
        .queue_again(queued.id, "Operator", WORKERS)
        .unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, again.id);
    let jobs = start(&env, true);
    let requeued = jobs
        .iter()
        .find(|j| j.state == JobState::Queued)
        .expect("queued again");
    assert_eq!(requeued.requeued_from, Some(again.id));
    let ended = run(&env, requeued.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
}

#[test]
fn nothing_else_moves_out_of_the_folder_while_a_plans_moves_wait() {
    let env = Env::new();
    assessed(&env, &["mystery.a26", "other.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, false).try_into().unwrap();
    // Letting the other jobs run leaves its moves waiting.
    env.store.let_jobs_run().unwrap();

    // Neither approved again, nor another plan of the folder approved, while its moves wait.
    let twice = env
        .store
        .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS);
    assert!(matches!(twice, Err(Error::Conflict(_))), "{twice:?}");
    env.scan();
    let other = env.plan(IngestAction::Discard, &["other.a26"]);
    let refused = env
        .store
        .approve_ingest_plan(other.id, &other.digest, "Operator", WORKERS);
    match refused {
        Err(Error::Conflict(why)) => assert!(
            why.contains(&format!("plan {}", plan.id)) && why.contains("not finished"),
            "{why}"
        ),
        other => panic!("refused: {other:?}"),
    }
    assert!(env.listing().contains(&"other.a26".to_owned()));

    // Once its moves are finished, the folder takes other plans again.
    let (_, again) = env.store.queue_again(job.id, "Operator", WORKERS).unwrap();
    run(&env, again.id);
    env.scan();
    let other = env.plan(IngestAction::Discard, &["other.a26"]);
    let applied = env
        .store
        .approve_ingest_plan(other.id, &other.digest, "Operator", WORKERS)
        .unwrap();
    assert!(applied.outcomes.iter().all(|o| o.moved), "{applied:#?}");
}

#[test]
fn a_plan_whose_moves_had_all_ended_is_finished_as_the_service_starts_and_queues_nothing() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = env.plan(IngestAction::Discard, &["mystery.a26"]);
    // Cut off once its one move ended, before the plan's end was recorded.
    env.store.hook_faults(Some(std::sync::Arc::new(|fault| {
        if fault == Fault::IngestItemMoved {
            panic!("killed");
        }
    })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err());

    assert!(start(&env, false).is_empty());
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
    assert!(env.store.jobs_held_since().unwrap().is_none());
}

#[test]
fn a_cancelled_job_still_finishes_a_move_it_began() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();

    let cancelled = env.store.cancel_job(job.id).unwrap();
    assert!(cancelled.cancel_requested_at.is_some());
    let ended = run(&env, job.id);

    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
    assert_eq!(env.state("mystery.a26"), ItemState::Moved);
}

/// As [`cut_off`], but cut off just after the plan recorded its move and before the move began, as a kill there leaves
/// the store: the move pending, the item where it was.
fn cut_off_pending(env: &Env, name: &str) -> IngestPlan {
    let plan = env.plan(IngestAction::Discard, &[name]);
    env.store.hook_faults(Some(std::sync::Arc::new(|fault| {
        if fault == Fault::IngestRenaming {
            panic!("killed");
        }
    })));
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.store
            .approve_ingest_plan(plan.id, &plan.digest, "Operator", WORKERS)
    }));
    env.store.hook_faults(None);
    assert!(ran.is_err(), "the approval is cut off");
    // Nothing was renamed yet: the state the move had a moment before.
    let db =
        rusqlite::Connection::open(env.store.dir().join(stage_select_store::DATABASE)).unwrap();
    let pending = db
        .execute(
            "UPDATE ingest_moves SET state = 'pending' WHERE plan_id = ?1",
            [plan.id],
        )
        .unwrap();
    assert_eq!(pending, 1);
    env.store.ingest_plan(plan.id).unwrap()
}

#[test]
fn a_cancelled_job_leaves_each_move_it_had_not_begun_and_finishes_the_plan() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off_pending(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();

    env.store.cancel_job(job.id).unwrap();
    let ended = run(&env, job.id);

    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    let plan = env.store.ingest_plan(plan.id).unwrap();
    assert!(plan.finished_at.is_some());
    let [outcome] = plan.outcomes.as_slice() else {
        panic!("{plan:#?}")
    };
    assert!(
        !outcome.moved
            && outcome
                .error
                .as_deref()
                .is_some_and(|e| e.contains("cancelled")),
        "{outcome:?}"
    );
    assert!(env.listing().contains(&"mystery.a26".to_owned()));
}

#[test]
fn a_cancel_you_made_holds_for_the_job_a_clean_stop_queues_in_its_place() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off_pending(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    env.store.cancel_job(job.id).unwrap();
    // Claimed, then cut off by a clean stop before it reached the move.
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);

    let jobs = start(&env, true);

    let again = jobs
        .iter()
        .find(|j| j.state == JobState::Queued)
        .expect("queued in its place");
    assert!(again.cancel_requested_at.is_some(), "{again:?}");
    run(&env, again.id);
    let plan = env.store.ingest_plan(plan.id).unwrap();
    assert!(!plan.outcomes[0].moved, "{plan:#?}");
    assert!(env.listing().contains(&"mystery.a26".to_owned()));
}

#[test]
fn a_job_that_could_not_finish_a_move_is_queued_again_once_you_fix_why_without_a_restart() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    // The ingest folder unavailable for a while, as when its root isn't mounted.
    let (folder, away) = (env.dir("in"), env.tmp.path().join("in-away"));
    std::fs::rename(&folder, &away).unwrap();

    let failed = run(&env, job.id);

    assert_eq!(failed.state, JobState::Failed, "{failed:?}");
    assert!(failed.queue_again, "{failed:?}");
    let why = failed.error.as_deref().unwrap();
    assert!(why.contains("queue it again"), "{why}");
    let unfinished = env.store.ingest_plan(plan.id).unwrap();
    assert_eq!(unfinished.finished_at, None);
    assert_eq!(unfinished.job.as_ref().map(|j| j.id), Some(job.id));

    std::fs::rename(&away, &folder).unwrap();
    let (was, again) = env.store.queue_again(job.id, "Operator", WORKERS).unwrap();
    assert!(!was.queue_again);
    let ended = run(&env, again.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
    assert_eq!(env.state("mystery.a26"), ItemState::Moved);
}

#[test]
fn a_job_that_could_not_finish_a_move_is_queued_again_by_the_next_start_too() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    let (folder, away) = (env.dir("in"), env.tmp.path().join("in-away"));
    std::fs::rename(&folder, &away).unwrap();
    run(&env, job.id);
    std::fs::rename(&away, &folder).unwrap();

    let jobs = start(&env, true);

    let [again] = jobs.as_slice() else {
        panic!("{jobs:#?}")
    };
    assert_eq!(
        (again.state, again.requeued_from),
        (JobState::Queued, Some(job.id))
    );
    assert!(
        !env.store.job(job.id).unwrap().queue_again,
        "queued again already"
    );
    run(&env, again.id);
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
}

#[test]
fn a_move_that_fails_for_good_is_the_plans_outcome_and_offers_nothing_to_queue_again() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off_pending(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    // Replaced before the job reached it: no longer the file the plan was made for.
    std::fs::remove_file(env.dir("in").join("mystery.a26")).unwrap();
    env.put("mystery.a26", b"someone else's");

    let ended = run(&env, job.id);

    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(!ended.queue_again);
    let plan = env.store.ingest_plan(plan.id).unwrap();
    assert!(plan.finished_at.is_some());
    assert!(
        !plan.outcomes[0].moved && plan.outcomes[0].error.is_some(),
        "{plan:#?}"
    );
}

#[test]
fn a_job_that_fails_by_any_path_is_yours_to_queue_again_exactly_while_its_plan_has_a_move_unfinished()
 {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);

    // As the service records a job whose run returned an error, before its move ended.
    let failed = env
        .store
        .fail_job(job.id, "the folder could not be synced")
        .unwrap();

    assert_eq!(failed.state, JobState::Failed);
    assert!(failed.queue_again, "{failed:?}");
    let (_, again) = env.store.queue_again(job.id, "Operator", WORKERS).unwrap();
    let ended = run(&env, again.id);
    assert_eq!(ended.state, JobState::Succeeded, "{ended:?}");
    assert!(
        env.store
            .ingest_plan(plan.id)
            .unwrap()
            .finished_at
            .is_some()
    );
}

#[test]
fn a_job_that_fails_once_its_plan_has_finished_offers_nothing_to_queue_again() {
    let env = Env::new();
    assessed(&env, &["mystery.a26"]);
    let plan = cut_off(&env, "mystery.a26");
    let [job] = start(&env, true).try_into().unwrap();
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, job.id);
    // Its move ended before the job did, as when the job fails after driving it.
    let db =
        rusqlite::Connection::open(env.store.dir().join(stage_select_store::DATABASE)).unwrap();
    db.execute(
        "UPDATE ingest_moves SET state = 'failed', error = 'gone' WHERE plan_id = ?1",
        [plan.id],
    )
    .unwrap();

    let failed = env
        .store
        .fail_job(job.id, "the folder could not be synced")
        .unwrap();

    assert_eq!(failed.state, JobState::Failed);
    assert!(!failed.queue_again, "{failed:?}");
    let refused = env
        .store
        .queue_again(job.id, "Operator", WORKERS)
        .unwrap_err();
    assert!(
        matches!(refused, stage_select_store::Error::Conflict(_)),
        "{refused:?}"
    );
}
