//! Stored Audits: run against a registered Source Set, kept as rows, pruned to summaries.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params, params_from_iter};
use sha2::{Digest, Sha256};

use super::dats::revision_by_id;
use super::dats::{DatRevisionRecord, REVISION_COLUMNS, revision_from_row};
use super::jobs::JobRow;
use super::placements::Proven;
use super::repairs::open_repair;
use super::sets::{Resolved, SourceSetRow, resolve, set_by_id, set_by_name};
use super::{Error, Result, Store, now};
use stage_select_api::build::PlacedFile;
use stage_select_api::storage::placed_path;
use stage_select_api::{AuditSummary, EntryRow, GameRow, SourceSetSummary};
use stage_select_engine::payload::Checksums;
use stage_select_engine::{
    ALGORITHMS, AuditEvidence, CompleteIn, DatRevision, Entry, Evidence, EvidenceLevel, FileStamp,
    Finding, Game, GameStatus, GameWarning, Header, HeaderRule, NamedHeaderRule, ONE_WORKER_EACH,
    Options, PayloadRead, PayloadReads, Placed, Progress, Report, Reuse, RomRef, SCHEMA, Summary,
    Workers,
};

/// An Audit the store has recorded, with the report generated from its rows.
#[derive(Debug)]
pub struct StoredAudit {
    pub id: i64,
    pub report: Report,
}

/// How an Audit runs: for which Job, with how many workers, and how it gets its checksums.
struct How {
    job: Option<i64>,
    workers: Workers,
    evidence: AuditEvidence,
    resumes: Option<i64>,
}

/// An Audit whose row is inserted as running, before its scan.
pub(super) struct RunningAudit {
    id: i64,
    set_id: i64,
    resolved: Resolved,
    revision: DatRevisionRecord,
    /// The Job running it, if any; it changes state with the Audit.
    job: Option<i64>,
    workers: Workers,
    /// For a Job, the pools its workers share with every other Job: its Root's readers and the Host's hash workers.
    pools: Option<crate::ceilings::JobPools>,
    evidence: AuditEvidence,
    /// For a Job queued again after a restart interrupted it, the interrupted Job, whose reads a full Audit resumes
    /// from.
    resumes: Option<i64>,
    /// The files of the Source Set's Placed Games, by the Library Folder that holds them.
    placed: Vec<PlacedRead>,
}

/// What an Audit reads of the Placed Games one Library Folder holds: their recorded files, through the folder's Root.
struct PlacedRead {
    folder: i64,
    resolved: Resolved,
    files: Vec<String>,
    /// Each of `files` as its Placement records it.
    records: Vec<PlacedFile>,
    /// For a Job, its pools for the folder's Root: its readers, and the Host's hash workers.
    pools: Option<crate::ceilings::JobPools>,
    /// Those of `files` that are CHDs, and how chdman reads them.
    chds: Vec<stage_select_engine::PlacedChd>,
    chd: stage_select_engine::ChdAudit,
}

/// The payload reads recorded for a Source Set, as an Audit of it reuses and records them.
struct StoredReads<'s> {
    store: &'s Store,
    set_id: i64,
    /// The running Audit, whose own stamps are recorded with each read it makes or reuses.
    audit: i64,
    /// The Job recording its reads, if any.
    job: Option<i64>,
    /// Which recorded reads may be reused: any, only those of one Job, or none.
    reuse: Option<Option<i64>>,
    /// The Placed Games' files as their Placements record them, by the path an Audit names each by.
    placed: HashMap<String, &'s PlacedFile>,
    /// What this Audit's reads proved of those hashed whole.
    proven: Mutex<Vec<Proven>>,
    /// The first error reading or recording, which fails the Audit once its scan ends.
    error: Mutex<Option<Error>>,
}

impl<'s> StoredReads<'s> {
    /// A full Audit reuses nothing, except, when it resumes an interrupted Job, what that Job read.
    fn new(store: &'s Store, running: &'s RunningAudit) -> StoredReads<'s> {
        let reuse = match (running.evidence, running.resumes) {
            (AuditEvidence::Full, None) => None,
            (AuditEvidence::Full, Some(job)) => Some(Some(job)),
            (AuditEvidence::Quick | AuditEvidence::Incremental, _) => Some(None),
        };
        StoredReads {
            store,
            set_id: running.set_id,
            audit: running.id,
            job: running.job,
            reuse,
            placed: (running.placed.iter().flat_map(|p| &p.records))
                .map(|f| (placed_path(f.library_folder, &f.path), f))
                .collect(),
            proven: Mutex::default(),
            error: Mutex::new(None),
        }
    }

    /// Records `stamp` as what this Audit read of `path`, in `tx`, with whether it is TorrentZip where that was read.
    fn stamp(
        &self,
        tx: &Transaction,
        path: &str,
        unreadable: bool,
        stamp: &FileStamp,
        torrentzip: Option<bool>,
    ) -> Result<()> {
        tx.execute(
            "DELETE FROM audit_stamps WHERE audit_id = ?1 AND path = ?2",
            params![self.audit, path],
        )?;
        tx.execute(
            "INSERT INTO audit_stamps (audit_id, path, unreadable, dev, ino, size, mtime_ns, ctime_ns, torrentzip)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                self.audit,
                path,
                unreadable,
                stamp.dev as i64,
                stamp.ino as i64,
                stamp.size as i64,
                stamp.mtime_ns as i64,
                stamp.ctime_ns as i64,
                torrentzip,
            ],
        )?;
        Ok(())
    }

    /// Keeps what `read`, of the Placed file at `path`, proved of it, where it was hashed whole.
    fn prove(&self, path: &str, read: &PayloadRead) -> Result<()> {
        if let Some(was) = self.placed.get(path)
            && let Some(proven) =
                (self.store).read(|c| crate::placements::proven_by(c, was, path, read))?
        {
            self.proven
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(proven);
        }
        Ok(())
    }

    fn keep(&self, err: Error) {
        self.error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(err);
    }
}

impl PayloadReads for StoredReads<'_> {
    fn prior(&self, path: &str) -> Option<PayloadRead> {
        let only_job = self.reuse?;
        let found = self.store.read(|c| {
            let row = c
                .query_row(
                    "SELECT dev, ino, size, mtime_ns, ctime_ns, read_at, members, header_rule, disk_sha1, torrentzip
                     FROM payload_reads
                     WHERE source_set_id = ?1 AND path = ?2 AND (?3 IS NULL OR job_id = ?3)",
                    params![self.set_id, path, only_job],
                    |r| {
                        Ok((
                            FileStamp {
                                dev: r.get::<_, i64>(0)? as u64,
                                ino: r.get::<_, i64>(1)? as u64,
                                size: r.get::<_, i64>(2)? as u64,
                                mtime_ns: r.get::<_, i64>(3)? as i128,
                                ctime_ns: r.get::<_, i64>(4)? as i128,
                            },
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                            r.get::<_, Option<String>>(7)?,
                            r.get::<_, Option<String>>(8)?,
                            r.get::<_, Option<bool>>(9)?,
                        ))
                    },
                )
                .optional()?;
            let Some((stamp, read_at, members, header_rule, disk, torrentzip)) = row else {
                return Ok(None);
            };
            let members: Vec<(Option<String>, Checksums)> =
                serde_json::from_str(&members).map_err(corrupt)?;
            Ok(Some(PayloadRead {
                stamp,
                read_at: timestamp(&read_at)?,
                members,
                header_rule: header_rule
                    .map(|r| HeaderRule::parse(&r).ok_or_else(|| corrupt(&r)))
                    .transpose()?,
                disk,
                torrentzip,
                whole: None,
            }))
        });
        found.unwrap_or_else(|err| {
            self.keep(err);
            None
        })
    }

    fn record(&self, path: &str, read: &PayloadRead) {
        let recorded = serde_json::to_string(&read.members)
            .map_err(corrupt)
            .and_then(|members| {
                self.store.write(|tx| {
                    tx.execute(
                        "INSERT OR REPLACE INTO payload_reads
                             (source_set_id, path, dev, ino, size, mtime_ns, ctime_ns, read_at, job_id, members,
                              header_rule, disk_sha1, torrentzip)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                        params![
                            self.set_id,
                            path,
                            read.stamp.dev as i64,
                            read.stamp.ino as i64,
                            read.stamp.size as i64,
                            read.stamp.mtime_ns as i64,
                            read.stamp.ctime_ns as i64,
                            read.read_at.to_string(),
                            self.job,
                            members,
                            read.header_rule.map(HeaderRule::as_str),
                            read.disk,
                            read.torrentzip,
                        ],
                    )?;
                    self.stamp(tx, path, false, &read.stamp, read.torrentzip)
                })
            })
            .and_then(|()| self.prove(path, read));
        if let Err(err) = recorded {
            self.keep(err);
        }
    }

    fn record_unreadable(&self, path: &str, stamp: &FileStamp) {
        if let Err(err) = self
            .store
            .write(|tx| self.stamp(tx, path, true, stamp, None))
        {
            self.keep(err);
        }
    }

    fn reused(&self, path: &str, stamp: &FileStamp) {
        // The read reused is the one on record, its stamp still this one: so is what it found of whether the file is
        // TorrentZip.
        let reused = self.store.write(|tx| {
            let torrentzip = tx
                .query_row(
                    "SELECT torrentzip FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
                    params![self.set_id, path],
                    |r| r.get::<_, Option<bool>>(0),
                )
                .optional()?
                .flatten();
            self.stamp(tx, path, false, stamp, torrentzip)
        });
        if let Err(err) = reused {
            self.keep(err);
        }
    }

    fn claimed(&self, path: &str, stamp: &FileStamp) {
        let recorded = self.store.write(|tx| {
            tx.execute(
                "INSERT OR REPLACE INTO audit_claim_stamps (audit_id, path, dev, ino, size, mtime_ns, ctime_ns)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    self.audit,
                    path,
                    stamp.dev as i64,
                    stamp.ino as i64,
                    stamp.size as i64,
                    stamp.mtime_ns as i64,
                    stamp.ctime_ns as i64,
                ],
            )?;
            Ok(())
        });
        if let Err(err) = recorded {
            self.keep(err);
        }
    }
}

