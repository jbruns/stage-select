//! Deleting and restoring kept files of several places from one request (#465). Each place keeps its own plan, its own
//! approval and its own locks: a Kept Files Job approves and carries out each place's plan in turn, and one place that
//! refuses, or fails, says why and doesn't stop the others. Cancelling the Job stops it between two files: each file
//! it deleted or restored stays so, the rest of that place's files are left kept, and the places it hadn't reached
//! are left as they were.

use std::cell::Cell;
use std::collections::BTreeSet;

use rusqlite::params;
use stage_select_api::build::{
    KeptDeletionOutcome, KeptRestoreOutcome, PlanKeptDeletion, PlanKeptRestore,
};
use stage_select_api::kept::{
    ApproveKept, KeptApproval, KeptApprovalPlace, KeptApprove, KeptFileOutcome, KeptOperation,
    KeptPick, KeptPlace, KeptPlaceState,
};
use stage_select_api::{Job, JobKind, JobState};
use stage_select_engine::Progress;

use crate::jobs::{finish_running, job_by_id};
use crate::repairs::deletion::Owner;
use crate::repairs::restore::Place;
use crate::{Error, Result, Store, now};

/// A file a Kept Files Job hadn't reached when you cancelled it.
pub(crate) const CANCELLED_FILE: &str =
    "you cancelled the job before it got to this file, so it was left kept";
/// As [`CANCELLED_FILE`], for an outcome that goes on to say it was left as it is.
pub(crate) const CANCELLED_BEFORE: &str = "you cancelled the job before it got to this file";
/// A place a Kept Files Job hadn't reached when you cancelled it.
const CANCELLED_PLACE: &str =
    "you cancelled the job before it got to this place; nothing of it was changed";
/// Why a Kept Files Job you cancelled ended.
const CANCELLED_JOB: &str = "you cancelled the job; each file it had deleted or restored stays so, and the rest are \
     still kept";
/// Why a Kept Files Job you cancelled before it started ended.
pub(crate) const CANCELLED_QUEUED: &str =
    "you cancelled the job before it started; nothing was changed";
/// Why a Kept Files Job in which no place's plan was approved failed.
const NONE_APPROVED: &str = "no place's plan was approved; each place says why";
/// Why a restart Interrupted a Kept Files Job, which is never queued again.
pub(crate) const INTERRUPTED: &str = "the service stopped while the job was running; the place it was carrying out is \
     finished as the service starts, and the places it hadn't reached were left as they were. Approve them again";

/// What a deletion or restore of kept files is told between two of its files: `stopped`, before each file, says
/// whether to stop there, leaving it and the rest kept; each file it settles counts as one step once it is settled.
#[derive(Clone, Copy)]
pub(crate) struct Steps<'a> {
    stop: &'a dyn Fn() -> bool,
    done: &'a dyn Fn(),
}

fn never() -> bool {
    false
}

fn always() -> bool {
    true
}

fn nothing() {}

impl Steps<'static> {
    /// Never stops, and counts nothing: a deletion or restore approved on its own.
    pub(crate) const NONE: Steps<'static> = Steps {
        stop: &never,
        done: &nothing,
    };

    /// Stops before each file not yet touched: recovering what a Job you cancelled had approved.
    pub(crate) const STOP: Steps<'static> = Steps {
        stop: &always,
        done: &nothing,
    };

    /// What recovery is told of a plan: to stop where the Job that approved it was cancelled, else nothing.
    pub(crate) fn recovering(cancelled: bool) -> Steps<'static> {
        if cancelled { Steps::STOP } else { Steps::NONE }
    }
}

/// Whether the Kept Files Job that approved `operation` plan `plan` of a `place` was cancelled. A plan approved on its
/// own, with no Job, never was.
pub(crate) fn cancelled_by_job(
    c: &rusqlite::Connection,
    operation: KeptOperation,
    place: KeptPlace,
    plan: i64,
) -> Result<bool> {
    Ok(c.query_row(
        "SELECT EXISTS (SELECT 1 FROM kept_files_job_places p JOIN jobs j ON j.id = p.job_id
                        WHERE p.operation = ?1 AND p.place = ?2 AND p.plan_id = ?3
                          AND p.state IN ('approving', 'approved') AND j.cancel_requested_at IS NOT NULL)",
        params![operation.as_str(), place.as_str(), plan],
        |r| r.get(0),
    )?)
}

