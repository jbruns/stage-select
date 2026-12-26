//! Durable Jobs: Queued, Running, Succeeded, Failed or Interrupted, each state change one transaction (ADR 0003).

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::audits::{check_blob_present, choose_revision, delete_audits};
use super::service::{self, LastStop};
use super::sets::set_by_name;
use super::{Error, Result, Store, now};
use stage_select_api::ingest::IngestSettling;
use stage_select_api::{
    Job, JobKind, JobMemory, JobState, JobThroughput, MemoryLimit, MemorySource, ProfileVersionRef,
    Workers,
};
use stage_select_engine::meter::{JobPeaks, Meter};
use stage_select_engine::{AuditEvidence, Progress};

/// Why a restart Interrupted a Job.
const INTERRUPTED: &str = "the service stopped while the job was running";
/// Why a restart Interrupted a Build Job, which is never queued again: its plan may no longer hold.
const BUILD_INTERRUPTED: &str = "the service stopped while the build was running; the files it applied stay, \
     and a new plan builds the rest";
/// Why a restart Interrupted a Check Job, which is never queued again: nothing depends on it.
const CHECK_INTERRUPTED: &str = "the service stopped while the check was running; nothing in the folder was changed. Check it again";
/// Why a restart Interrupted an Ingest Scan Job, which is never queued again: the next scan finds the same.
const SCAN_INTERRUPTED: &str = "the service stopped while the scan was running; nothing in the folder was changed. Scan it again";
/// Why a restart Failed a Job that was already queued again once.
const INTERRUPTED_AGAIN: &str =
    "the service stopped while the job was running, after it had already been queued again once";

/// What starting the Service did to a Job it found Running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interruption {
    /// The Job as it now is: Interrupted, or Failed when it was already the Job queued again.
    pub job: Job,
    /// The fresh Job queued in its place, if any.
    pub requeued: Option<Job>,
}

/// A Job's row, with the ids the store needs to run it.
pub(super) struct JobRow {
    pub id: i64,
    pub source_set_id: i64,
    pub dat_revision_id: i64,
    pub workers: Workers,
    pub evidence: AuditEvidence,
    pub requeued_from: Option<i64>,
}

pub(super) const JOB_QUERY: &str =
    "SELECT j.id, j.state, coalesce(s.name, ''), coalesce(r.sha256, ''), j.actor, j.attempt, j.requeued_from,
            j.audit_id, j.error, j.readers, j.hashers, j.created_at, j.started_at, j.finished_at, j.version,
            j.kind, p.name, v.version, j.selection_id, j.library_folder_id, j.plan_id, i.root, j.evidence,
            j.repair_plan_id, j.cancel_requested_at, ad.provider || '/' || ad.name, rs.platform, rs.outcome,
            rs.task_id, rs.detail, rs.requested_at, rs.ended_at, rs.additions, j.bytes_read, j.bytes_written,
            j.duration_ms, b.id, j.settling_items, j.settles_at, j.memory_source, j.memory_anon_peak,
            j.memory_total_peak, j.memory_limit_state, j.memory_limit, j.queue_again,
            j.most_readers, j.most_hashers, j.ingest_plan_id
     FROM jobs j
     LEFT JOIN source_sets s ON s.id = j.source_set_id
     LEFT JOIN dat_revisions r ON r.id = j.dat_revision_id
     LEFT JOIN ingest_folders i ON i.id = j.ingest_folder_id
     LEFT JOIN profile_versions v ON v.id = j.profile_version_id
     LEFT JOIN profiles p ON p.id = v.profile_id
     LEFT JOIN additions_sets a ON a.id = j.additions_set_id
     LEFT JOIN dats ad ON ad.id = a.dat_id
     LEFT JOIN romm_scans rs ON rs.job_id = j.id
     LEFT JOIN builds b ON b.job_id = j.id";

