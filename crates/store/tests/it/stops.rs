//! How the Service last stopped, and what a start does with the Jobs the stop cut off (#503).

use std::path::PathBuf;

use stage_select_api::roots::RootSpec;
use stage_select_api::{AuditEvidence, JobKind};
use stage_select_store::{Error, JobState, LastStop, Store, Workers};

use crate::common::{rom, write_dat};

const SET: &str = "Test - System";
const WORKERS: Workers = Workers {
    readers: 1,
    hashers: 1,
};
const MIB: u64 = 1024 * 1024;

struct Env {
    tmp: tempfile::TempDir,
    store: Store,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("roots/sets");
        std::fs::create_dir_all(root.join(SET)).unwrap();
        std::fs::write(root.join(SET).join("Pong (USA).a26"), b"pong").unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        crate::register(&store, &[RootSpec::new("sets", root)]);
        let dat = write_dat(
            tmp.path(),
            &[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])],
        );
        store.import_dat(&dat, None).unwrap();
        store
            .add_source_set("sets", SET, &format!("No-Intro/{SET}"))
            .unwrap();
        Env { tmp, store }
    }

    fn audit(&self) -> i64 {
        self.store
            .enqueue_audit(SET, None, "Operator", WORKERS, AuditEvidence::Full)
            .unwrap()
            .id
    }

    /// Queues an Audit and claims it, as the Service's runner does.
    fn running_audit(&self) -> i64 {
        let job = self.audit();
        assert_eq!(self.store.claim_job().unwrap().unwrap().id, job);
        job
    }

    fn database(&self) -> PathBuf {
        self.store.dir().join(stage_select_store::DATABASE)
    }

    /// The Service stops, as a kill stops it, or having recorded a clean stop, and its store is opened again.
    fn stopped(self, cleanly: bool) -> Env {
        let Env { tmp, store } = self;
        if cleanly {
            store.record_clean_stop().unwrap();
        }
        let dir = store.dir().to_path_buf();
        drop(store);
        let store = Store::open(&dir).unwrap();
        Env { tmp, store }
    }

    /// The Service starts: the Jobs it recovered, as `(job, state, requeued)`.
    fn start(&self) -> Vec<(i64, JobState, Option<i64>)> {
        let recovered = self.store.recover_jobs(WORKERS).unwrap();
        self.store.record_start().unwrap();
        recovered
            .into_iter()
            .map(|i| (i.job.id, i.job.state, i.requeued.map(|j| j.id)))
            .collect()
    }

    fn error(&self, job: i64) -> String {
        self.store.job(job).unwrap().error.unwrap()
    }

    fn held(&self) -> bool {
        self.store.jobs_held_since().unwrap().is_some()
    }
}

#[test]
fn a_job_cut_off_by_a_clean_stop_is_queued_again() {
    let env = Env::new();
    env.start();
    let job = env.running_audit();

    let env = env.stopped(true);
    assert_eq!(env.store.last_stop().unwrap(), LastStop::Clean);
    let recovered = env.start();

    let again = recovered[0].2.expect("queued again");
    assert_eq!(recovered, [(job, JobState::Interrupted, Some(again))]);
    assert!(!env.held());
    assert!(!env.store.job(job).unwrap().queue_again);
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, again);
}

#[test]
fn a_clean_stop_counts_for_one_start_only() {
    let env = Env::new();
    env.start();
    let env = env.stopped(true);
    env.start();
    let job = env.running_audit();

    let env = env.stopped(false);
    assert_eq!(env.store.last_stop().unwrap(), LastStop::Unexpected);
    assert_eq!(env.start(), [(job, JobState::Interrupted, None)]);
}

#[test]
fn a_start_that_fails_before_it_serves_leaves_the_clean_stop_recorded() {
    let env = Env::new();
    env.start();
    env.running_audit();
    let env = env.stopped(true);
    // It recovers Jobs, then can't bind its address: no Job ran, so no Job can have stopped it.
    env.store.recover_jobs(WORKERS).unwrap();

    let env = env.stopped(false);
    assert_eq!(env.store.last_stop().unwrap(), LastStop::Clean);
    env.start();
    assert!(!env.held());
    assert!(env.store.claim_job().unwrap().is_some());
}

#[test]
fn the_first_start_to_record_stops_queues_again_as_after_a_clean_stop() {
    let env = Env::new();
    let job = env.running_audit();

    let env = env.stopped(false);
    assert_eq!(env.store.last_stop().unwrap(), LastStop::Unrecorded);
    let recovered = env.start();

    assert_eq!(recovered[0].0, job);
    assert!(recovered[0].2.is_some());
    assert!(!env.held());
}