/// The kind of place whose kept files `owner` deletes.
pub(crate) fn place_of(owner: Owner) -> KeptPlace {
    match owner {
        Owner::Source => KeptPlace::SourceSet,
        Owner::Ingest => KeptPlace::IngestFolder,
        Owner::Additions => KeptPlace::AdditionsSet,
    }
}

impl<'a> Steps<'a> {
    pub(crate) fn stopped(&self) -> bool {
        (self.stop)()
    }

    /// One file, counted once the guard drops, however it was settled.
    pub(crate) fn step(&self) -> Step<'a> {
        Step(self.done)
    }
}

/// Counts one file settled as it drops.
pub(crate) struct Step<'a>(&'a dyn Fn());

impl Drop for Step<'_> {
    fn drop(&mut self) {
        (self.0)()
    }
}

/// Which deletion the kept files of `place` are deleted with.
fn owner(place: KeptPlace) -> Option<Owner> {
    match place {
        KeptPlace::SourceSet => Some(Owner::Source),
        KeptPlace::IngestFolder => Some(Owner::Ingest),
        KeptPlace::AdditionsSet => Some(Owner::Additions),
        KeptPlace::LibraryFolder => None,
    }
}

/// Which restore the kept files of `place` are restored with, if they can be.
fn restore_place(place: KeptPlace) -> Result<Place> {
    match place {
        KeptPlace::SourceSet => Ok(Place::Source),
        KeptPlace::IngestFolder => Ok(Place::Ingest),
        KeptPlace::LibraryFolder | KeptPlace::AdditionsSet => Err(Error::Refused(format!(
            "{}'s kept files can't be restored; only a source set's and an ingest folder's can",
            a_what(place)
        ))),
    }
}

/// The kind of place, with its article: "a library folder".
fn a_what(place: KeptPlace) -> &'static str {
    match place {
        KeptPlace::LibraryFolder => "a library folder",
        KeptPlace::SourceSet => "a source set",
        KeptPlace::IngestFolder => "an ingest folder",
        KeptPlace::AdditionsSet => "an additions set",
    }
}

/// One place's plan, as a Kept Files Job holds it.
struct JobPlace {
    position: i64,
    approve: KeptApprove,
    state: String,
    refusal: Option<String>,
    error: Option<String>,
}

/// A column holding what no Kept Files Job writes.
fn unknown(column: usize, value: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        column,
        rusqlite::types::Type::Text,
        format!("unknown {value} in a kept files job's place").into(),
    )
}