const SUMMARY_QUERY: &str = "SELECT a.id, s.name, a.started_at, a.finished_at, r.sha256, r.version,
            a.pruned_at IS NOT NULL, a.matched, a.misnamed, a.conflicting, a.mismatched, a.unmatched, a.unreadable,
            a.complete, a.incomplete, a.missing, a.nothing_to_check, a.evidence,
            -- From the index of claims alone, audit_entries_claims, never every Entry (#549): it is used only while the
            -- claim is the literal 'claim', as the index's own WHERE says.
            CASE WHEN a.pruned_at IS NULL THEN
                (SELECT COUNT(*) FROM audit_entries e WHERE e.audit_id = a.id AND e.evidence_level = 'claim')
            END,
            a.header_missing, a.header_rule, a.nothing_to_check_found, a.earlier_report
     FROM audits a
     JOIN dat_revisions r ON r.id = a.dat_revision_id
     JOIN source_sets s ON s.id = a.source_set_id";

fn summary_from_row(r: &Row) -> rusqlite::Result<AuditSummary> {
    let (findings, games) = counts_from(r, 7)?;
    Ok(AuditSummary {
        id: r.get(0)?,
        source_set: r.get(1)?,
        started_at: r.get(2)?,
        finished_at: r.get(3)?,
        dat_revision_sha256: r.get(4)?,
        dat_revision_version: r.get(5)?,
        pruned: r.get(6)?,
        evidence: evidence_from(r, 17)?,
        claimed: r.get::<_, Option<i64>>(18)?.map(|n| n as usize),
        findings,
        games,
        warnings: warnings_from(r, 19)?,
        header_rule: r
            .get::<_, Option<String>>(19 + GameWarning::ALL.len())?
            .as_deref()
            .map(NamedHeaderRule::new),
        nothing_to_check_found: r.get::<_, i64>(20 + GameWarning::ALL.len())? as usize,
        earlier_report: r.get(21 + GameWarning::ALL.len())?,
    })
}

/// The Game Warning counts of `audits`, from the column `first` on, in [`GameWarning::ALL`] order; those of none
/// are left out.
fn warnings_from(row: &Row, first: usize) -> rusqlite::Result<BTreeMap<GameWarning, usize>> {
    let mut warnings = BTreeMap::new();
    for (i, w) in GameWarning::ALL.iter().enumerate() {
        let n = row.get::<_, i64>(first + i)? as usize;
        if n > 0 {
            warnings.insert(*w, n);
        }
    }
    Ok(warnings)
}

/// The Game Warning count columns of `audits`, each named as the report names its warning.
fn warning_columns(prefix: &str) -> String {
    GameWarning::ALL
        .iter()
        .map(|w| format!("{prefix}{}", w.as_str()))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) const ENTRY_COLUMNS: &str = "path, member, finding, roms, named_game, named_rom, evidence_level, algorithms, reason, read_at, reused, header_bytes, disks, parent_sha1, complete_in_game, complete_in_path";

/// The `seq` column's index, when selected after [`ENTRY_COLUMNS`].
const ENTRY_SEQ: usize = 16;

const GAME_COLUMNS: &str = "name, status, missing_roms, claimed_roms, warnings, available_elsewhere, dependencies, \
                            not_dumped, bad_dumps, optional_roms, disks";

/// The `seq` column's index, when selected after [`GAME_COLUMNS`].
const GAME_SEQ: usize = 11;

pub(super) fn evidence_from(row: &Row, i: usize) -> rusqlite::Result<AuditEvidence> {
    let text: String = row.get(i)?;
    AuditEvidence::parse(&text).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            i,
            rusqlite::types::Type::Text,
            format!("unknown audit evidence {text}").into(),
        )
    })
}

/// The count columns of `audits`, Findings then Game Statuses, named as the report names them.
fn count_columns(prefix: &str) -> String {
    Finding::ALL
        .iter()
        .map(|f| f.as_str())
        .chain(GameStatus::ALL.iter().map(|g| g.as_str()))
        .map(|c| format!("{prefix}{c}"))
        .collect::<Vec<_>>()
        .join(", ")
}

type Counts = (BTreeMap<Finding, usize>, BTreeMap<GameStatus, usize>);

fn counts_from(row: &Row, first: usize) -> rusqlite::Result<Counts> {
    let mut findings = BTreeMap::new();
    for (i, f) in Finding::ALL.iter().enumerate() {
        findings.insert(*f, row.get::<_, i64>(first + i)? as usize);
    }
    let mut games = BTreeMap::new();
    for (i, g) in GameStatus::ALL.iter().enumerate() {
        games.insert(
            *g,
            row.get::<_, i64>(first + Finding::ALL.len() + i)? as usize,
        );
    }
    Ok((findings, games))
}

/// The checksums of each payload of a file as last read, by member: none for a loose file.
pub(crate) type MemberSums = Vec<(Option<String>, Checksums)>;

/// A file's read as [`payloads_as_stamped`] gives it: its members' checksums, and for a CHD read as a Disk, the
/// combined SHA-1 reading every hunk of it proved, which is its payload (ADR 0026, ADR 0035); its `members` are then
/// empty.
#[derive(Debug, Clone, Default)]
pub(crate) struct StampedRead {
    pub members: MemberSums,
    pub disk_sha1: Option<String>,
}

/// The reads [`payloads_as_stamped`] gives, by path.
pub(crate) type StampedReads = std::collections::HashMap<String, StampedRead>;

