//! How the Service last stopped, and the hold on Jobs an unexpected stop leaves (#503). A Job that took the Service
//! down, as at its memory limit, would take it down again if it ran by itself: after an unexpected stop no Job runs
//! until the Operator says so, whether one cut off, one that waited, or one the schedule queues meanwhile.

use rusqlite::{Connection, OptionalExtension, params};

use super::jobs::job_by_id;
use super::{Error, Result, Store, now};
use stage_select_api::{Job, JobKind, JobMemory, MemoryLimit, Workers};

/// How the Service last stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastStop {
    /// No start has recorded it: a new store, or one whose Service last ran an earlier release. Its Jobs are
    /// recovered as after a clean stop.
    Unrecorded,
    /// It was asked to stop.
    Clean,
    /// It was killed, or it crashed.
    Unexpected,
}

pub(crate) fn last_stop(c: &Connection) -> Result<LastStop> {
    let stop: String = c.query_row("SELECT last_stop FROM service", [], |r| r.get(0))?;
    Ok(match stop.as_str() {
        "clean" => LastStop::Clean,
        "unrecorded" => LastStop::Unrecorded,
        _ => LastStop::Unexpected,
    })
}

/// Why a Job an unexpected stop cut off was Interrupted: `why`, what a clean stop would say, and the most memory the
/// Service held while it ran, where that was recorded. It names no cause: the store can't know one.
pub(crate) fn unexpected(why: &str, memory: Option<&JobMemory>) -> String {
    let held = memory.map_or(String::new(), |m| {
        let limit = match m.limit {
            Some(MemoryLimit::Bytes(n)) => format!(" against a limit of {}", size(n)),
            Some(MemoryLimit::Max) => " with no limit set".to_owned(),
            Some(MemoryLimit::Unread) => " against a limit it couldn't read".to_owned(),
            None => String::new(),
        };
        format!(
            ", after holding up to {} of memory{limit}",
            size(m.anon_peak_bytes)
        )
    });
    why.replacen(
        "the service stopped while",
        "the service stopped unexpectedly while",
        1,
    )
    .replacen("was running", &format!("was running{held}"), 1)
}

/// A size of memory, in whole MiB below a GiB and tenths of a GiB from there.
fn size(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    if bytes < GIB {
        format!("{} MiB", bytes >> 20)
    } else {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    }
}

impl Store {
    /// How the Service last stopped, as the store records it until [`Store::record_start`].
    pub fn last_stop(&self) -> Result<LastStop> {
        self.read(last_stop)
    }

    /// Records that the Service has started and is about to run Jobs. From now until [`Store::record_clean_stop`], a
    /// stop is unexpected: a recorded clean stop counts for one start only.
    pub fn record_start(&self) -> Result<()> {
        self.set_last_stop("unexpected")
    }

    /// Records that the Service was asked to stop.
    pub fn record_clean_stop(&self) -> Result<()> {
        self.set_last_stop("clean")
    }