fn job_places(c: &rusqlite::Connection, job: i64) -> Result<Vec<JobPlace>> {
    let mut stmt = c.prepare(
        "SELECT position, operation, place, place_id, plan_id, digest, state, refusal, error
         FROM kept_files_job_places WHERE job_id = ?1 ORDER BY position",
    )?;
    let rows = stmt.query_map([job], |r| {
        let operation: String = r.get(1)?;
        let place: String = r.get(2)?;
        Ok(JobPlace {
            position: r.get(0)?,
            approve: KeptApprove {
                operation: KeptOperation::parse(&operation)
                    .ok_or_else(|| unknown(1, &operation))?,
                place: KeptPlace::parse(&place).ok_or_else(|| unknown(2, &place))?,
                id: r.get(3)?,
                plan: r.get(4)?,
                digest: r.get(5)?,
            },
            state: r.get(6)?,
            refusal: r.get(7)?,
            error: r.get(8)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn deletion_outcome(o: KeptDeletionOutcome) -> KeptFileOutcome {
    KeptFileOutcome {
        id: o.id,
        kept_name: o.kept_name,
        generation: o.generation,
        done: o.deleted,
        detail: o.detail,
    }
}

fn restore_outcome(o: KeptRestoreOutcome) -> KeptFileOutcome {
    KeptFileOutcome {
        id: o.id,
        kept_name: o.kept_name,
        generation: o.generation,
        done: o.restored,
        detail: o.detail,
    }
}

/// A place's plan as it stands: whether it is approved, when it finished, what each file came to, and why it was left
/// unfinished.
struct PlanStands {
    files: usize,
    approved: bool,
    finished: bool,
    outcomes: Vec<KeptFileOutcome>,
    recovery_error: Option<String>,
}

impl Store {
    /// Plans deleting or restoring the kept files `pick` picks of one place, as that place's own plans are made, and
    /// returns the plan's id under them. Nothing changes until you approve it.
    pub fn plan_kept_pick(&self, pick: &KeptPick) -> Result<i64> {
        let deletion = PlanKeptDeletion {
            ids: pick.ids.clone(),
            all: pick.all,
        };
        match (pick.operation, pick.place) {
            (KeptOperation::Delete, KeptPlace::LibraryFolder) => {
                Ok(self.plan_kept_deletion(pick.id, &deletion)?.id)
            }
            (KeptOperation::Delete, KeptPlace::SourceSet) => {
                Ok(self.plan_source_kept_deletion_by_id(pick.id, &deletion)?.id)
            }
            (KeptOperation::Delete, KeptPlace::AdditionsSet) => Ok(self
                .plan_additions_kept_deletion_by_id(pick.id, &deletion)?
                .id),
            (KeptOperation::Delete, KeptPlace::IngestFolder) => {
                let root = self.registered_name_of(Owner::Ingest, pick.id)?;
                Ok(self.plan_ingest_kept_deletion(&root, &deletion)?.id)
            }
            (KeptOperation::Restore, place) => {
                let place = restore_place(place)?;
                if pick.all {
                    return Err(Error::Refused(
                        "pick each kept file to restore: a restore can't take them all".into(),
                    ));
                }
                let restore = PlanKeptRestore {
                    ids: pick.ids.clone(),
                };
                let name = self.registered_name_of(place.owner(), pick.id)?;
                Ok(match place {
                    Place::Source => self.plan_source_kept_restore(&name, &restore)?.id,
                    Place::Ingest => self.plan_ingest_kept_restore(&name, &restore)?.id,
                })
            }
        }
    }

    /// The name `owner`'s set `id` is registered under; not found once it is unregistered.
    fn registered_name_of(&self, owner: Owner, id: i64) -> Result<String> {
        self.read(|c| owner.registered_name(c, id))?
            .ok_or_else(|| Error::NotFound(format!("no {} {id}", owner.what())))
    }

    /// Queues a Kept Files Job, started by `actor`, approving and carrying out each place's plan `request` names, in
    /// order. Refused for no plan, a plan named twice, and a restore of a place whose kept files can't be restored;
    /// each place's own refusals come once the Job reaches it.
    pub fn enqueue_kept_files_job(&self, request: &ApproveKept, actor: &str) -> Result<Job> {
        if request.plans.is_empty() {
            return Err(Error::Refused(
                "pick at least one place's plan to approve".into(),
            ));
        }
        let mut named = BTreeSet::new();
        for a in &request.plans {
            if a.operation == KeptOperation::Restore {
                restore_place(a.place)?;
            }
            if !named.insert((a.operation, a.place, a.plan)) {
                return Err(Error::Refused(format!(
                    "you named {} plan {} of {} more than once",
                    match a.operation {
                        KeptOperation::Delete => "deletion",
                        KeptOperation::Restore => "restore",
                    },
                    a.plan,
                    a_what(a.place)
                )));
            }
        }
        self.write(|tx| {
            tx.execute(
                "INSERT INTO jobs (state, kind, actor, readers, hashers, created_at)
                 VALUES ('queued', 'kept_files', ?1, 1, 1, ?2)",
                params![actor, now()],
            )?;
            let job = tx.last_insert_rowid();
            for (position, a) in request.plans.iter().enumerate() {
                tx.execute(
                    "INSERT INTO kept_files_job_places (job_id, position, operation, place, place_id, plan_id, digest)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        job,
                        position as i64,
                        a.operation.as_str(),
                        a.place.as_str(),
                        a.id,
                        a.plan,
                        a.digest
                    ],
                )?;
            }
            job_by_id(tx, job)
        })
    }

    /// Runs the Running Kept Files Job `id`: approves each place's plan in turn, with that place's own locks, and
    /// carries it out file by file, calling `progress` as each file of every place is settled. A place that refuses or
    /// fails is recorded with why, and the Job goes on to the next. Once you cancel it, it stops before the next file.
    /// It Succeeds once any place's plan was approved, and Fails when none was. Returns the Job as it ends.
    pub fn run_kept_files_job(
        &self,
        id: i64,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<Job> {
        let _metered = self.meter.job(id).on_this_thread();
        let job = self.job(id)?;
        if job.kind != JobKind::KeptFiles {
            return Err(Error::Refused(format!("job {id} is not a kept files job")));
        }
        if job.state != JobState::Running {
            return Err(Error::Refused(format!(
                "job {id} is {}, not running",
                job.state.as_str()
            )));
        }
        let places = self.read(|c| job_places(c, id))?;
        let files: Vec<usize> = places
            .iter()
            .map(|p| self.plan_stands(&p.approve).map_or(0, |s| s.files))
            .collect();
        let total: usize = files.iter().sum();
        let done = Cell::new(0usize);
        let report = || {
            if let Some(progress) = progress {
                progress(Progress {
                    files_done: done.get().min(total),
                    files_total: total,
                });
            }
        };
        let tick = || {
            done.set(done.get() + 1);
            report();
        };
        // Whether it stopped for your cancel: one that comes once every place is done stops nothing.
        let stopped = Cell::new(false);
        let cancelled = || {
            let asked = self.cancel_requested(id).unwrap_or(false);
            stopped.set(stopped.get() || asked);
            asked
        };
        report();
        let mut approved = false;
        for (place, files) in places.iter().zip(files) {
            let position = place.position;
            if cancelled() {
                // Never reached: it stays waiting, saying why, and nothing of it changes.
                self.set_job_place(id, position, "waiting", Some(CANCELLED_PLACE))?;
                continue;
            }
            self.set_job_place(id, position, "approving", None)?;
            if let Err(e) = self.approve_place(&place.approve, &job.actor) {
                // A place's refusal, or its failure, stays with it.
                self.set_job_place(id, position, "refused", Some(&e.to_string()))?;
                done.set(done.get() + files);
                report();
                continue;
            }
            self.set_job_place(id, position, "approved", None)?;
            approved = true;
            let steps = Steps {
                stop: &cancelled,
                done: &tick,
            };
            let left = match self.carry_out_place(&place.approve, steps) {
                Ok(ended) => ended.err(),
                Err(e) => Some(e.to_string()),
            };
            if let Some(why) = left {
                self.write(|tx| {
                    tx.execute(
                        "UPDATE kept_files_job_places SET error = ?3 WHERE job_id = ?1 AND position = ?2",
                        params![id, position, why],
                    )?;
                    Ok(())
                })?;
            }
        }
        let (state, error) = if stopped.get() {
            (JobState::Interrupted, Some(CANCELLED_JOB))
        } else if approved {
            (JobState::Succeeded, None)
        } else {
            (JobState::Failed, Some(NONE_APPROVED))
        };
        self.write(|tx| finish_running(tx, &self.meter, id, state, error))?;
        self.job(id)
    }

    fn set_job_place(
        &self,
        job: i64,
        position: i64,
        state: &str,
        refusal: Option<&str>,
    ) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE kept_files_job_places SET state = ?3, refusal = ?4 WHERE job_id = ?1 AND position = ?2",
                params![job, position, state, refusal],
            )?;
            Ok(())
        })
    }

    /// Records your approval of one place's plan, with that place's own checks and locks.
    fn approve_place(&self, a: &KeptApprove, actor: &str) -> Result<()> {
        match (a.operation, owner(a.place)) {
            (KeptOperation::Delete, None) => self
                .record_kept_deletion_approval(a.plan, a.id, &a.digest, actor)
                .map(drop),
            (KeptOperation::Delete, Some(owner)) => {
                self.record_kept_deletion_of(owner, a.plan, a.id, &a.digest, actor)
            }
            (KeptOperation::Restore, _) => {
                self.record_kept_restore_of(restore_place(a.place)?, a.plan, a.id, &a.digest, actor)
            }
        }
    }

    /// Carries out one place's plan, approved. `Err` says why it was left unfinished.
    fn carry_out_place(
        &self,
        a: &KeptApprove,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        match (a.operation, owner(a.place)) {
            (KeptOperation::Delete, None) => {
                let plan = self.kept_deletion(a.plan)?;
                let done = self.carry_out_deletion(a.plan, &plan.content, steps)?;
                Ok(match (done.finished_at, done.recovery_error) {
                    (None, Some(why)) => Err(why),
                    _ => Ok(()),
                })
            }
            (KeptOperation::Delete, Some(owner)) => {
                self.finish_kept_deletion_of(owner, a.plan, steps)
            }
            (KeptOperation::Restore, _) => {
                self.finish_kept_restore_of(restore_place(a.place)?, a.plan, steps)
            }
        }
    }

    /// One place's plan as it stands now.
    fn plan_stands(&self, a: &KeptApprove) -> Result<PlanStands> {
        Ok(match (a.operation, owner(a.place)) {
            (KeptOperation::Delete, None) => {
                let plan = self.kept_deletion(a.plan)?;
                PlanStands {
                    files: plan.content.files.len(),
                    approved: plan.approval.is_some(),
                    finished: plan.finished_at.is_some(),
                    outcomes: plan.outcomes.into_iter().map(deletion_outcome).collect(),
                    recovery_error: plan.recovery_error,
                }
            }
            (KeptOperation::Delete, Some(owner)) => {
                let plan = self.source_kept_deletion_of(owner, a.plan)?;
                PlanStands {
                    files: plan.content.files.len(),
                    approved: plan.approval.is_some(),
                    finished: plan.finished_at.is_some(),
                    outcomes: plan.outcomes.into_iter().map(deletion_outcome).collect(),
                    recovery_error: plan.recovery_error,
                }
            }
            (KeptOperation::Restore, _) => {
                let plan = self.kept_restore_of(restore_place(a.place)?, a.plan)?;
                PlanStands {
                    files: plan.content.files.len(),
                    approved: plan.approval.is_some(),
                    finished: plan.finished_at.is_some(),
                    outcomes: plan.outcomes.into_iter().map(restore_outcome).collect(),
                    recovery_error: plan.recovery_error,
                }
            }
        })
    }

    /// Kept Files Job `job`, and where each place's plan stands in it: refused with why, waiting, being carried out,
    /// or finished with an outcome per file.
    pub fn kept_approval(&self, job: i64) -> Result<KeptApproval> {
        let found = self.job(job)?;
        if found.kind != JobKind::KeptFiles {
            return Err(Error::NotFound(format!(
                "job {job} is not a kept files job"
            )));
        }
        let ended = found.state.is_final();
        let places = self.read(|c| job_places(c, job))?;
        let mut shown = Vec::new();
        for place in places {
            let a = &place.approve;
            let stands = self.plan_stands(a);
            let (state, why, outcomes) = match place.state.as_str() {
                "refused" => (KeptPlaceState::Refused, place.refusal, Vec::new()),
                "waiting" if ended => (KeptPlaceState::NotReached, place.refusal, Vec::new()),
                "waiting" => (KeptPlaceState::Waiting, None, Vec::new()),
                // Approving or approved: its own plan says how it went.
                _ => match stands {
                    Err(e) => (KeptPlaceState::Unfinished, Some(e.to_string()), Vec::new()),
                    Ok(s) if s.finished => (KeptPlaceState::Finished, None, s.outcomes),
                    Ok(s) if !s.approved && ended => (KeptPlaceState::NotReached, None, Vec::new()),
                    Ok(s) if !s.approved || (!ended && place.error.is_none()) => {
                        (KeptPlaceState::Running, None, s.outcomes)
                    }
                    Ok(s) => (
                        KeptPlaceState::Unfinished,
                        place.error.or(s.recovery_error),
                        s.outcomes,
                    ),
                },
            };
            shown.push(KeptApprovalPlace {
                operation: a.operation,
                place: a.place,
                id: a.id,
                plan: a.plan,
                state,
                why,
                outcomes,
            });
        }
        Ok(KeptApproval { job, places: shown })
    }
}