/// The checksums of each payload of each of `paths` in Source Set `set`, by member (none for a loose file), as last
/// read: only where that read's stamp is `stamps`' for the path, the one the Audit a repair is planned from recorded,
/// and its Header Rule is `header`, that Audit's. A later Audit, even one stopped before it finished, may have read the
/// unchanged file again under another revision's rule and recorded checksums that leave out a Header this one didn't.
pub(crate) fn payloads_as_stamped<'p>(
    c: &Connection,
    set: i64,
    paths: impl IntoIterator<Item = &'p str>,
    stamps: &std::collections::HashMap<String, FileStamp>,
    header: Option<HeaderRule>,
) -> Result<StampedReads> {
    let mut stmt = c.prepare(
        "SELECT dev, ino, size, mtime_ns, ctime_ns, members, header_rule, disk_sha1 FROM payload_reads
         WHERE source_set_id = ?1 AND path = ?2",
    )?;
    let mut found = std::collections::HashMap::new();
    for path in paths {
        let Some(stamp) = stamps.get(path) else {
            continue;
        };
        let row = stmt
            .query_row(params![set, path], |r| {
                Ok((
                    FileStamp {
                        dev: r.get::<_, i64>(0)? as u64,
                        ino: r.get::<_, i64>(1)? as u64,
                        size: r.get::<_, i64>(2)? as u64,
                        mtime_ns: r.get::<_, i64>(3)? as i128,
                        ctime_ns: r.get::<_, i64>(4)? as i128,
                    },
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })
            .optional()?;
        if let Some((read, members, rule, disk_sha1)) = row
            && read == *stamp
            && rule.as_deref() == header.map(HeaderRule::as_str)
        {
            let members = serde_json::from_str(&members).map_err(corrupt)?;
            found.insert(path.to_owned(), StampedRead { members, disk_sha1 });
        }
    }
    Ok(found)
}

/// The paths of the files holding an Entry whose payload matched a ROM but that lists none, as one that Counts Towards
/// none lists none (ADR 0017's amendment of 2026-12-07): its read ([`payloads_as_stamped`]) tells what it holds.
pub(crate) fn unlisted(entries: &[stage_select_api::Entry]) -> std::collections::BTreeSet<&str> {
    (entries.iter())
        .filter(|e| stage_select_engine::matched::matched(e.finding) && e.roms.is_empty())
        .map(|e| e.path.as_str())
        .collect()
}

/// The reads of the files [`unlisted`] gives of `entries`, of Audit `audit` of Source Set `set`
/// ([`payloads_as_stamped`]): what each such Entry holds, while the read it stamped is the read on record. Nothing is
/// read when no Entry is unlisted.
pub(crate) fn unlisted_reads(
    c: &Connection,
    set: i64,
    audit: i64,
    entries: &[stage_select_api::Entry],
    header: Option<HeaderRule>,
) -> Result<StampedReads> {
    let unlisted = unlisted(entries);
    if unlisted.is_empty() {
        return Ok(Default::default());
    }
    let stamps = crate::repairs::audit_stamps(c, audit, false)?;
    payloads_as_stamped(c, set, unlisted, &stamps, header)
}

/// The payload `reads` ([`payloads_as_stamped`]) give for `entry`: a CHD's proved SHA-1, as a Disk, or else its
/// member's checksums.
pub(crate) fn read_of(
    reads: &StampedReads,
    entry: &stage_select_api::Entry,
) -> Option<stage_select_engine::matched::Payload> {
    use stage_select_engine::matched::Payload;
    let read = reads.get(&entry.path)?;
    if entry.member.is_none()
        && let Some(sha1) = &read.disk_sha1
    {
        return Some(Payload::Disk {
            sha1: sha1.to_ascii_lowercase(),
        });
    }
    (read.members.iter())
        .find(|(member, _)| member.as_deref() == entry.member.as_deref())
        .map(|(_, sums)| Payload::read(sums))
}

pub(crate) fn corrupt(what: impl std::fmt::Display) -> Error {
    Error::Io(format!("unexpected stored value: {what}"))
}

fn timestamp(s: &str) -> Result<jiff::Timestamp> {
    s.parse().map_err(|_| corrupt(s))
}

/// The DAT Revision an Audit of `set` uses: the one whose SHA-256 starts with `prefix`; else the latest
/// Audit's, while that was against the bound DAT; else the newest revision of the bound DAT, as after its DAT changed.
pub(super) fn choose_revision(
    c: &Connection,
    set: &SourceSetRow,
    prefix: Option<&str>,
) -> Result<(i64, DatRevisionRecord)> {
    let base =
        format!("SELECT {REVISION_COLUMNS} FROM dat_revisions r JOIN dats d ON d.id = r.dat_id");
    let dat = &set.record.dat;
    if let Some(prefix) = prefix {
        let prefix = prefix.to_ascii_lowercase();
        if prefix.is_empty() || !prefix.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(Error::Refused(format!(
                "{prefix:?}: a DAT revision is chosen by a prefix of its SHA-256"
            )));
        }
        let mut stmt = c.prepare(&format!(
            "{base} WHERE r.dat_id = ?1 AND r.deleted_at IS NULL AND substr(r.sha256, 1, length(?2)) = ?2
             ORDER BY r.id"
        ))?;
        let mut found = stmt
            .query_map(params![set.dat_id, prefix], revision_from_row)?
            .collect::<Result<Vec<_>, _>>()?;
        return match found.len() {
            1 => Ok(found.remove(0)),
            0 => Err(Error::Refused(format!(
                "no DAT revision of {dat} has a SHA-256 starting {prefix}"
            ))),
            _ => Err(Error::Refused(format!(
                "{prefix} matches more than one DAT revision of {dat}"
            ))),
        };
    }
    let latest_audit = c
        .query_row(
            &format!(
                "{base} WHERE r.id = (SELECT dat_revision_id FROM audits
                                      WHERE source_set_id = ?1 AND status = 'finished'
                                      ORDER BY finish_seq DESC LIMIT 1)
                   AND r.dat_id = ?2"
            ),
            params![set.id, set.dat_id],
            revision_from_row,
        )
        .optional()?;
    if let Some(found) = latest_audit {
        return Ok(found);
    }
    c.query_row(
        &format!(
            "{base} WHERE r.dat_id = ?1 AND r.deleted_at IS NULL ORDER BY r.header_order DESC LIMIT 1"
        ),
        [set.dat_id],
        revision_from_row,
    )
    .optional()?
    .ok_or_else(|| Error::Refused(format!("no DAT revision of {dat} has been imported")))
}