pub(super) fn job_from_row(row: &Row) -> rusqlite::Result<Job> {
    let state: String = row.get(1)?;
    let state = JobState::parse(&state).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            format!("unknown job state {state}").into(),
        )
    })?;
    let kind: String = row.get(15)?;
    let kind = JobKind::parse(&kind).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            15,
            rusqlite::types::Type::Text,
            format!("unknown job kind {kind}").into(),
        )
    })?;
    let profile = match row.get::<_, Option<String>>(16)? {
        Some(name) => Some(ProfileVersionRef {
            name,
            version: row.get(17)?,
        }),
        None => None,
    };
    Ok(Job {
        id: row.get(0)?,
        kind,
        profile,
        selection: row.get(18)?,
        library_folder: row.get(19)?,
        plan: row.get(20)?,
        build: row.get(36)?,
        ingest_folder: row.get(21)?,
        ingest_plan: row.get(47)?,
        settling: match (row.get::<_, Option<i64>>(37)?, row.get(38)?) {
            (Some(items), Some(settles_at)) => Some(IngestSettling {
                items: items as u64,
                settles_at,
            }),
            _ => None,
        },
        evidence: match row.get::<_, Option<String>>(22)? {
            Some(text) => Some(AuditEvidence::parse(&text).ok_or_else(|| {
                rusqlite::Error::FromSqlConversionFailure(
                    22,
                    rusqlite::types::Type::Text,
                    format!("unknown audit evidence {text}").into(),
                )
            })?),
            None => None,
        },
        repair: row.get(23)?,
        cancel_requested_at: row.get(24)?,
        additions_set: row.get(25)?,
        romm_scan: crate::romm::scan_from_row(row, 26)?,
        throughput: match (
            row.get::<_, Option<i64>>(33)?,
            row.get::<_, Option<i64>>(34)?,
            row.get::<_, Option<i64>>(35)?,
        ) {
            (Some(read), Some(written), Some(ms)) => Some(JobThroughput {
                bytes_read: read as u64,
                bytes_written: written as u64,
                duration_ms: ms as u64,
            }),
            _ => None,
        },
        memory: memory_from_row(row, 39)?,
        most_at_work: match (
            row.get::<_, Option<i64>>(45)?,
            row.get::<_, Option<i64>>(46)?,
        ) {
            (Some(readers), Some(hashers)) => Some(Workers {
                readers: readers as usize,
                hashers: hashers as usize,
            }),
            _ => None,
        },
        state,
        source_set: row.get(2)?,
        dat_revision: row.get(3)?,
        actor: row.get(4)?,
        attempt: row.get(5)?,
        requeued_from: row.get(6)?,
        queue_again: row.get(44)?,
        audit: row.get(7)?,
        error: row.get(8)?,
        workers: Workers {
            readers: row.get::<_, i64>(9)? as usize,
            hashers: row.get::<_, i64>(10)? as usize,
        },
        created_at: row.get(11)?,
        started_at: row.get(12)?,
        finished_at: row.get(13)?,
        version: row.get::<_, i64>(14)? as u64,
    })
}

/// A Job's memory peaks, read from the five columns from `at` that `JOB_QUERY` selects.
fn memory_from_row(row: &Row, at: usize) -> rusqlite::Result<Option<JobMemory>> {
    let Some(text) = row.get::<_, Option<String>>(at)? else {
        return Ok(None);
    };
    let source = MemorySource::parse(&text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            at,
            rusqlite::types::Type::Text,
            format!("unknown memory source {text}").into(),
        )
    })?;
    Ok(Some(JobMemory {
        source,
        anon_peak_bytes: row.get::<_, i64>(at + 1)? as u64,
        total_peak_bytes: row.get::<_, i64>(at + 2)? as u64,
        limit: match row.get::<_, Option<String>>(at + 3)?.as_deref() {
            None => None,
            Some("max") => Some(MemoryLimit::Max),
            Some("unread") => Some(MemoryLimit::Unread),
            Some("bytes") => Some(MemoryLimit::Bytes(row.get::<_, i64>(at + 4)? as u64)),
            Some(other) => {
                return Err(rusqlite::Error::FromSqlConversionFailure(
                    at + 3,
                    rusqlite::types::Type::Text,
                    format!("unknown memory limit {other}").into(),
                ));
            }
        },
    }))
}