    fn set_last_stop(&self, stop: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE service SET last_stop = ?1", [stop])?;
            Ok(())
        })
    }

    /// Since when no Job starts, if an unexpected stop left Jobs held.
    pub fn jobs_held_since(&self) -> Result<Option<String>> {
        self.read(|c| Ok(c.query_row("SELECT jobs_held_at FROM service", [], |r| r.get(0))?))
    }

    /// Holds every Job, as the Service starts after an unexpected stop, if any was Queued or Running then.
    pub(crate) fn hold_jobs(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE service SET jobs_held_at = ?1
                 WHERE jobs_held_at IS NULL AND EXISTS (SELECT 1 FROM jobs WHERE state IN ('queued', 'running'))",
                [now()],
            )?;
            Ok(())
        })
    }

    /// Lets Jobs start again after an unexpected stop. Queues none.
    pub fn let_jobs_run(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute("UPDATE service SET jobs_held_at = NULL", [])?;
            Ok(())
        })
    }

    /// Queues Job `id`, which an unexpected stop cut off, or an Ingest Job that couldn't finish a move, again, as
    /// `actor` asks, and lets Jobs run: a Job doing the
    /// same that already waits or runs stands for it. Returns Job `id` as it now is and the one that runs in its
    /// place. Refused when it isn't to be queued again, or what queues its like now refuses.
    pub fn queue_again(&self, id: i64, actor: &str, workers: Workers) -> Result<(Job, Job)> {
        // Claimed only once what it resumes from is recorded.
        let _lifecycle = self.lifecycle_lock();
        let job = self.job(id)?;
        if !job.queue_again {
            return Err(Error::Conflict(format!(
                "job {id} isn't one to queue again: an unexpected stop of the service didn't cut it off, it isn't an \
                 ingest plan's job that couldn't finish a move, or it was queued again already"
            )));
        }
        let again = match self.queued_alike(id)? {
            // Another Additions Job of the set may hold other additions: `job`'s join it or a fresh one below.
            Some(alike) if job.kind != JobKind::Additions => alike,
            _ => self.queue_like(&job, actor, workers)?,
        };
        // Its message ends with what to do about it, which is done.
        let error = job.error.as_deref().map(|error| {
            let happened = error
                .rsplit_once(". ")
                .map_or(error, |(happened, _)| happened);
            format!("{happened}. It was queued again")
        });
        self.write(|tx| {
            tx.execute(
                "UPDATE jobs SET queue_again = 0, error = ?2, version = version + 1 WHERE id = ?1",
                params![id, error],
            )?;
            tx.execute("UPDATE service SET jobs_held_at = NULL", [])?;
            Ok((job_by_id(tx, id)?, job_by_id(tx, again)?))
        })
    }

    /// The Job Queued or Running that does what Job `id` did, if any.
    fn queued_alike(&self, id: i64) -> Result<Option<i64>> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT o.id FROM jobs o JOIN jobs j ON j.id = ?1
                 WHERE o.state IN ('queued', 'running') AND o.kind = j.kind
                   AND o.source_set_id IS j.source_set_id AND o.profile_version_id IS j.profile_version_id
                   AND o.library_folder_id IS j.library_folder_id AND o.ingest_folder_id IS j.ingest_folder_id
                   AND o.additions_set_id IS j.additions_set_id AND o.repair_plan_id IS j.repair_plan_id
                   AND o.ingest_plan_id IS j.ingest_plan_id
                   AND (o.kind NOT IN ('audit', 'selection')
                        OR (o.dat_revision_id IS j.dat_revision_id AND o.evidence IS j.evidence))
                 ORDER BY o.id LIMIT 1",
                [id],
                |r| r.get(0),
            )
            .optional()?)
        })
    }

    /// Queues a fresh Job doing what `job` did, linked to it, and returns its id.
    fn queue_like(&self, job: &Job, actor: &str, workers: Workers) -> Result<i64> {
        let missing =
            || Error::Conflict(format!("job {} no longer names what it works on", job.id));
        let set = job.source_set.as_str();
        let revision = Some(job.dat_revision.as_str());
        let queued = match job.kind {
            JobKind::Audit => {
                let evidence = job.evidence.unwrap_or_default();
                self.enqueue_audit(set, revision, actor, workers, evidence)?
            }
            JobKind::Selection => {
                let p = job.profile.as_ref().ok_or_else(missing)?;
                self.enqueue_selection(set, revision, &p.name, Some(p.version), actor, workers)?
            }
            JobKind::Check => self.enqueue_check(job.library_folder.ok_or_else(missing)?, actor)?,
            JobKind::IngestScan => {
                self.enqueue_ingest_scan(job.ingest_folder.as_deref().ok_or_else(missing)?, actor)?
            }
            JobKind::StatWalk => self.enqueue_stat_walk(set, actor)?,
            JobKind::Calibration => self.enqueue_calibration(actor)?,
            JobKind::Repair => {
                let plan = job.repair.ok_or_else(missing)?;
                return self.write(|tx| {
                    let finished: bool = tx.query_row(
                        "SELECT finished_at IS NOT NULL FROM repair_plans WHERE id = ?1",
                        [plan],
                        |r| r.get(0),
                    )?;
                    if finished {
                        return Err(Error::Conflict(format!("repair {plan} is finished")));
                    }
                    crate::repairs::queue_repair_job(tx, plan, Some(job.id))
                });
            }
            JobKind::Ingest => {
                let plan = job.ingest_plan.ok_or_else(missing)?;
                return self.write(|tx| {
                    let finished: bool = tx.query_row(
                        "SELECT finished_at IS NOT NULL FROM ingest_plans WHERE id = ?1",
                        [plan],
                        |r| r.get(0),
                    )?;
                    if finished {
                        return Err(Error::Conflict(format!("ingest plan {plan} is finished")));
                    }
                    crate::ingest::queue_ingest_job(tx, plan, Some(job.id))
                });
            }
            JobKind::Additions => {
                return self.write(|tx| {
                    crate::additions::queue_additions_jobs(tx)?;
                    let mine: Option<i64> = tx
                        .query_row(
                            "SELECT o.id FROM jobs o JOIN jobs j ON j.id = ?1
                             WHERE o.state = 'queued' AND o.additions_set_id = j.additions_set_id
                             ORDER BY o.id DESC LIMIT 1",
                            [job.id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let mine = mine.ok_or_else(|| {
                        Error::Conflict(format!("the additions of job {} are all settled", job.id))
                    })?;
                    link(tx, mine, job.id)?;
                    Ok(mine)
                });
            }
            JobKind::Build | JobKind::KeptFiles => return Err(missing()),
        };
        self.write(|tx| link(tx, queued.id, job.id))?;
        Ok(queued.id)
    }
}

/// Records that Job `again` was queued again for Job `from`, whose reads a full Audit resumes from.
fn link(c: &Connection, again: i64, from: i64) -> Result<()> {
    c.execute(
        "UPDATE jobs SET requeued_from = ?2 WHERE id = ?1",
        params![again, from],
    )?;
    Ok(())
}