/// Finishes the running Audit `id`: its counts and times, its Entries and its Game Statuses. Forgets the payload
/// reads of files in its Source Set that it did not find.
fn finish_audit(tx: &Transaction, id: i64, report: &Report) -> Result<()> {
    let watch = crate::observe::StaleWatch::start(tx)?;
    let mut values = vec![
        Value::Text(report.source_set.clone()),
        Value::Text(report.started_at.to_string()),
        Value::Text(report.finished_at.to_string()),
    ];
    for f in Finding::ALL {
        values.push(Value::Integer(report.summary.findings[&f] as i64));
    }
    for g in GameStatus::ALL {
        values.push(Value::Integer(report.summary.games[&g] as i64));
    }
    for w in GameWarning::ALL {
        let n = report.summary.warnings.get(&w).copied().unwrap_or(0);
        values.push(Value::Integer(n as i64));
    }
    values.push(match &report.dat_revision.header_rule {
        Some(rule) => Value::Text(rule.name.clone()),
        None => Value::Null,
    });
    let found = stage_select_api::report::games_found(&report.entries, &report.games);
    let nothing_to_check_found = report
        .games
        .iter()
        .filter(|g| g.status == GameStatus::NothingToCheck && found.contains(g.name.as_str()))
        .count();
    values.push(Value::Integer(nothing_to_check_found as i64));
    let counts: Vec<String> = Finding::ALL
        .iter()
        .map(|f| f.as_str())
        .chain(GameStatus::ALL.iter().map(|g| g.as_str()))
        .chain(GameWarning::ALL.iter().map(|w| w.as_str()))
        .chain(["header_rule", "nothing_to_check_found"])
        .map(|c| format!("{c} = ?"))
        .collect();
    values.push(Value::Integer(id));
    let updated = tx.execute(
        &format!(
            "UPDATE audits SET status = 'finished',
                               finish_seq = (SELECT coalesce(max(finish_seq), 0) + 1 FROM audits),
                               source_set_path = ?, started_at = ?, finished_at = ?, {}
             WHERE id = ? AND status = 'running'",
            counts.join(", ")
        ),
        params_from_iter(values),
    )?;
    if updated != 1 {
        return Err(Error::Io(format!("audit {id} is no longer running")));
    }
    crate::stale::note_followed_revisions(tx)?;
    watch.finish(tx)?;
    // The Audit now holds its revision, so a restored blob needs no other hold.
    tx.execute(
        "UPDATE dat_revisions SET restored_at = NULL
         WHERE id = (SELECT dat_revision_id FROM audits WHERE id = ?1)",
        [id],
    )?;

    let found: HashSet<&str> = report.entries.iter().map(|e| e.path.as_str()).collect();
    let set_id: i64 = tx.query_row(
        "SELECT source_set_id FROM audits WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    let recorded: Vec<String> = tx
        .prepare("SELECT path FROM payload_reads WHERE source_set_id = ?1")?
        .query_map([set_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for path in recorded.iter().filter(|p| !found.contains(p.as_str())) {
        tx.execute(
            "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
            params![set_id, path],
        )?;
    }

    let mut entry = tx.prepare(
        "INSERT INTO audit_entries (audit_id, seq, path, member, finding, roms, named_game, named_rom,
                                    evidence_level, algorithms, reason, read_at, reused, header_bytes,
                                    disks, parent_sha1, complete_in_game, complete_in_path)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
    )?;
    for (seq, e) in report.entries.iter().enumerate() {
        let roms = serde_json::to_string(&e.roms).map_err(corrupt)?;
        let disks = serde_json::to_string(&e.disks).map_err(corrupt)?;
        entry.execute(params![
            id,
            seq as i64,
            e.path,
            e.member,
            e.finding.as_str(),
            roms,
            e.named_rom.as_ref().map(|r| &r.game),
            e.named_rom.as_ref().map(|r| &r.name),
            e.evidence.as_ref().map(|ev| ev.level.as_str()),
            e.evidence.as_ref().map(|ev| ev.algorithms.join(",")),
            e.reason,
            e.evidence
                .as_ref()
                .and_then(|ev| ev.read_at)
                .map(|at| at.to_string()),
            e.evidence.as_ref().is_some_and(|ev| ev.reused.is_some()),
            e.evidence
                .as_ref()
                .and_then(|ev| ev.header)
                .map(|h| h.bytes as i64),
            disks,
            e.parent_sha1,
            e.complete_in.as_ref().map(|c| &c.game),
            e.complete_in.as_ref().map(|c| &c.path),
        ])?;
    }
    let mut game = tx.prepare(
        "INSERT INTO audit_games (audit_id, seq, name, status, missing_roms, claimed_roms, warnings,
                                  available_elsewhere, dependencies, not_dumped, bad_dumps, optional_roms,
                                  disks)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for (seq, g) in report.games.iter().enumerate() {
        let json = |roms: &[String]| serde_json::to_string(roms).map_err(corrupt);
        let warnings = serde_json::to_string(&g.warnings).map_err(corrupt)?;
        let elsewhere = serde_json::to_string(&g.available_elsewhere).map_err(corrupt)?;
        let dependencies = serde_json::to_string(&g.dependencies).map_err(corrupt)?;
        game.execute(params![
            id,
            seq as i64,
            g.name,
            g.status.as_str(),
            json(&g.missing_roms)?,
            json(&g.claimed_roms)?,
            warnings,
            elsewhere,
            dependencies,
            json(&g.not_dumped)?,
            json(&g.bad_dumps)?,
            json(&g.optional_roms)?,
            json(&g.disks)?,
        ])?;
    }
    drop((entry, game));
    let content = content_sha256(tx, id)?;
    tx.execute(
        "UPDATE audits SET content_sha256 = ?2 WHERE id = ?1",
        params![id, content],
    )?;
    // A placed file a Build flagged no longer needs review once a Full Audit verified that file itself, every Entry
    // of it Matched on Payload Evidence: never because another copy of its Game was found.
    if report.evidence == AuditEvidence::Full {
        for path in crate::placements::reviewed_paths(tx, set_id)? {
            let mut entries = report.entries.iter().filter(|e| e.path == path).peekable();
            let verified = entries.peek().is_some()
                && entries.all(|e| {
                    e.finding == Finding::Matched
                        && e.evidence
                            .as_ref()
                            .is_some_and(|ev| ev.level == EvidenceLevel::Payload)
                });
            if verified {
                crate::placements::clear_review_at(tx, set_id, &path)?;
            }
        }
    }
    Ok(())
}

/// What the Audit `id` found, as a SHA-256 over its DAT Revision, its Entries and its Game Statuses in a fixed order:
/// equal for two Audits that found the same. How an Entry was verified (its evidence, and when it was read) is left
/// out: a re-read of an unchanged file finds the same. Also left out are where it was found, its path and member, and
/// the Available Elsewhere ROMs, which only say where else: a Build that places, returns or converts a Game moves what
/// was found without changing it, and an Audit from before it must hash as one after it does (#385), whichever Library
/// Folder's Build used it. So are the ROMs each Entry lists: an Audit recorded under the earlier report listed every
/// ROM an Entry's payload matched, and one after it only those it Counts Towards (#499), so that an Audit of an
/// unchanged Source Set must hash as the earlier one did; what an Entry Counts Towards shows in its Games' statuses and
/// missing ROMs. A Header and Game Warnings count only where there are any.
pub(super) fn content_sha256(c: &Connection, id: i64) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut field = |value: Option<String>| {
        match value {
            Some(v) => {
                hasher.update((v.len() as u64).to_le_bytes());
                hasher.update(v.as_bytes());
            }
            None => hasher.update(u64::MAX.to_le_bytes()),
        };
    };
    let revision: i64 = c.query_row(
        "SELECT dat_revision_id FROM audits WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    field(Some(revision.to_string()));
    let mut entries = c.prepare(
        "SELECT finding, named_game, named_rom, reason, header_bytes FROM audit_entries
         WHERE audit_id = ?1 ORDER BY finding, named_game, named_rom, reason, header_bytes",
    )?;
    let mut rows = entries.query([id])?;
    while let Some(row) = rows.next()? {
        for i in 0..4 {
            field(row.get(i)?);
        }
        if let Some(bytes) = row.get::<_, Option<i64>>(4)? {
            field(Some(format!("header {bytes}")));
        }
    }
    field(None);
    let mut games = c.prepare(
        "SELECT name, status, missing_roms, claimed_roms, warnings FROM audit_games
         WHERE audit_id = ?1 ORDER BY name, seq",
    )?;
    let mut rows = games.query([id])?;
    while let Some(row) = rows.next()? {
        for i in 0..4 {
            field(row.get(i)?);
        }
        let warnings: String = row.get(4)?;
        if warnings != "[]" {
            field(Some(format!("warnings {warnings}")));
        }
    }
    Ok(stage_select_engine::hex(&hasher.finalize()))
}

/// The Audit `id`'s content SHA-256: as recorded when it finished, or else worked out now.
pub(super) fn recorded_content_sha256(c: &Connection, id: i64) -> Result<String> {
    let recorded: Option<String> = c.query_row(
        "SELECT content_sha256 FROM audits WHERE id = ?1",
        [id],
        |r| r.get(0),
    )?;
    match recorded {
        Some(sha) => Ok(sha),
        None => content_sha256(c, id),
    }
}

/// Forgets Audit `audit`'s recorded content SHA-256, as a rewrite of its Entries does in the transaction that makes it
/// (#385): until [`record_content_sha256`] records it again, [`recorded_content_sha256`] works it out from its rows.
/// Worked out at each rewrite instead, a Build placing every Game of a large Source Set would hash its Audit once per
/// Game.
pub(crate) fn forget_content_sha256(tx: &Transaction, audit: i64) -> Result<()> {
    tx.execute(
        "UPDATE audits SET content_sha256 = NULL WHERE id = ?1",
        [audit],
    )?;
    Ok(())
}

/// Records the content SHA-256 of each finished Audit whose Entries were rewritten since it was last recorded
/// ([`forget_content_sha256`]), from its rows as they are now.
pub(crate) fn record_content_sha256(tx: &Transaction) -> Result<()> {
    let ids: Vec<i64> = tx
        .prepare(
            "SELECT id FROM audits
             WHERE status = 'finished' AND pruned_at IS NULL AND content_sha256 IS NULL",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        let content = content_sha256(tx, id)?;
        tx.execute(
            "UPDATE audits SET content_sha256 = ?2 WHERE id = ?1",
            params![id, content],
        )?;
    }
    Ok(())
}

/// Deletes the Audits matching `condition`, with their Entries and Game Statuses.
pub(super) fn delete_audits(
    tx: &Transaction,
    condition: &str,
    params: impl rusqlite::Params + Copy,
) -> Result<usize> {
    // Claim stamps go with their audit by `ON DELETE CASCADE`.
    for table in ["audit_entries", "audit_games", "audit_citations"] {
        tx.execute(
            &format!(
                "DELETE FROM {table} WHERE audit_id IN (SELECT id FROM audits WHERE {condition})"
            ),
            params,
        )?;
    }
    Ok(tx.execute(&format!("DELETE FROM audits WHERE {condition}"), params)?)
}

pub(super) fn entry_from_row(row: &Row) -> Result<Entry> {
    let finding: String = row.get(2)?;
    let roms: String = row.get(3)?;
    let named_game: Option<String> = row.get(4)?;
    let named_name: Option<String> = row.get(5)?;
    let level: Option<String> = row.get(6)?;
    let algorithms: Option<String> = row.get(7)?;
    let read_at: Option<String> = row.get(9)?;
    let reused: bool = row.get(10)?;
    let header: Option<i64> = row.get(11)?;
    let evidence = match (level, algorithms) {
        (Some(level), Some(algorithms)) => Some(Evidence {
            level: EvidenceLevel::parse(&level).ok_or_else(|| corrupt(&level))?,
            algorithms: algorithms
                .split(',')
                .map(|a| {
                    ALGORITHMS
                        .into_iter()
                        .find(|k| *k == a)
                        .map(Into::into)
                        .ok_or_else(|| corrupt(a))
                })
                .collect::<Result<_>>()?,
            read_at: read_at.as_deref().map(timestamp).transpose()?,
            reused: reused.then_some(Reuse::UnchangedFileHeuristic),
            header: header.map(|bytes| Header {
                bytes: bytes as u64,
            }),
        }),
        _ => None,
    };
    Ok(Entry {
        path: row.get(0)?,
        member: row.get(1)?,
        finding: Finding::parse(&finding).ok_or_else(|| corrupt(&finding))?,
        roms: serde_json::from_str(&roms).map_err(corrupt)?,
        named_rom: match (named_game, named_name) {
            (Some(game), Some(name)) => Some(RomRef { game, name }),
            _ => None,
        },
        evidence,
        reason: row.get(8)?,
        disks: serde_json::from_str(&row.get::<_, String>(12)?).map_err(corrupt)?,
        parent_sha1: row.get(13)?,
        complete_in: match (row.get(14)?, row.get(15)?) {
            (Some(game), Some(path)) => Some(CompleteIn { game, path }),
            _ => None,
        },
    })
}

fn game_from_row(row: &Row) -> Result<Game> {
    let status: String = row.get(1)?;
    let missing: String = row.get(2)?;
    let claimed: String = row.get(3)?;
    let warnings: String = row.get(4)?;
    let elsewhere: String = row.get(5)?;
    let dependencies: String = row.get(6)?;
    let roms = |i: usize| -> Result<Vec<String>> {
        let json: String = row.get(i)?;
        serde_json::from_str(&json).map_err(corrupt)
    };
    Ok(Game {
        name: row.get(0)?,
        status: GameStatus::parse(&status).ok_or_else(|| corrupt(&status))?,
        missing_roms: serde_json::from_str(&missing).map_err(corrupt)?,
        claimed_roms: serde_json::from_str(&claimed).map_err(corrupt)?,
        warnings: serde_json::from_str(&warnings).map_err(corrupt)?,
        available_elsewhere: serde_json::from_str(&elsewhere).map_err(corrupt)?,
        dependencies: serde_json::from_str(&dependencies).map_err(corrupt)?,
        not_dumped: roms(7)?,
        bad_dumps: roms(8)?,
        optional_roms: roms(9)?,
        disks: roms(10)?,
    })
}

/// The report of the finished Audit `audit_id`, generated from its rows on `c`.
fn read_report(c: &Connection, audit_id: i64) -> Result<Report> {
    let head = c
        .query_row(
            &format!(
                "SELECT a.source_set_path, a.started_at, a.finished_at, a.pruned_at IS NOT NULL,
                        r.sha256, d.name, r.version, r.file_name, a.evidence, a.header_rule, {}, {}, a.earlier_report
                 FROM audits a
                 JOIN dat_revisions r ON r.id = a.dat_revision_id
                 JOIN dats d ON d.id = r.dat_id
                 WHERE a.id = ?1 AND a.status = 'finished'",
                count_columns("a."),
                warning_columns("a.")
            ),
            [audit_id],
            |r| {
                Ok((
                    (
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                    ),
                    DatRevision {
                        sha256: r.get(4)?,
                        name: r.get(5)?,
                        version: r.get(6)?,
                        file: r.get(7)?,
                        header_rule: r
                            .get::<_, Option<String>>(9)?
                            .as_deref()
                            .map(NamedHeaderRule::new),
                    },
                    evidence_from(r, 8)?,
                    counts_from(r, 10)?,
                    warnings_from(r, 10 + Finding::ALL.len() + GameStatus::ALL.len())?,
                    r.get::<_, bool>(
                        10 + Finding::ALL.len() + GameStatus::ALL.len() + GameWarning::ALL.len(),
                    )?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("no finished audit {audit_id}")))?;
    let (
        (source_set, started_at, finished_at, pruned),
        dat_revision,
        evidence,
        (findings, games),
        warnings,
        earlier,
    ) = head;
    if pruned {
        return Err(Error::Refused(format!(
            "audit {audit_id} was pruned; only its summary is kept"
        )));
    }
    if earlier {
        return Err(Error::Refused(earlier_report(audit_id)));
    }
    let mut stmt = c.prepare(&format!(
        "SELECT {ENTRY_COLUMNS} FROM audit_entries WHERE audit_id = ?1 ORDER BY seq"
    ))?;
    let mut rows = stmt.query([audit_id])?;
    let mut entries = Vec::new();
    while let Some(row) = rows.next()? {
        entries.push(entry_from_row(row)?);
    }
    let mut stmt = c.prepare(&format!(
        "SELECT {GAME_COLUMNS} FROM audit_games WHERE audit_id = ?1 ORDER BY seq"
    ))?;
    let mut rows = stmt.query([audit_id])?;
    let mut game_rows = Vec::new();
    while let Some(row) = rows.next()? {
        game_rows.push(game_from_row(row)?);
    }
    Ok(Report {
        schema: SCHEMA.to_owned(),
        dat_revision,
        source_set,
        evidence,
        started_at: timestamp(&started_at)?,
        finished_at: timestamp(&finished_at)?,
        summary: Summary {
            findings,
            games,
            warnings,
        },
        entries,
        games: game_rows,
    })
}

impl Store {
    /// Audits the registered Source Set `name` against the DAT Revision chosen by `revision` (a SHA-256 prefix),
    /// or by default the latest Audit's, else the newest revision of its DAT, getting checksums as
    /// `evidence` says. Each file's payload read is recorded as it finishes, for later Audits to reuse. The Audit is
    /// recorded in one transaction when it finishes; older Audits are then pruned and unheld DAT blobs dropped.
    pub fn audit_source_set(
        &self,
        name: &str,
        revision: Option<&str>,
        evidence: AuditEvidence,
    ) -> Result<StoredAudit> {
        let running = self.begin_audit(name, revision, evidence)?;
        self.complete_audit(running, None)
    }

    fn begin_audit(
        &self,
        name: &str,
        revision: Option<&str>,
        evidence: AuditEvidence,
    ) -> Result<RunningAudit> {
        let set = self.read(|c| set_by_name(c, name))?;
        let how = How {
            job: None,
            workers: ONE_WORKER_EACH,
            evidence,
            resumes: None,
        };
        self.begin(set, how, |tx, set| choose_revision(tx, set, revision))
    }

    /// Starts the Audit of a Running Job: its Source Set against the DAT Revision chosen when it was queued.
    pub(super) fn begin_job_audit(&self, job: &JobRow) -> Result<RunningAudit> {
        let set = self.read(|c| set_by_id(c, job.source_set_id))?;
        let revision_id = job.dat_revision_id;
        let how = How {
            job: Some(job.id),
            workers: job.workers,
            evidence: job.evidence,
            resumes: job.requeued_from,
        };
        self.begin(set, how, |tx, _| revision_by_id(tx, revision_id))
    }

    /// Chooses the revision with `choose` and inserts the running row in one transaction, which pins the blob:
    /// retention, which also runs under the writer, treats a running Audit as a holder.
    fn begin(
        &self,
        set: SourceSetRow,
        how: How,
        choose: impl FnOnce(&Transaction, &SourceSetRow) -> Result<(i64, DatRevisionRecord)>,
    ) -> Result<RunningAudit> {
        let roots = &*self.roots();
        let resolved = resolve(roots, &set.record.root, &set.record.path)?;
        let pools = how
            .job
            .map(|job| {
                let pools = self.job_pools(&set.record.root)?;
                pools.meter(&self.meter.job(job));
                Ok::<_, Error>(pools)
            })
            .transpose()?;
        let source_set_path = resolved.path.display().to_string();
        let placed = self.placed_reads(set.id, how.job)?;
        let (id, revision) = self.write(|tx| {
            crate::repairs::check_no_repair(tx, set.id, &set.record.name)?;
            crate::placements::check_no_holding_build(tx, set.id, &set.record.name)?;
            let (revision_id, revision) = choose(tx, &set)?;
            check_blob_present(&revision)?;
            tx.execute(
                "INSERT INTO audits (source_set_id, dat_revision_id, status, source_set_path, started_at, job_id,
                                     evidence)
                 VALUES (?1, ?2, 'running', ?3, ?4, ?5, ?6)",
                params![
                    set.id,
                    revision_id,
                    source_set_path,
                    now(),
                    how.job,
                    how.evidence.as_str()
                ],
            )?;
            Ok((tx.last_insert_rowid(), revision))
        })?;
        Ok(RunningAudit {
            id,
            set_id: set.id,
            resolved,
            revision,
            job: how.job,
            workers: how.workers,
            pools,
            evidence: how.evidence,
            resumes: how.resumes,
            placed,
        })
    }

    /// What an Audit of Source Set `set` reads of its Placed Games, by the Library Folder that holds them, with the
    /// pools of each folder's Root for the Job `job`, if it runs in one.
    fn placed_reads(&self, set: i64, job: Option<i64>) -> Result<Vec<PlacedRead>> {
        let chds = self.read(|c| crate::placements::placed_chds_of(c, set))?;
        // chdman, found as a Build finds it, only for an Audit that has a CHD to read.
        let chdman = match chds.is_empty() {
            true => Err("no placed game is a CHD".to_owned()),
            false => {
                let threads = self.chdman_threads()?;
                let tally =
                    job.map_or_else(Default::default, |job| self.meter.job(job).tally(None));
                self.chdman_with(threads, tally)
            }
        };
        let chd = stage_select_engine::ChdAudit {
            chdman,
            limits: self.settings()?.chd_limits(),
            tmp: self.dir().join(crate::TMP),
        };
        let mut records: HashMap<i64, Vec<PlacedFile>> = HashMap::new();
        for file in self.read(|c| crate::placements::placed_files_of(c, set))? {
            records.entry(file.library_folder).or_default().push(file);
        }
        self.placed_folders(set)?
            .into_iter()
            .map(|(folder, resolved, files)| {
                let pools = job.map(|_| self.job_pools(&resolved.root)).transpose()?;
                let chds = chds
                    .iter()
                    .filter(|c| c.folder == folder)
                    .map(|c| stage_select_engine::PlacedChd {
                        rel: c.path.clone(),
                        game: c.game.clone(),
                        sha1: c.sha1.clone(),
                        roms: c.roms.clone(),
                        cue: c
                            .cue
                            .as_deref()
                            .map(|sha| self.kept_cue(sha).map_err(|e| e.to_string())),
                    })
                    .collect();
                Ok(PlacedRead {
                    folder,
                    resolved,
                    files,
                    records: records.remove(&folder).unwrap_or_default(),
                    pools,
                    chds,
                    chd: chd.clone(),
                })
            })
            .collect()
    }

    /// Finishes a running Audit, then prunes the Source Set's Audits and drops unheld DAT blobs.
    pub(super) fn complete_audit(
        &self,
        running: RunningAudit,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<StoredAudit> {
        let set_id = running.set_id;
        let stored = self.finish(running, progress)?;
        self.prune(set_id, self.settings()?.retention.audits_keep)?;
        self.retain_blobs()?;
        Ok(stored)
    }

    /// Scans a running Audit and finishes it, and its Job if it has one, in one transaction, returning the report its
    /// rows were written from: never read back, as a report of a large Source Set is large. An Audit that fails is
    /// deleted, and its Job Failed, in one transaction.
    fn finish(
        &self,
        running: RunningAudit,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<StoredAudit> {
        let id = running.id;
        let job = running.job;
        let finished = (self.scan(&running, progress)).and_then(|(report, proven)| {
            let folders = self.opened_placed_folders(running.set_id)?;
            let verified = crate::placements::verified(proven, &report.entries, &folders);
            self.write(|tx| {
                finish_audit(tx, id, &report)?;
                crate::placements::refresh_verified(tx, &verified)?;
                // Whether each Placed file is still gone is asked again here, as this records it home.
                crate::placements::record_home(tx, (running.set_id, id), &report, &|f| {
                    crate::placements::gone(&folders, f)
                })?;
                if let Some(job) = job {
                    super::jobs::succeed(tx, &self.meter, job, id)?;
                }
                Ok(())
            })
            .map(|()| report)
        });
        match finished {
            Ok(report) => Ok(StoredAudit { id, report }),
            Err(err) => {
                // Best effort: a running row that survives this is deleted when the store next opens, and its
                // Job is Interrupted when the Service next starts.
                let _ = self.write(|tx| {
                    delete_audits(tx, "id = ?1", [id])?;
                    if let Some(job) = job {
                        super::jobs::fail(tx, &self.meter, job, &err.to_string())?;
                    }
                    Ok(())
                });
                Err(err)
            }
        }
    }

    /// Reads the Source Set's files against the revision's blob, confined to the Root. Returns what it found, and what
    /// its reads proved of the Placed files whose Placement lacked it.
    fn scan(
        &self,
        running: &RunningAudit,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<(Report, Vec<Proven>)> {
        let revision = &running.revision;
        let blob = self.blob_path(&revision.sha256);
        let reads = StoredReads::new(self, running);
        let placed: Vec<Placed> = running
            .placed
            .iter()
            .map(|p| Placed {
                id: p.folder,
                root: &p.resolved.canonical_root,
                folder: &p.resolved.rel,
                files: p.files.clone(),
                hashed: (p.records.iter())
                    .filter(|f| f.sha256.is_some())
                    .map(|f| (f.path.clone(), crate::placements::recorded_stamp(f)))
                    .collect(),
                pools: p.pools.as_ref().map(crate::ceilings::JobPools::pools),
                // Read from the Library Folder's Root, so counted against it.
                tally: running.job.map_or_else(Default::default, |job| {
                    self.meter.job(job).tally(Some(&p.resolved.root))
                }),
                chds: p.chds.clone(),
                chd: p.chd.clone(),
            })
            .collect();
        #[cfg_attr(not(feature = "test-seams"), allow(unused_mut))]
        let mut report = stage_select_engine::audit_with(
            &blob,
            &running.resolved.path,
            &Options {
                file: revision.file.clone(),
                confine: Some(&running.resolved.canonical_root),
                workers: running.workers,
                pools: running.pools.as_ref().map(crate::ceilings::JobPools::pools),
                progress,
                evidence: running.evidence,
                reads: Some(&reads),
                tally: running.job.map_or_else(Default::default, |job| {
                    self.meter.job(job).tally(Some(&running.resolved.root))
                }),
                placed: &placed,
            },
        )?;
        #[cfg(feature = "test-seams")]
        crate::amend_report(&mut report);
        let proven = (reads.proven.into_inner()).unwrap_or_else(PoisonError::into_inner);
        if let Some(err) = reads
            .error
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner)
        {
            return Err(err);
        }
        if report.dat_revision.sha256 != revision.sha256 {
            return Err(Error::Io(format!(
                "{}: the blob does not match its SHA-256",
                blob.display()
            )));
        }
        Ok((report, proven))
    }

    /// Deletes the rows of Audits left running by a process that stopped mid-Audit.
    pub(super) fn discard_unfinished_audits(&self) -> Result<usize> {
        self.write(|tx| delete_audits(tx, "status = 'running'", []))
    }

    /// The `stage-select.audit/2` report of a stored Audit, generated from its rows. Refused for one recorded under the
    /// earlier report ([`is_earlier_report`]).
    pub fn report(&self, audit_id: i64) -> Result<Report> {
        self.read(|conn| {
            // One read transaction, so a concurrent prune cannot leave the counts without their rows. It only
            // reads, so ending it by rollback when it drops is enough.
            let tx = conn.unchecked_transaction()?;
            read_report(&tx, audit_id)
        })
    }

    /// The Audits of the Source Set `name`, the latest to finish first.
    pub fn history(&self, name: &str) -> Result<Vec<AuditSummary>> {
        let set = self.read(|c| set_by_name(c, name))?;
        self.source_set_history_by_id(set.id)
    }

    /// The finished Audits of Source Set `id`, newest first, whether it is registered or Unregistered.
    pub fn source_set_history_by_id(&self, id: i64) -> Result<Vec<AuditSummary>> {
        self.read(|c| {
            crate::sets::set_by_id(c, id)?;
            let mut stmt = c.prepare(&format!("{SUMMARY_QUERY} WHERE a.source_set_id = ?1 AND a.status = 'finished' ORDER BY a.finish_seq DESC"))?;
            let rows = stmt.query_map([id], summary_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Every registered Source Set, by name, with its latest finished Audit and its open Repair: what the list of
    /// Source Sets shows, in one read.
    pub fn source_set_summaries(&self) -> Result<Vec<SourceSetSummary>> {
        let sets = self.source_sets()?;
        let mut summaries: Vec<SourceSetSummary> = self.read(|c| {
            let mut folders = crate::folders::bound_folders(c, None)?;
            sets.into_iter()
                .map(|set| {
                    let bound = folders.remove(&set.name).unwrap_or_default();
                    set_summary(c, set, bound)
                })
                .collect()
        })?;
        let roots = self.roots();
        for summary in &mut summaries {
            summary.folder_problem = folder_problem(&roots, &summary.set);
        }
        Ok(summaries)
    }

    /// The Source Set `name`'s row of [`Store::source_set_summaries`], read in one transaction.
    pub fn source_set_summary(&self, name: &str) -> Result<SourceSetSummary> {
        let mut summary = self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let set = crate::sets::set_by_name(&tx, name)?.record;
            let bound = crate::folders::bound_folders(&tx, Some(name))?
                .remove(name)
                .unwrap_or_default();
            set_summary(&tx, set, bound)
        })?;
        summary.folder_problem = folder_problem(&self.roots(), &summary.set);
        Ok(summary)
    }

    /// The summary of the finished Audit `audit_id`, pruned or not.
    pub fn audit(&self, audit_id: i64) -> Result<AuditSummary> {
        self.read(|c| {
            c.query_row(
                &format!("{SUMMARY_QUERY} WHERE a.id = ?1 AND a.status = 'finished'"),
                [audit_id],
                summary_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("no finished audit {audit_id}")))
        })
    }

    /// Up to `limit` of a full Audit's Entries after the one at `after`, in report order, optionally only those with
    /// `finding`. The second value is the position to pass as `after` for the next page, if there may be one.
    pub fn entries(
        &self,
        audit_id: i64,
        after: Option<u64>,
        limit: usize,
        finding: Option<Finding>,
    ) -> Result<(Vec<EntryRow>, Option<u64>)> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            check_full(&tx, audit_id)?;
            check_current_report(&tx, audit_id)?;
            let mut stmt = tx.prepare(&format!(
                "SELECT {ENTRY_COLUMNS}, seq FROM audit_entries
                 WHERE audit_id = ?1 AND seq > ?2 AND (?3 IS NULL OR finding = ?3)
                 ORDER BY seq LIMIT ?4"
            ))?;
            let mut rows = stmt.query(params![
                audit_id,
                after.map_or(-1, |a| a as i64),
                finding.map(Finding::as_str),
                limit as i64 + 1
            ])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                items.push(EntryRow {
                    seq: row.get::<_, i64>(ENTRY_SEQ)? as u64,
                    entry: entry_from_row(row)?,
                });
            }
            Ok(page(items, limit, |e| e.seq))
        })
    }

    /// Calls `f` with each of a full Audit's Entries in report order, in one read transaction, until it returns
    /// false. On a connection of its own, as `f` may take as long as a download's client does.
    pub fn for_each_entry(&self, audit_id: i64, mut f: impl FnMut(EntryRow) -> bool) -> Result<()> {
        self.read_apart(|conn| {
            let tx = conn.unchecked_transaction()?;
            check_full(&tx, audit_id)?;
            check_current_report(&tx, audit_id)?;
            let mut stmt = tx.prepare(&format!(
                "SELECT {ENTRY_COLUMNS}, seq FROM audit_entries WHERE audit_id = ?1 ORDER BY seq"
            ))?;
            let mut rows = stmt.query([audit_id])?;
            while let Some(row) = rows.next()? {
                let entry = EntryRow {
                    seq: row.get::<_, i64>(ENTRY_SEQ)? as u64,
                    entry: entry_from_row(row)?,
                };
                if !f(entry) {
                    break;
                }
            }
            Ok(())
        })
    }

    /// How many Games, besides those Entry `seq` of the full Audit `audit` Counts Towards, list a ROM identical to its
    /// payload ([`IdenticalRoms`]): looked up in its DAT Revision's Ingest index by size and checksums, as the Audit
    /// matched the payload, reading no DAT file. Its payload is the Audit's read of it, while that is the read on record,
    /// or else what the first ROM it lists gives, as for a claim or a CHD. Unknown for an Entry whose payload matched no ROM, a claim that Counts Towards none, and
    /// once the revision's file, and with it its index, is dropped.
    pub fn identical_roms(
        &self,
        audit_id: i64,
        seq: u64,
    ) -> Result<stage_select_api::IdenticalRoms> {
        use stage_select_engine::matched::Payload;
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            check_full(&tx, audit_id)?;
            check_current_report(&tx, audit_id)?;
            let entry = tx
                .query_row(
                    &format!(
                        "SELECT {ENTRY_COLUMNS} FROM audit_entries WHERE audit_id = ?1 AND seq = ?2"
                    ),
                    params![audit_id, seq as i64],
                    |row| Ok(entry_from_row(row)),
                )
                .optional()?
                .ok_or_else(|| Error::NotFound(format!("audit {audit_id} has no entry {seq}")))??;
            let unknown = stage_select_api::IdenticalRoms { other_games: None };
            if !stage_select_engine::matched::matched(entry.finding) {
                return Ok(unknown);
            }
            let (set, revision, header): (i64, i64, Option<String>) = tx.query_row(
                "SELECT source_set_id, dat_revision_id, header_rule FROM audits WHERE id = ?1",
                [audit_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let Some(index) = crate::ingest::index::Index::load(&tx, revision)? else {
                return Ok(unknown);
            };
            let claim = (entry.evidence.as_ref()).is_some_and(|e| e.level == EvidenceLevel::Claim);
            // The Audit's read of it, while that is the read on record: every checksum it had, where a DAT ROM may
            // give only some.
            let header = header.as_deref().and_then(HeaderRule::named);
            let stamps: std::collections::HashMap<String, FileStamp> =
                (crate::repairs::audit_stamp(&tx, audit_id, &entry.path)?.into_iter())
                    .map(|stamp| (entry.path.clone(), stamp))
                    .collect();
            let paths = std::collections::BTreeSet::from([entry.path.as_str()]);
            let reads = payloads_as_stamped(&tx, set, paths, &stamps, header)?;
            let read = read_of(&reads, &entry);
            let payload = match (read, entry.roms.first()) {
                (Some(read), _) => Some(read),
                (None, Some(listed)) => {
                    let rom = match index.game_index(&tx, &listed.game)? {
                        Some(game) => index.rom_named(&tx, game, &listed.name)?,
                        None => None,
                    };
                    rom.map(|rom| match (rom.disk, claim) {
                        (true, _) => Payload::Disk {
                            sha1: rom.sha1.map(String::from).unwrap_or_default(),
                        },
                        (false, true) => Payload::Claim {
                            size: rom.size,
                            crc: rom.crc.map(String::from).unwrap_or_default(),
                        },
                        (false, false) => Payload::Read {
                            size: rom.size,
                            crc: rom.crc.map(String::from),
                            md5: rom.md5.map(String::from),
                            sha1: rom.sha1.map(String::from),
                            sha256: rom.sha256.map(String::from),
                        },
                    })
                }
                (None, None) => None,
            };
            let Some(payload) = payload else {
                return Ok(unknown);
            };
            let candidates = match &payload {
                Payload::Disk { sha1 } => index.disks_with_sha1(&tx, sha1)?,
                Payload::Read { size, crc, .. } => {
                    index.candidates(&tx, *size, crc.as_deref().unwrap_or_default())?
                }
                Payload::Claim { size, crc } => index.candidates(&tx, *size, crc)?,
            };
            let counted: HashSet<&str> = entry.roms.iter().map(|r| r.game.as_str()).collect();
            let mut games = std::collections::BTreeSet::new();
            for rom in candidates.iter().filter(|rom| payload.is(rom)) {
                games.insert(rom.game);
            }
            let mut others = 0;
            for game in games {
                let name = index.game_name(&tx, game)?.unwrap_or_default();
                others += u64::from(!counted.contains(name.as_str()));
            }
            Ok(stage_select_api::IdenticalRoms {
                other_games: Some(others),
            })
        })
    }

    /// Up to `limit` of a full Audit's Game Statuses after the one at `after`, like [`Store::entries`].
    pub fn games(
        &self,
        audit_id: i64,
        after: Option<u64>,
        limit: usize,
        status: Option<GameStatus>,
    ) -> Result<(Vec<GameRow>, Option<u64>)> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            check_full(&tx, audit_id)?;
            let mut stmt = tx.prepare(&format!(
                "SELECT {GAME_COLUMNS}, seq FROM audit_games
                 WHERE audit_id = ?1 AND seq > ?2 AND (?3 IS NULL OR status = ?3)
                 ORDER BY seq LIMIT ?4"
            ))?;
            let mut rows = stmt.query(params![
                audit_id,
                after.map_or(-1, |a| a as i64),
                status.map(GameStatus::as_str),
                limit as i64 + 1
            ])?;
            let mut items = Vec::new();
            while let Some(row) = rows.next()? {
                items.push(GameRow {
                    seq: row.get::<_, i64>(GAME_SEQ)? as u64,
                    game: game_from_row(row)?,
                });
            }
            Ok(page(items, limit, |g| g.seq))
        })
    }

    /// The Source Set `name`'s latest finished Audit, read in one transaction with its Games and Entries: `game` is
    /// called with each Game's name and Game Status, then `entry` with each Entry in report order. One snapshot, so a
    /// newer Audit finishing meanwhile, and pruning this one, can't refuse or split the read. None before its first
    /// Audit, or once it is unregistered.
    pub fn latest_audit_rows(
        &self,
        name: &str,
        mut game: impl FnMut(&str, GameStatus),
        mut entry: impl FnMut(EntryRow),
    ) -> Result<Option<AuditSummary>> {
        self.read(|conn| {
            let tx = conn.unchecked_transaction()?;
            let Some(latest) = tx
                .query_row(
                    &format!(
                        "{SUMMARY_QUERY} WHERE s.name = ?1 AND s.unregistered_at IS NULL
                         AND a.status = 'finished' ORDER BY a.finish_seq DESC LIMIT 1"
                    ),
                    [name],
                    summary_from_row,
                )
                .optional()?
            else {
                return Ok(None);
            };
            check_full(&tx, latest.id)?;
            let mut stmt =
                tx.prepare("SELECT name, status FROM audit_games WHERE audit_id = ?1")?;
            let mut rows = stmt.query([latest.id])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                let status: String = row.get(1)?;
                game(
                    &name,
                    GameStatus::parse(&status).ok_or_else(|| corrupt(&status))?,
                );
            }
            let mut stmt = tx.prepare(&format!(
                "SELECT {ENTRY_COLUMNS}, seq FROM audit_entries WHERE audit_id = ?1 ORDER BY seq"
            ))?;
            let mut rows = stmt.query([latest.id])?;
            while let Some(row) = rows.next()? {
                entry(EntryRow {
                    seq: row.get::<_, i64>(ENTRY_SEQ)? as u64,
                    entry: entry_from_row(row)?,
                });
            }
            Ok(Some(latest))
        })
    }

    /// Prunes the Source Set's full Audits beyond the latest `keep` to finish to their summary rows, except any
    /// cited as provenance. The latest Audit is always kept.
    fn prune(&self, set_id: i64, keep: usize) -> Result<Vec<i64>> {
        self.write(|tx| {
            let mut stmt = tx.prepare(
                "SELECT id, EXISTS (SELECT 1 FROM audit_citations c WHERE c.audit_id = a.id)
                 FROM audits a
                 WHERE source_set_id = ?1 AND status = 'finished' AND pruned_at IS NULL
                 ORDER BY finish_seq DESC",
            )?;
            let full = stmt
                .query_map([set_id], |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let pruned: Vec<i64> = full
                .into_iter()
                .skip(keep.max(1))
                .filter(|(_, cited)| !cited)
                .map(|(id, _)| id)
                .collect();
            let at = now();
            for id in &pruned {
                tx.execute("DELETE FROM audit_entries WHERE audit_id = ?1", [id])?;
                tx.execute("DELETE FROM audit_games WHERE audit_id = ?1", [id])?;
                tx.execute("DELETE FROM audit_stamps WHERE audit_id = ?1", [id])?;
                tx.execute("DELETE FROM audit_claim_stamps WHERE audit_id = ?1", [id])?;
                tx.execute(
                    "UPDATE audits SET pruned_at = ?1 WHERE id = ?2",
                    params![at, id],
                )?;
            }
            Ok(pruned)
        })
    }
}