/// Records `peaks` as those of Job `id`, while it is Running, leaving what is recorded where there is none.
fn record_peaks(c: &Connection, id: i64, peaks: &JobPeaks) -> Result<()> {
    if let Some(memory) = &peaks.memory {
        record_memory(c, id, memory)?;
    }
    if let Some(most) = peaks.workers {
        c.execute(
            "UPDATE jobs SET most_readers = ?2, most_hashers = ?3 WHERE id = ?1 AND state = 'running'",
            params![id, most.readers as i64, most.hashers as i64],
        )?;
    }
    Ok(())
}

/// Records `memory` as the memory peaks of Job `id`, while it is Running.
fn record_memory(c: &Connection, id: i64, memory: &JobMemory) -> Result<()> {
    let as_sql = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    c.execute(
        "UPDATE jobs SET memory_source = ?2, memory_anon_peak = ?3, memory_total_peak = ?4, memory_limit_state = ?5,
                         memory_limit = ?6
         WHERE id = ?1 AND state = 'running'",
        params![
            id,
            memory.source.as_str(),
            as_sql(memory.anon_peak_bytes),
            as_sql(memory.total_peak_bytes),
            memory.limit.map(|l| match l {
                MemoryLimit::Bytes(_) => "bytes",
                MemoryLimit::Max => "max",
                MemoryLimit::Unread => "unread",
            }),
            match memory.limit {
                Some(MemoryLimit::Bytes(n)) => Some(as_sql(n)),
                _ => None,
            },
        ],
    )?;
    Ok(())
}

pub(crate) fn job_by_id(c: &Connection, id: i64) -> Result<Job> {
    c.query_row(&format!("{JOB_QUERY} WHERE j.id = ?1"), [id], job_from_row)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("no job {id}")))
}

/// Moves the Running Job `id` to `to`, failing if it is not Running. What `meter` counted for it so far, the most
/// workers it had at work at once, and the most memory the Service held while it ran, with a last sample taken now,
/// are recorded in the same write, so that it keeps its average throughput and whoever sees it end sees that too;
/// nothing, if it isn't metered. A Failed Ingest Job may be queued again exactly while its plan has a move unfinished.
pub(crate) fn finish_running(
    tx: &Transaction,
    meter: &Meter,
    id: i64,
    to: JobState,
    error: Option<&str>,
) -> Result<()> {
    meter.sample_memory();
    if let Some(peaks) = meter.peaks_of(id) {
        record_peaks(tx, id, &peaks)?;
    }
    let metered = meter.so_far(id);
    let as_sql = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    let updated = tx.execute(
        "UPDATE jobs SET state = ?2, error = ?3, finished_at = ?4, bytes_read = ?5, bytes_written = ?6,
                         duration_ms = ?7, version = version + 1
         WHERE id = ?1 AND state = 'running'",
        params![
            id,
            to.as_str(),
            error,
            now(),
            metered.map(|m| as_sql(m.counted.read)),
            metered.map(|m| as_sql(m.counted.written)),
            metered.map(|m| as_sql(u64::try_from(m.duration.as_millis()).unwrap_or(u64::MAX))),
        ],
    )?;
    if updated != 1 {
        return Err(Error::Io(format!("job {id} is no longer running")));
    }
    // An Ingest Job that failed, by whatever path, is yours to queue again once you've fixed why exactly while its
    // plan still has a move unfinished: one that failed for good is an outcome of the plan, which then finishes.
    if to == JobState::Failed {
        tx.execute(
            "UPDATE jobs SET queue_again = EXISTS (
                 SELECT 1 FROM ingest_moves m WHERE m.plan_id = jobs.ingest_plan_id
                 AND m.state NOT IN ('done', 'failed')
                 AND NOT EXISTS (SELECT 1 FROM additions a WHERE a.move_id = m.id))
             WHERE id = ?1 AND kind = 'ingest'",
            [id],
        )?;
    }
    release_holds(tx, id)
}