#[test]
fn a_job_cut_off_by_an_unexpected_stop_is_not_queued_again_until_you_ask() {
    let env = Env::new();
    env.start();
    let job = env.running_audit();

    let env = env.stopped(false);
    assert_eq!(env.start(), [(job, JobState::Interrupted, None)]);
    assert_eq!(
        env.error(job),
        "the service stopped unexpectedly while the job was running. Queue it again to run it"
    );
    assert!(env.store.claim_job().unwrap().is_none());

    let (interrupted, again) = env.store.queue_again(job, "Someone", WORKERS).unwrap();
    assert!(!interrupted.queue_again);
    assert_eq!(
        interrupted.error.as_deref(),
        Some("the service stopped unexpectedly while the job was running. It was queued again")
    );
    assert!(interrupted.version > 3, "{interrupted:?}");
    assert_eq!(
        (again.kind, again.state, again.requeued_from, again.attempt),
        (JobKind::Audit, JobState::Queued, Some(job), 1)
    );
    assert_eq!(
        (again.actor.as_str(), again.evidence),
        ("Someone", Some(AuditEvidence::Full))
    );
    assert_eq!(
        env.store.claim_job().unwrap().unwrap().id,
        again.id,
        "one action: it runs"
    );
    assert_eq!(
        env.store.run_audit_job(again.id, None).unwrap().state,
        JobState::Succeeded
    );

    assert!(matches!(
        env.store.queue_again(job, "Someone", WORKERS),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_job_you_queued_again_still_survives_a_clean_stop() {
    let env = Env::new();
    env.start();
    let job = env.running_audit();
    let env = env.stopped(false);
    env.start();
    let (_, again) = env.store.queue_again(job, "Operator", WORKERS).unwrap();
    env.store.claim_job().unwrap();

    let env = env.stopped(true);
    let recovered = env.start();
    assert_eq!(recovered[0].0, again.id);
    assert!(recovered[0].2.is_some(), "{recovered:?}");
}

#[test]
fn an_unexpected_stop_holds_every_job_across_clean_stops_until_you_let_jobs_run() {
    let env = Env::new();
    env.start();
    let running = env.running_audit();
    let queued = env.store.enqueue_calibration("Operator").unwrap().id;

    let env = env.stopped(false);
    env.start();
    assert!(env.held());
    assert!(env.store.claim_job().unwrap().is_none());

    let env = env.stopped(true);
    env.start();
    assert!(env.held(), "a clean restart is not your say");
    let env = env.stopped(false);
    env.start();
    assert!(env.store.claim_job().unwrap().is_none());

    env.store.let_jobs_run().unwrap();
    assert!(!env.held());
    assert_eq!(env.store.claim_job().unwrap().unwrap().id, queued);
    assert_eq!(
        env.store.job(running).unwrap().state,
        JobState::Interrupted,
        "letting jobs run queues none again"
    );
}

#[test]
fn an_unexpected_stop_with_no_job_at_work_holds_none() {
    let env = Env::new();
    env.start();
    let env = env.stopped(false);
    assert!(env.start().is_empty());
    assert!(!env.held());
}

#[test]
fn a_second_attempt_cut_off_by_an_unexpected_stop_ends_interrupted_like_the_first() {
    let env = Env::new();
    env.start();
    env.running_audit();
    let env = env.stopped(true);
    let second = env.start()[0].2.unwrap();
    env.store.claim_job().unwrap();

    let env = env.stopped(false);
    assert_eq!(env.start(), [(second, JobState::Interrupted, None)]);
    assert!(env.store.job(second).unwrap().queue_again);
}

#[test]
fn a_job_to_queue_again_is_listed_however_old_until_you_queue_it_again() {
    let env = Env::new();
    env.start();
    let job = env.running_audit();
    let env = env.stopped(false);
    env.start();
    env.store.let_jobs_run().unwrap();
    let later = env.running_audit();
    env.store.run_audit_job(later, None).unwrap();

    let ids = |jobs: Vec<stage_select_api::Job>| jobs.iter().map(|j| j.id).collect::<Vec<_>>();
    assert_eq!(ids(env.store.jobs(1).unwrap()), [later, job]);
    assert_eq!(ids(env.store.job_snapshot(1).unwrap()), [later, job]);

    let (_, again) = env.store.queue_again(job, "Operator", WORKERS).unwrap();
    assert_eq!(ids(env.store.jobs(1).unwrap()), [again.id]);
    assert_eq!(ids(env.store.job_snapshot(1).unwrap()), [again.id, later]);
}

#[test]
fn a_job_that_waits_already_is_the_one_queueing_it_again_returns() {
    let env = Env::new();
    env.start();
    let walk = {
        let job = env.running_audit();
        env.store.run_audit_job(job, None).unwrap();
        let walk = env.store.enqueue_stat_walk(SET, "schedule").unwrap().id;
        env.store.claim_job().unwrap();
        walk
    };
    let env = env.stopped(false);
    env.start();
    let scheduled = env.store.enqueue_stat_walk(SET, "schedule").unwrap().id;

    let (_, again) = env.store.queue_again(walk, "Operator", WORKERS).unwrap();
    assert_eq!(again.id, scheduled);
    assert!(!env.held());
}

#[test]
fn the_message_says_the_memory_the_service_held_only_as_far_as_it_was_recorded() {
    for (memory, says) in [
        (
            "'cgroup', 943718400, 1072693248, 'bytes', 1073741824",
            ", after holding up to 900 MiB of memory against a limit of 1.0 GiB",
        ),
        (
            "'cgroup', 943718400, 1072693248, 'max', NULL",
            ", after holding up to 900 MiB of memory with no limit set",
        ),
        (
            "'cgroup', 943718400, 1072693248, 'unread', NULL",
            ", after holding up to 900 MiB of memory against a limit it couldn't read",
        ),
        (
            "'process', 943718400, 1072693248, NULL, NULL",
            ", after holding up to 900 MiB of memory",
        ),
    ] {
        let env = Env::new();
        env.start();
        let job = env.running_audit();
        rusqlite::Connection::open(env.database())
            .unwrap()
            .execute_batch(&format!(
                "UPDATE jobs SET (memory_source, memory_anon_peak, memory_total_peak, memory_limit_state,
                                  memory_limit) = ({memory})"
            ))
            .unwrap();

        let env = env.stopped(false);
        env.start();
        assert_eq!(
            env.error(job),
            format!(
                "the service stopped unexpectedly while the job was running{says}. Queue it again to run it"
            )
        );
        assert_eq!(
            env.store.job(job).unwrap().memory.unwrap().anon_peak_bytes,
            900 * MIB
        );
    }
}