/// Keeps the first `limit` items; the cursor is the last kept item's position when more followed.
fn page<T>(mut items: Vec<T>, limit: usize, seq: impl Fn(&T) -> u64) -> (Vec<T>, Option<u64>) {
    let more = items.len() > limit;
    items.truncate(limit);
    let next = if more { items.last().map(seq) } else { None };
    (items, next)
}

/// Refuses an Audit that is not finished or whose Entries were pruned.
/// `set` with its latest finished Audit, its open Repair and `library_folders`, the folders bound to it.
fn set_summary(
    c: &Connection,
    set: stage_select_api::SourceSetRecord,
    library_folders: Vec<stage_select_api::BoundFolder>,
) -> Result<SourceSetSummary> {
    let latest = c
        .prepare_cached(&format!(
            "{SUMMARY_QUERY} WHERE s.name = ?1 AND s.unregistered_at IS NULL AND a.status = 'finished'
             ORDER BY a.finish_seq DESC LIMIT 1"
        ))?
        .query_row([&set.name], summary_from_row)
        .optional()?;
    let repair = open_repair(c, &set.name, latest.as_ref().map(|a| a.id))?;
    Ok(SourceSetSummary {
        set,
        latest,
        repair,
        outside_coverage: None,
        covered_entries: None,
        coverage_unavailable: false,
        folder_problem: None,
        library_folders,
    })
}