/// Ends the Queued Job `id` as `to`, with `error`, and releases its holds, as a Running one's end does. Returns whether
/// it was still Queued: one that has started is left as it is.
pub(crate) fn end_queued(tx: &Transaction, id: i64, to: JobState, error: &str) -> Result<bool> {
    let updated = tx.execute(
        "UPDATE jobs SET state = ?2, error = ?3, finished_at = ?4, version = version + 1
         WHERE id = ?1 AND state = 'queued'",
        params![id, to.as_str(), error, now()],
    )?;
    if updated != 1 {
        return Ok(false);
    }
    release_holds(tx, id)?;
    crate::folder_deletion::finish_unstarted(
        tx,
        id,
        &format!("its build ended before it started: {error}"),
    )?;
    Ok(true)
}

/// What holds a Build Job's Selection and Audit from pruning, from its approval until it ends.
pub(super) fn build_hold(job: i64) -> String {
    format!("build-job:{job}")
}

/// Releases the holds of Job `id`, which has ended. A Build that succeeded has made its folder cite its inputs.
fn release_holds(tx: &Transaction, id: i64) -> Result<()> {
    let hold = build_hold(id);
    tx.execute(
        "DELETE FROM selection_citations WHERE cited_by = ?1",
        [&hold],
    )?;
    tx.execute("DELETE FROM audit_citations WHERE cited_by = ?1", [&hold])?;
    Ok(())
}

/// Marks the Running Job `id` Succeeded, having recorded `audit_id`.
pub(super) fn succeed(tx: &Transaction, meter: &Meter, id: i64, audit_id: i64) -> Result<()> {
    finish_running(tx, meter, id, JobState::Succeeded, None)?;
    tx.execute(
        "UPDATE jobs SET audit_id = ?2 WHERE id = ?1",
        params![id, audit_id],
    )?;
    Ok(())
}

/// Marks the Running Job `id` Failed with `error`, and discards its running Audit, which releases its DAT Revision.
pub(super) fn fail(tx: &Transaction, meter: &Meter, id: i64, error: &str) -> Result<()> {
    finish_running(tx, meter, id, JobState::Failed, Some(error))?;
    delete_audits(tx, "job_id = ?1 AND status = 'running'", [id])?;
    Ok(())
}

/// Refuses a Job of `kind` while the Source Set has one Queued or Running.
pub(crate) fn check_no_active(
    c: &Connection,
    set_id: i64,
    set_name: &str,
    kind: JobKind,
) -> Result<()> {
    let active: Option<i64> = c
        .query_row(
            "SELECT id FROM jobs WHERE source_set_id = ?1 AND kind = ?2 AND state IN ('queued', 'running')",
            params![set_id, kind.as_str()],
            |r| r.get(0),
        )
        .optional()?;
    match active {
        Some(job) => Err(Error::JobActive {
            source_set: set_name.to_owned(),
            job,
            kind,
        }),
        None => Ok(()),
    }
}

/// Why a restart Interrupted a Job of `kind`, when it is one no restart queues again; `None` for any other, and for a
/// Build, which has more to record.
fn never_requeued_why(kind: &str) -> Option<&'static str> {
    Some(match JobKind::parse(kind)? {
        JobKind::Check => CHECK_INTERRUPTED,
        JobKind::IngestScan => SCAN_INTERRUPTED,
        JobKind::StatWalk => crate::stale::WALK_INTERRUPTED,
        JobKind::Calibration => crate::calibration::INTERRUPTED,
        JobKind::KeptFiles => crate::kept_jobs::INTERRUPTED,
        _ => return None,
    })
}

