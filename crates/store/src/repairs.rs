//! Repairing a Source Set: a Change Plan proposed from its latest Audit, on Payload Evidence only, and from assessed
//! items of Ingest Folders, carried out once you approve it. A repair writes only to a Source Set its Root lets it
//! write to, found writable when it runs, with this store's marker, which the first approved repair writes.
//!
//! Every change is a step recorded as a durable intent with the approval, before anything changes, and advanced
//! before each change, so that recovery rolls it forward from where it stopped. A Game is written to a staged name
//! recorded first, checked against the DAT, and published by a rename that never replaces anything, only once each
//! file it reads or displaces is kept aside, by one rename that never replaces anything, into the Source Set's kept
//! files: nothing in a Source Set is deleted, except kept files you approve deleting. A Game filled from an Ingest
//! Folder is moved with the one move out of an Ingest Folder there is.

pub(crate) mod deletion;
pub(crate) mod planning;
pub(crate) mod restore;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use rustix::fs::{Access, AtFlags, FileType};
use stage_select_api::build::{Approval, ExpectedRom, FileStat, MARKER, Marker, kept_name};
use stage_select_api::ingest::FolderEntry;
use stage_select_api::lifecycle::RegistrationKind;
use stage_select_api::planning::PlanStep;
use stage_select_api::repair::{
    KeptFileReviewed, LeftIncomplete, PlanRepair, PlannedStep, RepairChoice, RepairKind,
    RepairOutcome, RepairPlan, RepairPlanContent, RepairRom, RepairStep, SeenFile, SourceSetMarker,
};
use stage_select_api::storage::{StorageScope, placed_path, release_of, split_placed};
use stage_select_api::{AuditEvidence, Job, JobKind, JobState, OpenRepair, Workers};
use stage_select_engine::build::{
    FromSource, copy_members, repack_sources, verify, verify_as_stamped, verify_loose,
    verify_loose_stamped, write_loose, write_loose_members,
};
use stage_select_engine::dat::Dat;
use stage_select_engine::matched::Matches;
use stage_select_engine::meter::{Interruptible, Tally};
use stage_select_engine::{FileStamp, Progress};

use crate::builds::{sha256_of, still_sha256};
use crate::checks::Seen;
use crate::folder_dir::{
    FolderDir, Identity, create_staged, ctime_ns, file_stat, parent_made, parent_of,
    remove_emptied, staged_name,
};
use crate::folders::{
    MARKER_LIMIT, MARKER_NEW, check_marker, folder_by_id, open_folder, open_writable_folder,
    store_id,
};
use crate::ingest::OwedAudits;
use crate::ingest::fill_candidates;
use crate::ingest::moves::{Destination, Move};
use crate::jobs::{finish_running, job_by_id};
use crate::kept::{
    Scope, kept_found, name_key, open_area_deleting, open_retention, settle_dir_temps, unique,
};
use crate::plan_meter::PlanMeter;
use crate::plans::returns::{bytes, rounded};
use crate::plans::{json, to_json};
use crate::sets::{set_by_id, set_by_name};
use crate::{Error, Fault, Result, Store, now};
use planning::base_name;

/// What a Source Set's marker must be for a repair to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerRule {
    /// This store's marker for the Source Set.
    Required,
    /// This store's marker, or none yet: the first repair writes it.
    Creating,
}

/// Why a Root does not let a repair write to Source Set `set`.
fn not_writable(set: &str, root: &str) -> String {
    format!(
        "Stage Select may not change source set {set}, in read-only root {root}. Turn on \"Stage Select may change \
         this source set\" on its overview, and propose the repair again"
    )
}

enum MarkerFound {
    Absent,
    Unreadable(String),
    Present(SourceSetMarker),
}

fn read_set_marker(dir: &FolderDir) -> MarkerFound {
    match dir.read(MARKER, MARKER_LIMIT) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => MarkerFound::Absent,
        Err(e) => MarkerFound::Unreadable(e.to_string()),
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(marker) => MarkerFound::Present(marker),
            Err(e) => MarkerFound::Unreadable(e.to_string()),
        },
    }
}

/// Checks, through `dir`, that the Source Set's marker is `expected`, or, under [`MarkerRule::Creating`], absent.
fn check_set_marker(
    dir: &FolderDir,
    expected: &SourceSetMarker,
    rule: MarkerRule,
) -> std::result::Result<(), String> {
    let path = dir.path().display();
    match read_set_marker(dir) {
        MarkerFound::Present(marker) if marker == *expected => dir.close_state(expected),
        MarkerFound::Absent if rule == MarkerRule::Creating => Ok(()),
        MarkerFound::Present(marker) if marker.store != expected.store => Err(format!(
            "{path}: its .stage-select marker is from another store; is this the right folder, or the right mount? \
             Nothing in it was changed"
        )),
        MarkerFound::Present(marker) => Err(format!(
            "{path}: its .stage-select marker is for source set {}, not {}; is this the right mount? Nothing in it \
             was changed",
            marker.source_set, expected.source_set
        )),
        MarkerFound::Absent => Err(format!(
            "{path}: its .stage-select marker, which its first repair wrote, is gone; is its share mounted? Nothing \
             in it was changed"
        )),
        MarkerFound::Unreadable(e) => Err(format!(
            "{path}: its .stage-select marker cannot be read ({e}); nothing in it was changed"
        )),
    }
}

/// Opens Source Set `set` for a repair to write to: only when its Root lets a repair write to it, the folder is
/// found writable now, and its marker is as `rule` says.
pub(crate) fn open_repairable(
    store: &Store,
    roots: &crate::roots::Roots,
    set: i64,
    rule: MarkerRule,
) -> Result<std::result::Result<FolderDir, String>> {
    let row = store.read(|c| set_by_id(c, set))?;
    let record = &row.record;
    let Some(root) = roots.root(&record.root) else {
        return Ok(Err(format!("there is no root {}", record.root)));
    };
    if !root.may_write(&record.path) {
        return Ok(Err(not_writable(&record.name, &record.root)));
    }
    let dir = match FolderDir::open_in(root, &record.path) {
        Ok(dir) => dir,
        Err(e) => return Ok(Err(e.to_string())),
    };
    if let Err(e) = rustix::fs::accessat(&dir, ".", Access::WRITE_OK, AtFlags::EACCESS) {
        return Ok(Err(format!(
            "{}: Stage Select cannot write to it ({e}); nothing in it was changed",
            dir.path().display()
        )));
    }
    let expected = SourceSetMarker {
        store: store.read(store_id)?,
        source_set: set,
    };
    Ok(check_set_marker(&dir, &expected, rule).map(|()| dir))
}

/// Every entry under `dir` but Stage Select's own, by path relative to it, and the regular files among them as seen.
/// `walked` is called as each regular file is seen.
// `st_nlink` is narrower than u64 on some platforms.
#[allow(clippy::unnecessary_cast)]
fn walk(
    dir: &FolderDir,
    walked: &dyn Fn(),
) -> io::Result<(Vec<FolderEntry>, BTreeMap<String, Seen>)> {
    fn visit(
        dir: &FolderDir,
        prefix: &str,
        entries: &mut Vec<FolderEntry>,
        files: &mut BTreeMap<String, Seen>,
        walked: &dyn Fn(),
    ) -> io::Result<()> {
        for (name, _) in dir.entries()? {
            if stage_select_engine::is_own_entry(&name) {
                continue;
            }
            let Some(st) = dir.stat(&name)? else {
                continue;
            };
            let rel = format!("{prefix}{name}");
            let seen = Seen::of(&st);
            entries.push(FolderEntry {
                name: rel.clone(),
                identity: seen.identity.into(),
                file: seen.file.clone(),
                ctime_ns: seen.ctime_ns,
                nlink: st.st_nlink as u64,
            });
            match FolderDir::kind(&st) {
                FileType::RegularFile => {
                    walked();
                    files.insert(rel, seen);
                }
                FileType::Directory => {
                    visit(&dir.sub(&name)?, &format!("{rel}/"), entries, files, walked)?
                }
                _ => {}
            }
        }
        Ok(())
    }
    let (mut entries, mut files) = (Vec::new(), BTreeMap::new());
    visit(dir, "", &mut entries, &mut files, walked)?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((entries, files))
}

/// [`walk`] of Source Set `set`'s folder `dir`, with each recorded file of its Placed Games still there, as seen in
/// the Library Folder holding it and named by its path in the Source Set's Audits. `walked` is called as each regular
/// file is seen.
// `st_nlink` is narrower than u64 on some platforms.
#[allow(clippy::unnecessary_cast)]
fn walk_with_placed(
    store: &Store,
    roots: &crate::roots::Roots,
    set: i64,
    dir: &FolderDir,
    walked: &dyn Fn(),
) -> Result<(Vec<FolderEntry>, BTreeMap<String, Seen>)> {
    let (mut entries, mut files) = walk(dir, walked).map_err(io_err)?;
    let placed = store.read(|c| crate::placements::placed_files_of(c, set))?;
    let mut dirs = BTreeMap::new();
    for file in placed {
        let folder = match dirs.entry(file.library_folder) {
            std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
            std::collections::btree_map::Entry::Vacant(at) => {
                let row = store.read(|c| folder_by_id(c, file.library_folder))?;
                let opened = match open_folder(roots, &row.root, &row.path) {
                    Ok(opened) => Some(opened),
                    // A folder deleted holds none of its files.
                    Err(_)
                        if store.read(|c| {
                            crate::recreate::deleted(c, roots, file.library_folder)
                        })? =>
                    {
                        None
                    }
                    Err(e) => {
                        return Err(Error::Refused(format!(
                            "play library folder {}/{}, which holds placed games of the source set, can't be \
                             opened: {e}",
                            row.root, row.path
                        )));
                    }
                };
                at.insert(opened)
            }
        };
        let Some(folder) = folder else {
            continue;
        };
        let Some(st) = folder.stat(&file.path).map_err(io_err)? else {
            continue;
        };
        let name = placed_path(file.library_folder, &file.path);
        let seen = Seen::of(&st);
        entries.push(FolderEntry {
            name: name.clone(),
            identity: seen.identity.into(),
            file: seen.file.clone(),
            ctime_ns: seen.ctime_ns,
            nlink: st.st_nlink as u64,
        });
        if FolderDir::kind(&st) == FileType::RegularFile {
            walked();
            files.insert(name, seen);
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((entries, files))
}

/// The Library Folders holding Placed Games whose files the steps of `content` read, write, rename or keep aside.
pub(crate) fn placed_folders(content: &RepairPlanContent) -> BTreeSet<i64> {
    content
        .steps
        .iter()
        .flat_map(|s| match &s.step {
            RepairStep::Keep { path, .. } => vec![path.as_str()],
            RepairStep::Rename { from, to, .. } => vec![from.as_str(), to.as_str()],
            RepairStep::Build {
                target, sources, ..
            } => std::iter::once(target.as_str())
                .chain(sources.keys().map(String::as_str))
                .collect(),
            RepairStep::Publish { target, .. } | RepairStep::Fill { target, .. } => {
                vec![target.as_str()]
            }
            RepairStep::Delete { .. } => Vec::new(),
        })
        .filter_map(|path| split_placed(path).map(|(folder, _)| folder))
        .collect()
}

/// Why the steps of `content` can't be carried out as planned: one that deletes a Placed Game's file, or writes or
/// renames a file from one folder into another, Library Folder or Source Set. None when every step can.
fn unplaceable(content: &RepairPlanContent) -> Option<String> {
    let folder = |path: &str| split_placed(path).map(|(folder, _)| folder);
    content.steps.iter().find_map(|s| {
        let placed = match &s.step {
            RepairStep::Build {
                target, sources, ..
            } => sources.keys().any(|p| folder(p) != folder(target)),
            RepairStep::Delete { path, .. } => folder(path).is_some(),
            RepairStep::Rename { from, to, .. } => folder(from) != folder(to),
            RepairStep::Publish { .. } | RepairStep::Keep { .. } | RepairStep::Fill { .. } => false,
        };
        placed.then(|| {
            format!(
                "{}: a repair can't do that to a placed game",
                s.step.describe()
            )
        })
    })
}

/// Opens Library Folder `folder`, holding Placed Games a repair reads, writes, renames or keeps aside, for it to write
/// to: only while its Root is writable and its marker is this store's for it at its build generation, and nothing
/// else changes it now.
fn open_placed(
    store: &Store,
    roots: &crate::roots::Roots,
    folder: i64,
) -> Result<std::result::Result<FolderDir, String>> {
    let (row, store_id, busy) = store.read(|c| {
        let mut busy = crate::lifecycle::library_folder_work(c, folder)?;
        let moving: Option<i64> = c
            .query_row(
                "SELECT id FROM library_folder_moves
                 WHERE folder_id = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL",
                [folder],
                |r| r.get(0),
            )
            .optional()?;
        if moving.is_some() {
            busy.push("its move is not finished".into());
        }
        Ok((folder_by_id(c, folder)?, store_id(c)?, busy))
    })?;
    let label = format!("play library folder {}/{}", row.root, row.path);
    if let Some(why) = busy.first() {
        return Ok(Err(format!("{label}: {why}")));
    }
    let dir = match open_writable_folder(roots, &row.root, &row.path) {
        Ok(dir) => dir,
        Err(why) => return Ok(Err(format!("{label}: {why}"))),
    };
    let expected = Marker {
        store: store_id,
        folder,
        generation: row.generation,
    };
    Ok(check_marker(&dir, &expected).map(|()| dir))
}

/// Where a repair step that carries a file across filesystems records its [`crate::carry::Intent`]: on its own row.
struct StepCarry<'a> {
    store: &'a Store,
    step: i64,
    seq: u32,
}

impl crate::carry::Intents for StepCarry<'_> {
    fn load(&self) -> Result<crate::carry::Intent> {
        self.store.read(|c| {
            Ok(c.query_row(
                "SELECT copy_staged, copy_dev, copy_ino, copy_sha256, copy_slot, copy_ctime_ns FROM repair_steps
                 WHERE id = ?1",
                [self.step],
                |r| {
                    let staged_id = match (r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?) {
                        (Some(dev), Some(ino)) => Some(Identity::from_sql(dev, ino)),
                        _ => None,
                    };
                    Ok(crate::carry::Intent {
                        staged: r.get(0)?,
                        staged_id,
                        sha256: r.get(3)?,
                        slot: r.get(4)?,
                        moved_ctime: r
                            .get::<_, Option<String>>(5)?
                            .and_then(|ns| ns.parse().ok()),
                    })
                },
            )?)
        })
    }

    fn setting_aside(&self) {
        self.store
            .fault_point(Fault::RepairCarrySettingAside(self.seq));
    }

    fn moved(&self) {
        self.store.fault_point(Fault::RepairCarryMoved(self.seq));
    }

    fn verifying(&self) {
        self.store.fault_point(Fault::RepairCarryChecking(self.seq));
    }

    fn save(&self, intent: &crate::carry::Intent) -> Result<()> {
        let (dev, ino) = intent.staged_id.map(Identity::to_sql).unzip();
        self.store.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET copy_staged = ?2, copy_dev = ?3, copy_ino = ?4, copy_sha256 = ?5,
                     copy_slot = ?6, copy_ctime_ns = ?7
                 WHERE id = ?1",
                params![
                    self.step,
                    intent.staged,
                    dev,
                    ino,
                    intent.sha256,
                    intent.slot,
                    intent.moved_ctime.map(|ns| ns.to_string())
                ],
            )?;
            Ok(())
        })
    }
}

/// Whether repair step `step` has begun to carry a file across filesystems, by a copy.
fn carrying(store: &Store, step: i64) -> Result<bool> {
    store.read(|c| {
        Ok(c.query_row(
            "SELECT copy_staged IS NOT NULL FROM repair_steps WHERE id = ?1",
            [step],
            |r| r.get(0),
        )?)
    })
}

fn seen_file(seen: &Seen) -> SeenFile {
    SeenFile {
        identity: seen.identity.into(),
        file: seen.file.clone(),
        ctime_ns: seen.ctime_ns,
    }
}

fn seen_of(seen: &SeenFile) -> Seen {
    Seen {
        identity: seen.identity.into(),
        file: seen.file.clone(),
        ctime_ns: seen.ctime_ns,
    }
}

/// Whether `name` in `dir` is, without following a symlink, the regular file `seen`, unchanged.
fn is_seen(dir: &FolderDir, name: &str, seen: &Seen) -> io::Result<bool> {
    Ok(matches!(dir.stat(name)?, Some(st)
        if FolderDir::kind(&st) == FileType::RegularFile && Seen::of(&st) == *seen))
}

/// Whether `name` in `dir`, opened without following a symlink, is still the file `seen` and is valid TorrentZip
/// holding exactly `roms`, each payload hashed again; or, `loose`, exactly the one ROM of `roms`.
fn holds_exactly(
    dir: &FolderDir,
    name: &str,
    seen: &Seen,
    roms: &[ExpectedRom],
    loose: bool,
    tally: &Tally,
) -> io::Result<std::result::Result<(), String>> {
    let file = dir.open_file(name)?;
    if Seen::of(&rustix::fs::fstat(&file)?) != *seen {
        return Ok(Err("it changed while it was opened".into()));
    }
    Ok(checks_as(&file, roms, loose, tally))
}

/// Whether `file` is exactly `roms` as stored: valid TorrentZip holding them, or, `loose`, the one ROM of them. What
/// is read back to check it is counted to `tally`, of the Root `file` is in.
fn checks_as(
    file: &File,
    roms: &[ExpectedRom],
    loose: bool,
    tally: &Tally,
) -> std::result::Result<(), String> {
    match (loose, roms) {
        (false, _) => verify(file, roms, tally),
        (true, [rom]) => verify_loose(file, rom, tally),
        (true, _) => Err("a loose file is one ROM".into()),
    }
}

/// As [`checks_as`], and the SHA-256 of `file` whole, hashed in the same pass that checks it: so that a file written is
/// checked and stamped by one read.
fn checks_stamped(
    file: &File,
    roms: &[ExpectedRom],
    loose: bool,
    tally: &Tally,
) -> std::result::Result<String, String> {
    verify_as_stamped(file, roms, loose, tally).map(|(sha, _)| sha)
}

/// Why Rename source `from`, which is `name` in `dir`, can't be renamed: it is not the file the plan saw (`in_place`
/// false), or no longer reads as exactly `roms`. None when it can be. The plan saw it exactly as its Audit read it,
/// change time included, so that read stands for its payloads while a descriptor opened on it now finds it still
/// exactly that; a TorrentZip's headers are checked again, as the plan read only its directory. Only a rename a stop
/// cut short, `resumed`, reads it all again (ADR 0024).
fn source_changed(
    (dir, name): (&FolderDir, &str),
    (in_place, resumed): (bool, bool),
    from: &str,
    (seen, roms, loose): (&Seen, &[ExpectedRom], bool),
    tally: &Tally,
) -> Result<Option<String>> {
    if !in_place {
        return Ok(Some(format!("{from} changed since the plan was made")));
    }
    if !resumed {
        let file = dir.open_file(name).map_err(io_err)?;
        let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
        if Seen::of(&st) != *seen {
            return Ok(Some(format!("{from} changed since the plan was made")));
        }
        // The plan checked a TorrentZip's central directory alone; its local headers are checked here, without
        // reading a payload, so a ZIP that is not TorrentZip is never renamed into place as one.
        if !loose
            && let Err(e) =
                stage_select_engine::torrentzip::validate(&mut io::BufReader::new(&file))
        {
            return Ok(Some(format!("{from} is not valid TorrentZip: {e}")));
        }
        return Ok(None);
    }
    Ok(holds_exactly(dir, name, seen, roms, loose, tally)
        .map_err(io_err)?
        .err()
        .map(|why| format!("{from} no longer reads as the audit found it: {why}")))
}

/// Whether `path` of the repair `r` is still, without following a symlink, the file `seen`.
fn still_seen(r: &Repairing, path: &str, seen: &Seen) -> Result<bool> {
    let Ok((base, rel)) = r.locate(path) else {
        return Ok(false);
    };
    let Ok((parent, name)) = parent_of(base, rel) else {
        return Ok(false);
    };
    is_seen(parent.as_ref().unwrap_or(base), name, seen).map_err(io_err)
}

/// Whether `name` in `dir` is, without following a symlink, the regular file `id`.
fn is_file(dir: &FolderDir, name: &str, id: Identity) -> io::Result<bool> {
    Ok(matches!(dir.stat(name)?, Some(st)
        if FolderDir::kind(&st) == FileType::RegularFile && Identity::of(&st) == id))
}

fn undeleted(dir: &FolderDir, staged_name: &str) -> String {
    format!(
        "{}/{staged_name}, a file Stage Select staged and won't use, could not be deleted; it was left where it is",
        dir.path().display()
    )
}

/// How a Root with `free` bytes free falls short of `needs`, if it does, or why its free space can't be read.
pub(crate) fn short_of(free: Result<u64>, needs: u64) -> Option<String> {
    match free {
        Ok(free) if free >= needs => None,
        Ok(free) => Some(format!("it has {} free", bytes(free))),
        Err(e) => Some(format!("its free space can't be read ({e})")),
    }
}

/// The space a plan that releases placed CHDs needs in `root`, to set them aside there.
fn space_to_release(needs: u64, root: &str) -> String {
    format!(
        "setting aside the placed CHDs this plan takes out of your play library needs up to {} free in root {root}",
        bytes(needs)
    )
}

fn io_err(e: io::Error) -> Error {
    Error::Io(e.to_string())
}

fn digest(content: &RepairPlanContent) -> String {
    let bytes = serde_json::to_vec(content).expect("a plan always serializes");
    stage_select_engine::sha256_hex(&bytes)
}

const PLAN_QUERY: &str = "SELECT id, digest, created_at, content, approved_digest, approved_by, approved_at, \
     finished_at, outcomes, recovery_error, audit_job_id, audit_owed, audit_error, \
     (SELECT max(j.id) FROM jobs j WHERE j.repair_plan_id = repair_plans.id) FROM repair_plans";

fn plan_from_row(r: &Row) -> rusqlite::Result<RepairPlan> {
    let outcomes: Option<String> = r.get(8)?;
    Ok(RepairPlan {
        id: r.get(0)?,
        digest: r.get(1)?,
        created_at: r.get(2)?,
        content: json(r, 3)?,
        approval: match r.get::<_, Option<String>>(4)? {
            Some(digest) => Some(Approval {
                digest,
                actor: r.get(5)?,
                at: r.get(6)?,
            }),
            None => None,
        },
        finished_at: r.get(7)?,
        outcomes: match outcomes {
            Some(_) => json(r, 8)?,
            None => Vec::new(),
        },
        recovery_error: r.get(9)?,
        audit_job: r.get(10)?,
        audit_owed: r.get(11)?,
        audit_error: r.get(12)?,
        job: r.get(13)?,
    })
}

fn plan_by_id(c: &Connection, id: i64) -> Result<RepairPlan> {
    c.query_row(&format!("{PLAN_QUERY} WHERE id = ?1"), [id], plan_from_row)
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("no repair plan {id}")))
}

/// The generation the Source Set's last approved repair kept files under, advanced too by each Build that places its
/// Games so that a repair planned before it is refused, and whether its marker was written.
pub(crate) fn source_folder(c: &Connection, set: i64) -> Result<(u64, bool)> {
    Ok(c.query_row(
        "SELECT generation, marker_at IS NOT NULL FROM source_folders WHERE source_set_id = ?1",
        [set],
        |r| Ok((r.get::<_, i64>(0)? as u64, r.get(1)?)),
    )
    .optional()?
    .unwrap_or((0, false)))
}