/// Why `set`'s folder can't be used now, in the words its Audit is refused with: a part of its path below its Root is
/// a symlink, or the folder is gone. `None` when it resolves.
fn folder_problem(
    roots: &crate::roots::Roots,
    set: &stage_select_api::SourceSetRecord,
) -> Option<String> {
    match resolve(roots, &set.root, &set.path) {
        Ok(_) => None,
        Err(Error::Refused(why)) => Some(why),
        Err(e) => Some(e.to_string()),
    }
}

fn check_full(c: &Connection, audit_id: i64) -> Result<()> {
    let pruned: Option<bool> = c
        .query_row(
            "SELECT pruned_at IS NOT NULL FROM audits WHERE id = ?1 AND status = 'finished'",
            [audit_id],
            |r| r.get(0),
        )
        .optional()?;
    match pruned {
        None => Err(Error::NotFound(format!("no finished audit {audit_id}"))),
        Some(true) => Err(Error::Refused(format!(
            "audit {audit_id} was pruned; only its summary is kept"
        ))),
        Some(false) => Ok(()),
    }
}

/// Why the report or the Entries of Audit `audit`, recorded under the earlier report, are refused.
pub(crate) fn earlier_report(audit: i64) -> String {
    format!(
        "an earlier version of Stage Select made audit {audit}, whose entries list every ROM their payload matches, \
         so this version doesn't show it; audit the source set again"
    )
}