impl Store {
    /// Queues an Audit of the Source Set `name`, started by `actor`, pinned now to the DAT Revision `revision` (a
    /// SHA-256 prefix) or by default the latest Audit's, else the newest revision of its DAT, getting
    /// checksums as `evidence` says. Refused, naming the Job, while the Source Set already has an Audit Job Queued or
    /// Running.
    pub fn enqueue_audit(
        &self,
        name: &str,
        revision: Option<&str>,
        actor: &str,
        workers: Workers,
        evidence: AuditEvidence,
    ) -> Result<Job> {
        if workers.readers == 0 || workers.hashers == 0 {
            return Err(Error::Refused(
                "a job needs at least one payload reader and one hash worker".into(),
            ));
        }
        self.write(|tx| {
            let set = set_by_name(tx, name)?;
            check_no_active(tx, set.id, &set.record.name, JobKind::Audit)?;
            crate::repairs::check_no_repair(tx, set.id, &set.record.name)?;
            crate::placements::check_no_holding_build(tx, set.id, &set.record.name)?;
            let (revision_id, chosen) = choose_revision(tx, &set, revision)?;
            check_blob_present(&chosen)?;
            tx.execute(
                "INSERT INTO jobs (state, source_set_id, dat_revision_id, actor, readers, hashers, created_at, evidence)
                 VALUES ('queued', ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    set.id,
                    revision_id,
                    actor,
                    workers.readers as i64,
                    workers.hashers as i64,
                    now(),
                    evidence.as_str()
                ],
            )?;
            job_by_id(tx, tx.last_insert_rowid())
        })
    }

    /// Moves the oldest Queued Job to Running and returns it, or returns `None` when none is Queued. A stat walk is
    /// low priority: it is claimed only when no other Job is Queued, and never while a Repair or Build of its Source
    /// Set is Queued or Running. A Calibration goes ahead of every other Queued Job and runs alone: it is claimed
    /// once no Job is Running, and no other Job is claimed while it is Queued or Running.
    /// None is claimed while an unexpected stop holds Jobs ([`Store::jobs_held_since`]).
    pub fn claim_job(&self) -> Result<Option<Job>> {
        // A Job claimed reads the Roots as they are once it is Running, when no change to a Root it works on is let
        // through: a change under way is published before it is claimed.
        let _lifecycle = self.lifecycle_lock();
        self.write(|tx| {
            let id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM jobs j WHERE state = 'queued'
                       AND NOT EXISTS (SELECT 1 FROM service WHERE jobs_held_at IS NOT NULL)
                       AND CASE WHEN kind = 'calibration'
                           THEN NOT EXISTS (SELECT 1 FROM jobs r WHERE r.state = 'running')
                           ELSE NOT EXISTS (SELECT 1 FROM jobs c WHERE c.kind = 'calibration'
                                            AND c.state IN ('queued', 'running'))
                       END
                       AND NOT (kind = 'stat_walk' AND EXISTS (
                           SELECT 1 FROM jobs o WHERE o.source_set_id = j.source_set_id
                           AND o.kind IN ('build', 'repair') AND o.state IN ('queued', 'running')))
                     ORDER BY kind = 'stat_walk', id LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(id) = id else { return Ok(None) };
            tx.execute(
                "UPDATE jobs SET state = 'running', started_at = ?2, version = version + 1 WHERE id = ?1",
                params![id, now()],
            )?;
            job_by_id(tx, id).map(Some)
        })
    }