/// Why nothing else is done to Source Set `set` now, when a repair, or a deletion or restore of its kept files, is
/// unfinished.
pub(crate) fn repair_active(c: &Connection, set: i64) -> Result<Option<String>> {
    let repair: Option<i64> = c
        .query_row(
            "SELECT id FROM repair_plans
             WHERE source_set_id = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = repair {
        return Ok(Some(format!(
            "repair {id} of the source set is not finished; its repair job finishes it, or, if that job failed, the \
             one queued when the service next starts, or, if the service stopped unexpectedly while it ran, the one \
             you queue again in Activity"
        )));
    }
    for (table, what) in [
        ("source_kept_deletions", "deletion"),
        ("source_kept_restores", "restore"),
    ] {
        let unfinished: Option<i64> = c
            .query_row(
                &format!(
                    "SELECT id FROM {table}
                     WHERE source_set_id = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL"
                ),
                [set],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = unfinished {
            return Ok(Some(format!(
                "{what} {id} of kept files of the source set is not finished; the service finishes it when it \
                 next starts"
            )));
        }
    }
    Ok(None)
}

/// Refuses to start reading Source Set `set_name` (`set`) while a repair reserves it: a Repair Job Queued or
/// Running, or a repair, or a deletion or restore of its kept files, not finished. An Audit or a Build reading the
/// Source Set calls this in the transaction that starts or queues it.
pub(crate) fn check_no_repair(c: &Connection, set: i64, set_name: &str) -> Result<()> {
    let job: Option<i64> = c
        .query_row(
            "SELECT id FROM jobs WHERE source_set_id = ?1 AND kind = 'repair' AND state IN ('queued', 'running')",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(job) = job {
        return Err(Error::JobActive {
            source_set: set_name.to_owned(),
            job,
            kind: JobKind::Repair,
        });
    }
    match repair_active(c, set)? {
        Some(why) => Err(Error::Conflict(format!("source set {set_name}: {why}"))),
        None => Ok(()),
    }
}

/// Why a repair of Source Set `set`, or a restore of its kept files, cannot be approved now: an Audit, Build or repair
/// of it Queued or Running, an Audit of it running outside a Job, the Audit a repair owes not yet queued, or a repair,
/// or a deletion or restore of its kept files, not finished.
pub(crate) fn reserved(c: &Connection, set: i64) -> Result<Option<String>> {
    if let Some(why) = repair_active(c, set)? {
        return Ok(Some(why));
    }
    let job: Option<(i64, String)> = c
        .query_row(
            "SELECT id, kind FROM jobs WHERE source_set_id = ?1 AND kind IN ('audit', 'build', 'repair')
             AND state IN ('queued', 'running') ORDER BY id LIMIT 1",
            [set],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((job, kind)) = job {
        return Ok(Some(format!(
            "{kind} job {job}, which reads the source set, is queued or running; approve the repair once it ends"
        )));
    }
    let owed: Option<i64> = c
        .query_row(
            "SELECT id FROM repair_plans WHERE source_set_id = ?1 AND audit_owed = 1",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = owed {
        return Ok(Some(format!(
            "the incremental audit repair {id} owes is not queued yet; it is once the job it waits for ends"
        )));
    }
    let audit: Option<i64> = c
        .query_row(
            "SELECT id FROM audits WHERE source_set_id = ?1 AND status = 'running'",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    Ok(audit.map(|id| {
        format!("audit {id} of the source set is running; approve the repair once it ends")
    }))
}

/// Queues a Repair Job for approved repair `plan`, as `last`'s next attempt when it is queued again. Returns its id.
pub(crate) fn queue_repair_job(tx: &Transaction, plan: i64, last: Option<i64>) -> Result<i64> {
    tx.execute(
        "INSERT INTO jobs (state, kind, source_set_id, dat_revision_id, actor, attempt, requeued_from, readers,
                           hashers, created_at, repair_plan_id, cancel_requested_at)
         SELECT 'queued', 'repair', p.source_set_id, a.dat_revision_id, p.approved_by,
                coalesce((SELECT attempt + 1 FROM jobs WHERE id = ?2), 1), ?2, max(p.readers, 1), max(p.hashers, 1),
                ?3, p.id, (SELECT cancel_requested_at FROM jobs WHERE id = ?2)
         FROM repair_plans p JOIN audits a ON a.id = p.audit_id WHERE p.id = ?1",
        params![plan, last, now()],
    )?;
    Ok(tx.last_insert_rowid())
}

/// One step of an approved repair, as recorded.
#[derive(Clone)]
struct StepRow {
    id: i64,
    seq: u32,
    item: String,
    step: RepairStep,
    state: String,
    staged_name: Option<String>,
    staged: Option<Identity>,
    move_id: Option<i64>,
    error: Option<String>,
    note: Option<String>,
    aside_name: Option<String>,
    aside_why: Option<String>,
    discard_slot: Option<String>,
}

/// One Build step of an [extraction](Store::run_extraction): the ROM it writes loose to `target`, read from
/// `member` of the ZIP every step of it reads.
struct Extracting {
    step: StepRow,
    target: String,
    rom: ExpectedRom,
    member: String,
}

const STEP_QUERY: &str = "SELECT id, seq, item, detail, state, staged_name, staged_dev, staged_ino, move_id, \
     error, note, aside_name, aside_why, discard_slot FROM repair_steps";

fn step_from_row(r: &Row) -> rusqlite::Result<StepRow> {
    let staged = match (r.get::<_, Option<i64>>(6)?, r.get::<_, Option<i64>>(7)?) {
        (Some(dev), Some(ino)) => Some(Identity::from_sql(dev, ino)),
        _ => None,
    };
    Ok(StepRow {
        id: r.get(0)?,
        seq: r.get::<_, i64>(1)? as u32,
        item: r.get(2)?,
        step: json(r, 3)?,
        state: r.get(4)?,
        staged_name: r.get(5)?,
        staged,
        move_id: r.get(8)?,
        error: r.get(9)?,
        note: r.get(10)?,
        aside_name: r.get(11)?,
        aside_why: r.get(12)?,
        discard_slot: r.get(13)?,
    })
}

/// The items of a repair's `steps` that are committed, and run to their end even once you cancel: those one of whose
/// steps other than a Build has started, or a committed or started step keeping a file aside needs one of whose
/// Builds, and every disc of a game one of whose discs is.
fn committed_items(steps: &[StepRow]) -> std::collections::HashSet<String> {
    // A step skipped changed nothing, so it commits nothing.
    let started = |s: &StepRow| !matches!(s.state.as_str(), "pending" | "skipped");
    let mut committed: std::collections::HashSet<&str> = steps
        .iter()
        .filter(|s| !matches!(s.step, RepairStep::Build { .. }) && started(s))
        .map(|s| s.item.as_str())
        .collect();
    loop {
        let before = committed.len();
        for step in steps {
            if let RepairStep::Keep { needs, affects, .. } = &step.step
                && (started(step)
                    || committed.contains(step.item.as_str())
                    || affects.iter().any(|a| committed.contains(a.as_str())))
            {
                committed.insert(step.item.as_str());
                committed.extend(affects.iter().map(String::as_str));
                for need in needs {
                    // Another item's Fill, Rename or Publish it waits for is skipped on a cancel, and the Keep with it.
                    if let Some(needed) = steps.iter().find(|b| b.seq == *need)
                        && !matches!(
                            needed.step,
                            RepairStep::Fill { .. }
                                | RepairStep::Rename { .. }
                                | RepairStep::Publish { .. }
                        )
                    {
                        committed.insert(needed.item.as_str());
                    }
                }
            }
        }
        // Every disc of a game is stored alike: once one disc's repair has changed something, the others
        // finish too.
        let releases: std::collections::HashSet<String> = committed
            .iter()
            .filter_map(|item| item.strip_prefix("game:"))
            .map(release_of)
            .collect();
        for step in steps {
            if step
                .item
                .strip_prefix("game:")
                .is_some_and(|game| releases.contains(&release_of(game)))
            {
                committed.insert(step.item.as_str());
            }
        }
        if committed.len() == before {
            break;
        }
    }
    committed.into_iter().map(str::to_owned).collect()
}

fn steps_of(c: &Connection, plan: i64) -> Result<Vec<StepRow>> {
    let mut stmt = c.prepare(&format!("{STEP_QUERY} WHERE plan_id = ?1 ORDER BY seq"))?;
    Ok(stmt
        .query_map([plan], step_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn is_terminal(state: &str) -> bool {
    matches!(state, "done" | "failed" | "skipped")
}

/// How running a step ended: `Err` leaves it unfinished, for recovery.
type Ran = Result<std::result::Result<(), String>>;

/// A Source Set being repaired: the plan, and its folder opened.
struct Repairing<'a> {
    plan: &'a RepairPlan,
    dir: FolderDir,
    /// Where the bytes written into the Source Set's Root are counted.
    to: Tally,
    /// The Library Folders holding the Placed Games whose files it reads, writes, renames or keeps aside, opened for it
    /// to write to, with where what is read of each is counted.
    placed: BTreeMap<i64, (FolderDir, Tally)>,
    /// What its Conversions hold open from their one read of each file to the deletion it proves (ADR 0024).
    held: std::cell::RefCell<Held>,
}

/// The descriptors a Repair's Conversions hold from the one read of each file: while one still shows its file as
/// last recorded, change time included, it stands in for reading that file again. A stop loses them all, and what
/// is left is read again, through fresh descriptors, as ADR 0010 requires.
#[derive(Default)]
struct Held {
    /// Each original a Delete step deletes, by its path.
    originals: HashMap<String, HeldOriginal>,
    /// Each file a Delete step proves, by its Build step.
    staged: HashMap<u32, HeldStaged>,
    /// Each original a Delete step of the plan deletes, by its path, with the Build steps whose files prove it.
    proven_by: HashMap<String, Vec<u32>>,
    /// The original each Delete step deletes, by the Delete step.
    original_of: HashMap<u32, String>,
    /// The last Delete or Keep step each Build step's file proves, by the Build step.
    last_proof: HashMap<u32, u32>,
    /// Each Keep step that sets a Conversion's original aside once its new files are in place, with the Build and
    /// Publish steps of every file converted from it, each to verify in place before it is set aside.
    converted: HashMap<u32, Vec<(u32, u32)>>,
}

/// An original a Delete step deletes, as its Conversion holds it.
struct HeldOriginal {
    /// The descriptor its Build step read it through.
    file: File,
    /// Its stat as that step read it, while it held still.
    read: Seen,
    /// Its change time just after the rename that kept it aside, read through `file`, once it is kept.
    kept_ctime: Option<i128>,
}

/// A file a Delete step proves, as its Conversion holds it.
struct HeldStaged {
    /// The descriptor its Build step wrote, checked and stamped it through.
    file: File,
    /// Its stat as last recorded through `file`.
    seen: Seen,
    /// Whether `seen` is its stat just after it was put in place.
    published: bool,
}

impl Held {
    /// Nothing held yet, for the Delete steps of `plan` and the Keep steps that set a Conversion's original aside.
    fn of(plan: &RepairPlan) -> Held {
        let mut held = Held::default();
        let steps = &plan.content.steps;
        // The items that rewrite a Game's file into a new one: Conversions, and TorrentZips whose members alone are
        // renamed, which are disposed of like a Conversion's originals.
        let converted_items: HashSet<&str> = (plan.content.items.iter())
            .filter(|i| matches!(i.kind, RepairKind::Convert | RepairKind::Rename))
            .map(|i| i.key.as_str())
            .collect();
        let mut deleted: HashSet<u32> = HashSet::new();
        for (seq, s) in steps.iter().enumerate() {
            if let RepairStep::Delete {
                path,
                build,
                keep,
                publish,
                also,
            } = &s.step
            {
                let pairs: Vec<(u32, u32)> = std::iter::once((*build, *publish))
                    .chain(also.iter().copied())
                    .collect();
                held.proves(seq as u32, &pairs);
                held.proven_by
                    .insert(path.clone(), pairs.iter().map(|(b, _)| *b).collect());
                held.original_of.insert(seq as u32, path.clone());
                // Set aside once its new files are in place, it waits for them to verify; an original in the way of a
                // new file is kept aside before that file is put in place, so it can't.
                if *publish < *keep {
                    held.converted.insert(*keep, pairs);
                }
                deleted.insert(*keep);
            }
        }
        // With no Delete step, as with Delete Originals After Conversion off, a Conversion's original is set aside once each
        // file its Keep step waits for is in place: its own item's Publish steps, each with its Build step.
        for (seq, s) in steps.iter().enumerate() {
            let seq = seq as u32;
            let RepairStep::Keep { needs, .. } = &s.step else {
                continue;
            };
            if deleted.contains(&seq) || !converted_items.contains(s.item.as_str()) {
                continue;
            }
            let pairs: Vec<(u32, u32)> = (needs.iter())
                .filter(|&&n| n < seq)
                .filter_map(|&n| match steps.get(n as usize) {
                    Some(PlannedStep {
                        item,
                        step: RepairStep::Publish { build, .. },
                    }) if *item == s.item => Some((*build, n)),
                    _ => None,
                })
                .collect();
            if pairs.is_empty() {
                continue;
            }
            held.proves(seq, &pairs);
            held.converted.insert(seq, pairs);
        }
        held
    }

    /// Records that step `seq` proves the file of each Build step of `pairs`, held until the last step that does.
    fn proves(&mut self, seq: u32, pairs: &[(u32, u32)]) {
        for (build, _) in pairs {
            let last = self.last_proof.entry(*build).or_insert(seq);
            *last = (*last).max(seq);
        }
    }
}

impl Repairing<'_> {
    /// Holds `file`, which Build step `build` read `path` through while it held still as `seen`, when a Delete step
    /// of the plan deletes `path` once that step's file verifies.
    fn hold_original(&self, build: u32, path: &str, file: &File, seen: Seen) {
        let mut held = self.held.borrow_mut();
        let deleted = held.proven_by.get(path).is_some_and(|b| b.contains(&build));
        if let (true, Ok(file)) = (deleted, file.try_clone()) {
            let original = HeldOriginal {
                file,
                read: seen,
                kept_ctime: None,
            };
            held.originals.insert(path.to_owned(), original);
        }
    }

    /// Holds `file`, the one Build step `build` wrote, checked and stamped, when a Delete step proves it, while it is
    /// still as it was, `before`, when it was checked.
    fn hold_staged(&self, build: u32, file: &File, before: &Seen) {
        let mut held = self.held.borrow_mut();
        let proves = held.last_proof.contains_key(&build);
        let unchanged = matches!(rustix::fs::fstat(file), Ok(st) if Seen::of(&st) == *before);
        if let (true, true, Ok(file)) = (proves, unchanged, file.try_clone()) {
            let staged = HeldStaged {
                file,
                seen: before.clone(),
                published: false,
            };
            held.staged.insert(build, staged);
        }
    }

    /// Drops what Delete or Keep step `seq` held that no later step needs.
    fn release(&self, seq: u32) {
        let mut held = self.held.borrow_mut();
        let Held {
            staged,
            originals,
            original_of,
            last_proof,
            ..
        } = &mut *held;
        staged.retain(|build, _| last_proof.get(build).is_some_and(|last| *last > seq));
        if let Some(path) = original_of.get(&seq) {
            originals.remove(path);
        }
    }

    fn scope(&self) -> Scope {
        Scope::Source(self.plan.content.set_id)
    }

    /// The folder holding `path`, as the plan names it, and its path relative to that folder: the Library Folder
    /// holding a Placed Game's file, or the Source Set's own folder.
    fn locate<'p>(&self, path: &'p str) -> io::Result<(&FolderDir, &'p str)> {
        match split_placed(path) {
            None => Ok((&self.dir, path)),
            Some((folder, rel)) => self
                .placed
                .get(&folder)
                .map(|(dir, _)| (dir, rel))
                .ok_or_else(|| {
                    io::Error::other(format!("{path}: its play library folder is not open"))
                }),
        }
    }

    /// The Game of the item `step` carries out, if it is a Game's.
    fn game_of(&self, step: &StepRow) -> Option<&str> {
        self.plan
            .content
            .items
            .iter()
            .find(|i| i.key == step.item)
            .and_then(|i| i.game.as_deref())
    }

    /// Whether anything is at `at`, as the plan names it, in a folder this repair opened; None when its folder isn't
    /// open.
    fn holds(&self, at: &str) -> io::Result<Option<bool>> {
        match self.locate(at) {
            Ok((dir, rel)) => Ok(Some(dir.stat(rel)?.is_some())),
            Err(_) => Ok(None),
        }
    }

    /// Where what is read of `path` is counted: its folder's Root's.
    fn tally(&self, path: &str) -> &Tally {
        split_placed(path)
            .and_then(|(folder, _)| self.placed.get(&folder))
            .map_or(&self.to, |(_, tally)| tally)
    }

    /// Opens `path`, as the plan names it, to read it: in the Library Folder holding it, for a Placed Game's file.
    fn open_source(&self, path: &str) -> std::result::Result<File, String> {
        let (base, rel) = self.locate(path).map_err(|e| e.to_string())?;
        let (parent, name) = parent_of(base, rel).map_err(|e| e.to_string())?;
        parent
            .as_ref()
            .unwrap_or(base)
            .open_file(name)
            .map_err(|e| e.to_string())
    }
}

/// Where a Source Set's Placed Games are ([`Store::placed_as_reported`]).
#[derive(Default)]
struct PlacedGames {
    /// Each Placed Game the Audit found a file of where it is placed, by its name: its Library Folder and folder there.
    games: HashMap<String, planning::Located>,
    /// The Game each placed file is of, by its path in the Audit.
    files: HashMap<String, String>,
    /// The placed files that are CHDs, by their paths in the Audit.
    chds: HashSet<String>,
}

impl Store {
    /// Proposes a repair of Source Set `name` from its latest Audit and the assessed items of Ingest Folders, with
    /// the choices `request` makes in place of the defaults. Refused unless the Source Set's Root lets a repair write
    /// to it. Changes nothing in the Source Set.
    pub fn plan_repair(&self, name: &str, request: &PlanRepair) -> Result<RepairPlan> {
        self.plan_repair_metered(name, request, &PlanMeter::default())
    }

    /// The Games of Source Set `name` that a repair planned now would leave Incomplete, because nothing it reads holds
    /// a ROM each lacks, with each one's reason, as [`RepairPlan`]'s `left_incomplete` gives them (#389). Worked out
    /// as it is asked for, from the latest Audit as it was stored, the cue packs and the assessed Ingest Folder items:
    /// no file of the Source Set is read or walked. None before its first Audit, while its latest Audit is pruned or
    /// was against another DAT than the one it is bound to, or while that Audit found no Game Incomplete.
    pub fn unfillable_games(&self, name: &str) -> Result<Vec<LeftIncomplete>> {
        let set = self.read(|c| set_by_name(c, name))?;
        let record = &set.record;
        let Some(audit) = self.history(name)?.into_iter().next() else {
            return Ok(Vec::new());
        };
        let incomplete = audit.games.get(&stage_select_api::GameStatus::Incomplete);
        if audit.pruned || audit.earlier_report || incomplete.is_none_or(|n| *n == 0) {
            return Ok(Vec::new());
        }
        let bound: bool = self.read(|c| {
            Ok(c.query_row(
                "SELECT r.dat_id = ?2 FROM audits a JOIN dat_revisions r ON r.id = a.dat_revision_id
                 WHERE a.id = ?1",
                params![audit.id, set.dat_id],
                |r| r.get(0),
            )?)
        })?;
        if !bound {
            return Ok(Vec::new());
        }
        let report = self.report(audit.id)?;
        let dat = Dat::read(&self.blob_path(&report.dat_revision.sha256))
            .map_err(|e| Error::Io(e.to_string()))?;
        let reported: HashSet<&str> = report.entries.iter().map(|e| e.path.as_str()).collect();
        let placed = self.placed_as_reported(set.id, &reported)?;
        let storage =
            self.read(|c| crate::storage::policy(c, StorageScope::SourceSets, &record.dat))?;
        let cues = self.cue_sheets(&record.dat)?;
        let (ingest_folders, cue_packs) = self.looked_in(&record.dat)?;
        let candidates =
            self.read(|c| fill_candidates(c, &record.name, &report.dat_revision.sha256))?;
        let covering = self.covering(record)?;
        let header = (report.dat_revision.header_rule.as_ref()).and_then(|h| h.rule);
        let reads = self.read(|c| {
            crate::audits::unlisted_reads(c, set.id, audit.id, &report.entries, header)
        })?;
        let matches = Matches::new(&dat, &report.entries, |e| crate::audits::read_of(&reads, e));
        // Whether a release every CHD of which is gone is released turns on whether what is beside them is there.
        let beside: HashSet<String> = (self.laid_beside_now(&self.roots(), set.id)?)
            .into_keys()
            .collect();
        Ok(planning::unfillable(&planning::Stored {
            report: &report,
            matches: &matches,
            looked: planning::Looked::new(
                &report,
                &dat,
                &record.dat,
                &cue_packs,
                &ingest_folders,
                &placed.games,
            ),
            storage,
            cues: &cues,
            candidates: &candidates,
            covers: &|game| covering.covers(game),
            placed_files: &placed.files,
            placed_chds: &placed.chds,
            beside: &beside,
        }))
    }

    /// The files a build laid out beside each of Source Set `set`'s placed releases' CHDs, such as its `.m3u`, by
    /// release: each that is there now, by its path in an Audit, as seen now.
    fn laid_beside_now(
        &self,
        roots: &crate::roots::Roots,
        set: i64,
    ) -> Result<BTreeMap<String, Vec<(String, Seen)>>> {
        let mut beside: BTreeMap<String, Vec<(String, Seen)>> = BTreeMap::new();
        for (folder, path, release) in self.read(|c| crate::placements::laid_beside(c, set))? {
            let row = self.read(|c| folder_by_id(c, folder))?;
            let Ok(opened) = open_folder(roots, &row.root, &row.path) else {
                continue;
            };
            if let Some(st) = opened.stat(&path).map_err(io_err)?
                && FolderDir::kind(&st) == FileType::RegularFile
            {
                beside
                    .entry(release)
                    .or_default()
                    .push((placed_path(folder, &path), Seen::of(&st)));
            }
        }
        Ok(beside)
    }

    /// Where Source Set `set`'s Placed Games are, as a plan reads them: each one's Library Folder and folder there,
    /// while the Audit, which reported the paths `reported`, found a file of it there; one whose every file is gone is
    /// filled, or written, in the Source Set's folder, as any missing Game is. With the Game each placed file is of, by
    /// its path in the Audit, and which of them are CHDs.
    fn placed_as_reported(&self, set: i64, reported: &HashSet<&str>) -> Result<PlacedGames> {
        let mut placed = PlacedGames::default();
        for file in self.read(|c| crate::placements::placed_files_of(c, set))? {
            let at = placed_path(file.library_folder, &file.path);
            if file.chd {
                placed.chds.insert(at.clone());
            }
            if reported.contains(at.as_str()) {
                placed.games.entry(file.game.clone()).or_insert_with(|| {
                    let dir = file.path.rsplit_once('/').map_or("", |(dir, _)| dir);
                    Some((file.library_folder, dir.to_owned()))
                });
            }
            placed.files.insert(at, file.game);
        }
        Ok(placed)
    }

    /// Where a ROM no file of a Source Set of DAT `dat` holds is looked for: every Ingest Folder, by its Root's name,
    /// and every cue pack of the DAT whose file is kept, by its file name.
    fn looked_in(&self, dat: &str) -> Result<(Vec<String>, Vec<String>)> {
        let ingest_folders: Vec<String> = self.roots().ingest().map(|r| r.name.clone()).collect();
        let cue_packs: Vec<String> = (self.cue_packs()?.into_iter())
            .filter(|p| p.dat == dat && p.blob_present)
            .map(|p| p.file)
            .collect();
        Ok((ingest_folders, cue_packs))
    }

    /// [`Store::plan_repair`], counting in `meter` how far it has got: the files walked, then the DAT's Games
    /// planned.
    pub fn plan_repair_metered(
        &self,
        name: &str,
        request: &PlanRepair,
        meter: &PlanMeter,
    ) -> Result<RepairPlan> {
        let roots = &*self.roots();
        let set = self.read(|c| set_by_name(c, name))?;
        let record = &set.record;
        let running: Option<i64> = self.read(|c| {
            Ok(c.query_row(
                "SELECT id FROM repair_plans
                 WHERE source_set_id = ?1 AND approved_digest IS NOT NULL AND finished_at IS NULL
                 ORDER BY id DESC LIMIT 1",
                [set.id],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        if let Some(id) = running {
            return Err(Error::Conflict(format!(
                "repair plan {id} of source set {name} is approved and hasn't finished; propose a repair once it has"
            )));
        }
        let root = roots
            .root(&record.root)
            .ok_or_else(|| Error::Refused(format!("there is no root {}", record.root)))?;
        if !root.may_write(&record.path) {
            return Err(Error::Refused(not_writable(&record.name, &record.root)));
        }
        let audit = self
            .history(name)?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Refused(format!("audit {name} before you repair it")))?;
        if audit.earlier_report {
            return Err(Error::Refused(crate::audits::audit_again_before(
                name,
                "repair it",
            )));
        }
        let audited: Option<String> = self.read(|c| {
            Ok(c.query_row(
                "SELECT d.provider || '/' || d.name FROM audits a JOIN dat_revisions r ON r.id = a.dat_revision_id
                 JOIN dats d ON d.id = r.dat_id WHERE a.id = ?1 AND r.dat_id <> ?2",
                params![audit.id, set.dat_id],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        // Its DAT also changed since that Audit when Stage Select moved it to an Arcade DAT, which reads it otherwise.
        let audited = audited.or_else(|| {
            record.stale.iter().find_map(|s| match s {
                stage_select_api::SourceSetStale::DatChanged { from, .. } => Some(from.clone()),
                _ => None,
            })
        });
        if let Some(audited) = audited {
            return Err(Error::Refused(format!(
                "source set {name}'s latest audit was against {audited}, but it is now bound to {}; audit it \
                 against {} before you repair it",
                record.dat, record.dat
            )));
        }
        let report = self.report(audit.id)?;
        let dat = Dat::read(&self.blob_path(&report.dat_revision.sha256))
            .map_err(|e| Error::Io(e.to_string()))?;
        let dir = FolderDir::open_in(root, &record.path).map_err(io_err)?;
        // Others' access to its own folder is removed only once its marker shows it is this store's Source Set. One
        // that can't be removed is refused, with how to fix it, when the plan is approved.
        let expected = SourceSetMarker {
            store: self.read(store_id)?,
            source_set: set.id,
        };
        if matches!(read_set_marker(&dir), MarkerFound::Present(marker) if marker == expected) {
            let _ = dir.close_state(&expected);
        }
        let folder = dir.identity().map_err(io_err)?;
        let reported: HashSet<&str> = report.entries.iter().map(|e| e.path.as_str()).collect();
        // The files the Audit read are as good a guess as any of how many there are now.
        meter.start(PlanStep::Walking, reported.len() as u64);
        let (fingerprint, files) = walk_with_placed(self, roots, set.id, &dir, &|| meter.tick())?;
        let mut stamps = self.read(|c| audit_stamps(c, audit.id, false))?;
        let unreadable = self.read(|c| audit_stamps(c, audit.id, true))?;
        let header = report
            .dat_revision
            .header_rule
            .as_ref()
            .and_then(|h| h.rule);
        // A file of its own folder whose change time alone moved since the Audit read it, as a change of permissions
        // or owner moves it, is read again: one that holds what the Audit read is planned as read (ADR 0031).
        let moved: Vec<(&str, FileStamp)> = files
            .iter()
            .filter(|(path, _)| split_placed(path).is_none())
            .filter_map(|(path, seen)| {
                let stamp = stamps.get(path)?;
                let id: stage_select_api::build::FileIdentity = seen.identity.into();
                let now = FileStamp {
                    dev: id.dev,
                    ino: id.ino,
                    size: seen.file.size,
                    mtime_ns: seen.file.mtime_ns,
                    ctime_ns: seen.ctime_ns,
                };
                crate::stale::only_ctime_moved(stamp, &now).then_some((path.as_str(), *stamp))
            })
            .collect();
        let reread =
            self.confirm_unchanged((set.id, audit.id), &root.path.join(&record.path), &moved)?;
        stamps.extend(reread.confirmed);
        // The checksums the Audit read of each file holding a Mismatched Entry, which its item shows beside the DAT's,
        // or holding an Entry whose payload matched a ROM but that lists none, as one that Counts Towards none, which
        // tell what it holds.
        let mut mismatched: BTreeSet<&str> = (report.entries.iter())
            .filter(|e| e.finding == stage_select_api::Finding::Mismatched)
            .map(|e| e.path.as_str())
            .collect();
        mismatched.extend(crate::audits::unlisted(&report.entries));
        let payloads = self.read(|c| {
            crate::audits::payloads_as_stamped(
                c,
                set.id,
                mismatched.iter().copied(),
                &stamps,
                header,
            )
        })?;
        let candidates =
            self.read(|c| fill_candidates(c, &record.name, &report.dat_revision.sha256))?;
        // Where each Placed Game is ([`Store::placed_as_reported`]). Each placed file is a source for its own Game
        // only.
        let PlacedGames {
            games: placed,
            files: placed_files,
            chds: placed_chds,
        } = self.placed_as_reported(set.id, &reported)?;
        // Each Library Folder holding a placed file the Audit found, opened to read it.
        let mut placed_dirs = BTreeMap::new();
        let folders = (placed_files.keys())
            .filter(|at| reported.contains(at.as_str()))
            .filter_map(|at| split_placed(at).map(|(folder, _)| folder));
        for folder in folders {
            if let std::collections::btree_map::Entry::Vacant(at) = placed_dirs.entry(folder) {
                let row = self.read(|c| folder_by_id(c, folder))?;
                if let Ok(opened) = open_folder(roots, &row.root, &row.path) {
                    at.insert(opened);
                }
            }
        }
        // The files laid out beside each placed release's CHDs, as seen now, which go with it when it is released.
        let beside = self.laid_beside_now(roots, set.id)?;
        let torrentzip = |path: &str| -> bool {
            let (dir, path) = match split_placed(path) {
                None => (&dir, path),
                Some((folder, rel)) => match placed_dirs.get(&folder) {
                    Some(placed) => (placed, rel),
                    None => return false,
                },
            };
            let Ok((parent, name)) = parent_of(dir, path) else {
                return false;
            };
            parent
                .as_ref()
                .unwrap_or(dir)
                .open_file(name)
                .is_ok_and(|file| {
                    stage_select_engine::torrentzip::central(&mut io::BufReader::new(file)).is_ok()
                })
        };
        let storage =
            self.read(|c| crate::storage::policy(c, StorageScope::SourceSets, &record.dat))?;
        let cues = self.cue_sheets(&record.dat)?;
        let (ingest_folders, cue_packs) = self.looked_in(&record.dat)?;
        let covering = self.covering(record)?;
        let matches = Matches::new(&dat, &report.entries, |e| {
            crate::audits::read_of(&payloads, e)
        });
        let planned = planning::plan(&planning::Inputs {
            report: &report,
            dat: &dat,
            matches: &matches,
            files: &files,
            stamps: &stamps,
            unreadable: &unreadable,
            payloads: &payloads,
            torrentzip: &torrentzip,
            candidates: &candidates,
            choices: &request.choices,
            storage,
            additions: &request.additions,
            cues: &cues,
            cue_packs: &cue_packs,
            dat_name: &record.dat,
            ingest_folders: &ingest_folders,
            covers: &|game| covering.covers(game),
            placed: &placed,
            placed_files: &placed_files,
            placed_chds: &placed_chds,
            beside: &beside,
            meter,
        })?;
        let mut planned = planned;
        // Each file added as an Addition is read now, through a descriptor held on it while it is the file
        // walked and its ctime, size and mtime stay still: the plan binds the one ROM it holds, and the addition is
        // published only while its kept file still holds exactly that.
        for item in planned.items.iter_mut() {
            let (Some(_), Some(path)) = (&item.addition, &item.path) else {
                continue;
            };
            let rom = (|| -> io::Result<Option<ExpectedRom>> {
                let (parent, name) = parent_of(&dir, path)?;
                let held = parent.as_ref().unwrap_or(&dir).open_file(name)?;
                let before = rustix::fs::fstat(&held)?;
                let seen = files.get(path.as_str());
                if seen.is_none_or(|s| {
                    s.identity != Identity::of(&before)
                        || s.file != file_stat(&before)
                        || s.ctime_ns != ctime_ns(&before)
                }) {
                    return Ok(None);
                }
                // Planned for you, by no Job: no Job's meter counts it.
                let read = stage_select_engine::build::probe(&held, &Tally::default())?;
                let after = rustix::fs::fstat(&held)?;
                if file_stat(&after) != file_stat(&before) || ctime_ns(&after) != ctime_ns(&before)
                {
                    return Ok(None);
                }
                Ok(crate::additions::sole_rom(&read, path).map(|(rom, _)| rom))
            })()
            .map_err(io_err)?;
            match rom {
                Some(rom) => item.addition_rom = Some(rom),
                None => {
                    return Err(Error::Refused(format!(
                        "{path} changed while it was read, or does not hold exactly one ROM that can be read whole, \
                         so it cannot be added as an addition; plan the repair again"
                    )));
                }
            }
        }
        let mut names = std::collections::HashSet::new();
        for item in planned.items.iter_mut() {
            let (Some(new), Some(rom)) = (&item.addition, &item.addition_rom) else {
                continue;
            };
            let target = self.read(|c| crate::additions::check_new(c, new, &rom.name))?;
            item.addition_target = Some(target.reviewed());
            if !names.insert((new.system.clone(), new.name.to_lowercase())) {
                return Err(Error::Refused(format!(
                    "two files would be added as the addition {} of {}; choose another name for one",
                    new.name, new.system
                )));
            }
        }
        let (generation, marked) = self.read(|c| source_folder(c, set.id))?;
        let needs = self.release_needs(&planned, &dir, generation + 1)?;
        // What Stage Select changed of the permissions of the Source Set's own entries, it says.
        planned
            .notes
            .extend(crate::folder_dir::take_repaired(dir.path()));
        if let Some(needs) = needs {
            planned.notes.push(format!(
                "{}, and the plan can't be approved without it",
                space_to_release(needs, &record.root)
            ));
        }
        let content = RepairPlanContent {
            source_set: record.name.clone(),
            set_id: set.id,
            root: record.root.clone(),
            path: record.path.clone(),
            audit: audit.id,
            dat_revision: report.dat_revision.sha256.clone(),
            generation: generation + 1,
            creates_marker: !marked,
            folder: folder.into(),
            items: planned.items,
            steps: planned.steps,
            fingerprint,
            notes: planned.notes,
            left_incomplete: planned.left_incomplete,
            storage,
            set_aside: false,
            coverage: record.coverage.clone(),
            needs: needs
                .map(|needs| BTreeMap::from([(record.root.clone(), needs)]))
                .unwrap_or_default(),
        };
        let digest = digest(&content);
        let packs: BTreeSet<&str> = content
            .steps
            .iter()
            .filter_map(|s| match &s.step {
                RepairStep::Build { roms, .. } => Some(roms),
                _ => None,
            })
            .flatten()
            .filter_map(|r| r.cue_pack.as_deref())
            .collect();
        self.fault_point(crate::Fault::RepairPlanned);
        // The plan is recorded only while every cue pack it reads is still kept: once recorded, it holds them.
        let recorded = self.write(|tx| {
            for pack in &packs {
                let kept: bool = tx
                    .query_row(
                        "SELECT blob_dropped_at IS NULL FROM cue_packs WHERE sha256 = ?1",
                        [pack],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(false);
                if !kept {
                    return Ok(None);
                }
            }
            tx.execute(
                "INSERT INTO repair_plans (source_set_id, audit_id, content, digest, created_at, readers, hashers)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
                params![set.id, audit.id, to_json(&content), digest, now()],
            )?;
            plan_by_id(tx, tx.last_insert_rowid()).map(Some)
        })?;
        match recorded {
            Some(plan) => Ok(plan),
            // A cue pack it reads was deleted as it was made, and stays deleted until imported again, so planning
            // again reads only the packs still kept. The meter stays as it was, finishing, rather than go back.
            None => self.plan_repair(name, request),
        }
    }

    /// Proposes setting Source Set `name` aside whole: a repair that keeps every file in it aside where it is, in
    /// its kept files, by renaming it there, and once each is kept unregisters the Source Set. Its kept files are
    /// then deleted, if you want, as any are. Refused while anything holds the Source Set, and until it is audited:
    /// the plan is approved as a repair is, against the latest Audit.
    pub fn plan_set_aside(&self, name: &str) -> Result<RepairPlan> {
        let roots = &*self.roots();
        let set = self.read(|c| set_by_name(c, name))?;
        let record = &set.record;
        let holds =
            self.read(|c| crate::lifecycle::holds_of(c, RegistrationKind::SourceSet, set.id))?;
        if !holds.is_empty() {
            return Err(Error::Conflict(format!(
                "source set {name} can't be set aside yet: {}",
                holds.join("; ")
            )));
        }
        let root = roots
            .root(&record.root)
            .ok_or_else(|| Error::Refused(format!("there is no root {}", record.root)))?;
        if !root.may_write(&record.path) {
            return Err(Error::Refused(not_writable(&record.name, &record.root)));
        }
        let audit = self
            .history(name)?
            .into_iter()
            .next()
            .ok_or_else(|| Error::Refused(format!("audit {name} before you set it aside")))?;
        let report = self.report(audit.id)?;
        let dir = FolderDir::open_in(root, &record.path).map_err(io_err)?;
        let folder = dir.identity().map_err(io_err)?;
        let (fingerprint, files) = walk(&dir, &|| {}).map_err(io_err)?;
        if files.is_empty() {
            return Err(Error::Refused(format!(
                "source set {name} holds no file to set aside; unregister it instead"
            )));
        }
        let mut names = std::collections::BTreeSet::new();
        let (mut items, mut steps) = (Vec::new(), Vec::new());
        for (path, seen) in &files {
            let key = format!("file:{path}");
            let summary = format!("{path} is set aside with the source set");
            let base = path.rsplit('/').next().unwrap_or(path);
            let kept = (1..)
                .map(|n| kept_name(base, n))
                .find(|kept| !names.contains(&name_key(kept)))
                .expect("a free name");
            names.insert(name_key(&kept));
            items.push(stage_select_api::repair::RepairItem {
                key: key.clone(),
                kind: stage_select_api::repair::RepairKind::KeepAside,
                game: None,
                path: Some(path.clone()),
                from: Vec::new(),
                from_outside: Vec::new(),
                member: None,
                summary: summary.clone(),
                choices: vec![RepairChoice::KeepAside],
                default: RepairChoice::KeepAside,
                chosen: RepairChoice::KeepAside,
                note: None,
                addition: None,
                addition_rom: None,
                addition_target: None,
            });
            steps.push(PlannedStep {
                item: key,
                step: RepairStep::Keep {
                    path: path.clone(),
                    kept_name: kept,
                    reason: summary,
                    seen: seen_file(seen),
                    needs: Vec::new(),
                    affects: Vec::new(),
                },
            });
        }
        let (generation, marked) = self.read(|c| source_folder(c, set.id))?;
        let storage =
            self.read(|c| crate::storage::policy(c, StorageScope::SourceSets, &record.dat))?;
        let content = RepairPlanContent {
            source_set: record.name.clone(),
            set_id: set.id,
            root: record.root.clone(),
            path: record.path.clone(),
            audit: audit.id,
            dat_revision: report.dat_revision.sha256.clone(),
            generation: generation + 1,
            creates_marker: !marked,
            folder: folder.into(),
            items,
            steps,
            fingerprint,
            notes: Vec::new(),
            left_incomplete: Vec::new(),
            storage,
            set_aside: true,
            coverage: None,
            needs: BTreeMap::new(),
        };
        let digest = digest(&content);
        self.write(|tx| {
            tx.execute(
                "INSERT INTO repair_plans (source_set_id, audit_id, content, digest, created_at, readers, hashers)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
                params![set.id, audit.id, to_json(&content), digest, now()],
            )?;
            plan_by_id(tx, tx.last_insert_rowid())
        })
    }

    pub fn repair_plan(&self, id: i64) -> Result<RepairPlan> {
        self.read(|c| plan_by_id(c, id))
    }

    /// The repair plans of Source Set `name`, newest first.
    pub fn repair_plans(&self, name: &str) -> Result<Vec<RepairPlan>> {
        self.read(|c| {
            let set = set_by_name(c, name)?;
            let mut stmt = c.prepare(&format!(
                "{PLAN_QUERY} WHERE source_set_id = ?1 ORDER BY id DESC"
            ))?;
            Ok(stmt
                .query_map([set.id], plan_from_row)?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// The most free space `planned` needs in the Source Set's Root, whose folder is `dir`, to release placed CHDs
    /// into the kept files of `generation` (ADR 0023): each file it sets aside that no rename is proven to take there,
    /// copied across. None when it needs none.
    fn release_needs(
        &self,
        planned: &planning::Planned,
        dir: &FolderDir,
        generation: u64,
    ) -> Result<Option<u64>> {
        let roots = &*self.roots();
        // Where the kept files go, or the nearest folder of the way there that is there now; none proves a rename
        // where a folder of the way there can't be opened.
        let kept = dir.nearest(&crate::kept::generation_dir(generation)).ok();
        // Whether a rename is proven to take `path` there: only when the folder holding it is on the same mount.
        let renamed = |path: &str| -> Result<bool> {
            let Some((id, rel)) = split_placed(path) else {
                return Ok(true);
            };
            if self.across_filesystems(None) {
                return Ok(false);
            }
            let row = self.read(|c| folder_by_id(c, id))?;
            let Ok(lib) = open_folder(roots, &row.root, &row.path) else {
                return Ok(false);
            };
            Ok(kept.as_ref().is_some_and(|kept| {
                parent_of(&lib, rel).is_ok_and(|(parent, _)| {
                    crate::folder_dir::one_mount(parent.as_ref().unwrap_or(&lib), kept)
                })
            }))
        };
        let mut needs = 0;
        for s in planned
            .steps
            .iter()
            .filter(|s| planned.released.contains(&s.item))
        {
            if let RepairStep::Keep { path, seen, .. } = &s.step
                && !renamed(path)?
            {
                needs += rounded(seen.file.size);
            }
        }
        Ok((needs > 0).then_some(needs))
    }

    /// Why `content` can't release the placed CHDs it sets aside, if it can't: the Root it writes in hasn't the space
    /// it needs, or its free space can't be read.
    fn release_unfit(&self, content: &RepairPlanContent) -> Option<String> {
        content.needs.iter().find_map(|(root, needs)| {
            let short = short_of(self.free_space(&content.root, &content.path), *needs)?;
            Some(format!(
                "{}, and {short}; nothing was changed. Free some space there, or leave them placed, then plan the \
                 repair again",
                space_to_release(*needs, root)
            ))
        })
    }

    /// Approves repair plan `id`, reviewed as `digest`, as `actor`, and carries it out. Refused unless its Audit is
    /// still the Source Set's latest, no other repair was approved since it was made, the Root still lets a repair
    /// write to the Source Set and it is writable, its marker is this store's (or, for its first repair, absent),
    /// every entry in it is as the plan saw it, and no Job of the Source Set is Queued or Running. Once it ends, an
    /// incremental Audit of the Source Set is queued, with `workers`.
    pub fn approve_repair(
        &self,
        id: i64,
        digest: &str,
        actor: &str,
        workers: Workers,
    ) -> Result<RepairPlan> {
        let roots = &*self.roots();
        let plan = self.repair_plan(id)?;
        if plan.approval.is_some() {
            return Err(Error::Conflict(format!(
                "repair plan {id} was already approved"
            )));
        }
        if plan.digest != digest {
            return Err(Error::Conflict(format!(
                "repair plan {id} is not the plan you reviewed (its digest is {}); review it again",
                plan.digest
            )));
        }
        let content = &plan.content;
        if let Some(why) = planning::split_release(&content.items) {
            return Err(Error::Refused(format!(
                "{why}; nothing was changed. Plan the repair again and review the new plan"
            )));
        }
        let set = self.read(|c| set_by_id(c, content.set_id))?;
        if set.record.root != content.root || set.record.path != content.path {
            return Err(Error::Conflict(format!(
                "source set {} moved since the plan was made; plan it again",
                content.source_set
            )));
        }
        let latest = self.history(&set.record.name)?.into_iter().next();
        if latest.as_ref().map(|a| a.id) != Some(content.audit) {
            return Err(Error::Conflict(format!(
                "source set {} was audited again since the plan was made; plan the repair again from the latest \
                 audit",
                content.source_set
            )));
        }
        let (generation, _) = self.read(|c| source_folder(c, content.set_id))?;
        if generation + 1 != content.generation {
            return Err(Error::Conflict(format!(
                "another repair of source set {} was approved since this one was made; plan it again",
                content.source_set
            )));
        }
        let rule = match content.creates_marker {
            true => MarkerRule::Creating,
            false => MarkerRule::Required,
        };
        let dir = open_repairable(self, roots, content.set_id, rule)?.map_err(Error::Refused)?;
        if let Some(why) = unplaceable(content) {
            return Err(Error::Refused(format!(
                "{why}; nothing was changed. Plan the repair again and review the new plan"
            )));
        }
        for folder in placed_folders(content) {
            open_placed(self, roots, folder)?.map_err(Error::Refused)?;
        }
        let (fingerprint, _) = walk_with_placed(self, roots, content.set_id, &dir, &|| {})?;
        if Identity::from(content.folder) != dir.identity().map_err(io_err)?
            || fingerprint != content.fingerprint
        {
            return Err(Error::Conflict(format!(
                "source set {} changed since the plan was made; nothing was changed. Audit it, plan again and \
                 review the new plan",
                content.source_set
            )));
        }
        if let Some(why) = self.read(|c| reserved(c, content.set_id))? {
            return Err(Error::Conflict(why));
        }
        for step in &content.steps {
            if let RepairStep::Fill { item, .. } = &step.step
                && let Some(why) = self.read(|c| crate::ingest::item_unmovable(c, *item, false))?
            {
                return Err(Error::Conflict(format!(
                    "{why}; nothing was changed. Plan the repair again and review the new plan"
                )));
            }
        }
        if let Err(why) = settle_dir_temps(self, Scope::Source(content.set_id), &dir)? {
            return Err(Error::Refused(why));
        }
        if let Some(why) = self.release_unfit(content) {
            return Err(Error::Refused(why));
        }
        self.fault_point(crate::Fault::RepairApproving);
        let _lifecycle = match self.lock_roots_unchanged(roots) {
            Ok(held) => held,
            Err(changed) => {
                // Unregistering a Source Set changes its Root too: say the cause, not the consequence.
                self.read(|c| {
                    crate::lifecycle::check_live(c, RegistrationKind::SourceSet, content.set_id)
                })?;
                return Err(changed);
            }
        };
        self.write(|tx| {
            // The reservation: checked again in the transaction that queues the Repair Job, which Audits and Builds
            // of the Source Set check in theirs.
            crate::lifecycle::check_live(tx, RegistrationKind::SourceSet, content.set_id)?;
            // Each Ingest Folder a game is filled from, by the registration its item was found in, which the steps
            // inserted below then hold until they end.
            for step in &content.steps {
                if let RepairStep::Fill { item, .. } = &step.step {
                    crate::lifecycle::check_live(tx, RegistrationKind::IngestFolder, item_folder(tx, *item)?)?;
                }
            }
            if let Some(why) = reserved(tx, content.set_id)? {
                return Err(Error::Conflict(why));
            }
            if content.set_aside {
                let holds = crate::lifecycle::holds_of(tx, RegistrationKind::SourceSet, content.set_id)?;
                if !holds.is_empty() {
                    return Err(Error::Conflict(format!(
                        "source set {} can't be set aside yet: {}",
                        content.source_set,
                        holds.join("; ")
                    )));
                }
            }
            let latest: Option<i64> = tx
                .query_row(
                    "SELECT id FROM audits WHERE source_set_id = ?1 AND status = 'finished'
                     ORDER BY finish_seq DESC LIMIT 1",
                    [content.set_id],
                    |r| r.get(0),
                )
                .optional()?;
            if latest != Some(content.audit) {
                return Err(Error::Conflict(format!(
                    "source set {} was audited again since the plan was made; plan the repair again from the \
                     latest audit",
                    content.source_set
                )));
            }
            let bound: bool = tx.query_row(
                "SELECT r.dat_id = s.dat_id FROM audits a JOIN dat_revisions r ON r.id = a.dat_revision_id
                 JOIN source_sets s ON s.id = a.source_set_id WHERE a.id = ?1",
                [content.audit],
                |r| r.get(0),
            )?;
            if !bound {
                return Err(Error::Conflict(format!(
                    "source set {} was bound to another DAT since the plan was made; nothing was changed. Audit it \
                     against its DAT and plan the repair again",
                    content.source_set
                )));
            }
            // A plan proposes fills only for the Games its Coverage covered (ADR 0021).
            if !content.set_aside && crate::sets::set_by_id(tx, content.set_id)?.record.coverage != content.coverage {
                return Err(Error::Conflict(format!(
                    "the coverage of source set {} changed since the plan was made; nothing was changed. Plan the \
                     repair again and review the new plan",
                    content.source_set
                )));
            }
            if crate::storage::policy(tx, StorageScope::SourceSets, &set.record.dat)? != content.storage {
                return Err(Error::Conflict(format!(
                    "the storage policy for source set {} changed since the plan was made; plan the repair again",
                    content.source_set
                )));
            }
            let advanced = tx.execute(
                "INSERT INTO source_folders (source_set_id, generation) VALUES (?1, ?2)
                 ON CONFLICT (source_set_id) DO UPDATE SET generation = excluded.generation
                 WHERE generation = ?3",
                params![
                    content.set_id,
                    content.generation as i64,
                    generation as i64
                ],
            )?;
            let approved = tx.execute(
                "UPDATE repair_plans SET approved_digest = ?2, approved_by = ?3, approved_at = ?4, readers = ?5,
                                         hashers = ?6
                 WHERE id = ?1 AND approved_at IS NULL",
                params![
                    id,
                    digest,
                    actor,
                    now(),
                    workers.readers as i64,
                    workers.hashers as i64
                ],
            )?;
            if advanced != 1 || approved != 1 {
                return Err(Error::Conflict(format!(
                    "repair plan {id} was approved, or another repair applied, meanwhile; review it again"
                )));
            }
            for (seq, PlannedStep { item, step }) in content.steps.iter().enumerate() {
                tx.execute(
                    "INSERT INTO repair_steps (plan_id, seq, item, detail, state) VALUES (?1, ?2, ?3, ?4, 'pending')",
                    params![id, seq as i64, item, to_json(step)],
                )?;
            }
            // Each Addition is published from the file its item keeps aside, once the repair has kept it.
            for item in &content.items {
                if let (RepairChoice::AddAddition, Some(new), Some(path)) = (item.chosen, &item.addition, &item.path) {
                    let rom = item.addition_rom.as_ref().ok_or_else(|| {
                        Error::Refused(format!("{path} records no ROM to add; plan the repair again"))
                    })?;
                    crate::additions::insert_addition(
                        tx,
                        new,
                        path,
                        crate::additions::Link::Repair { plan: id, key: &item.key },
                        rom,
                        item.addition_target.as_ref(),
                        actor,
                    )?;
                }
            }
            queue_repair_job(tx, id, None)?;
            Ok(())
        })?;
        self.repair_plan(id)
    }

    /// Run when the service starts, after [`Store::recover_jobs`]: leaving one whose Job an unexpected stop cut off until
    /// the Operator queues that again, queues a Repair Job for each approved repair that
    /// is not finished and has none Queued or Running, as when the last one failed. Returns the Jobs queued.
    pub fn recover_repairs(&self) -> Result<Vec<Job>> {
        self.write(|tx| {
            let mut stmt = tx.prepare(
                "SELECT p.id, (SELECT max(j.id) FROM jobs j WHERE j.repair_plan_id = p.id) FROM repair_plans p
                 WHERE p.approved_at IS NOT NULL AND p.finished_at IS NULL
                   AND NOT EXISTS (SELECT 1 FROM jobs j WHERE j.repair_plan_id = p.id
                                   AND (j.state IN ('queued', 'running') OR j.queue_again = 1))
                 ORDER BY p.id",
            )?;
            let unfinished = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            unfinished
                .into_iter()
                .map(|(plan, last)| {
                    let job = queue_repair_job(tx, plan, last)?;
                    job_by_id(tx, job)
                })
                .collect()
        })
    }

    /// Runs the Running Repair Job `id`: carries out each step of its repair not yet ended, calling `progress` as
    /// steps end, and stopping at the next safe point once you cancel it. Once every step has ended, the repair's
    /// outcome, the incremental Audit it owes and the Job's end are recorded in one transaction; that Audit is
    /// queued by [`Store::fulfil_repair_audits`], which the service runs after every Job ends. A repair it cannot go on with is left unfinished, with why, and the Job Failed; nothing else is done
    /// to its Source Set until a later Job, queued when the service next starts, finishes it. Returns the Job as it
    /// ends.
    pub fn run_repair_job(
        &self,
        id: i64,
        progress: Option<&(dyn Fn(Progress) + Sync)>,
    ) -> Result<Job> {
        // What it reads and writes is counted for it, even where it isn't handed its meter.
        let _metered = self.meter.job(id).on_this_thread();
        let job = self.job(id)?;
        let Some(plan) = job.repair else {
            return Err(Error::Refused(format!("job {id} is not a repair")));
        };
        if job.state != JobState::Running {
            return Err(Error::Refused(format!(
                "job {id} is {}, not running",
                job.state.as_str()
            )));
        }
        let ran = {
            let _unpacking = self.unpack_while_repairing();
            self.run_repair(plan, id, progress)
        };
        let why = match &ran {
            Ok(Ok(())) => None,
            Ok(Err(why)) => Some(why.clone()),
            Err(err) => Some(err.to_string()),
        };
        if let Some(why) = why {
            self.write(|tx| {
                tx.execute(
                    "UPDATE repair_plans SET recovery_error = ?2 WHERE id = ?1 AND finished_at IS NULL",
                    params![plan, why],
                )?;
                match finish_running(tx, &self.meter, id, JobState::Failed, Some(&why)) {
                    Err(Error::Io(_)) | Ok(()) => Ok(()),
                    Err(err) => Err(err),
                }
            })?;
        }
        drop(ran);
        // Additions whose files the repair kept aside are published from there by their Additions Jobs.
        self.write(|tx| crate::additions::queue_additions_jobs(tx).map(drop))?;
        self.job(id)
    }

    /// Asks the Queued or Running Repair, Build or Additions Job `id` to stop at its next safe point. A repair stops
    /// between two steps, or within a Build for an item nothing was yet changed for: each step that changed something,
    /// and every step of the same item, still ends as planned; every other is skipped. A Fill whose 7z waits at the
    /// archive gate stops waiting, even for an item already changed, and is skipped, leaving the 7z as it was and
    /// committing its item to nothing; an addition's move whose 7z waits fails its addition so. A build stops between
    /// two files, or within the staging of one: each file it put in place stays, recorded as built, and the original a
    /// conversion replaced is disposed of before it stops. An Additions Job stops between two additions: each it
    /// started is settled, and each it had not fails. A Calibration stops between two steps,
    /// keeping what it measured of the Host and each Root it finished; a Queued one ends at once. A Kept Files Job
    /// stops between two files: each it deleted or restored stays so, and the rest stay kept; a Queued one ends at
    /// once. An Ingest Job stops before each move it hasn't begun, which fails and leaves its item as it is; a move a
    /// stop cut off half-way is still finished.
    pub fn cancel_job(&self, id: i64) -> Result<Job> {
        self.write(|tx| {
            let job = job_by_id(tx, id)?;
            if !matches!(
                job.kind,
                JobKind::Repair
                    | JobKind::Build
                    | JobKind::Additions
                    | JobKind::Calibration
                    | JobKind::KeptFiles
                    | JobKind::Ingest
            ) {
                return Err(Error::Refused(format!(
                    "job {id} is not a repair, a build, an additions job, a calibration, a kept files job or an \
                     ingest job; only those can be cancelled"
                )));
            }
            if job.state.is_final() {
                return Err(Error::Conflict(format!("job {id} has already ended")));
            }
            if job.kind == JobKind::KeptFiles && job.state == JobState::Queued {
                // Nothing approved yet: it ends now, and changes nothing.
                tx.execute(
                    "UPDATE jobs SET cancel_requested_at = ?2 WHERE id = ?1",
                    params![id, now()],
                )?;
                crate::jobs::end_queued(
                    tx,
                    id,
                    JobState::Interrupted,
                    crate::kept_jobs::CANCELLED_QUEUED,
                )?;
                return job_by_id(tx, id);
            }
            if job.kind == JobKind::Calibration && job.state == JobState::Queued {
                // Nothing to stop at a safe point: it ends now, so it holds back no other Job.
                crate::calibration::end_queued(tx, id)?;
                return job_by_id(tx, id);
            }
            tx.execute(
                "UPDATE jobs SET cancel_requested_at = ?2, version = version + 1
                 WHERE id = ?1 AND cancel_requested_at IS NULL",
                params![id, now()],
            )?;
            job_by_id(tx, id)
        })
        .inspect(|_| self.meter.cancel(id))
    }

    /// Queues each incremental Audit a finished repair owes, once no other Job of its Source Set stands in the way.
    pub fn fulfil_repair_audits(&self) -> Result<OwedAudits> {
        let owed: Vec<i64> = self.read(|c| {
            let mut stmt =
                c.prepare("SELECT id FROM repair_plans WHERE audit_owed = 1 ORDER BY id")?;
            Ok(stmt
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut done = OwedAudits::default();
        for id in owed {
            if let Some(why) = self.queue_repair_audit(id)? {
                done.failed.push(why);
            }
            if let Some(job) = self.repair_plan(id)?.audit_job {
                done.queued.push(self.job(job)?);
            }
        }
        Ok(done)
    }

    /// Queues the incremental Audit repair `id` owes; one that must wait for another Job stays owed. Returns why it
    /// could not be queued, if it could not.
    fn queue_repair_audit(&self, id: i64) -> Result<Option<String>> {
        let (set, actor, readers, hashers): (String, String, i64, i64) = self.read(|c| {
            Ok(c.query_row(
                "SELECT s.name, p.approved_by, p.readers, p.hashers
                 FROM repair_plans p JOIN source_sets s ON s.id = p.source_set_id WHERE p.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?)
        })?;
        let workers = Workers {
            readers: (readers as usize).max(1),
            hashers: (hashers as usize).max(1),
        };
        let (job, owed, error) =
            match self.enqueue_audit(&set, None, &actor, workers, AuditEvidence::Incremental) {
                Ok(job) => (Some(job.id), false, None),
                Err(Error::JobActive { .. }) => (None, true, None),
                Err(err) => (None, false, Some(err.to_string())),
            };
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_plans SET audit_job_id = ?2, audit_owed = ?3, audit_error = ?4 WHERE id = ?1",
                params![id, job, owed, error],
            )?;
            Ok(())
        })?;
        Ok(error.map(|why| format!("an incremental audit of {set} after repair {id}: {why}")))
    }

    /// Carries out each step of approved repair `id` not yet ended, as Running Job `job`, then, once every step has
    /// ended, records what it did. `Err` says why it was left unfinished.
    fn run_repair(&self, id: i64, job: i64, progress: Option<&(dyn Fn(Progress) + Sync)>) -> Ran {
        let roots = &*self.roots();
        let plan = self.repair_plan(id)?;
        let content = &plan.content;
        let (_, marked) = self.read(|c| source_folder(c, content.set_id))?;
        let rule = match marked {
            true => MarkerRule::Required,
            false => MarkerRule::Creating,
        };
        // Until a step starts, nothing the plan names was changed, so a repair that cannot start ends rather than
        // being tried again; once one has, it is left for recovery to finish.
        let unstarted = self
            .read(|c| steps_of(c, id))?
            .iter()
            .all(|s| s.state == "pending");
        let stop = |why: String| -> Ran {
            if unstarted {
                self.abandon_repair(&plan, job, &why)?;
                return Ok(Err(why));
            }
            // A fill whose move a stop left unable to go on says why first: where its file went.
            let blocked = self.read(|c| blocked_moves(c, id))?;
            Ok(Err(match blocked.is_empty() {
                true => why,
                false => format!("{}; {why}", blocked.join("; ")),
            }))
        };
        // Nothing is written to, nor a marker made in, the folder of a Source Set once it is Unregistered.
        if let Err(Error::Conflict(why)) = self
            .read(|c| crate::lifecycle::check_live(c, RegistrationKind::SourceSet, content.set_id))
        {
            return stop(why);
        }
        let dir = match open_repairable(self, roots, content.set_id, rule)? {
            Ok(dir) => dir,
            Err(why) => return stop(why),
        };
        if Identity::from(content.folder) != dir.identity().map_err(io_err)? {
            return stop(format!(
                "{} is no longer the folder the plan was made for; nothing in it was changed",
                dir.path().display()
            ));
        }
        // Space freed since the approval may be taken again before the repair starts.
        if unstarted && let Some(why) = self.release_unfit(content) {
            return stop(why);
        }
        let mut placed = BTreeMap::new();
        for folder in placed_folders(content) {
            let opened = match open_placed(self, roots, folder)? {
                Ok(opened) => opened,
                Err(why) => return stop(why),
            };
            let root = self.read(|c| folder_by_id(c, folder))?.root;
            placed.insert(folder, (opened, self.meter.job(job).tally(Some(&root))));
        }
        // Cancelled before its first repair wrote the marker, nothing in the Source Set was changed, nor is.
        let untouched = !marked && self.cancel_requested(job)?;
        if !marked
            && !untouched
            && let Err(why) = self.bootstrap_marker(content.set_id, &dir)?
        {
            return stop(why);
        }
        if !untouched && let Err(why) = settle_dir_temps(self, Scope::Source(content.set_id), &dir)?
        {
            return Ok(Err(why));
        }
        let repairing = Repairing {
            plan: &plan,
            dir,
            to: self.meter.job(job).tally(Some(&content.root)),
            placed,
            held: std::cell::RefCell::new(Held::of(&plan)),
        };
        let total = self.read(|c| steps_of(c, id))?.len();
        let mut cancelled = self.read(|c| {
            Ok(c.query_row(
                "SELECT cancelled FROM repair_plans WHERE id = ?1",
                [id],
                |r| r.get::<_, bool>(0),
            )?)
        })?;
        if cancelled && let Err(why) = self.discard_skipped(&repairing)? {
            return Ok(Err(why));
        }
        for seq in 0..total {
            if !cancelled && (untouched || self.cancel_requested(job)?) {
                cancelled = true;
                if let Err(why) = self.cancel_uncommitted(&repairing)? {
                    return Ok(Err(why));
                }
            }
            let step = self.other_step(id, seq as u32)?;
            // A Build for an item nothing was yet changed for is dropped on a cancel, so a cancel stops its reads and
            // writes at once rather than wait out the caps, and is then taken at once, as before the next step.
            let droppable = !cancelled
                && !is_terminal(&step.state)
                && matches!(step.step, RepairStep::Build { .. })
                && !committed_items(&self.read(|c| steps_of(c, id))?).contains(&step.item);
            let fill = !is_terminal(&step.state) && matches!(step.step, RepairStep::Fill { .. });
            if !is_terminal(&step.state)
                && let Err(why) = self.run_step(&repairing, &step, droppable)?
            {
                return Ok(Err(why));
            }
            // A Fill whose 7z a cancel stopped waiting at the archive gate is skipped, having changed nothing: the
            // cancel is then taken at once, again if it was already, so that it skips the rest of the Fill's item
            // unless something else changed it, and the Job ends cancelled even when it was the last step.
            let stopped_fill = fill && {
                let ran = self.other_step(id, seq as u32)?;
                ran.state == "skipped"
                    && ran
                        .error
                        .as_deref()
                        .is_some_and(crate::ingest::moves::stopped_at_gate)
            };
            if (stopped_fill || droppable) && self.cancel_requested(job)? {
                cancelled = true;
                if let Err(why) = self.cancel_uncommitted(&repairing)? {
                    return Ok(Err(why));
                }
            }
            if let Some(progress) = progress {
                progress(Progress {
                    files_done: seq + 1,
                    files_total: total,
                });
            }
        }
        self.finish_repair(&plan, job, cancelled)?;
        Ok(Ok(()))
    }

    /// Ends approved repair `plan`, none of whose steps started, as its Job `job` fails with `why`: every step fails
    /// with it, the plan finishes, owing no Audit since nothing was changed, and its Source Set is released, all in one
    /// transaction: a stop before it leaves every step pending, so the Job queued after it abandons the plan again.
    fn abandon_repair(&self, plan: &RepairPlan, job: i64, why: &str) -> Result<()> {
        let at = now();
        self.fault_point(Fault::RepairAbandoning);
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = 'failed', error = ?2, finished_at = ?3
                 WHERE plan_id = ?1 AND state = 'pending'",
                params![plan.id, why, at],
            )?;
            let outcomes = Self::outcomes(tx, plan)?;
            tx.execute(
                "UPDATE repair_plans SET finished_at = ?2, outcomes = ?3, recovery_error = NULL WHERE id = ?1",
                params![plan.id, at, to_json(&outcomes)],
            )?;
            finish_running(tx, &self.meter, job, JobState::Failed, Some(why))
        })
    }

    /// Ends approved repair `plan`, none of whose steps started, in `tx` as voided: every step fails with `why`, and
    /// the plan finishes, owing no Audit, as when it is abandoned. Its queued Job is ended by the caller.
    pub(crate) fn void_repair(tx: &Transaction, plan: i64, why: &str, at: &str) -> Result<()> {
        tx.execute(
            "UPDATE repair_steps SET state = 'failed', error = ?2, finished_at = ?3
             WHERE plan_id = ?1 AND state = 'pending'",
            params![plan, why, at],
        )?;
        let plan = plan_by_id(tx, plan)?;
        let outcomes = Self::outcomes(tx, &plan)?;
        tx.execute(
            "UPDATE repair_plans SET finished_at = ?2, outcomes = ?3, recovery_error = NULL WHERE id = ?1",
            params![plan.id, at, to_json(&outcomes)],
        )?;
        Ok(())
    }

    /// Writes Source Set `set`'s first marker through `dir`, durably: that its temporary file is about to be created
    /// is committed first, and its identity as soon as it is; it is written and synced, renamed to the marker only
    /// while it is still that file and by a rename that never replaces anything, and the folder synced before the
    /// marker is recorded. A temporary file a stop left is written again and published, but only while it is the
    /// file recorded and holds no more than the marker, or, when its identity was not yet committed, the empty file
    /// this service's user just made.
    /// Anything else at either name, a marker that appeared meanwhile included, stops the repair with nothing changed.
    pub(crate) fn bootstrap_marker(
        &self,
        set: i64,
        dir: &FolderDir,
    ) -> Result<std::result::Result<(), String>> {
        let path = dir.path().display().to_string();
        let marker = SourceSetMarker {
            store: self.read(store_id)?,
            source_set: set,
        };
        let mut json = serde_json::to_vec_pretty(&marker).expect("a marker always serializes");
        json.push(b'\n');
        let (pending, recorded) = self.read(|c| {
            Ok(c.query_row(
                "SELECT marker_temp_pending, marker_temp_dev, marker_temp_ino FROM source_folders
                 WHERE source_set_id = ?1",
                [set],
                |r| {
                    let id = match (r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?) {
                        (Some(dev), Some(ino)) => Some(Identity::from_sql(dev, ino)),
                        _ => None,
                    };
                    Ok((r.get::<_, bool>(0)?, id))
                },
            )?)
        })?;
        let stat = |name: &str| dir.stat(name).map_err(io_err);
        let is_file = |st: &rustix::fs::Stat, id: Identity| {
            FolderDir::kind(st) == FileType::RegularFile && Identity::of(st) == id
        };
        let forget = |store: &Store| {
            store.write(|tx| {
                tx.execute(
                    "UPDATE source_folders SET marker_temp_pending = 0, marker_temp_dev = NULL,
                         marker_temp_ino = NULL WHERE source_set_id = ?1",
                    [set],
                )?;
                Ok(())
            })
        };
        if let Some(st) = stat(MARKER)? {
            // Renamed into place before a stop, or put there by something else.
            if let Some(id) = recorded
                && is_file(&st, id)
                && dir.read(MARKER, MARKER_LIMIT).map_err(io_err)? == json
            {
                dir.sync_holding(MARKER).map_err(io_err)?;
                return self.record_marker(set).map(Ok);
            }
            // The temporary file recorded is gone, so what is there may be what the rename published in its place.
            if recorded.is_some() && stat(MARKER_NEW)?.is_none() {
                return self.unpublish_marker(set, dir);
            }
            forget(self)?;
            return Ok(Err(format!(
                "{path}: a .stage-select marker appeared in it before its first repair wrote one; is this the right \
                 folder? Nothing in it was changed"
            )));
        }
        let not_it = |store: &Store| -> Result<std::result::Result<(), String>> {
            forget(store)?;
            Ok(Err(format!(
                "{path}: {MARKER_NEW} is not the file Stage Select was writing its marker to; move it out of the \
                 folder, then plan the repair again. Nothing in it was changed"
            )))
        };
        let at = dir.path().join(MARKER_NEW);
        // Why the marker temp, `st` as found, could not be opened to write with `e`, where its permissions or its
        // folder's keep Stage Select out: what is wrong and how to fix it, the temp left pending so that once the
        // Operator fixes it the next repair takes it up again. `None` for anything else.
        let denied = |e: &io::Error, st: Option<rustix::fs::Stat>| -> Option<String> {
            if e.kind() != io::ErrorKind::PermissionDenied {
                return None;
            }
            if let Ok(Some(why)) = dir.state_exposed() {
                return Some(why);
            }
            let st = st.filter(|st| FolderDir::kind(st) == FileType::RegularFile)?;
            crate::folder_dir::closed_to_others(
                crate::folder_dir::Opened::Not,
                &st,
                &at,
                crate::folder_dir::Needs::File,
                crate::folder_dir::PermissionFix::Deferred,
            )
            .err()
        };
        // Opened once: checked, written and published through the one descriptor, held throughout, so nothing put in
        // its place, even with the inode number it freed, is ever written to.
        let mut file = match (stat(MARKER_NEW)?, recorded) {
            (Some(found), Some(id)) => {
                let mut file = match dir.open_write(MARKER_NEW) {
                    Ok(file) => file,
                    Err(e) => {
                        if is_file(&found, id)
                            && let Some(why) = denied(&e, Some(found))
                        {
                            return Ok(Err(why));
                        }
                        return not_it(self);
                    }
                };
                let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
                let mut held = Vec::new();
                {
                    use std::io::Read;
                    (&mut file)
                        .take(MARKER_LIMIT)
                        .read_to_end(&mut held)
                        .map_err(io_err)?;
                }
                // Only what this store wrote to it, at most the marker.
                if !is_file(&st, id) || !json.starts_with(&held) {
                    return not_it(self);
                }
                file
            }
            (Some(found), None) if pending => {
                // Whoever owns it, as for Stage Select's own folders (ADR 0031). What it can't fix is left pending,
                // so that once the Operator fixes it the next repair takes it up again.
                let file = match dir.open_write(MARKER_NEW) {
                    Ok(file) => file,
                    Err(e) => match denied(&e, Some(found)) {
                        Some(why) => return Ok(Err(why)),
                        None => return not_it(self),
                    },
                };
                let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
                if !(st.st_size == 0 && st.st_nlink == 1) {
                    return not_it(self);
                }
                self.record_marker_temp(set, Identity::of(&st))?;
                file
            }
            (Some(_), _) => return not_it(self),
            (None, _) => {
                self.write(|tx| {
                    tx.execute(
                        "UPDATE source_folders SET marker_temp_pending = 1, marker_temp_dev = NULL,
                             marker_temp_ino = NULL WHERE source_set_id = ?1",
                        [set],
                    )?;
                    Ok(())
                })?;
                let file =
                    match parent_made(dir, MARKER_NEW).and_then(|_| dir.create_new(MARKER_NEW)) {
                        Ok(file) => file,
                        Err(e) => {
                            forget(self)?;
                            return Ok(Err(format!("{path}: {e}; nothing in it was changed")));
                        }
                    };
                // Made exclusively through this descriptor, so it is this store's: the umask's "other" bits are
                // taken off before anything is written, as for a folder it makes, with nothing to report.
                if let Ok(st) = rustix::fs::fstat(&file) {
                    // `st_mode` is `u32` on Linux and `u16` on macOS.
                    #[allow(clippy::unnecessary_cast)]
                    let mode = st.st_mode as u32 & 0o7777;
                    let _ = rustix::fs::fchmod(
                        &file,
                        rustix::fs::Mode::from_raw_mode((mode & !0o007) as _),
                    );
                }
                self.record_marker_temp(set, Identity::of_fd(&file).map_err(io_err)?)?;
                file
            }
        };
        let id = Identity::of_fd(&file).map_err(io_err)?;
        // Whichever way it was found or made, it is closed to others through the descriptor held before anything is
        // written to it, and again before it is published: a temp that came out, or was made, open to others is never
        // the marker. One that can't be closed is refused with how to fix it, its record kept, so that once it is
        // fixed the next repair takes it up again.
        let closed = |file: &std::fs::File| -> Result<std::result::Result<(), String>> {
            let st = rustix::fs::fstat(file).map_err(|e| io_err(e.into()))?;
            Ok(crate::folder_dir::closed_to_others(
                crate::folder_dir::Opened::File(std::os::fd::AsFd::as_fd(file)),
                &st,
                &at,
                crate::folder_dir::Needs::File,
                crate::folder_dir::PermissionFix::Allowed,
            )
            .map(|_| ()))
        };
        if let Err(why) = closed(&file)? {
            return Ok(Err(why));
        }
        self.fault_point(Fault::RepairMarkerChecked);
        {
            use std::io::{Seek, Write};
            file.set_len(0)
                .and_then(|()| file.rewind())
                .and_then(|()| file.write_all(&json))
                .and_then(|()| file.sync_all())
                .map_err(io_err)?;
        }
        self.fault_point(Fault::RepairMarkerWritten);
        if let Err(why) = closed(&file)? {
            return Ok(Err(why));
        }
        if !stat(MARKER_NEW)?.is_some_and(|st| is_file(&st, id)) {
            forget(self)?;
            return Ok(Err(format!(
                "{path}: {MARKER_NEW} was replaced while the marker was written; nothing in it was changed"
            )));
        }
        if let Err(e) = dir.rename_new(MARKER_NEW, dir, MARKER) {
            return Ok(Err(match e.kind() {
                io::ErrorKind::AlreadyExists => format!(
                    "{path}: a .stage-select marker appeared in it while its first repair wrote one; is this the \
                     right folder? Nothing in it was changed"
                ),
                _ => format!("{path}: {e}; nothing in it was changed"),
            }));
        }
        self.fault_point(Fault::RepairMarkerPublished);
        dir.sync_holding(MARKER).map_err(io_err)?;
        if !stat(MARKER)?.is_some_and(|st| is_file(&st, id)) {
            return self.unpublish_marker(set, dir);
        }
        self.record_marker(set).map(Ok)
    }

    /// Puts back, as the temporary name, what the first marker's rename published in place of the file recorded, by
    /// a rename that never replaces anything, then forgets the temporary file; never leaves it as the marker.
    fn unpublish_marker(
        &self,
        set: i64,
        dir: &FolderDir,
    ) -> Result<std::result::Result<(), String>> {
        let path = dir.path().display().to_string();
        if let Err(e) = dir.rename_new(MARKER, dir, MARKER_NEW) {
            return Ok(Err(format!(
                "{path}: its .stage-select marker was replaced as it was written, and what replaced it could not be \
                 moved back to {MARKER_NEW} ({e}); move it out of the folder, then plan the repair again"
            )));
        }
        dir.sync_holding(MARKER).map_err(io_err)?;
        self.write(|tx| {
            tx.execute(
                "UPDATE source_folders SET marker_temp_pending = 0, marker_temp_dev = NULL,
                     marker_temp_ino = NULL WHERE source_set_id = ?1",
                [set],
            )?;
            Ok(())
        })?;
        Ok(Err(format!(
            "{path}: its .stage-select marker was replaced as it was written, so what replaced it was moved back to \
             {MARKER_NEW}; move it out of the folder, then plan the repair again. Nothing else in it was changed"
        )))
    }

    fn record_marker_temp(&self, set: i64, id: Identity) -> Result<()> {
        let (dev, ino) = id.to_sql();
        self.write(|tx| {
            tx.execute(
                "UPDATE source_folders SET marker_temp_pending = 1, marker_temp_dev = ?2, marker_temp_ino = ?3
                 WHERE source_set_id = ?1",
                params![set, dev, ino],
            )?;
            Ok(())
        })
    }

    fn record_marker(&self, set: i64) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE source_folders SET marker_at = ?2, marker_temp_pending = 0, marker_temp_dev = NULL,
                     marker_temp_ino = NULL WHERE source_set_id = ?1",
                params![set, now()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn cancel_requested(&self, job: i64) -> Result<bool> {
        self.read(|c| {
            Ok(c.query_row(
                "SELECT cancel_requested_at IS NOT NULL FROM jobs WHERE id = ?1",
                [job],
                |r| r.get(0),
            )?)
        })
    }

    /// Once you cancel a repair: skips every step of each item nothing was yet changed for, deleting the files its
    /// Builds staged. An item is committed, and runs to its end, once one of its steps other than a Build has
    /// started, or a committed or started step keeping a file aside needs one of its Builds.
    fn cancel_uncommitted(&self, r: &Repairing) -> Ran {
        let steps = self.read(|c| steps_of(c, r.plan.id))?;
        let committed = committed_items(&steps);
        let skipped: Vec<i64> = steps
            .iter()
            .filter(|s| {
                !committed.contains(&s.item) && !matches!(s.state.as_str(), "failed" | "skipped")
            })
            .map(|s| s.id)
            .collect();
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_plans SET cancelled = 1 WHERE id = ?1",
                [r.plan.id],
            )?;
            for id in &skipped {
                tx.execute(
                    "UPDATE repair_steps SET state = 'skipped', error = ?2, finished_at = ?3 WHERE id = ?1",
                    params![
                        id,
                        "you cancelled the repair before it changed anything for this",
                        now()
                    ],
                )?;
            }
            Ok(())
        })?;
        self.fault_point(Fault::RepairCancelled);
        self.discard_skipped(r)
    }

    /// Deletes each file a skipped Build staged, if it is still there. Returns why one could not be, leaving the
    /// repair unfinished so a later Job tries again.
    fn discard_skipped(&self, r: &Repairing) -> Ran {
        for step in self.read(|c| steps_of(c, r.plan.id))? {
            if let (RepairStep::Build { .. }, "skipped", Some(name), Some(id)) = (
                &step.step,
                step.state.as_str(),
                &step.staged_name,
                step.staged,
            ) && let Err(why) = self.discard_staged(r, &step, name, id)?
            {
                return Ok(Err(why));
            }
        }
        Ok(Ok(()))
    }

    /// Records what repair `plan` did, the incremental Audit it owes, and the end of its Job `job`, in one
    /// transaction.
    fn finish_repair(&self, plan: &RepairPlan, job: i64, cancelled: bool) -> Result<()> {
        let outcomes = self.read(|c| Self::outcomes(c, plan))?;
        // A Source Set set aside whole is unregistered once every file is kept aside, and owes no Audit: there is
        // nothing left to audit. Otherwise it stays registered, and is audited as after any repair.
        let aside = plan.content.set_aside && !cancelled && outcomes.iter().all(|o| o.done);
        let set_aside = self.write(|tx| {
            tx.execute(
                "UPDATE repair_plans SET finished_at = ?2, outcomes = ?3, recovery_error = NULL, audit_owed = ?4
                 WHERE id = ?1",
                params![plan.id, now(), to_json(&outcomes), !aside],
            )?;
            match cancelled {
                true => finish_running(
                    tx,
                    &self.meter,
                    job,
                    JobState::Interrupted,
                    Some(
                        "you cancelled the repair; what it had started was finished, and the rest was left as it \
                         was",
                    ),
                ),
                false => finish_running(tx, &self.meter, job, JobState::Succeeded, None),
            }?;
            if !aside {
                return Ok(false);
            }
            let set = plan.content.set_id;
            if crate::lifecycle::holds_of(tx, RegistrationKind::SourceSet, set)?.is_empty() {
                crate::lifecycle::unregister_in(tx, RegistrationKind::SourceSet, set)?;
                return Ok(true);
            }
            tx.execute("UPDATE repair_plans SET audit_owed = 1 WHERE id = ?1", [plan.id])?;
            Ok(false)
        })?;
        if set_aside {
            self.settle_marker(RegistrationKind::SourceSet, plan.content.set_id)?;
        }
        self.fault_point(Fault::RepairFinished);
        Ok(())
    }

    /// What each item of repair `plan` came to, from its steps as recorded, read through `c`.
    fn outcomes(c: &Connection, plan: &RepairPlan) -> Result<Vec<RepairOutcome>> {
        let steps = steps_of(c, plan.id)?;
        let mut outcomes: Vec<RepairOutcome> = Vec::new();
        for step in &steps {
            let outcome = match outcomes.iter_mut().find(|o| o.item == step.item) {
                Some(outcome) => outcome,
                None => {
                    outcomes.push(RepairOutcome {
                        item: step.item.clone(),
                        done: true,
                        detail: Vec::new(),
                        error: None,
                    });
                    outcomes.last_mut().expect("just pushed")
                }
            };
            let describe = step.step.describe();
            match step.state.as_str() {
                "done" => outcome.detail.push(describe),
                _ => {
                    outcome.done = false;
                    let why = step.error.clone().unwrap_or_else(|| "not done".into());
                    outcome.detail.push(format!("did not {describe}: {why}"));
                    outcome.error.get_or_insert(why);
                }
            }
            outcome.detail.extend(step.note.clone());
        }
        let done_releases: std::collections::HashSet<String> = outcomes
            .iter()
            .filter(|o| o.done)
            .filter_map(|o| o.item.strip_prefix("game:"))
            .map(release_of)
            .collect();
        // A disc is stored apart when what stores it anew is not all in place.
        let unplaced = |item: &str| {
            steps.iter().any(|s| {
                s.item == item
                    && matches!(s.step, RepairStep::Publish { .. } | RepairStep::Fill { .. })
                    && s.state != "done"
            })
        };
        for outcome in outcomes.iter_mut().filter(|o| !o.done) {
            if let Some(game) = outcome.item.strip_prefix("game:")
                && done_releases.contains(&release_of(game))
                && unplaced(&outcome.item)
            {
                outcome.detail.push(format!(
                    "{game} was not repaired while another disc of the same game was, so the discs of this \
                     game are stored apart until a repair makes them alike"
                ));
            }
        }
        Ok(outcomes)
    }

    fn step_failed(&self, step: &StepRow, state: &str, why: String) -> Ran {
        self.fail_step(step, state, why)?;
        Ok(Ok(()))
    }

    fn fail_step(&self, step: &StepRow, state: &str, why: String) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = ?2, error = ?3, finished_at = ?4 WHERE id = ?1",
                params![step.id, state, why, now()],
            )?;
            Ok(())
        })
    }

    fn step_state(&self, step: &StepRow, state: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = ?2 WHERE id = ?1",
                params![step.id, state],
            )?;
            Ok(())
        })
    }

    fn step_done(&self, step: &StepRow, note: Option<String>) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = 'done', note = ?2, finished_at = ?3 WHERE id = ?1",
                params![step.id, note, now()],
            )?;
            Ok(())
        })
    }

    /// The state of step `seq` of the plan, and the step itself.
    fn other_step(&self, plan: i64, seq: u32) -> Result<StepRow> {
        self.read(|c| {
            c.query_row(
                &format!("{STEP_QUERY} WHERE plan_id = ?1 AND seq = ?2"),
                params![plan, seq as i64],
                step_from_row,
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("no step {seq} of repair plan {plan}")))
        })
    }

    /// Runs `step`; a Build `droppable` by a cancel stops its reads and writes for one ([`Interruptible`]).
    fn run_step(&self, r: &Repairing, step: &StepRow, droppable: bool) -> Ran {
        // A disc placed as a CHD is never completed where it is placed: no file of another format is written beside
        // it, whatever the plan says. Keeping its files aside, as a release does, writes nothing.
        let writes = match &step.step {
            RepairStep::Build { target, .. }
            | RepairStep::Fill { target, .. }
            | RepairStep::Publish { target, .. } => Some(target.as_str()),
            RepairStep::Rename { to, .. } => Some(to.as_str()),
            RepairStep::Keep { .. } | RepairStep::Delete { .. } => None,
        };
        if let Some(target) = writes.filter(|t| split_placed(t).is_some()) {
            let game = r.game_of(step);
            let set = r.plan.content.set_id;
            let as_chd = match game {
                Some(game) => self.read(|c| {
                    Ok(c.query_row(
                        "SELECT EXISTS (SELECT 1 FROM placed_files
                         WHERE source_set_id = ?1 AND game = ?2 AND chd_roms IS NOT NULL)",
                        params![set, game],
                        |r| r.get::<_, bool>(0),
                    )?)
                })?,
                None => false,
            };
            if as_chd {
                return self.step_failed(
                    step,
                    "failed",
                    format!(
                        "{} is placed as a CHD, so {target} is never written beside it; it was left as it is",
                        game.unwrap_or_default()
                    ),
                );
            }
        }
        match &step.step {
            RepairStep::Build {
                target,
                roms,
                sources,
                loose,
            } => self.run_build(r, step, (target, roms, sources, *loose), droppable),
            RepairStep::Keep { .. } => {
                let ran = self.run_keep_step(r, step);
                r.release(step.seq);
                ran
            }
            RepairStep::Rename {
                from,
                to,
                seen,
                roms,
                loose,
            } => self.run_rename(r, step, from, to, &seen_of(seen), roms, *loose),
            RepairStep::Publish { build, target } => self.run_publish(r, step, *build, target),
            RepairStep::Fill { .. } => self.run_fill(r, step),
            RepairStep::Delete {
                path,
                build,
                keep,
                publish,
                also,
            } => {
                let ran = self.run_delete(r, step, path, *build, *keep, *publish, also);
                r.release(step.seq);
                ran
            }
        }
    }

    /// Runs Keep step `step` once every step it waits for is done, and, for a Conversion's original, once every file
    /// converted from it verifies in place.
    fn run_keep_step(&self, r: &Repairing, step: &StepRow) -> Ran {
        let RepairStep::Keep {
            path,
            kept_name,
            reason,
            seen,
            needs,
            ..
        } = &step.step
        else {
            unreachable!("a keep step");
        };
        for need in needs {
            let needed = self.other_step(r.plan.id, *need)?;
            if needed.state != "done" {
                let why = match &needed.step {
                    // A placed CHD is released only with every file laid out beside it.
                    RepairStep::Keep { path: beside, .. } => format!(
                        "{path} was left as it is, since {beside} could not be set aside with it"
                    ),
                    // A file of another item, written with a copy of what this one holds.
                    RepairStep::Build { target, .. }
                    | RepairStep::Publish { target, .. }
                    | RepairStep::Fill { target, .. }
                    | RepairStep::Rename { to: target, .. }
                        if needed.item != step.item =>
                    {
                        format!(
                            "{path} was left as it is, since {target}, which would hold a copy of \
                                 what it holds, was not written"
                        )
                    }
                    _ => format!(
                        "{path} was left as it is, since its game's new file was not written"
                    ),
                };
                return self.step_failed(
                    step,
                    "skipped",
                    format!("{why}: {}", needed.error.unwrap_or_default()),
                );
            }
        }
        // A Conversion's original is set aside only once every file converted from it verifies, whether it is
        // to be deleted or not, and after a stop as before one, so that one that does not leaves it where it
        // is. A Keep a stop left moving finishes.
        let converted = match step.state.as_str() {
            "pending" => r.held.borrow().converted.get(&step.seq).cloned(),
            _ => None,
        };
        if let Some(pairs) = converted {
            for (build, publish) in pairs {
                if let Err(why) = self.converted_verified(r, build, publish)? {
                    return self.step_failed(
                            step,
                            "skipped",
                            format!(
                                "{path} was left as it is, since its converted file did not verify: {why}"
                            ),
                        );
                }
            }
        }
        // The file at a Rename's target is set aside only once the file renamed there still reads as
        // the plan found it, so that one changed since leaves both where they are: before a Keep starts, and
        // again when a stop left it moving with the file still in place.
        let unmoved = step.state == "pending"
            || (step.state == "moving" && still_seen(r, path, &seen_of(seen))?);
        if unmoved && let Some(why) = self.rename_onto_changed(r, path)? {
            return self.step_failed(
                    step,
                    "skipped",
                    format!(
                        "{path} was left as it is, as the file to be renamed in its place can't be: {why}"
                    ),
                );
        }
        self.run_keep(r, step, path, kept_name, reason, &seen_of(seen))
    }

    /// Writes a Build step's file under a staged name recorded first, from its sources while each is still the file
    /// the plan saw, and checks it against the DAT.
    ///
    /// A `droppable` step, stopped by a cancel while it writes its file, deletes what it staged and is left for the
    /// cancel to skip.
    fn run_build(
        &self,
        r: &Repairing,
        step: &StepRow,
        (target, roms, sources, loose): (&str, &[RepairRom], &BTreeMap<String, SeenFile>, bool),
        droppable: bool,
    ) -> Ran {
        let dir = &r.dir;
        // A staged file a stop left being deleted is deleted before anything is staged again.
        if let (Some(staged_name), Some(id), Some(_)) =
            (&step.staged_name, step.staged, &step.discard_slot)
            && let Err(why) = self.discard_staged(r, step, staged_name, id)?
        {
            return Ok(Err(why));
        }
        if let (Some(staged_name), "staging") = (&step.staged_name, step.state.as_str()) {
            match step.staged {
                Some(id) if is_file(dir, staged_name, id).map_err(io_err)? => {
                    let file = dir.open_file(staged_name).map_err(io_err)?;
                    let expected: Vec<_> = roms.iter().map(|r| r.rom.clone()).collect();
                    if checks_as(&file, &expected, loose, &r.to).is_ok() && file.sync_all().is_ok()
                    {
                        dir.sync_holding(staged_name).map_err(io_err)?;
                        // Its source was not read now, so no hash of it is trusted, and a conversion keeps it.
                        return self.build_staged(step, (&file, &r.to), None, (None, None));
                    }
                    drop(file);
                    if let Err(why) = self.discard_staged(r, step, staged_name, id)? {
                        return Ok(Err(why));
                    }
                }
                Some(_) => {}
                None if dir.stat(staged_name).map_err(io_err)?.is_some() => {
                    return self.step_failed(
                        step,
                        "failed",
                        format!(
                            "{}/{staged_name} is not the file Stage Select was writing; it was left as it is",
                            dir.path().display()
                        ),
                    );
                }
                None => {}
            }
        }
        if let Some(batch) = self.extraction_of(r, step, roms, sources, loose)? {
            return self.run_extraction(r, &batch, sources, droppable);
        }
        let staged_name = staged_name(base_name(target));
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = 'staging', staged_name = ?2, staged_dev = NULL, staged_ino = NULL,
                     staged_size = NULL, staged_mtime_ns = NULL, staged_sha256 = NULL
                 WHERE id = ?1",
                params![step.id, staged_name],
            )?;
            Ok(())
        })?;
        let file = match create_staged(dir, &staged_name) {
            Ok(file) => file,
            Err(e) => return self.step_failed(step, "failed", e.to_string()),
        };
        let id = Identity::of_fd(&file).map_err(io_err)?;
        let (dev, ino) = id.to_sql();
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET staged_dev = ?2, staged_ino = ?3 WHERE id = ?1",
                params![step.id, dev, ino],
            )?;
            Ok(())
        })?;
        type Written = (Option<String>, Option<String>);
        let interruptible = droppable.then(Interruptible::new);
        let mut opened: Vec<File> = Vec::new();
        // The staged file as it was once written, before it was checked and stamped, and the SHA-256 the check hashed
        // it to.
        let mut written_as: Option<Seen> = None;
        let mut checked: Option<String> = None;
        let written = (|| -> std::result::Result<Written, String> {
            let mut index: HashMap<&str, usize> = HashMap::new();
            for (path, seen) in sources {
                let file = r.open_source(path)?;
                let st = rustix::fs::fstat(&file).map_err(|e| e.to_string())?;
                if Seen::of(&st) != seen_of(seen) {
                    return Err(format!(
                        "{path} changed since the plan was made; it was left as it is"
                    ));
                }
                index.insert(path, opened.len());
                opened.push(file);
            }
            let in_set = opened.len();
            // A `.cue` sheet from a cue pack is read from the pack kept in the store, after every file of the
            // Source Set.
            let mut packs: HashMap<&str, usize> = HashMap::new();
            for pack in roms.iter().filter_map(|r| r.cue_pack.as_deref()) {
                if packs.contains_key(pack) {
                    continue;
                }
                let path = self.cue_pack_path(pack);
                let file = File::open(&path)
                    .map_err(|e| format!("the cue pack {pack} is no longer in the store: {e}"))?;
                packs.insert(pack, opened.len());
                opened.push(file);
            }
            let from: Vec<FromSource> = roms
                .iter()
                .map(|rom| {
                    let at = match &rom.cue_pack {
                        Some(pack) => packs[pack.as_str()],
                        None => index[rom.from.as_str()],
                    };
                    (&rom.rom, at, rom.member.as_deref())
                })
                .collect();
            // The Source Set's files are read from its Root, and a Placed Game's from its Library Folder's; the cue
            // packs, kept in the store and in no Root, are counted for the Job alone.
            let store = r.to.job().map(|job| job.tally(None)).unwrap_or_default();
            let tallies: Vec<&Tally> = sources.keys().map(|path| r.tally(path)).collect();
            let refs: Vec<(&File, &Tally)> = opened
                .iter()
                .enumerate()
                .map(|(i, file)| (file, if i < in_set { tallies[i] } else { &store }))
                .collect();
            // Every ROM a member of one ZIP of the Source Set: copied, not deflated again, when that ZIP is TorrentZip.
            let members: Option<Vec<(&ExpectedRom, &str)>> =
                (!loose && in_set == 1 && packs.is_empty())
                    .then(|| {
                        roms.iter()
                            .map(|rom| Some((&rom.rom, rom.member.as_deref()?)))
                            .collect()
                    })
                    .flatten();
            let copied = match &members {
                Some(members) => copy_members(&file, members, &opened[0], tallies[0], &r.to)?,
                None => None,
            };
            let read = match (copied, loose) {
                (Some(read), _) => vec![read],
                (None, true) => write_loose(&file, &from, &refs, &r.to)?,
                (None, false) => repack_sources(&file, &from, &refs, &r.to)?,
            };
            written_as = Some(Seen::of(
                &rustix::fs::fstat(&file).map_err(|e| e.to_string())?,
            ));
            let expected: Vec<_> = roms.iter().map(|r| r.rom.clone()).collect();
            checked = Some(
                checks_stamped(&file, &expected, loose, &r.to)
                    .map_err(|why| format!("the new {target} did not check: {why}"))?,
            );
            for ((path, seen), source) in sources.iter().zip(&opened) {
                let st = rustix::fs::fstat(source).map_err(|e| e.to_string())?;
                if Seen::of(&st) != seen_of(seen) {
                    return Err(format!(
                        "{path} changed while it was read; it was left as it is"
                    ));
                }
            }
            file.sync_all().map_err(|e| e.to_string())?;
            // What each file a conversion reads was, hashed as it was read while its stamp, ctime included, held
            // still: the hash its original must still have to be deleted.
            let reads: BTreeMap<&str, &str> = sources
                .iter()
                .zip(&read)
                .filter(|((_, seen), (_, size))| seen.file.size == *size)
                .map(|((path, _), (sha, _))| (path.as_str(), sha.as_str()))
                .collect();
            let single = match (reads.values().next(), sources.len(), packs.len()) {
                (Some(sha), 1, 0) => Some(sha.to_string()),
                _ => None,
            };
            let reads = (!reads.is_empty())
                .then(|| serde_json::to_string(&reads).expect("a map of strings"));
            Ok((single, reads))
        })();
        let interrupted = interruptible
            .as_ref()
            .is_some_and(Interruptible::interrupted);
        drop(interruptible);
        let (source_sha, reads) = match written {
            Ok(read) => read,
            Err(why) => {
                self.stamp_staged(step, (&file, &r.to), None)?;
                // The step stays unfinished until what it staged is deleted, so nothing is left behind untracked.
                if let Err(left) = self.discard_staged(r, step, &staged_name, id)? {
                    return Ok(Err(format!("{why}; {left}")));
                }
                if interrupted {
                    return Ok(Ok(()));
                }
                return self.step_failed(step, "failed", why);
            }
        };
        dir.sync_holding(&staged_name).map_err(io_err)?;
        let proof = checked.zip(written_as.as_ref());
        let built = self.build_staged(step, (&file, &r.to), proof, (source_sha, reads.clone()))?;
        if built.is_ok() {
            // What it read, and what it wrote, are held for the Delete steps that dispose of a Conversion's
            // originals: each is then read only this once.
            let read: BTreeMap<String, String> = reads
                .and_then(|json| serde_json::from_str(&json).ok())
                .unwrap_or_default();
            for ((path, seen), source) in sources.iter().zip(&opened) {
                if read.contains_key(path) {
                    r.hold_original(step.seq, path, source, seen_of(seen));
                }
            }
            if let Some(before) = &written_as {
                r.hold_staged(step.seq, &file, before);
            }
        }
        Ok(built)
    }

    /// The Build steps, `step` first, that extract a Game's ROMs from one ZIP of the Source Set into loose files, one
    /// each: `step` and the steps right after it of the same item, each reading only that ZIP as the plan saw it, none
    /// started. None when there is just `step`, which is then run alone.
    fn extraction_of(
        &self,
        r: &Repairing,
        step: &StepRow,
        roms: &[RepairRom],
        sources: &BTreeMap<String, SeenFile>,
        loose: bool,
    ) -> Result<Option<Vec<Extracting>>> {
        let one = |state: &str, staged: &Option<String>, roms: &[RepairRom]| match roms {
            [rom] if state == "pending" && staged.is_none() && rom.cue_pack.is_none() => {
                rom.member.clone().map(|member| (rom.rom.clone(), member))
            }
            _ => None,
        };
        if !loose || sources.len() != 1 {
            return Ok(None);
        }
        let Some((rom, member)) = one(&step.state, &step.staged_name, roms) else {
            return Ok(None);
        };
        let RepairStep::Build { target, .. } = &step.step else {
            return Ok(None);
        };
        let mut batch = vec![Extracting {
            step: step.clone(),
            target: target.clone(),
            rom,
            member,
        }];
        for next in self.read(|c| steps_of(c, r.plan.id))? {
            if next.seq <= step.seq {
                continue;
            }
            let RepairStep::Build {
                target,
                roms,
                sources: theirs,
                loose: true,
            } = &next.step
            else {
                break;
            };
            if next.item != step.item || theirs != sources {
                break;
            }
            let Some((rom, member)) = one(&next.state, &next.staged_name, roms) else {
                break;
            };
            batch.push(Extracting {
                target: target.clone(),
                step: next.clone(),
                rom,
                member,
            });
        }
        Ok((batch.len() > 1).then_some(batch))
    }

    /// Runs the Build steps of `batch` together: their staged files are recorded and created first, then written in
    /// one pass over the one ZIP they read, opened once and hashed as it is read while its stamp holds still, and
    /// each checked against the DAT. Each step records the hash that one read gave, which a conversion deletes its
    /// original by, as a step run alone would. When any fails, none is written.
    fn run_extraction(
        &self,
        r: &Repairing,
        batch: &[Extracting],
        sources: &BTreeMap<String, SeenFile>,
        droppable: bool,
    ) -> Ran {
        let dir = &r.dir;
        let (path, seen) = sources.iter().next().expect("one source");
        let mut staged: Vec<(&Extracting, String, File, Identity)> = Vec::new();
        let mut failed: Option<String> = None;
        for one in batch {
            let staged_name = staged_name(base_name(&one.target));
            self.write(|tx| {
                tx.execute(
                    "UPDATE repair_steps SET state = 'staging', staged_name = ?2, staged_dev = NULL,
                         staged_ino = NULL, staged_size = NULL, staged_mtime_ns = NULL, staged_sha256 = NULL
                     WHERE id = ?1",
                    params![one.step.id, staged_name],
                )?;
                Ok(())
            })?;
            let file = match create_staged(dir, &staged_name) {
                Ok(file) => file,
                Err(e) => {
                    failed = Some(e.to_string());
                    break;
                }
            };
            let id = Identity::of_fd(&file).map_err(io_err)?;
            let (dev, ino) = id.to_sql();
            self.write(|tx| {
                tx.execute(
                    "UPDATE repair_steps SET staged_dev = ?2, staged_ino = ?3 WHERE id = ?1",
                    params![one.step.id, dev, ino],
                )?;
                Ok(())
            })?;
            staged.push((one, staged_name, file, id));
        }
        let interruptible = droppable.then(Interruptible::new);
        // The ZIP read, held, and each staged file as it was once written, before it was checked and stamped, with the
        // SHA-256 its check hashed it to.
        let mut held: Option<File> = None;
        let mut written_as: Vec<(Seen, String)> = Vec::new();
        let written = match failed {
            Some(why) => Err(why),
            None => (|| -> std::result::Result<(String, u64), String> {
                let source = r.open_source(path)?;
                let st = rustix::fs::fstat(&source).map_err(|e| e.to_string())?;
                if Seen::of(&st) != seen_of(seen) {
                    return Err(format!(
                        "{path} changed since the plan was made; it was left as it is"
                    ));
                }
                let dests: Vec<&File> = staged.iter().map(|(_, _, file, _)| file).collect();
                let roms: Vec<(&ExpectedRom, &str)> = staged
                    .iter()
                    .map(|(one, ..)| (&one.rom, one.member.as_str()))
                    .collect();
                let read = write_loose_members(&dests, &roms, &source, r.tally(path), &r.to)?;
                for (one, _, file, _) in &staged {
                    let st = rustix::fs::fstat(file).map_err(|e| e.to_string())?;
                    let (sha, _) = verify_loose_stamped(file, &one.rom, &r.to)
                        .map_err(|why| format!("the new {} did not check: {why}", one.target))?;
                    written_as.push((Seen::of(&st), sha));
                }
                let st = rustix::fs::fstat(&source).map_err(|e| e.to_string())?;
                if Seen::of(&st) != seen_of(seen) {
                    return Err(format!(
                        "{path} changed while it was read; it was left as it is"
                    ));
                }
                held = Some(source);
                Ok(read)
            })(),
        };
        let interrupted = interruptible
            .as_ref()
            .is_some_and(Interruptible::interrupted);
        drop(interruptible);
        match written {
            Ok((sha, size)) => {
                // What the ZIP was, hashed as it was read while its stamp, ctime included, held still.
                let single = (seen.file.size == size).then_some(sha);
                let reads = single.as_ref().map(|sha| {
                    serde_json::to_string(&BTreeMap::from([(path.as_str(), sha.as_str())]))
                        .expect("a map of strings")
                });
                for (_, staged_name, _, _) in &staged {
                    dir.sync_holding(staged_name).map_err(io_err)?;
                }
                for ((one, _, file, _), (before, sha)) in staged.iter().zip(&written_as) {
                    let proof = Some((sha.clone(), before));
                    let read = (single.clone(), reads.clone());
                    if let Err(why) = self.build_staged(&one.step, (file, &r.to), proof, read)? {
                        return Ok(Err(why));
                    }
                }
                // The ZIP read once, and each file written from it, are held for the Delete step that disposes of
                // it: each is then read only this once.
                for ((one, _, file, _), (before, _)) in staged.iter().zip(&written_as) {
                    if let (Some(source), Some(_)) = (&held, &single) {
                        r.hold_original(one.step.seq, path, source, seen_of(seen));
                    }
                    r.hold_staged(one.step.seq, file, before);
                }
                Ok(Ok(()))
            }
            Err(why) => {
                for (one, staged_name, file, id) in &staged {
                    self.stamp_staged(&one.step, (file, &r.to), None)?;
                    // The step stays unfinished until what it staged is deleted, so nothing is left behind untracked.
                    if let Err(left) = self.discard_staged(r, &one.step, staged_name, *id)? {
                        return Ok(Err(format!("{why}; {left}")));
                    }
                }
                if interrupted {
                    return Ok(Ok(()));
                }
                for one in batch {
                    self.fail_step(&one.step, "failed", why.clone())?;
                }
                Ok(Ok(()))
            }
        }
    }

    /// Records a Build step done, with the stamp of what it staged read through `file`, the descriptor that wrote or
    /// checked it, or taken from `proof`, and what it read its sources as, recorded only with the step done so a stop
    /// before then leaves no read of them trusted.
    fn build_staged(
        &self,
        step: &StepRow,
        file: (&File, &Tally),
        proof: Option<(String, &Seen)>,
        (source_sha, reads): (Option<String>, Option<String>),
    ) -> Ran {
        let sha = self.stamp_staged(step, file, proof)?;
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET state = 'done', sha256 = ?2, finished_at = ?3, source_sha256 = ?4,
                 source_reads = ?5 WHERE id = ?1",
                params![step.id, sha, now(), source_sha, reads],
            )?;
            Ok(())
        })?;
        self.fault_point(Fault::RepairStaged(step.seq));
        Ok(Ok(()))
    }

    /// Records the size, modification time and SHA-256 of the file a step staged, read through `file`, a descriptor
    /// held since it was written or checked, its bytes counted to `tally`. Returns the SHA-256.
    ///
    /// `proof` is the SHA-256 the check of it hashed it to and the stamp it had, ctime included, before that check:
    /// while `file` still has that stamp nothing has written to it since, and that SHA-256 is taken unread.
    fn stamp_staged(
        &self,
        step: &StepRow,
        (file, tally): (&File, &Tally),
        proof: Option<(String, &Seen)>,
    ) -> Result<String> {
        let st = rustix::fs::fstat(file).map_err(|e| io_err(e.into()))?;
        let sha = match proof {
            Some((sha, before)) if Seen::of(&st) == *before => sha,
            _ => sha256_of(file, tally).map_err(io_err)?.0,
        };
        let stat = file_stat(&st);
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET staged_size = ?2, staged_mtime_ns = ?3, staged_sha256 = ?4 WHERE id = ?1",
                params![step.id, stat.size as i64, stat.mtime_ns.to_string(), sha],
            )?;
            Ok(())
        })?;
        Ok(sha)
    }

    /// The stamp recorded through its descriptor when step `seq` wrote its staged file, if any.
    fn staged_stamp(&self, plan: i64, seq: u32) -> Result<Option<FileStat>> {
        self.read(|c| {
            let row: Option<(Option<i64>, Option<String>)> = c
                .query_row(
                    "SELECT staged_size, staged_mtime_ns FROM repair_steps WHERE plan_id = ?1 AND seq = ?2",
                    params![plan, seq as i64],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            Ok(match row {
                Some((Some(size), Some(mtime))) => mtime.parse().ok().map(|mtime_ns| FileStat {
                    size: size as u64,
                    mtime_ns,
                }),
                _ => None,
            })
        })
    }

    /// Deletes a staged file Stage Select wrote and will not publish: moved into the private `.deleting` folder
    /// under a slot recorded on `step` first, and deleted there only while it is still the file `id`. Anything else
    /// found in the slot was swapped in for it and is put back under `staged_name`, never deleted. Resumes from
    /// wherever a stop left the file; the intent is cleared only once the slot is empty and the file is gone from
    /// `staged_name`. Returns why it could not be, leaving the intent for a later try.
    fn discard_staged(
        &self,
        r: &Repairing,
        step: &StepRow,
        staged_name: &str,
        id: Identity,
    ) -> Ran {
        let dir = &r.dir;
        let left = || Ok(Err(undeleted(dir, staged_name)));
        type Recorded = (Option<String>, Option<String>, Option<(FileStat, String)>);
        let (recorded, kept, stamp): Recorded = self.read(|c| {
            Ok(c.query_row(
                "SELECT discard_slot, discard_kept, staged_size, staged_mtime_ns, staged_sha256 FROM repair_steps
                 WHERE id = ?1",
                [step.id],
                |r| {
                    let stamp = match (
                        r.get::<_, Option<i64>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ) {
                        (Some(size), Some(mtime), Some(sha)) => mtime.parse().ok().map(|mtime_ns| {
                            (
                                FileStat {
                                    size: size as u64,
                                    mtime_ns,
                                },
                                sha,
                            )
                        }),
                        _ => None,
                    };
                    Ok((r.get(0)?, r.get(1)?, stamp))
                },
            )?)
        })?;
        let here = is_file(dir, staged_name, id).map_err(io_err)?;
        if recorded.is_none() && !here {
            return Ok(Ok(()));
        }
        let slot = match recorded {
            Some(slot) => slot,
            None => {
                let slot = format!("repair-staged-{}", unique());
                self.write(|tx| {
                    tx.execute(
                        "UPDATE repair_steps SET discard_slot = ?2, discard_ctime_ns = NULL WHERE id = ?1",
                        params![step.id, slot],
                    )?;
                    Ok(())
                })?;
                slot
            }
        };
        let Ok(Some(deleting)) = open_area_deleting(self, r.scope(), dir, true)? else {
            return left();
        };
        let mut _pin = None;
        if here && kept.is_none() {
            _pin = dir.pin(staged_name, id);
            if dir.rename_new(staged_name, &deleting, &slot).is_err() {
                return left();
            }
            // Its ctime, which the rename moved, read through the descriptor held across it.
            if let Some(held) = &_pin {
                let moved = rustix::fs::fstat(held).map_err(|e| io_err(e.into()))?;
                if Identity::of(&moved) == id {
                    let ctime = ctime_ns(&moved).to_string();
                    self.write(|tx| {
                        tx.execute(
                            "UPDATE repair_steps SET discard_ctime_ns = ?2 WHERE id = ?1",
                            params![step.id, ctime],
                        )?;
                        Ok(())
                    })?;
                }
            }
            self.fault_point(Fault::RepairDiscarding(step.seq));
        }
        // Whether this call or one before a stop moved it, both folders are synced before it is deleted.
        dir.sync_holding(staged_name).map_err(io_err)?;
        deleting.sync().map_err(io_err)?;
        if let Some(kept) = kept {
            return self.keep_discarded(r, step, &deleting, &slot, staged_name, id, &kept);
        }
        match deleting.stat(&slot).map_err(io_err)? {
            Some(st)
                if FolderDir::kind(&st) == FileType::RegularFile && Identity::of(&st) == id =>
            {
                // Deleted only while it matches the stamp recorded as it was written, read through one descriptor;
                // anything else, or a file with no stamp, is kept.
                let moved: Option<String> = self.read(|c| {
                    Ok(c.query_row(
                        "SELECT discard_ctime_ns FROM repair_steps WHERE id = ?1",
                        [step.id],
                        |r| r.get(0),
                    )?)
                })?;
                let moved = moved.and_then(|at| at.parse::<i128>().ok());
                let file = deleting.open_file(&slot).map_err(io_err)?;
                let held = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
                let matches = match (&stamp, moved) {
                    (Some((stat, sha)), Some(moved))
                        if Identity::of(&held) == id && file_stat(&held) == *stat =>
                    {
                        still_sha256(&file, moved, &r.to).map_err(io_err)?.as_ref() == Some(sha)
                    }
                    _ => false,
                };
                if !matches {
                    drop(file);
                    let kept = self.record_discard_kept(r, step, staged_name)?;
                    return self.keep_discarded(r, step, &deleting, &slot, staged_name, id, &kept);
                }
                deleting.unlink(&slot).map_err(io_err)?;
                deleting.sync().map_err(io_err)?;
            }
            Some(_) => {
                if deleting.rename_new(&slot, dir, staged_name).is_err() {
                    return Ok(Err(format!(
                        "what was moved to be deleted from {}/{staged_name} is not the file Stage Select staged, \
                         and could not be put back; it was left at .stage-select/retained/.deleting/{slot}",
                        dir.path().display()
                    )));
                }
                deleting.sync().map_err(io_err)?;
                dir.sync_holding(staged_name).map_err(io_err)?;
            }
            None => {}
        }
        if is_file(dir, staged_name, id).map_err(io_err)?
            || deleting.stat(&slot).map_err(io_err)?.is_some()
        {
            return left();
        }
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET discard_slot = NULL, discard_ctime_ns = NULL WHERE id = ?1",
                [step.id],
            )?;
            Ok(())
        })?;
        Ok(Ok(()))
    }

    /// Records the kept name, free in this repair's generation, a staged file that can't be told to be the one
    /// written is moved to from its slot instead of being deleted.
    fn record_discard_kept(
        &self,
        r: &Repairing,
        step: &StepRow,
        staged_name: &str,
    ) -> Result<String> {
        let generation =
            match open_retention(self, r.scope(), &r.dir, r.plan.content.generation, true)? {
                Ok(Some(retention)) => retention.generation,
                _ => return Err(Error::Io("the kept files folder is missing".into())),
            };
        let leaf = staged_name.rsplit('/').next().unwrap_or(staged_name);
        let kept = (1..)
            .map(|n| kept_name(leaf, n))
            .find(|name| matches!(generation.stat(name), Ok(None)))
            .expect("a free name");
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET discard_kept = ?2 WHERE id = ?1",
                params![step.id, kept],
            )?;
            Ok(())
        })?;
        Ok(kept)
    }

    /// Moves what is in a staged file's slot, `id` but not the file written, into this repair's kept files as
    /// `kept`, recorded before, without replacing anything, and records it kept, clearing the discard, in one
    /// transaction; from wherever a stop left it. Never deletes it.
    #[allow(clippy::too_many_arguments)]
    fn keep_discarded(
        &self,
        r: &Repairing,
        step: &StepRow,
        deleting: &FolderDir,
        slot: &str,
        staged_name: &str,
        id: Identity,
        kept: &str,
    ) -> Ran {
        let content = &r.plan.content;
        let generation = match open_retention(self, r.scope(), &r.dir, content.generation, true)? {
            Ok(Some(retention)) => retention.generation,
            _ => return Ok(Err(undeleted(&r.dir, staged_name))),
        };
        let _pin = deleting.pin(slot, id);
        if deleting.stat(slot).map_err(io_err)?.is_some()
            && let Err(e) = deleting.rename_new(slot, &generation, kept)
        {
            return Ok(Err(format!(
                "{}/{staged_name}, a file Stage Select staged, changed since it was written, and could not be kept \
                 aside ({e}); it was left at .stage-select/retained/.deleting/{slot}",
                r.dir.path().display()
            )));
        }
        deleting.sync().map_err(io_err)?;
        generation.sync().map_err(io_err)?;
        let staged = format!(
            "{}/{staged_name}, a file Stage Select staged,",
            r.dir.path().display()
        );
        let st = match kept_found((&r.dir, &generation), content.generation, kept, &staged)? {
            Err(moved) => return Ok(Err(moved)),
            Ok(Some(st)) if FolderDir::kind(&st) == FileType::RegularFile => st,
            _ => {
                return Ok(Err(format!(
                    "{}/{staged_name}, a file Stage Select staged, changed since it was written, and is neither in \
                     .stage-select/retained/.deleting/{slot} nor kept as {kept}",
                    r.dir.path().display()
                )));
            }
        };
        let found = Identity::of(&st);
        let (dev, ino) = found.to_sql();
        let file = file_stat(&st);
        let note = format!(
            "{staged_name}, a file this repair staged, changed since it was written, so it was kept as {kept} \
             rather than deleted"
        );
        self.write(|tx| {
            let recorded: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT dev, ino FROM source_kept
                     WHERE source_set_id = ?1 AND generation = ?2 AND kept_name = ?3",
                    params![content.set_id, content.generation as i64, kept],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if recorded.is_none() {
                tx.execute(
                    "INSERT INTO source_kept (source_set_id, plan_id, generation, name, kept_name, reason, size,
                                              mtime_ns, dev, ino, kept_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        content.set_id,
                        r.plan.id,
                        content.generation as i64,
                        staged_name,
                        kept,
                        "a file a repair staged, changed since it was written",
                        file.size as i64,
                        file.mtime_ns.to_string(),
                        dev,
                        ino,
                        now()
                    ],
                )?;
            }
            tx.execute(
                "UPDATE repair_steps SET discard_slot = NULL, discard_kept = NULL, discard_ctime_ns = NULL,
                     note = COALESCE(note || '; ', '') || ?2 WHERE id = ?1",
                params![step.id, note],
            )?;
            Ok(())
        })?;
        Ok(Ok(()))
    }

    /// Keeps `path` aside as `kept`, by one rename that never replaces anything, with the intent recorded first. A
    /// placed CHD, or a file laid out beside a release's CHDs, kept aside releases what it is of the release, and each
    /// disc of the release whose CHD is gone is then no longer placed either: each forgotten only while its Library
    /// Folder is still the one at its path and nothing is at its path.
    #[allow(clippy::too_many_arguments)]
    fn run_keep(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
        kept: &str,
        reason: &str,
        seen: &Seen,
    ) -> Ran {
        let kept_placed = split_placed(path).map(|(folder, rel)| (folder, rel.to_owned()));
        let others = self.other_placed_chds(r, step, path)?;
        let done = |tx: &Transaction, kept_id: i64| -> Result<()> {
            // Each is looked for again as the Keep is recorded: one put back since, or in a folder that can't be shown to
            // be the one at its path, stays placed, and the kept copy stays kept, so the release is parted, for the next
            // repair to release the rest of.
            for (folder, placed) in kept_placed.iter().chain(&others) {
                if self.held_in_place(r, *folder)?.is_ok()
                    && r.holds(&placed_path(*folder, placed)).map_err(io_err)? == Some(false)
                {
                    crate::placements::forget_placed(tx, *folder, placed)?;
                }
            }
            tx.execute(
                "UPDATE repair_steps SET state = 'done', kept_id = ?2, finished_at = ?3 WHERE id = ?1",
                params![step.id, kept_id, now()],
            )?;
            Ok(())
        };
        match self.keep_file(r, step, path, kept, reason, seen, &done)? {
            Ok(Some(_)) => {
                if let Ok((base, rel)) = r.locate(path) {
                    remove_emptied(base, rel);
                }
                self.fault_point(Fault::RepairStepDone(step.seq));
                Ok(Ok(()))
            }
            Ok(None) => Ok(Ok(())),
            Err(why) => Ok(Err(why)),
        }
    }

    /// The other placed CHDs, by Library Folder and path, of the release that step `step`'s Game belongs to, when its
    /// Keep of `path` releases part of it: those it forgets if it finds them gone. A CHD's Keep forgets them; a Keep
    /// of a file laid out beside the CHDs does only when the plan keeps none of them, every one being gone, and only
    /// when it is the release's last Keep, which needs every one before it: so a release stays recorded by its CHDs
    /// until one of them is kept, and by its records until every file beside them is.
    fn other_placed_chds(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
    ) -> Result<Vec<(i64, String)>> {
        let (Some(game), Some((folder, rel))) = (r.game_of(step), split_placed(path)) else {
            return Ok(Vec::new());
        };
        let release = release_of(game);
        let (this, others): (Vec<_>, Vec<_>) = self
            .read(|c| crate::placements::placed_chds_of(c, r.plan.content.set_id))?
            .into_iter()
            .filter(|c| release_of(&c.game) == release)
            .map(|c| (c.folder, c.path))
            .partition(|(f, p)| (*f, p.as_str()) == (folder, rel));
        let kept = |(f, p): &(i64, String)| {
            r.plan.content.steps.iter().any(
                |s| matches!(&s.step, RepairStep::Keep { path, .. } if *path == placed_path(*f, p)),
            )
        };
        // The release's own last Keep, by its discs' items: no other item's Keep, such as a Conflicting Entry's.
        let last = r
            .plan
            .content
            .steps
            .iter()
            .rposition(|s| {
                matches!(s.step, RepairStep::Keep { .. })
                    && s.item
                        .strip_prefix("game:")
                        .is_some_and(|g| release_of(g) == release)
            })
            .is_some_and(|last| last == step.seq as usize);
        Ok(
            match this.is_empty() && (others.iter().any(kept) || !last) {
                true => Vec::new(),
                false => others,
            },
        )
    }

    /// Moves `path` into the kept files of this repair's generation as `kept`, while it is the file `seen`, then
    /// records it kept and runs `finish` in the same transaction, so that the step ends with the record. A record a
    /// stop left, of this file under this name, is taken as this one. `None` when the step failed instead, as
    /// recorded; `Err` leaves it for recovery.
    #[allow(clippy::too_many_arguments)]
    fn keep_file(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
        kept: &str,
        reason: &str,
        seen: &Seen,
        finish: &dyn Fn(&Transaction, i64) -> Result<()>,
    ) -> Result<std::result::Result<Option<i64>, String>> {
        let content = &r.plan.content;
        // A Placed Game's file is kept aside into the Source Set's kept files, from its Library Folder.
        let found = r
            .locate(path)
            .and_then(|(base, rel)| Ok((base, parent_of(base, rel)?)));
        let (base, (parent, name)) = match found {
            Ok(found) => found,
            Err(e) => {
                self.fail_step(step, "failed", format!("{e}; it was left as it is"))?;
                return Ok(Ok(None));
            }
        };
        let parent = parent.as_ref().unwrap_or(base);
        let retention = match open_retention(self, r.scope(), &r.dir, content.generation, true)? {
            Ok(Some(retention)) => retention,
            Ok(None) => return Ok(Err("the kept files folder is missing".into())),
            Err(why) => return Ok(Err(why)),
        };
        let generation = &retention.generation;
        // A Placed Game's file no rename takes into the Source Set's kept files is copied there instead.
        let across = |e: Option<&io::Error>| -> Result<bool> {
            Ok(split_placed(path).is_some()
                && (carrying(self, step.id)? || self.across_filesystems(e)))
        };
        // The descriptor its Conversion's Build step read it through, held: proves it, kept here by a rename made
        // now, while it still shows it as read. None other is held.
        let mut held = r.held.borrow_mut().originals.remove(path);
        if across(None)? && (step.state == "pending" || carrying(self, step.id)?) {
            return self.keep_across(
                r,
                step,
                path,
                (base, parent, name),
                kept,
                reason,
                seen,
                finish,
            );
        }
        let in_place = is_seen(parent, name, seen).map_err(io_err)?;
        let mut pin = None;
        if step.state == "pending" || (in_place && step.state == "moving") {
            if !in_place {
                self.fail_step(
                    step,
                    "failed",
                    format!("{path} changed since the plan was made; it was left as it is"),
                )?;
                return Ok(Ok(None));
            }
            self.step_state(step, "moving")?;
            pin = parent.pin(name, seen.identity);
            // Written to since it was read, it is still kept aside, but never by a stamp a deletion trusts without
            // reading it again: the rename moves its ctime, which would hide that.
            held = held.filter(|h| {
                h.read == *seen
                    && matches!(rustix::fs::fstat(&h.file), Ok(st) if Seen::of(&st) == *seen)
            });
            if let Err(e) = parent.rename_new(name, generation, kept) {
                if across(Some(&e))? {
                    drop(pin);
                    return self.keep_across(
                        r,
                        step,
                        path,
                        (base, parent, name),
                        kept,
                        reason,
                        seen,
                        finish,
                    );
                }
                self.fail_step(
                    step,
                    "failed",
                    format!("{path} could not be set aside: {e}; it was left as it is"),
                )?;
                return Ok(Ok(None));
            }
            // Its ctime just after the rename, read through the descriptor held across it, before anything else.
            held = held.and_then(|h| {
                let st = rustix::fs::fstat(&h.file).ok()?;
                (Identity::of(&st) == seen.identity && file_stat(&st) == seen.file).then(|| {
                    HeldOriginal {
                        kept_ctime: Some(ctime_ns(&st)),
                        ..h
                    }
                })
            });
            self.fault_point(Fault::RepairMoved(step.seq));
        } else {
            held = None;
        }
        // Whether this call or one before a stop moved it, both folders are synced before it is recorded kept.
        parent.sync().map_err(io_err)?;
        generation.sync().map_err(io_err)?;
        let found = match kept_found((&r.dir, generation), content.generation, kept, path)? {
            Ok(found) => found,
            Err(moved) => {
                self.fail_step(step, "failed", moved)?;
                return Ok(Ok(None));
            }
        };
        let st = match found {
            // The stamp recorded is the one `seen` was trusted with, never one taken from the kept name now.
            Some(st)
                if FolderDir::kind(&st) == FileType::RegularFile
                    && Identity::of(&st) == seen.identity
                    && file_stat(&st) == seen.file =>
            {
                st
            }
            Some(st) => {
                return self.keep_substitute(r, step, path, (parent, name), generation, kept, &st);
            }
            None => {
                self.fail_step(
                    step,
                    "failed",
                    format!("{path} is neither where it was nor kept as {kept}"),
                )?;
                return Ok(Ok(None));
            }
        };
        let file = file_stat(&st);
        // Its ctime once kept, read through the descriptor held across the rename: never one read from a name.
        let kept_ctime = match &held {
            Some(h) => h.kept_ctime,
            None => pin
                .as_ref()
                .and_then(|pin| rustix::fs::fstat(pin).ok())
                .filter(|st| Identity::of(st) == seen.identity && file_stat(st) == seen.file)
                .map(|st| ctime_ns(&st)),
        }
        .map(|ctime| ctime.to_string());
        let (dev, ino) = seen.identity.to_sql();
        let kept_id = self.write(|tx| {
            let recorded: Option<(i64, i64, i64, String)> = tx
                .query_row(
                    "SELECT id, dev, ino, name FROM source_kept
                     WHERE source_set_id = ?1 AND generation = ?2 AND kept_name = ?3",
                    params![content.set_id, content.generation as i64, kept],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            if let Some((id, rdev, rino, name)) = recorded {
                if (rdev, rino) != (dev, ino) || name != path {
                    return Ok(Err(format!(
                        "{kept} in the kept files is recorded as another file than {path}; it was left as it is"
                    )));
                }
                finish(tx, id)?;
                return Ok(Ok(id));
            }
            tx.execute(
                "INSERT INTO source_kept (source_set_id, plan_id, generation, name, kept_name, reason, size,
                                          mtime_ns, dev, ino, kept_at, kept_ctime_ns)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    content.set_id,
                    r.plan.id,
                    content.generation as i64,
                    path,
                    kept,
                    reason,
                    file.size as i64,
                    file.mtime_ns.to_string(),
                    dev,
                    ino,
                    now(),
                    kept_ctime
                ],
            )?;
            let id = tx.last_insert_rowid();
            finish(tx, id)?;
            Ok(Ok(id))
        })?;
        // Held on for the Delete step that deletes it, by the ctime just recorded.
        if let (Ok(_), Some(held)) = (&kept_id, held)
            && held.kept_ctime.is_some()
        {
            r.held.borrow_mut().originals.insert(path.to_owned(), held);
        }
        Ok(kept_id.map(Some))
    }

    /// Keeps the Placed Game's file `path`, in the Library Folder `lib` as `name` in `parent`, aside as `kept` in the
    /// Source Set's kept files of this repair's generation, where no rename takes it: copied there and recorded kept
    /// first, so its Game always has a copy recorded, then deleted where it was placed only while it is still exactly
    /// what was copied ([`crate::carry`]), and then `finish` runs. When it can't be proven unchanged, it stays placed,
    /// its copy stays kept, and the step fails saying why.
    #[allow(clippy::too_many_arguments)]
    fn keep_across(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
        (lib, parent, name): (&FolderDir, &FolderDir, &str),
        kept: &str,
        reason: &str,
        seen: &Seen,
        finish: &dyn Fn(&Transaction, i64) -> Result<()>,
    ) -> Result<std::result::Result<Option<i64>, String>> {
        let content = &r.plan.content;
        let Some((folder, _)) = split_placed(path) else {
            return Ok(Err(format!("{path} is not a placed game's file")));
        };
        let generation = match open_retention(self, r.scope(), &r.dir, content.generation, true)? {
            Ok(Some(retention)) => retention.generation,
            Ok(None) => return Ok(Err("the kept files folder is missing".into())),
            Err(why) => return Ok(Err(why)),
        };
        let deleting = match open_area_deleting(self, Scope::Library(folder), lib, true)? {
            Ok(Some(deleting)) => deleting,
            Ok(None) => {
                return Ok(Err(
                    "the play library folder's private .deleting folder is missing".into(),
                ));
            }
            Err(why) => return Ok(Err(why)),
        };
        // A copy not yet begun is made only while it fits: one a plan counted on a rename, which then fails across
        // mounts, was never counted.
        if !carrying(self, step.id)? {
            let needs = rounded(seen.file.size);
            if let Some(short) = short_of(self.free_in(&r.dir), needs) {
                self.fail_step(
                    step,
                    "failed",
                    format!(
                        "{path} is on another filesystem than your source set's kept files, and copying it there \
                         needs {} free in root {}, and {short}; it was left as it is",
                        bytes(needs),
                        content.root
                    ),
                )?;
                return Ok(Ok(None));
            }
        }
        let original = crate::carry::Original {
            dir: parent,
            name,
            label: path,
            id: seen.identity,
            file: seen.file.clone(),
            ctime: Some(seen.ctime_ns),
            sha256: None,
            deleting: &deleting,
            tally: r.tally(path),
        };
        let intents = StepCarry {
            store: self,
            step: step.id,
            seq: step.seq,
        };
        self.step_state(step, "moving")?;
        let dest = crate::carry::Dest {
            root: &r.dir,
            dir: &generation,
            name: kept,
            rel: None,
            tally: &r.to,
        };
        let carried = match crate::carry::copy(&original, &dest, &intents)? {
            Ok(carried) => carried,
            Err(why) => {
                self.fail_step(
                    step,
                    "failed",
                    format!("{path} could not be set aside: {why}; it was left as it is"),
                )?;
                return Ok(Ok(None));
            }
        };
        let st = carried.st;
        self.fault_point(Fault::RepairMoved(step.seq));
        match kept_found((&r.dir, &generation), content.generation, kept, path)? {
            Ok(Some(found)) if Identity::of(&found) == Identity::of(&st) => {}
            Ok(_) => {
                self.fail_step(
                    step,
                    "failed",
                    format!("{path}'s copy is not at {kept} in the kept files; nothing records it as kept"),
                )?;
                return Ok(Ok(None));
            }
            Err(moved) => {
                self.fail_step(step, "failed", moved)?;
                return Ok(Ok(None));
            }
        }
        let file = file_stat(&st);
        let (dev, ino) = Identity::of(&st).to_sql();
        let kept_id = self.write(|tx| {
            let recorded: Option<(i64, i64, i64)> = tx
                .query_row(
                    "SELECT id, dev, ino FROM source_kept
                     WHERE source_set_id = ?1 AND generation = ?2 AND kept_name = ?3",
                    params![content.set_id, content.generation as i64, kept],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match recorded {
                Some((id, rdev, rino)) if (rdev, rino) == (dev, ino) => Ok(Ok(id)),
                Some(_) => Ok(Err(format!(
                    "{kept} in the kept files is recorded as another file than {path}'s copy; it was left as it is"
                ))),
                None => {
                    tx.execute(
                        "INSERT INTO source_kept (source_set_id, plan_id, generation, name, kept_name, reason, size,
                                                  mtime_ns, dev, ino, kept_at, kept_ctime_ns)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![
                            content.set_id,
                            r.plan.id,
                            content.generation as i64,
                            path,
                            kept,
                            reason,
                            file.size as i64,
                            file.mtime_ns.to_string(),
                            dev,
                            ino,
                            now(),
                            ctime_ns(&st).to_string()
                        ],
                    )?;
                    Ok(Ok(tx.last_insert_rowid()))
                }
            }
        })?;
        let kept_id = match kept_id {
            Ok(id) => id,
            Err(why) => return Ok(Err(why)),
        };
        if let Err(why) = crate::carry::dispose(&original, &dest, &intents, Some(&carried))? {
            self.fail_step(
                step,
                "failed",
                format!(
                    "{path} was copied into the kept files as {kept}, but {why}; it stays placed"
                ),
            )?;
            return Ok(Ok(None));
        }
        let done = self.write(|tx| {
            finish(tx, kept_id)?;
            Ok(kept_id)
        })?;
        Ok(Ok(Some(done)))
    }

    /// Settles `st`, found kept as `kept` where the rename of `path` should have put the file planned: another file
    /// was moved in its place. A regular file is recorded kept under its own identity, in the same transaction that
    /// fails the step; anything else is put back as `path` without replacing anything, or, when that name was taken,
    /// left where it is, as the step fails saying so. A regular file is never left in the kept files unrecorded.
    #[allow(clippy::too_many_arguments)]
    fn keep_substitute(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
        (parent, name): (&FolderDir, &str),
        generation: &FolderDir,
        kept: &str,
        st: &rustix::fs::Stat,
    ) -> Result<std::result::Result<Option<i64>, String>> {
        let content = &r.plan.content;
        if FolderDir::kind(st) != FileType::RegularFile {
            // Not a file, so never recorded kept: put back if its name is free, else left visible where it is.
            let why = match generation.rename_new(kept, parent, name) {
                Ok(()) => {
                    parent.sync_holding(name).map_err(io_err)?;
                    generation.sync().map_err(io_err)?;
                    format!(
                        "{path} was replaced by something else as it was set aside; that was put back as {path}, \
                         which was left as it is"
                    )
                }
                Err(e) => format!(
                    "{path} was replaced by something else as it was set aside, which could not be put back ({e}); \
                     it was left at {kept} in the kept files"
                ),
            };
            self.fail_step(step, "failed", why)?;
            return Ok(Ok(None));
        }
        let found = Identity::of(st);
        let (dev, ino) = found.to_sql();
        let file = file_stat(st);
        let why = format!(
            "{path} was replaced by another file as it was set aside; that file was kept as {kept} instead, and {path} \
             left as it is"
        );
        let settled = self.write(|tx| {
            let recorded: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT dev, ino FROM source_kept
                     WHERE source_set_id = ?1 AND generation = ?2 AND kept_name = ?3",
                    params![content.set_id, content.generation as i64, kept],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            match recorded {
                Some(ids) if ids != (dev, ino) => {
                    return Ok(Err(format!(
                        "{kept} in the kept files is recorded as another file than the one found there"
                    )));
                }
                Some(_) => {}
                None => {
                    tx.execute(
                        "INSERT INTO source_kept (source_set_id, plan_id, generation, name, kept_name, reason, size,
                                                  mtime_ns, dev, ino, kept_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            content.set_id,
                            r.plan.id,
                            content.generation as i64,
                            path,
                            kept,
                            format!("found in place of {path} as it was set aside"),
                            file.size as i64,
                            file.mtime_ns.to_string(),
                            dev,
                            ino,
                            now()
                        ],
                    )?;
                }
            }
            tx.execute(
                "UPDATE repair_steps SET state = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1",
                params![step.id, why, now()],
            )?;
            Ok(Ok(()))
        })?;
        Ok(settled.map(|()| None))
    }

    /// Renames `from` to `to`, by one rename that never replaces anything, while `from` is the file `seen` and reads
    /// as exactly `roms`.
    #[allow(clippy::too_many_arguments)]
    fn run_rename(
        &self,
        r: &Repairing,
        step: &StepRow,
        from: &str,
        to: &str,
        seen: &Seen,
        roms: &[ExpectedRom],
        loose: bool,
    ) -> Ran {
        // A Placed Game's file is renamed where it is placed: within its Library Folder.
        let found = r.locate(from).and_then(|(base, from_rel)| {
            let (to_base, to_rel) = r.locate(to)?;
            if !std::ptr::eq(base, to_base) {
                return Err(io::Error::other(format!(
                    "{to} is in another folder than {from}"
                )));
            }
            Ok((base, from_rel, to_rel))
        });
        let (base, from_rel, to_rel) = match found {
            Ok(found) => found,
            Err(e) => {
                return self.step_failed(step, "failed", format!("{e}; it was left as it is"));
            }
        };
        // A Placed Game's file stays a file of the Game it was placed as: never renamed as another's.
        if let Some((folder, rel)) = split_placed(from) {
            let game = r.game_of(step);
            let placed = self.read(|c| crate::placements::placed_game_of(c, folder, rel))?;
            if placed.is_none() || placed.as_deref() != game {
                return self.step_failed(
                    step,
                    "failed",
                    format!(
                        "{from} is a file of {}, placed as its only copy, not of {}; it was left as it is",
                        placed.as_deref().unwrap_or("no placed game"),
                        game.unwrap_or("this game")
                    ),
                );
            }
        }
        let (parent, name) = match parent_of(base, from_rel) {
            Ok(found) => found,
            Err(e) => {
                return self.step_failed(step, "failed", format!("{e}; it was left as it is"));
            }
        };
        let parent = parent.as_ref().unwrap_or(base);
        let in_place = is_seen(parent, name, seen).map_err(io_err)?;
        let mut _pin = None;
        if step.state == "pending" || (in_place && step.state == "moving") {
            if let Some(why) = source_changed(
                (parent, name),
                (in_place, step.state == "moving"),
                from,
                (seen, roms, loose),
                r.tally(from),
            )? {
                return self.step_failed(step, "failed", format!("{why}; it was left as it is"));
            }
            self.step_state(step, "moving")?;
            _pin = parent.pin(name, seen.identity);
            let renamed = parent_made(base, to_rel).and_then(|(to_parent, to_name)| {
                parent.rename_new(name, to_parent.as_ref().unwrap_or(base), to_name)
            });
            if let Err(e) = renamed {
                return self.step_failed(
                    step,
                    "failed",
                    format!("{from} could not be renamed: {e}; it was left as it is"),
                );
            }
            self.fault_point(Fault::RepairMoved(step.seq));
        }
        parent.sync().map_err(io_err)?;
        base.sync().map_err(io_err)?;
        let (to_parent, to_name) = match parent_of(base, to_rel) {
            Ok(found) => found,
            Err(e) => {
                return self.step_failed(
                    step,
                    "failed",
                    format!("{from} is neither where it was nor at {to}: {e}"),
                );
            }
        };
        let to_dir = to_parent.as_ref().unwrap_or(base);
        to_dir.sync().map_err(io_err)?;
        if !is_file(to_dir, to_name, seen.identity).map_err(io_err)? {
            if to_dir.stat(to_name).map_err(io_err)?.is_none() {
                return self.step_failed(
                    step,
                    "failed",
                    format!("{from} is neither where it was nor at {to}"),
                );
            }
            // Something else was renamed in place of the file planned: it is put back, never left under the name.
            let why = match to_dir.rename_new(to_name, parent, name) {
                Ok(()) => {
                    parent.sync().map_err(io_err)?;
                    to_dir.sync().map_err(io_err)?;
                    format!(
                        "{from} was replaced by another file as it was renamed; that file was put back as {from}"
                    )
                }
                Err(e) => format!(
                    "{from} was replaced by another file as it was renamed, and that file could not be put back \
                     ({e}); it was left as {to}, for the audit this repair queues to read"
                ),
            };
            return self.step_failed(step, "failed", why);
        }
        remove_emptied(base, from_rel);
        // A Placed Game's file stays placed under its new name, recorded as it now is.
        match (split_placed(from), split_placed(to)) {
            (Some((folder, from_rel)), Some((_, to_rel))) => {
                let Some(st) = to_dir.stat(to_name).map_err(io_err)? else {
                    return self.step_failed(
                        step,
                        "failed",
                        format!("{to} is gone as it was renamed"),
                    );
                };
                self.write(|tx| {
                    // The file at `to` is this one, just checked: a Placement still recorded there is of a file
                    // that vanished, and is forgotten, as a Repair forgets every vanished Placement.
                    crate::placements::forget_placed(tx, folder, to_rel)?;
                    crate::placements::move_placed(tx, folder, (from_rel, to_rel), &st, roms)?;
                    tx.execute(
                        "UPDATE repair_steps SET state = 'done', finished_at = ?2 WHERE id = ?1",
                        params![step.id, now()],
                    )?;
                    Ok(())
                })?;
            }
            // Written in the Source Set's folder: its Game's placed files that are gone are no longer placed.
            (_, None) => {
                let vanished = self.vanished(r, step)?;
                self.done_unplacing(step, None, &vanished, None)?;
            }
            _ => self.step_done(step, None)?,
        }
        self.fault_point(Fault::RepairStepDone(step.seq));
        Ok(Ok(()))
    }

    /// Why a pending Rename of this repair onto `path` can't happen, its source changed since the plan was made:
    /// that Rename is failed with the reason, which is returned. None when every one onto `path` still can.
    fn rename_onto_changed(&self, r: &Repairing, path: &str) -> Result<Option<String>> {
        for s in self.read(|c| steps_of(c, r.plan.id))? {
            let RepairStep::Rename {
                from,
                to,
                seen,
                roms,
                loose,
            } = &s.step
            else {
                continue;
            };
            if to != path || s.state != "pending" {
                continue;
            }
            let seen = seen_of(seen);
            let why = match r
                .locate(from)
                .and_then(|(base, rel)| Ok((base, parent_of(base, rel)?)))
            {
                Err(e) => Some(e.to_string()),
                Ok((base, (parent, name))) => {
                    let parent = parent.as_ref().unwrap_or(base);
                    let in_place = is_seen(parent, name, &seen).map_err(io_err)?;
                    source_changed(
                        (parent, name),
                        (in_place, false),
                        from,
                        (&seen, roms, *loose),
                        r.tally(from),
                    )?
                }
            };
            if let Some(why) = why {
                self.fail_step(&s, "failed", format!("{why}; it was left as it is"))?;
                return Ok(Some(why));
            }
        }
        Ok(None)
    }

    /// Publishes the staged file of Build step `build` as `target`, by one rename that never replaces anything. A
    /// staged file that cannot be published is kept aside rather than left.
    fn run_publish(&self, r: &Repairing, step: &StepRow, build: u32, target: &str) -> Ran {
        let built = self.other_step(r.plan.id, build)?;
        let (Some(staged_name), Some(staged), "done") =
            (&built.staged_name, built.staged, built.state.as_str())
        else {
            return self.step_failed(
                step,
                "skipped",
                format!(
                    "the new {target} was not written: {}",
                    built.error.unwrap_or_default()
                ),
            );
        };
        if let Some(kept) = &step.aside_name {
            let why = step.aside_why.clone().unwrap_or_default();
            return self.keep_unpublished(r, step, staged_name, staged, kept, why);
        }
        let dir = &r.dir;
        // A Placed Game's new file is put in place in the Library Folder holding it.
        let (base, rel) = match r.locate(target) {
            Ok(found) => found,
            Err(e) => {
                return self.step_failed(
                    step,
                    "failed",
                    format!("{e}; the new {target} was left at {staged_name}"),
                );
            }
        };
        let placed = split_placed(target).is_some();
        // The descriptor its Build step wrote it through, held, proves it once it is put in place only by a rename
        // made now, of the file still as it was checked: none other is held.
        let held = r.held.borrow_mut().staged.remove(&build);
        if placed && (carrying(self, step.id)? || self.across_filesystems(None)) {
            return self.publish_across(r, step, &built, (staged_name, staged), target);
        }
        let at_staged = is_file(dir, staged_name, staged).map_err(io_err)?;
        let mut _pin = None;
        let mut renamed = None;
        if step.state == "pending" || (at_staged && step.state == "moving") {
            if !at_staged {
                self.put_back_cleared(r, step, target)?;
                return self.step_failed(
                    step,
                    "failed",
                    format!("the new {target} is no longer at {staged_name}"),
                );
            }
            self.step_state(step, "moving")?;
            _pin = dir.pin(staged_name, staged);
            // Written to since it was checked, it is not proven by the descriptor: the rename moves its ctime.
            renamed = held.filter(
                |h| matches!(rustix::fs::fstat(&h.file), Ok(st) if Seen::of(&st) == h.seen),
            );
            let published = parent_made(base, rel).and_then(|(parent, name)| {
                dir.rename_new(staged_name, parent.as_ref().unwrap_or(base), name)
            });
            // Its stat just after the rename, read through the descriptor held across it, before anything else.
            renamed = renamed.and_then(|h| {
                let st = rustix::fs::fstat(&h.file).ok()?;
                (Identity::of(&st) == staged).then(|| HeldStaged {
                    seen: Seen::of(&st),
                    published: true,
                    ..h
                })
            });
            if let Err(e) = published {
                if placed && self.across_filesystems(Some(&e)) {
                    drop(_pin);
                    return self.publish_across(r, step, &built, (staged_name, staged), target);
                }
                let why = format!("the new {target} could not be put in place: {e}");
                self.put_back_cleared(r, step, target)?;
                let kept = match self.record_aside(r, step, staged_name, staged, target, &why)? {
                    Ok(kept) => kept,
                    Err(left) => return self.step_failed(step, "failed", left),
                };
                return self.keep_unpublished(r, step, staged_name, staged, &kept, why);
            }
            self.fault_point(Fault::RepairMoved(step.seq));
        }
        dir.sync_holding(staged_name).map_err(io_err)?;
        let in_place = match parent_of(base, rel) {
            Ok((parent, name)) => {
                let parent = parent.as_ref().unwrap_or(base);
                parent.sync().map_err(io_err)?;
                match parent.stat(name).map_err(io_err)? {
                    Some(st)
                        if FolderDir::kind(&st) == FileType::RegularFile
                            && Identity::of(&st) == staged =>
                    {
                        Some(st)
                    }
                    _ => None,
                }
            }
            Err(_) => None,
        };
        let Some(st) = in_place else {
            self.put_back_cleared(r, step, target)?;
            return self.step_failed(
                step,
                "failed",
                format!("{target} is not the new file Stage Select wrote"),
            );
        };
        if let Some(held) = renamed {
            r.held.borrow_mut().staged.insert(build, held);
        }
        match placed {
            true => self.publish_placed(r, step, &built, target, &st)?,
            false => {
                let vanished = self.vanished(r, step)?;
                self.done_unplacing(step, None, &vanished, None)?;
            }
        }
        self.fault_point(Fault::RepairStepDone(step.seq));
        Ok(Ok(()))
    }

    /// Puts the file Build step `built` staged as `staged_name`, `staged`, in place as the Placed Game's file
    /// `target`, in a Library Folder no rename from the Source Set's folder reaches: copied there and checked against
    /// the SHA-256 it was staged with ([`crate::carry`]), then the staged file deleted, only while it is still exactly
    /// that, as one not published is.
    fn publish_across(
        &self,
        r: &Repairing,
        step: &StepRow,
        built: &StepRow,
        (staged_name, staged): (&str, Identity),
        target: &str,
    ) -> Ran {
        let (base, rel) = r.locate(target).map_err(io_err)?;
        let stamp = self.staged_stamp(r.plan.id, built.seq)?;
        let sha: Option<String> = self.read(|c| {
            Ok(c.query_row(
                "SELECT sha256 FROM repair_steps WHERE id = ?1",
                [built.id],
                |r| r.get(0),
            )?)
        })?;
        let (Some(stamp), Some(sha)) = (stamp, sha) else {
            return self.step_failed(
                step,
                "failed",
                format!("the new {target} has no stamp recorded; it was left at {staged_name}"),
            );
        };
        let deleting = match open_area_deleting(self, r.scope(), &r.dir, true)? {
            Ok(Some(deleting)) => deleting,
            Ok(None) => return Ok(Err("the private .deleting folder is missing".into())),
            Err(why) => return Ok(Err(why)),
        };
        let (parent, name) = match parent_made(base, rel) {
            Ok(found) => found,
            Err(e) => {
                return self.step_failed(
                    step,
                    "failed",
                    format!(
                        "the folder of {target} could not be made ({e}); the new {target} was left at \
                         {staged_name}"
                    ),
                );
            }
        };
        let label = format!("the new {target}");
        let original = crate::carry::Original {
            dir: &r.dir,
            name: staged_name,
            label: &label,
            id: staged,
            file: stamp,
            ctime: None,
            sha256: Some(&sha),
            deleting: &deleting,
            tally: &r.to,
        };
        let dest = crate::carry::Dest {
            root: base,
            dir: parent.as_ref().unwrap_or(base),
            name,
            rel: None,
            tally: r.tally(target),
        };
        let intents = StepCarry {
            store: self,
            step: step.id,
            seq: step.seq,
        };
        self.step_state(step, "moving")?;
        let carried = match crate::carry::copy(&original, &dest, &intents)? {
            Ok(carried) => carried,
            Err(why) => {
                let why = format!("the new {target} could not be put in place: {why}");
                self.put_back_cleared(r, step, target)?;
                let kept = match self.record_aside(r, step, staged_name, staged, target, &why)? {
                    Ok(kept) => kept,
                    Err(left) => return self.step_failed(step, "failed", left),
                };
                return self.keep_unpublished(r, step, staged_name, staged, &kept, why);
            }
        };
        self.fault_point(Fault::RepairMoved(step.seq));
        // The staged file stands in for nothing until its copy in place is checked to hold, now or after a stop:
        // otherwise it is kept aside as one not published is, and nothing is recorded placed.
        if let Err(why) = crate::carry::published_holds(&dest, &intents, Some(&carried))? {
            let why = format!("the new {target} was copied into place, but {why}");
            self.put_back_cleared(r, step, target)?;
            let kept = match self.record_aside(r, step, staged_name, staged, target, &why)? {
                Ok(kept) => kept,
                Err(left) => return self.step_failed(step, "failed", left),
            };
            return self.keep_unpublished(r, step, staged_name, staged, &kept, why);
        }
        // The staged file, copied, is deleted as one not published is: only while it is still what was staged.
        if let Err(why) = self.discard_staged(r, built, staged_name, staged)? {
            return Ok(Err(why));
        }
        self.publish_placed(r, step, built, target, &carried.st)?;
        self.fault_point(Fault::RepairStepDone(step.seq));
        Ok(Ok(()))
    }

    /// Records the file Build step `built` wrote, now in place as `target`, statted as `st`, as a file of the Placed
    /// Game its item repairs, in the transaction that ends `step`: placed where it was put.
    fn publish_placed(
        &self,
        r: &Repairing,
        step: &StepRow,
        built: &StepRow,
        target: &str,
        st: &rustix::fs::Stat,
    ) -> Result<()> {
        let (folder, rel) = split_placed(target).expect("a placed target");
        let game = r
            .game_of(step)
            .map(str::to_owned)
            .ok_or_else(|| Error::Io(format!("step {} names no game", step.seq)))?;
        self.write(|tx| {
            let sha: String = tx.query_row(
                "SELECT sha256 FROM repair_steps WHERE id = ?1",
                [built.id],
                |r| r.get(0),
            )?;
            crate::placements::place_file(tx, r.plan.content.set_id, folder, rel, &game, st, &sha)?;
            if let RepairStep::Build {
                roms,
                sources,
                loose,
                ..
            } = &built.step
            {
                let roms: Vec<ExpectedRom> = roms.iter().map(|r| r.rom.clone()).collect();
                let replaced: Vec<&str> = sources
                    .keys()
                    .filter_map(|s| split_placed(s))
                    .filter(|(f, _)| *f == folder)
                    .map(|(_, rel)| rel)
                    .collect();
                crate::placements::record_rewritten(
                    tx,
                    &crate::placements::RepairWrote {
                        folder,
                        path: rel,
                        game: &game,
                        roms: &roms,
                        loose: *loose,
                        st,
                        sha256: &sha,
                        replaced: &replaced,
                    },
                )?;
            }
            tx.execute(
                "UPDATE repair_steps SET state = 'done', finished_at = ?2 WHERE id = ?1",
                params![step.id, now()],
            )?;
            Ok(())
        })
    }

    /// The files of the Placed Game step `step`'s item makes whole that are gone from where they were placed, by
    /// Library Folder and path: forgotten as the step ends ([`Store::done_unplacing`]), since the Game is in the Source
    /// Set's folder again, or each file it is completed with where it is placed is recorded anew. A file still there,
    /// or in a Library Folder that can't be read now, stays placed; one of a folder that was deleted
    /// ([`crate::recreate::deleted`]) is gone.
    fn vanished(&self, r: &Repairing, step: &StepRow) -> Result<Vec<(i64, String)>> {
        let roots = &*self.roots();
        let Some(game) = r.game_of(step) else {
            return Ok(Vec::new());
        };
        let set = r.plan.content.set_id;
        let placed = self.read(|c| crate::placements::placed_files_of(c, set))?;
        let mut gone = Vec::new();
        for file in placed.into_iter().filter(|f| f.game == game) {
            let row = self.read(|c| folder_by_id(c, file.library_folder))?;
            let Ok(dir) = open_folder(roots, &row.root, &row.path) else {
                if self.read(|c| crate::recreate::deleted(c, roots, file.library_folder))? {
                    gone.push((file.library_folder, file.path));
                }
                continue;
            };
            if dir.stat(&file.path).map_err(io_err)?.is_none() {
                gone.push((file.library_folder, file.path));
            }
        }
        Ok(gone)
    }

    /// The Library Folder `folder` this repair opened and checked, held, while it is still the folder at its path: not
    /// moved away, nor replaced. Returns why not.
    fn held_in_place<'r>(
        &self,
        r: &'r Repairing,
        folder: i64,
    ) -> Result<std::result::Result<&'r FolderDir, String>> {
        let roots = &*self.roots();
        let Some((held, _)) = r.placed.get(&folder) else {
            return Ok(Err(format!("play library folder {folder} is not open")));
        };
        let row = self.read(|c| folder_by_id(c, folder))?;
        let label = format!("play library folder {}/{}", row.root, row.path);
        let at = match open_folder(roots, &row.root, &row.path) {
            Ok(at) => at,
            Err(why) => return Ok(Err(format!("{label}: {why}"))),
        };
        Ok(
            match at.identity().map_err(io_err)? == held.identity().map_err(io_err)? {
                true => Ok(held),
                false => Err(format!(
                    "{label} was moved or replaced since this repair began"
                )),
            },
        )
    }

    /// The file Fill step `step` wrote as `target`, where the Placed Game its item completes is placed, to record
    /// placed: its Game, its stat and its SHA-256. That is `sha256`, what the move recorded, while the file is still
    /// exactly as the move published it, `published`, read through the descriptor it held from writing it across that
    /// rename; otherwise it is read again, and must be `sha256` when the move recorded it. Err says why it can't be.
    fn filled_placed(
        &self,
        r: &Repairing,
        step: &StepRow,
        target: &str,
        (sha256, published): (Option<String>, Option<Seen>),
    ) -> Result<std::result::Result<Filled, String>> {
        let game = r
            .game_of(step)
            .map(str::to_owned)
            .ok_or_else(|| Error::Io(format!("step {} names no game", step.seq)))?;
        let file = match r.open_source(target) {
            Ok(file) => file,
            Err(e) => {
                return Ok(Err(format!(
                    "{target} was written, but can't be read now ({e})"
                )));
            }
        };
        let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
        // What is recorded placed is what is there: as published, or read again.
        let as_published = published.is_some_and(|p| p == Seen::of(&st));
        let read = match sha256.clone().filter(|_| as_published) {
            Some(written) => written,
            None => match sha256_of(&file, r.tally(target)) {
                Ok((read, _)) => read,
                Err(e) => {
                    return Ok(Err(format!(
                        "{target} was written, but can't be read now ({e})"
                    )));
                }
            },
        };
        if sha256.is_some_and(|written| written != read) {
            return Ok(Err(format!(
                "{target} changed since it was written, so it is not recorded placed"
            )));
        }
        let sha256 = read;
        let (folder, rel) = split_placed(target).expect("a placed target");
        let (roms, loose) = match &step.step {
            RepairStep::Fill { roms, loose, .. } => {
                (roms.iter().map(|r| r.rom.clone()).collect(), *loose)
            }
            // Only a Fill step fills: no ROMs, and nothing is recorded of what it holds.
            _ => (Vec::new(), false),
        };
        Ok(Ok(Filled {
            set: r.plan.content.set_id,
            folder,
            path: rel.to_owned(),
            game,
            st,
            sha256,
            roms,
            loose,
        }))
    }

    /// Records `step` done, with `note`, forgets the placed files `vanished` and records the file it filled where its
    /// Game is placed, `filled`, in the same transaction: a stop never leaves the Game recorded placed once it is
    /// written in the Source Set's folder, nor a file it completed it with where it is placed unrecorded.
    fn done_unplacing(
        &self,
        step: &StepRow,
        note: Option<String>,
        vanished: &[(i64, String)],
        filled: Option<Filled>,
    ) -> Result<()> {
        self.write(|tx| {
            for (folder, path) in vanished {
                crate::placements::forget_placed(tx, *folder, path)?;
            }
            if let Some(f) = &filled {
                crate::placements::place_file(
                    tx, f.set, f.folder, &f.path, &f.game, &f.st, &f.sha256,
                )?;
                crate::placements::record_rewritten(
                    tx,
                    &crate::placements::RepairWrote {
                        folder: f.folder,
                        path: &f.path,
                        game: &f.game,
                        roms: &f.roms,
                        loose: f.loose,
                        st: &f.st,
                        sha256: &f.sha256,
                        replaced: &[],
                    },
                )?;
            }
            tx.execute(
                "UPDATE repair_steps SET state = 'done', note = ?2, finished_at = ?3 WHERE id = ?1",
                params![step.id, note, now()],
            )?;
            Ok(())
        })
    }

    /// Records the intent to keep the staged file `staged_name`, `staged`, that could not be published as `target`,
    /// aside under the first name free in this repair's generation and reserved by no other step of it, and why. Returns that name, or why the file was
    /// left where it is.
    fn record_aside(
        &self,
        r: &Repairing,
        step: &StepRow,
        staged_name: &str,
        staged: Identity,
        target: &str,
        why: &str,
    ) -> Result<std::result::Result<String, String>> {
        let generation =
            match open_retention(self, r.scope(), &r.dir, r.plan.content.generation, true)? {
                Ok(Some(retention)) => retention.generation,
                _ => return Ok(Err(format!("{why}; it was left at {staged_name}"))),
            };
        // Neither a name a Keep step of this repair keeps a file as, nor one another step means to keep a new file
        // aside as, though nothing is there yet.
        let reserved: BTreeSet<String> = self
            .read(|c| steps_of(c, r.plan.id))?
            .into_iter()
            .filter(|s| s.id != step.id)
            .flat_map(|s| {
                let keep = match s.step {
                    RepairStep::Keep { kept_name, .. } => Some(kept_name),
                    _ => None,
                };
                keep.into_iter().chain(s.aside_name)
            })
            .map(|name| name_key(&name))
            .collect();
        let kept = (1..)
            .map(|n| kept_name(base_name(target), n))
            .find(|name| {
                !reserved.contains(&name_key(name)) && matches!(generation.stat(name), Ok(None))
            })
            .expect("a free name");
        let (dev, ino) = staged.to_sql();
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET aside_name = ?2, aside_why = ?3, staged_name = ?4, staged_dev = ?5,
                                         staged_ino = ?6
                 WHERE id = ?1",
                params![step.id, kept, why, staged_name, dev, ino],
            )?;
            Ok(())
        })?;
        Ok(Ok(kept))
    }

    /// Settles a step whose staged file, to be kept aside as `kept`, is neither there nor at `staged_name`: another
    /// file found in either place is recorded as a kept file found in its place, moved into the kept files first by
    /// one rename that never replaces anything if it is still at `staged_name`, before the step ends.
    fn keep_found_instead(
        &self,
        r: &Repairing,
        step: &StepRow,
        staged_name: &str,
        generation: &FolderDir,
        kept: &str,
        why: &str,
    ) -> Ran {
        let settle = |st: &rustix::fs::Stat| -> Ran {
            match self.keep_substitute(
                r,
                step,
                staged_name,
                (&r.dir, staged_name),
                generation,
                kept,
                st,
            )? {
                Ok(_) => Ok(Ok(())),
                Err(left) => Ok(Err(left)),
            }
        };
        // A stop may have left a rename unsynced: nothing is recorded, nor the step ended, until both are synced.
        r.dir.sync_holding(staged_name).map_err(io_err)?;
        generation.sync().map_err(io_err)?;
        self.fault_point(Fault::RepairFoundSynced(step.seq));
        let kept_at = r.plan.content.generation;
        match kept_found((&r.dir, generation), kept_at, kept, staged_name)? {
            Ok(Some(st)) => return settle(&st),
            Ok(None) => {}
            Err(moved) => return self.step_failed(step, "failed", moved),
        }
        match r.dir.stat(staged_name).map_err(io_err)? {
            Some(st) if FolderDir::kind(&st) == FileType::RegularFile => {
                let _pin = r.dir.pin(staged_name, Identity::of(&st));
                if let Err(e) = r.dir.rename_new(staged_name, generation, kept) {
                    return self.step_failed(
                        step,
                        "failed",
                        format!(
                            "{why}; another file was found at {staged_name}, which could not be set aside ({e}) \
                             and was left there"
                        ),
                    );
                }
                r.dir.sync_holding(staged_name).map_err(io_err)?;
                generation.sync().map_err(io_err)?;
                match kept_found((&r.dir, generation), kept_at, kept, staged_name)? {
                    Ok(Some(st)) => settle(&st),
                    Ok(None) => Ok(Err(format!(
                        "{kept} was moved from the kept files as it was set aside"
                    ))),
                    Err(moved) => self.step_failed(step, "failed", moved),
                }
            }
            Some(_) => self.step_failed(
                step,
                "failed",
                format!(
                    "{why}; something other than a file was found at {staged_name} and left there"
                ),
            ),
            None => self.step_failed(
                step,
                "failed",
                format!("{why}; it is neither at {staged_name} nor kept as {kept}"),
            ),
        }
    }

    /// Keeps the staged file `staged_name`, `staged`, that could not be published aside as `kept`, its intent
    /// recorded, and fails the step with `why`; from wherever a stop left it.
    fn keep_unpublished(
        &self,
        r: &Repairing,
        step: &StepRow,
        staged_name: &str,
        staged: Identity,
        kept: &str,
        why: String,
    ) -> Ran {
        let generation =
            match open_retention(self, r.scope(), &r.dir, r.plan.content.generation, true)? {
                Ok(Some(retention)) => retention.generation,
                _ => {
                    return self.step_failed(
                        step,
                        "failed",
                        format!("{why}; it was left at {staged_name}"),
                    );
                }
            };
        let RepairStep::Publish { build, .. } = &step.step else {
            unreachable!("a publish step");
        };
        let Some(stamp) = self.staged_stamp(r.plan.id, *build)? else {
            return self.step_failed(
                step,
                "failed",
                format!("{why}; it was left at {staged_name}, with no record of what was written"),
            );
        };
        // Only the stamp recorded through the descriptor it was written with says it is still the file written.
        let found = |d: &FolderDir, name: &str| -> Result<Option<Seen>> {
            Ok(d.stat(name)
                .map_err(io_err)?
                .filter(|st| Identity::of(st) == staged)
                .map(|st| Seen {
                    file: stamp.clone(),
                    ..Seen::of(&st)
                }))
        };
        let Some(seen) = found(&r.dir, staged_name)?.or(found(&generation, kept)?) else {
            return self.keep_found_instead(r, step, staged_name, &generation, kept, &why);
        };
        let keeping = StepRow {
            state: "moving".into(),
            ..self.other_step(r.plan.id, step.seq)?
        };
        let target = match &step.step {
            RepairStep::Publish { target, .. } => target.as_str(),
            _ => staged_name,
        };
        let reason = format!("a repair's new {target}, which could not be put in place");
        let failed = |tx: &Transaction, _: i64| -> Result<()> {
            tx.execute(
                "UPDATE repair_steps SET state = 'failed', error = ?2, finished_at = ?3 WHERE id = ?1",
                params![step.id, format!("{why}; it was set aside as {kept}"), now()],
            )?;
            Ok(())
        };
        match self.keep_file(r, &keeping, staged_name, kept, &reason, &seen, &failed)? {
            Ok(Some(_)) => Ok(Ok(())),
            Ok(None) => {
                let left = self
                    .other_step(r.plan.id, step.seq)?
                    .error
                    .unwrap_or_default();
                self.step_failed(step, "failed", format!("{why}; {left}"))
            }
            Err(left) => Ok(Err(left)),
        }
    }

    /// Puts back the file a Keep step of `step`'s item set aside, before the Publish step `step`, to clear the place of
    /// its new file `target`, now that that file won't be put there: such as a TorrentZip whose members alone are
    /// renamed, kept aside from its own name. It is renamed back out of the kept files without replacing anything, and
    /// is then no longer recorded kept. One that can't be put back stays kept, and its Keep step says where. From
    /// wherever a stop left it: the kept file found back at `target` is recorded put back. A Placed Game's file is left
    /// kept, and its Keep step says so, as its placement is forgotten once it is kept.
    fn put_back_cleared(&self, r: &Repairing, step: &StepRow, target: &str) -> Result<()> {
        let cleared = r.plan.content.steps.iter().enumerate().find(|(n, s)| {
            s.item == step.item
                && (*n as u32) < step.seq
                && matches!(&s.step, RepairStep::Keep { path, .. } if path == target)
        });
        let Some((keep, _)) = cleared else {
            return Ok(());
        };
        let keep = keep as u32;
        let (state, kept_id): (String, Option<i64>) = self.read(|c| {
            Ok(c.query_row(
                "SELECT state, kept_id FROM repair_steps WHERE plan_id = ?1 AND seq = ?2",
                params![r.plan.id, keep as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        let Some(kept_id) = kept_id.filter(|_| state == "done") else {
            return Ok(());
        };
        type Kept = (u64, String, String, i64, i64, i64, String);
        let (generation, kept, kept_state, size, dev, ino, mtime): Kept = self.read(|c| {
            Ok(c.query_row(
                "SELECT generation, kept_name, state, size, dev, ino, mtime_ns FROM source_kept WHERE id = ?1",
                [kept_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )?)
        })?;
        if kept_state != "kept" {
            return Ok(());
        }
        self.fault_point(Fault::RepairPublishFailed(step.seq));
        let at = format!("{}/{kept}", crate::kept::generation_dir(generation));
        let note = |note: String| {
            self.write(|tx| {
                tx.execute(
                    "UPDATE repair_steps SET note = ?2 WHERE plan_id = ?1 AND seq = ?3",
                    params![r.plan.id, note, keep as i64],
                )?;
                Ok(())
            })
        };
        let left = |why: String| {
            note(format!(
                "{target} stays in the kept files, at {at}: it could not be put back ({why})"
            ))
        };
        if split_placed(target).is_some() {
            return left("it was placed in a library folder, which no longer records it".into());
        }
        let id = Identity::from_sql(dev, ino);
        let file = FileStat {
            size: size as u64,
            mtime_ns: mtime.parse().unwrap_or_default(),
        };
        let held = match open_retention(self, r.scope(), &r.dir, generation, false)? {
            Ok(Some(retention)) => retention.generation,
            Ok(None) => {
                return note(format!(
                    "{target} could not be put back: it was set aside as {at}, but the kept files folder is \
                     missing"
                ));
            }
            Err(why) => return left(why),
        };
        let (base, rel) = r.locate(target).map_err(io_err)?;
        let (parent, name) = match parent_made(base, rel) {
            Ok(found) => found,
            Err(e) => return left(e.to_string()),
        };
        let parent = parent.as_ref().unwrap_or(base);
        if crate::kept::is_kept_entry(&held, &kept, id, Some(&file), false) {
            let _pin = held.pin(&kept, id);
            if let Err(e) = held.rename_new(&kept, parent, name) {
                return left(e.to_string());
            }
            self.fault_point(Fault::RepairPutBack(step.seq));
        }
        // Whether this call or one before a stop moved it, both folders are synced before it is recorded put back.
        parent.sync().map_err(io_err)?;
        held.sync().map_err(io_err)?;
        if !crate::kept::is_kept_entry(parent, name, id, Some(&file), false) {
            return note(format!(
                "{target} could not be put back: it was set aside as {at}, but it is no longer there as it was kept"
            ));
        }
        let put_back = format!("{target} was put back, as its new file could not be put in place");
        self.write(|tx| {
            tx.execute(
                "UPDATE repair_steps SET kept_id = NULL, note = ?2 WHERE plan_id = ?1 AND seq = ?3",
                params![r.plan.id, put_back, keep as i64],
            )?;
            tx.execute("DELETE FROM source_kept WHERE id = ?1", [kept_id])?;
            Ok(())
        })
    }

    /// Fills a Game from an Ingest Folder item with the move out of an Ingest Folder, its intent recorded with the
    /// step. The item's original is deleted only when the move names the one ROM it is, exactly.
    /// Deletes `path`, the original a conversion read and kept aside, once the converted file is verified: still the
    /// file the Build step `build` wrote and stamped, as the Publish step `publish` put it in place, and exactly the
    /// Game's ROMs as stored. The original is deleted only while it still reads as the Build read it, through the
    /// stamp kept with it by the Keep step `keep`; without that stamp, or with anything else amiss, it stays kept.
    /// A conversion into a loose folder writes several files: each other Build and Publish pair in `also` is
    /// verified too.
    #[allow(clippy::too_many_arguments)]
    fn run_delete(
        &self,
        r: &Repairing,
        step: &StepRow,
        path: &str,
        build: u32,
        keep: u32,
        publish: u32,
        also: &[(u32, u32)],
    ) -> Ran {
        let kept = |why: String| Some(format!("{path} stays in the kept files: {why}"));
        let (keep_state, kept_id): (String, Option<i64>) = self.read(|c| {
            Ok(c.query_row(
                "SELECT state, kept_id FROM repair_steps WHERE plan_id = ?1 AND seq = ?2",
                params![r.plan.id, keep as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        let Some(kept_id) = kept_id.filter(|_| keep_state == "done") else {
            // A Keep done with no file kept put it back ([`Store::put_back_cleared`]).
            let why = match keep_state.as_str() {
                "done" => "it was put back, as its converted file could not be put in place",
                _ => "it was not set aside",
            };
            return self.step_failed(
                step,
                "skipped",
                format!("{path} was not deleted, since {why}"),
            );
        };
        let (state, kept_ctime, error): (String, Option<String>, Option<String>) =
            self.read(|c| {
                Ok(c.query_row(
                    "SELECT state, kept_ctime_ns, error FROM source_kept WHERE id = ?1",
                    [kept_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )?)
            })?;
        let (source_sha, reads): (Option<String>, Option<String>) = self.read(|c| {
            Ok(c.query_row(
                "SELECT source_sha256, source_reads FROM repair_steps WHERE plan_id = ?1 AND seq = ?2",
                params![r.plan.id, build as i64],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })?;
        // What the Build read this original as: by its path when it read several files.
        let source_sha = reads
            .and_then(|json| serde_json::from_str::<BTreeMap<String, String>>(&json).ok())
            .and_then(|mut reads| reads.remove(path))
            .or(source_sha);
        match (state.as_str(), step.state.as_str()) {
            ("deleted", _) => {
                self.step_done(
                    step,
                    Some(format!(
                        "{path} was deleted once its converted file was verified"
                    )),
                )?;
                return Ok(Ok(()));
            }
            ("gone", _) => {
                self.step_done(step, kept("it was gone when it was to be deleted".into()))?;
                return Ok(Ok(()));
            }
            ("kept", "moving") => {
                self.step_done(
                    step,
                    kept(error.unwrap_or_else(|| "it was not deleted".into())),
                )?;
                return Ok(Ok(()));
            }
            ("kept", _) => {}
            ("deleting", _) => {}
            (other, _) => {
                self.step_done(step, kept(format!("it is {other}")))?;
                return Ok(Ok(()));
            }
        }
        let read = match (
            source_sha,
            kept_ctime.and_then(|at| at.parse::<i128>().ok()),
        ) {
            (Some(sha256), Some(ctime_ns)) => KeptFileReviewed {
                id: kept_id,
                ctime_ns,
                sha256: Some(sha256),
            },
            _ => {
                self.step_done(
                    step,
                    kept(
                        "no stamp read as it was converted and kept can show it is unchanged"
                            .into(),
                    ),
                )?;
                return Ok(Ok(()));
            }
        };
        if state == "kept" {
            for &(build, publish) in std::iter::once(&(build, publish)).chain(also) {
                if let Err(why) = self.converted_verified(r, build, publish)? {
                    self.step_done(
                        step,
                        kept(format!("its converted file did not verify: {why}")),
                    )?;
                    return Ok(Ok(()));
                }
            }
            self.fault_point(Fault::ConversionVerified(step.seq));
            self.write(|tx| {
                tx.execute(
                    "UPDATE source_kept SET state = 'deleting', error = NULL WHERE id = ?1 AND state = 'kept'",
                    [kept_id],
                )?;
                tx.execute(
                    "UPDATE repair_steps SET state = 'moving' WHERE id = ?1",
                    [step.id],
                )?;
                Ok(())
            })?;
        }
        // Held since its Build step read it, and across the rename that kept it, the original is proven by that
        // descriptor and the ctime it recorded, with nothing read again (ADR 0024).
        let held = r
            .held
            .borrow_mut()
            .originals
            .remove(path)
            .filter(|h| h.kept_ctime == Some(read.ctime_ns))
            .map(|h| h.file);
        let outcome = self.delete_converted((&r.dir, &r.to), kept_id, &read, held)?;
        let note = match outcome.deleted {
            true => Some(format!(
                "{path} was deleted once its converted file was verified"
            )),
            false => kept(
                outcome
                    .detail
                    .unwrap_or_else(|| "it was not deleted".into()),
            ),
        };
        self.step_done(step, note)?;
        self.fault_point(Fault::RepairStepDone(step.seq));
        Ok(Ok(()))
    }

    /// Whether the file Build step `build` wrote is in place as Publish step `publish` put it: the same file, with
    /// the stamp and SHA-256 `staged_sha` read through the descriptor that wrote it, and, read again, exactly its
    /// Game's ROMs as stored. `Err` says why not.
    fn converted_verified(
        &self,
        r: &Repairing,
        build: u32,
        publish: u32,
    ) -> Result<std::result::Result<(), String>> {
        let staged_sha: Option<String> = self.read(|c| {
            Ok(c.query_row(
                "SELECT staged_sha256 FROM repair_steps WHERE plan_id = ?1 AND seq = ?2",
                params![r.plan.id, build as i64],
                |r| r.get(0),
            )?)
        })?;
        let staged_sha = staged_sha.as_deref();
        let built = self.other_step(r.plan.id, build)?;
        let published = self.other_step(r.plan.id, publish)?;
        let (
            RepairStep::Build {
                target,
                roms,
                loose,
                ..
            },
            "done",
            "done",
        ) = (&built.step, built.state.as_str(), published.state.as_str())
        else {
            return Ok(Err("it was not put in place".into()));
        };
        let (Some(id), Some(stamp), Some(staged_sha)) = (
            built.staged,
            self.staged_stamp(r.plan.id, build)?,
            staged_sha,
        ) else {
            return Ok(Err("it has no stamp recorded as it was written".into()));
        };
        // A Placed Game's new file is read in the Library Folder holding it.
        let file = match r.locate(target).and_then(|(base, rel)| {
            parent_of(base, rel)
                .and_then(|(parent, name)| parent.as_ref().unwrap_or(base).open_file(name))
        }) {
            Ok(file) => file,
            Err(e) => return Ok(Err(format!("{target} could not be read: {e}"))),
        };
        let st = rustix::fs::fstat(&file).map_err(|e| io_err(e.into()))?;
        if Identity::of(&st) != id || file_stat(&st) != stamp {
            return Ok(Err(format!("{target} is no longer the file written")));
        }
        // Held through its publish since it was checked and stamped, it is proven by that descriptor alone while it
        // still shows it as it was just after the rename, change time included (ADR 0024).
        if let Some(held) = r.held.borrow().staged.get(&build)
            && held.published
            && matches!(rustix::fs::fstat(&held.file), Ok(now) if Seen::of(&now) == held.seen)
            && Identity::of(&st) == held.seen.identity
        {
            return Ok(Ok(()));
        }
        let Some(sha) = still_sha256(&file, ctime_ns(&st), &r.to).map_err(io_err)? else {
            return Ok(Err(format!("{target} changed while it was read")));
        };
        if sha != staged_sha {
            return Ok(Err(format!("{target} no longer reads as it was written")));
        }
        let expected: Vec<ExpectedRom> = roms.iter().map(|r| r.rom.clone()).collect();
        Ok(checks_as(&file, &expected, *loose, &r.to))
    }

    fn run_fill(&self, r: &Repairing, step: &StepRow) -> Ran {
        let RepairStep::Fill {
            target,
            ingest_root,
            item,
            name,
            seen,
            sha256,
            roms,
            exact,
            loose,
            leave,
        } = &step.step
        else {
            unreachable!("a fill step");
        };
        // A Placed Game is completed through the Library Folder this repair opened and checked, held: never through
        // whatever is at its path now.
        let placed_in = split_placed(target).map(|(folder, _)| folder);
        let held = placed_in.and_then(|folder| r.placed.get(&folder).map(|(dir, _)| dir));
        // A move a stop cut short is settled by reading what it published again (ADR 0024).
        let resumed = step.state == "moving";
        let move_id = match (step.state.as_str(), step.move_id) {
            ("moving", Some(move_id)) => move_id,
            _ => {
                let steps = self.read(|c| steps_of(c, r.plan.id))?;
                if let Some(left) = steps.iter().find(|s| {
                    s.item == step.item
                        && matches!(s.step, RepairStep::Keep { .. })
                        && matches!(s.state.as_str(), "failed" | "skipped")
                }) {
                    return self.step_failed(
                        step,
                        "skipped",
                        format!(
                            "{name} in ingest folder {ingest_root} was left as it is, since {}",
                            left.error.clone().unwrap_or_default()
                        ),
                    );
                }
                // An item an earlier fill was to copy, and didn't, is copied by this one too, left for the next repair
                // to fill that one from.
                let leave = *leave || steps.iter().any(|s| {
                    s.seq < step.seq
                        && matches!(&s.step, RepairStep::Fill { item: other, .. } if other == item)
                        && matches!(s.state.as_str(), "failed" | "skipped")
                });
                // The registration the item was found in, never one made since at the same root, while nothing else
                // moves out of it: not an ingest plan of it that hasn't finished its moves, nor another move of the
                // item.
                let reserved = self.write(|tx| {
                    let folder = item_folder(tx, *item)?;
                    if crate::lifecycle::check_live(tx, RegistrationKind::IngestFolder, folder)
                        .is_err()
                    {
                        return Ok(Err(format!(
                            "ingest folder {ingest_root} is no longer registered"
                        )));
                    }
                    if let Some(why) = crate::ingest::plan_unfinished(tx, folder, None)? {
                        return Ok(Err(format!(
                            "{name} in ingest folder {ingest_root} was left as it is: {why}"
                        )));
                    }
                    let moving: bool = tx.query_row(
                        "SELECT EXISTS (SELECT 1 FROM ingest_moves WHERE item_id = ?1
                                        AND state NOT IN ('done', 'failed'))",
                        [*item],
                        |r| r.get(0),
                    )?;
                    if moving {
                        return Ok(Err(format!(
                            "{name} in ingest folder {ingest_root} is still being moved by an earlier plan; it was \
                             left as it is"
                        )));
                    }
                    tx.execute(
                        "UPDATE ingest_folders SET generation = generation + 1 WHERE id = ?1",
                        [folder],
                    )?;
                    let generation: i64 = tx.query_row(
                        "SELECT generation FROM ingest_folders WHERE id = ?1",
                        [folder],
                        |r| r.get(0),
                    )?;
                    Ok(Ok((folder, generation as u64)))
                })?;
                let (folder, generation) = match reserved {
                    Ok(reserved) => reserved,
                    Err(why) => return self.step_failed(step, "failed", why),
                };
                // A file of a loose folder goes into the folder, made first if it is missing: a Placed Game's in the
                // Library Folder holding it, where it is completed.
                let made = r
                    .locate(target)
                    .and_then(|(base, rel)| match rel.contains('/') {
                        true => parent_made(base, rel).map(drop),
                        false => Ok(()),
                    });
                if let Err(e) = made {
                    return self.step_failed(
                        step,
                        "failed",
                        format!(
                            "the folder of {target} could not be made ({e}); {name} in ingest folder {ingest_root} \
                             was left as it is"
                        ),
                    );
                }
                // Begun only while the folder held is still the one at its path.
                if let Some(folder) = placed_in
                    && let Err(why) = self.held_in_place(r, folder)?
                {
                    return self.step_failed(
                        step,
                        "failed",
                        format!("{why}; {name} in ingest folder {ingest_root} was left as it is"),
                    );
                }
                let content = &r.plan.content;
                let (root, rel, into) = match split_placed(target) {
                    Some((folder, rel)) => {
                        let row = self.read(|c| folder_by_id(c, folder))?;
                        (row.root, row.path, rel.to_owned())
                    }
                    None => (content.root.clone(), content.path.clone(), target.clone()),
                };
                let mv = Move {
                    folder,
                    plan: None,
                    item: Some(*item),
                    name,
                    seen: seen_of(seen),
                    sha256: sha256.clone(),
                    dest: Destination::Path {
                        root,
                        rel,
                        name: into,
                        generation,
                    },
                    // A loose file of the one ROM is moved as it is, or copied while a later fill still reads it;
                    // anything else is written as the policy stores it.
                    repack: match (loose, roms.as_slice()) {
                        (true, [only]) if only.member.is_none() => None,
                        _ => Some(
                            roms.iter()
                                .map(|rom| (rom.rom.clone(), rom.member.clone()))
                                .collect(),
                        ),
                    },
                    exact: exact.clone(),
                    loose: *loose,
                    leave,
                };
                let recorded = self.record_move(mv, held, &mut |tx, move_id| {
                    tx.execute(
                        "UPDATE repair_steps SET state = 'moving', move_id = ?2 WHERE id = ?1",
                        params![step.id, move_id],
                    )?;
                    Ok(())
                })?;
                match recorded {
                    Ok(move_id) => move_id,
                    Err(why) => return self.step_failed(step, "failed", why),
                }
            }
        };
        match self.drive_move_into(move_id, held)? {
            Ok(moved) => {
                let vanished = self.vanished(r, step)?;
                // Recorded placed only while the folder it was written in is still the one at its path.
                let placed = match placed_in {
                    Some(folder) => {
                        let filled = match self.held_in_place(r, folder)? {
                            Ok(_) => {
                                let published = match resumed {
                                    true => None,
                                    false => self.read(|c| {
                                        crate::ingest::moves::published_stamp(c, move_id)
                                    })?,
                                };
                                self.filled_placed(r, step, target, (moved.dest_sha256, published))?
                            }
                            Err(why) => Err(format!("{target} was written, but {why}")),
                        };
                        match filled {
                            Ok(filled) => Some(filled),
                            Err(why) => return self.step_failed(step, "failed", why),
                        }
                    }
                    None => None,
                };
                self.done_unplacing(step, moved.note, &vanished, placed)?;
                self.fault_point(Fault::RepairStepDone(step.seq));
                Ok(Ok(()))
            }
            Err(why) => {
                let state: String = self.read(|c| {
                    Ok(c.query_row(
                        "SELECT state FROM ingest_moves WHERE id = ?1",
                        [move_id],
                        |r| r.get(0),
                    )?)
                })?;
                match state.as_str() {
                    // It changed nothing, so it commits its item to nothing: a cancel then skips the item's other
                    // steps, as for any item nothing was yet changed for.
                    "failed" if crate::ingest::moves::stopped_at_gate(&why) => {
                        self.step_failed(step, "skipped", why)
                    }
                    "failed" => self.step_failed(step, "failed", why),
                    _ => Ok(Err(why)),
                }
            }
        }
    }
}

/// A file a Fill step wrote where the Placed Game it completes is placed: Library Folder `folder`'s `path`, a file of
/// Source Set `set`'s Game `game`, statted as `st` and read as `sha256`.
struct Filled {
    set: i64,
    folder: i64,
    path: String,
    game: String,
    st: rustix::fs::Stat,
    sha256: String,
    /// The ROMs the Fill step wrote it holding, and whether it is the one of them, loose.
    roms: Vec<ExpectedRom>,
    loose: bool,
}

/// Why each move out of an Ingest Folder a fill of repair `plan` began is left unfinished, as recorded.
fn blocked_moves(c: &Connection, plan: i64) -> Result<Vec<String>> {
    let mut stmt = c.prepare(
        "SELECT m.blocked FROM repair_steps st JOIN ingest_moves m ON m.id = st.move_id
         WHERE st.plan_id = ?1 AND m.blocked IS NOT NULL AND m.state NOT IN ('done', 'failed') ORDER BY st.seq",
    )?;
    Ok(stmt
        .query_map([plan], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The Ingest Folder registration ingest item `item` was found in.
fn item_folder(c: &Connection, item: i64) -> Result<i64> {
    c.query_row(
        "SELECT folder_id FROM ingest_items WHERE id = ?1",
        [item],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("no ingest item {item}")))
}

/// The stamp each file had when Audit `audit` read its payloads, by path: those it read in full, or, when
/// `unreadable`, those with a payload it could not read.
pub(crate) fn audit_stamps(
    c: &Connection,
    audit: i64,
    unreadable: bool,
) -> Result<HashMap<String, FileStamp>> {
    let mut stmt = c.prepare(
        "SELECT path, dev, ino, size, mtime_ns, ctime_ns FROM audit_stamps WHERE audit_id = ?1 AND unreadable = ?2",
    )?;
    Ok(stmt
        .query_map(params![audit, unreadable], |r| {
            Ok((
                r.get::<_, String>(0)?,
                FileStamp {
                    dev: r.get::<_, i64>(1)? as u64,
                    ino: r.get::<_, i64>(2)? as u64,
                    size: r.get::<_, i64>(3)? as u64,
                    mtime_ns: r.get::<_, i64>(4)? as i128,
                    ctime_ns: r.get::<_, i64>(5)? as i128,
                },
            ))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?)
}

/// The stamp Audit `audit` recorded for `path` when it read its payloads, by the stamps' primary key: one file's, as
/// [`audit_stamps`] gives every one.
pub(crate) fn audit_stamp(c: &Connection, audit: i64, path: &str) -> Result<Option<FileStamp>> {
    Ok(c.query_row(
        "SELECT dev, ino, size, mtime_ns, ctime_ns FROM audit_stamps
         WHERE audit_id = ?1 AND unreadable = 0 AND path = ?2",
        params![audit, path],
        |r| {
            Ok(FileStamp {
                dev: r.get::<_, i64>(0)? as u64,
                ino: r.get::<_, i64>(1)? as u64,
                size: r.get::<_, i64>(2)? as u64,
                mtime_ns: r.get::<_, i64>(3)? as i128,
                ctime_ns: r.get::<_, i64>(4)? as i128,
            })
        },
    )
    .optional()?)
}

/// Whether the file seen as `seen` is still as `stamp` recorded it when its payloads were read.
fn as_read(seen: &Seen, stamp: &FileStamp) -> bool {
    let id: stage_select_api::build::FileIdentity = seen.identity.into();
    id.dev == stamp.dev
        && id.ino == stamp.ino
        && seen.file
            == FileStat {
                size: stamp.size,
                mtime_ns: stamp.mtime_ns,
            }
        && seen.ctime_ns == stamp.ctime_ns
}

/// The open Repair of Source Set `name`, whose latest finished Audit is `latest`: the newest one approved and not
/// finished; or else the newest one not yet approved, proposed from `latest` after its last approved one.
pub(super) fn open_repair(
    c: &Connection,
    name: &str,
    latest: Option<i64>,
) -> Result<Option<OpenRepair>> {
    Ok(c.query_row(
        "SELECT p.id, p.audit_id, p.approved_digest IS NOT NULL,
                (SELECT j.id FROM jobs j WHERE j.repair_plan_id = p.id ORDER BY j.id DESC LIMIT 1)
         FROM repair_plans p JOIN source_sets s ON s.id = p.source_set_id
         WHERE s.name = ?1 AND s.unregistered_at IS NULL
           AND ((p.approved_digest IS NOT NULL AND p.finished_at IS NULL)
             OR (p.approved_digest IS NULL AND p.audit_id = ?2
                 AND p.id > (SELECT COALESCE(MAX(q.id), 0) FROM repair_plans q
                             WHERE q.source_set_id = p.source_set_id AND q.approved_digest IS NOT NULL)))
         ORDER BY p.approved_digest IS NOT NULL DESC, p.id DESC LIMIT 1",
        params![name, latest],
        |r| {
            Ok(OpenRepair {
                id: r.get(0)?,
                audit: r.get(1)?,
                approved: r.get(2)?,
                job: r.get(3)?,
            })
        },
    )
    .optional()?)
}

#[cfg(test)]
mod digest_tests {
    use super::digest;

    #[test]
    fn a_repair_plan_digest_is_the_sha256_of_its_compact_json() {
        let json = r#"{"source_set":"Set","set_id":1,"root":"r","path":"p","audit":2,"dat_revision":"abc","generation":3,"creates_marker":true,"folder":{"dev":4,"ino":5},"items":[],"steps":[],"fingerprint":[]}"#;
        let content: stage_select_api::repair::RepairPlanContent =
            serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&content).unwrap(), json);
        assert_eq!(
            digest(&content),
            "84b1e807b7c2e9c4bbf38c784dc83d35f620175e5ffe1896f62aaf98cacbbe3b"
        );
    }
}