/// Why `doing` (build, repair) is refused for Source Set `set` while its latest Audit is an earlier version's.
pub(crate) fn audit_again_before(set: &str, doing: &str) -> String {
    format!(
        "an earlier version of Stage Select made the latest audit of source set {set}; audit it again before you \
         {doing}"
    )
}

/// Whether Audit `audit` was recorded under the earlier report (migration 20): its Entries list every ROM their
/// payload matched, where an Audit's now list only what each Counts Towards.
pub(crate) fn is_earlier_report(c: &Connection, audit: i64) -> Result<bool> {
    Ok(c.query_row(
        "SELECT earlier_report FROM audits WHERE id = ?1",
        [audit],
        |r| r.get(0),
    )?)
}

/// Refuses Audit `audit` when it was recorded under the earlier report ([`is_earlier_report`]).
fn check_current_report(c: &Connection, audit: i64) -> Result<()> {
    match is_earlier_report(c, audit)? {
        true => Err(Error::Refused(earlier_report(audit))),
        false => Ok(()),
    }
}

pub(super) fn check_blob_present(revision: &DatRevisionRecord) -> Result<()> {
    if revision.blob_present {
        return Ok(());
    }
    Err(Error::Refused(format!(
        "DAT revision {} of {} is no longer kept; import its file ({}) again to restore it",
        revision.sha256, revision.dat, revision.file
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_content_sha256_frames_each_field_by_its_length() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE audits (id INTEGER PRIMARY KEY, dat_revision_id INTEGER NOT NULL);
             CREATE TABLE audit_entries (audit_id INTEGER, seq INTEGER, path TEXT, member TEXT, finding TEXT,
                 roms TEXT, named_game TEXT, named_rom TEXT, reason TEXT, header_bytes INTEGER);
             CREATE TABLE audit_games (audit_id INTEGER, seq INTEGER, name TEXT, status TEXT, missing_roms TEXT,
                 claimed_roms TEXT, warnings TEXT, available_elsewhere TEXT);
             INSERT INTO audits VALUES (1, 9);
             INSERT INTO audit_entries VALUES
                 (1, 1, 'b.zip', NULL, 'unknown', '[]', NULL, NULL, 'no game has it', NULL),
                 (1, 0, 'a.zip', 'a.bin', 'matched', '[\"a.bin\"]', 'A', 'a.bin', NULL, 512);
             INSERT INTO audit_games VALUES
                 (1, 0, 'A', 'complete', '[]', '[]', '[]', '[]'),
                 (1, 1, 'B', 'missing', '[\"b.bin\"]', '[]', '[\"w\"]', '[\"e\"]');",
        )
        .unwrap();
        let content = content_sha256(&c, 1).unwrap();
        assert_eq!(
            content,
            "4f071dd526ee351ce07cfba8972cc7ab785bffc2c75a93b2e29a44db99b8691e"
        );

        // Where it was found, and where else a missing ROM is, change nothing (#385), and nor do the ROMs an Entry
        // lists, which an Audit under the earlier report listed in full (#499).
        c.execute_batch(
            "UPDATE audit_entries SET path = 'placed/' || path, member = NULL, roms = '[]';
             UPDATE audit_games SET available_elsewhere = '[]';",
        )
        .unwrap();
        assert_eq!(content_sha256(&c, 1).unwrap(), content);
    }

    /// A store with keep = 1 and one Source Set `Test` in a Root, bound to an imported DAT.
    fn store_with_a_set() -> (tempfile::TempDir, Store) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("sets");
        std::fs::create_dir_all(root.join("Test")).unwrap();
        let dat = tmp.path().join("Test.dat");
        std::fs::write(
            &dat,
            "<datafile><header><name>Test</name><version>1</version></header></datafile>",
        )
        .unwrap();
        let store = Store::open(&tmp.path().join("store")).unwrap();
        store
            .register_root(
                &stage_select_api::roots::RootSpec::new("sets", &root),
                "test",
            )
            .unwrap();
        store
            .update_settings(
                &stage_select_api::settings::SettingsUpdate {
                    retention: Some(stage_select_api::settings::Retention {
                        audits_keep: 1,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                "Operator",
            )
            .unwrap();
        store.import_dat(&dat, None).unwrap();
        store
            .add_source_set("sets", "Test", "unknown-logiqx/Test")
            .unwrap();

        (tmp, store)
    }

    #[test]
    fn the_latest_audit_is_the_last_to_finish_and_is_never_pruned_by_its_own_completion() {
        let (_tmp, store) = store_with_a_set();
        let first = store
            .begin_audit("Test", None, AuditEvidence::Incremental)
            .unwrap();
        let second = store
            .begin_audit("Test", None, AuditEvidence::Incremental)
            .unwrap();
        let (first_id, second_id) = (first.id, second.id);
        store.complete_audit(second, None).unwrap();
        let completed = store.complete_audit(first, None).unwrap();

        assert_eq!(completed.id, first_id);
        let history = store.history("Test").unwrap();
        assert_eq!(
            history.iter().map(|a| (a.id, a.pruned)).collect::<Vec<_>>(),
            vec![(first_id, false), (second_id, true)],
            "the Audit that finished last is the latest"
        );
        assert!(store.report(first_id).is_ok());
        let set = &store.source_sets().unwrap()[0];
        let last = set.last_verified_against.as_ref().unwrap();
        assert_eq!(last.finished_at, history[0].finished_at);
    }

    #[test]
    fn a_finished_audits_report_survives_another_audit_pruning_it_before_its_own_pruning() {
        let (_tmp, store) = store_with_a_set();
        let first = store
            .begin_audit("Test", None, AuditEvidence::Incremental)
            .unwrap();
        let second = store
            .begin_audit("Test", None, AuditEvidence::Incremental)
            .unwrap();
        let (first_id, set_id) = (first.id, first.set_id);

        let finished = store.finish(first, None).unwrap();
        store.complete_audit(second, None).unwrap();
        store
            .prune(set_id, store.settings().unwrap().retention.audits_keep)
            .unwrap();

        assert_eq!(finished.id, first_id);
        assert_eq!(finished.report.dat_revision.name, "Test");
        assert!(
            store.history("Test").unwrap()[1].pruned,
            "the other Audit finished later and pruned it"
        );
        assert!(matches!(store.report(first_id), Err(Error::Refused(_))));
    }

    #[test]
    fn pruning_an_audit_deletes_the_stamps_it_read() {
        let (tmp, store) = store_with_a_set();
        std::fs::write(tmp.path().join("sets/Test/readme.txt"), b"hello").unwrap();
        let first = store
            .audit_source_set("Test", None, AuditEvidence::Full)
            .unwrap();
        let second = store
            .audit_source_set("Test", None, AuditEvidence::Full)
            .unwrap();

        let stamps = |id: i64| -> i64 {
            store
                .read(|c| {
                    Ok(c.query_row(
                        "SELECT COUNT(*) FROM audit_stamps WHERE audit_id = ?1",
                        [id],
                        |r| r.get(0),
                    )?)
                })
                .unwrap()
        };
        assert!(store.audit(first.id).unwrap().pruned);
        assert_eq!(stamps(first.id), 0);
        assert_eq!(stamps(second.id), 1);
    }
}