    /// Runs the Running Job `id`'s Audit to completion, calling `progress` as files are read. The Audit and the
    /// Job's Succeeded state are recorded in one transaction; an Audit that fails is discarded and the Job Failed in
    /// one transaction. Returns the Job as it ends. An error means the Job's outcome could not be recorded, or that
    /// pruning or retention failed after the Job Succeeded.
    pub fn run_audit_job(
        &self,
        id: i64,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<Job> {
        // What it reads and writes is counted for it, even where it isn't handed its meter.
        let _metered = self.meter.job(id).on_this_thread();
        let row = self.read(|c| {
            c.query_row(
                "SELECT id, source_set_id, dat_revision_id, readers, hashers, state, kind, evidence, requeued_from
                 FROM jobs WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        JobRow {
                            id: r.get(0)?,
                            source_set_id: r.get(1)?,
                            dat_revision_id: r.get(2)?,
                            workers: Workers {
                                readers: r.get::<_, i64>(3)? as usize,
                                hashers: r.get::<_, i64>(4)? as usize,
                            },
                            evidence: r
                                .get::<_, Option<String>>(7)?
                                .as_deref()
                                .and_then(AuditEvidence::parse)
                                .unwrap_or(AuditEvidence::Full),
                            requeued_from: r.get(8)?,
                        },
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("no job {id}")))
        })?;
        let (row, state, kind) = row;
        if kind != JobKind::Audit.as_str() {
            return Err(Error::Refused(format!("job {id} is not an audit")));
        }
        if state != JobState::Running.as_str() {
            return Err(Error::Refused(format!("job {id} is {state}, not running")));
        }
        let outcome = self
            .begin_job_audit(&row)
            .and_then(|running| self.complete_audit(running, progress));
        if let Err(err) = &outcome {
            // A failure before the Audit's row existed leaves the Job Running; one after has Failed it already.
            let message = err.to_string();
            let _ = self.write(|tx| match fail(tx, &self.meter, id, &message) {
                Err(Error::Io(_)) => Ok(()),
                other => other,
            });
        }
        let job = self.job(id)?;
        match outcome {
            Ok(_) => Ok(job),
            Err(err) if job.state == JobState::Succeeded => Err(err),
            Err(_) if job.state.is_final() => Ok(job),
            Err(err) => Err(err),
        }
    }

    /// Marks the Running Job `id` Failed with `error` and discards its running Audit, if any, in one transaction.
    /// Does nothing to a Job that is not Running.
    pub fn fail_job(&self, id: i64, error: &str) -> Result<Job> {
        self.write(|tx| match fail(tx, &self.meter, id, error) {
            Err(Error::Io(_)) | Ok(()) => job_by_id(tx, id),
            Err(err) => Err(err),
        })
    }

    /// Run when the Service starts: every Job still Running was cut off by a stop. Its Audit was already discarded
    /// when the store opened. A first attempt becomes Interrupted and a fresh Job is queued for it with `workers`; a
    /// Job that was itself queued again becomes Failed. A Build Job becomes Interrupted and is not queued again, since
    /// its plan may no longer hold, or Failed with its error when it had failed and was recovering its folder;
    /// [`Store::recover_builds`] then cleans up its folder. A Check Job becomes Interrupted too, as do an Ingest Scan,
    /// a stat walk and a Calibration, which keeps what it finished. A Repair or Ingest Job becomes Interrupted and
    /// another is queued, whatever its attempt: what it carries out is recorded step by step, so it runs on from where
    /// it stopped. Each Job's change is one transaction.
    ///
    /// After an unexpected stop ([`Store::last_stop`]), none is queued again: each ends Interrupted, whatever its
    /// attempt, and every Job is held until the Operator queues one again or lets Jobs run.
    pub fn recover_jobs(&self, workers: Workers) -> Result<Vec<Interruption>> {
        // What an Audit killed while chdman extracted a placed CHD left in the store's scratch directory, in a store
        // an earlier release ran: an Audit now reads a CHD's tracks where it is (#516), so only such a store holds
        // any. No Job runs yet, so none of it is in use.
        for entry in std::fs::read_dir(self.dir().join(crate::TMP))
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with("audit-chd-")
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        // Held before any Job ends Interrupted: a start cut off here must hold them too.
        let unexpected = self.last_stop()? == LastStop::Unexpected;
        if unexpected {
            self.hold_jobs()?;
        }
        let running: Vec<(i64, u32, String, Option<String>)> = self.read(|c| {
            let mut stmt = c.prepare(
                "SELECT id, attempt, kind, error FROM jobs WHERE state = 'running' ORDER BY id",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })?;
        running
            .into_iter()
            .map(|(id, attempt, kind, error)| {
                self.write(|tx| {
                    if unexpected && error.is_none() {
                        return self.interrupt_unexpectedly(tx, id, &kind);
                    }
                    if kind == JobKind::Build.as_str() {
                        // One that had failed was stopped while it recovered its folder: it ends with its error.
                        match &error {
                            Some(error) => {
                                finish_running(tx, &self.meter, id, JobState::Failed, Some(error))?
                            }
                            None => finish_running(
                                tx,
                                &self.meter,
                                id,
                                JobState::Interrupted,
                                Some(BUILD_INTERRUPTED),
                            )?,
                        }
                        tx.execute(
                            "UPDATE builds SET state = 'interrupted', finished_at = ?2
                             WHERE job_id = ?1 AND state = 'running'",
                            params![id, now()],
                        )?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: None,
                        });
                    }
                    if let Some(why) = never_requeued_why(&kind) {
                        finish_running(tx, &self.meter, id, JobState::Interrupted, Some(why))?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: None,
                        });
                    }
                    if kind == JobKind::Repair.as_str() {
                        // Every step is a durable intent, so the repair always runs on from where it stopped.
                        finish_running(tx, &self.meter, id, JobState::Interrupted, Some(INTERRUPTED))?;
                        let plan: i64 = tx.query_row(
                            "SELECT repair_plan_id FROM jobs WHERE id = ?1",
                            [id],
                            |r| r.get(0),
                        )?;
                        let requeued = crate::repairs::queue_repair_job(tx, plan, Some(id))?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: Some(job_by_id(tx, requeued)?),
                        });
                    }
                    if kind == JobKind::Ingest.as_str() {
                        // Every move is a durable intent, so its plan's moves always run on from where they stopped.
                        finish_running(tx, &self.meter, id, JobState::Interrupted, Some(INTERRUPTED))?;
                        let plan: i64 = tx.query_row(
                            "SELECT ingest_plan_id FROM jobs WHERE id = ?1",
                            [id],
                            |r| r.get(0),
                        )?;
                        let requeued = crate::ingest::queue_ingest_job(tx, plan, Some(id))?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: Some(job_by_id(tx, requeued)?),
                        });
                    }
                    if kind == JobKind::Additions.as_str() {
                        // Every addition records its step before it is taken; another Job settles what this left.
                        finish_running(tx, &self.meter, id, JobState::Interrupted, Some(INTERRUPTED))?;
                        let requeued = crate::additions::queue_recovered_additions(tx)?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: match requeued.first() {
                                Some(job) => Some(job_by_id(tx, *job)?),
                                None => None,
                            },
                        });
                    }
                    if attempt > 1 {
                        finish_running(tx, &self.meter, id, JobState::Failed, Some(INTERRUPTED_AGAIN))?;
                        return Ok(Interruption {
                            job: job_by_id(tx, id)?,
                            requeued: None,
                        });
                    }
                    finish_running(tx, &self.meter, id, JobState::Interrupted, Some(INTERRUPTED))?;
                    tx.execute(
                        "INSERT INTO jobs (state, source_set_id, dat_revision_id, actor, attempt, requeued_from,
                                           readers, hashers, created_at, kind, profile_version_id, evidence)
                         SELECT 'queued', source_set_id, dat_revision_id, actor, attempt + 1, id, ?2, ?3, ?4,
                                kind, profile_version_id, evidence
                         FROM jobs WHERE id = ?1",
                        params![id, workers.readers as i64, workers.hashers as i64, now()],
                    )?;
                    let requeued = job_by_id(tx, tx.last_insert_rowid())?;
                    Ok(Interruption {
                        job: job_by_id(tx, id)?,
                        requeued: Some(requeued),
                    })
                })
            })
            .collect()
    }

    /// Ends the Running Job `id` Interrupted, as an unexpected stop cut it off: not queued again, but kept to be when
    /// the Operator asks, unless it is of a kind that needs a new plan.
    fn interrupt_unexpectedly(
        &self,
        tx: &Transaction,
        id: i64,
        kind: &str,
    ) -> Result<Interruption> {
        let memory = job_by_id(tx, id)?.memory;
        let build = kind == JobKind::Build.as_str();
        let again = !build && kind != JobKind::KeptFiles.as_str();
        let why = match never_requeued_why(kind) {
            _ if build => BUILD_INTERRUPTED.to_owned(),
            _ if kind == JobKind::Ingest.as_str() => {
                format!("{INTERRUPTED}. Queue it again to finish the plan's move it cut off")
            }
            Some(why) => why.to_owned(),
            None => format!("{INTERRUPTED}. Queue it again to run it"),
        };
        let why = service::unexpected(&why, memory.as_ref());
        finish_running(tx, &self.meter, id, JobState::Interrupted, Some(&why))?;
        if build {
            tx.execute(
                "UPDATE builds SET state = 'interrupted', finished_at = ?2 WHERE job_id = ?1 AND state = 'running'",
                params![id, now()],
            )?;
        }
        tx.execute(
            "UPDATE jobs SET queue_again = ?2 WHERE id = ?1",
            params![id, again],
        )?;
        Ok(Interruption {
            job: job_by_id(tx, id)?,
            requeued: None,
        })
    }

    pub fn job(&self, id: i64) -> Result<Job> {
        self.read(|c| job_by_id(c, id))
    }

    /// Records the peaks, of memory and of workers at work, of each Running Job that have risen since they were last
    /// recorded, so that a Job cut off by a stop, as by the kernel at the memory limit, keeps the most it saw.
    /// Sampling never waits on this: the meter samples apart and keeps the peaks, and a busy writer only delays their
    /// write.
    pub fn record_peaks(&self) -> Result<()> {
        let risen = self.meter.peaks_to_record();
        if risen.is_empty() {
            return Ok(());
        }
        self.write(|tx| {
            for (id, peaks) in &risen {
                record_peaks(tx, *id, peaks)?;
            }
            Ok(())
        })?;
        self.meter.peaks_recorded(&risen);
        Ok(())
    }

    /// Reads the Service's memory from now on from `files`, in place of the cgroup's and the process's own. Only
    /// with the `test-seams` feature.
    #[cfg(feature = "test-seams")]
    pub fn read_memory_from(&self, files: stage_select_engine::memory::Files) {
        self.meter.read_memory_from(files);
    }

    /// Stops metering Job `id`, once it has ended: what it read and wrote, and for how long, was recorded as it
    /// ended. Whether it was metered.
    pub fn end_metering(&self, id: i64) -> bool {
        self.meter.end(id).is_some()
    }

    /// Every Queued or Running Job, the `recent` latest others, and every Job to be queued again, newest first, read in
    /// one query.
    pub fn job_snapshot(&self, recent: usize) -> Result<Vec<Job>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!(
                "{JOB_QUERY} WHERE j.state IN ('queued', 'running')
                    OR j.id IN (SELECT id FROM jobs WHERE state NOT IN ('queued', 'running') ORDER BY id DESC LIMIT ?1)
                    OR j.queue_again = 1
                 ORDER BY j.id DESC"
            ))?;
            let rows = stmt.query_map([recent as i64], job_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Every Failed Job, newest first, however long ago it failed.
    pub fn failed_jobs(&self) -> Result<Vec<Job>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!(
                "{JOB_QUERY} WHERE j.state = 'failed' ORDER BY j.id DESC"
            ))?;
            let rows = stmt.query_map([], job_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The latest `limit` Jobs and every Job to be queued again, however old, newest first: the list is where the
    /// Operator queues one again.
    pub fn jobs(&self, limit: usize) -> Result<Vec<Job>> {
        self.read(|c| {
            let mut stmt = c.prepare(&format!(
                "{JOB_QUERY} WHERE j.id IN (SELECT id FROM jobs ORDER BY id DESC LIMIT ?1) OR j.queue_again = 1
                 ORDER BY j.id DESC"
            ))?;
            let rows = stmt.query_map([limit as i64], job_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}
