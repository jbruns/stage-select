//! Change Plans: what building a Selection into a Library Folder would do, computed from the store and a stat of the
//! folder and of the sources, and stored with the SHA-256 of its canonical JSON, which an approval binds to.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::Metadata;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stage_select_api::build::{
    Approval, Blocker, BlockerKind, Cause, CheckSummary, CleanupAction, ExpectedRom, FileIdentity,
    FileOutcome, FileStat, FolderCheck, GeneratedFile, GeneratedKind, ItemKind, KeepAside,
    KeepReason, Plan, PlanAddition, PlanBuild, PlanChange, PlanChoices, PlanContent, PlanItem,
    PlanRemoval, PlanSource, RETENTION, RemovalKind, RemoveAction, STAGING, STATE, invalid_name,
};
use stage_select_api::planning::PlanStep;
use stage_select_api::report::Finding;
use stage_select_api::selection::{Outcome, ReleaseRow, Selection, SelectionProfile, diff_rows};
use stage_select_api::storage::{
    Laid, Storage, StorageFormat, StorageScope, lay_out, multidisc_dir, playlist, playlist_name,
    release_of, sbi_beside,
};
use stage_select_api::{DatFormat, DatRevisionRecord, Job, Workers};
use stage_select_engine::build::{Probe, holds_as, is_torrentzip};
use stage_select_engine::dat::Dat;
use stage_select_engine::matched::roms_named;
use stage_select_engine::{FileStamp, entry_name, sha256_hex};

use super::checks::{Ack, Scan, ScanInput, Seen, read_acks, read_probes, scan, store_check};
use super::dats::revision_by_id;
use super::folder_dir::{FolderDir, Identity, file_stat};
use super::folders::{
    FolderRow, MARKER_NEW, folder_by_id, is_own, marker_problem, open_folder, store_id,
};
use super::jobs::{build_hold, job_by_id};
use super::kept::{deletion_active, folder_dirs, is_dir_temp, name_key};
use super::plan_meter::PlanMeter;
use super::selections::{read_rows, read_selection, record_by_id};
use super::sets::{resolve, set_by_id};
use super::{Error, Result, Store, now};

mod candidates;
mod cleanup;
mod place;
pub(crate) mod returns;

use candidates::{Candidates, Held, Wanted};

/// A file a Build wrote into a Library Folder, as the store recorded it.
#[derive(Debug, Clone)]
pub(super) struct Built {
    pub game: String,
    pub roms: Vec<ExpectedRom>,
    pub file: FileStat,
    /// Its device, inode and change time as recorded with `file`; none for a file recorded before they were, which is
    /// therefore never trusted unread until a check reads it and records them.
    pub stamp: Option<(Identity, i128)>,
    /// The Build that recorded it.
    pub build: i64,
    pub sha256: Option<String>,
    pub torrentzip: bool,
    /// Whether it was built loose, its one ROM under its DAT name.
    pub loose: bool,
    /// Whether it was built as a CHD, with the SHA-1, of its data and metadata, and the raw data SHA-1 its header
    /// recorded once its extraction matched the DAT.
    pub chd: bool,
    pub chd_sha1: Option<String>,
    pub chd_raw_sha1: Option<String>,
    /// Whether it is a Disk of an Arcade DAT's Game, `<game>/<disk>.chd`, copied from its Source Set.
    pub disk: bool,
    /// The Addition it was built from, when it was.
    pub addition: Option<i64>,
}

impl Built {
    /// Whether it is stored as `item` says its game is: loose, CHD or TorrentZip alike.
    pub fn stored_as(&self, item: &PlanItem) -> bool {
        self.loose == item.loose && self.chd == item.chd
    }

    /// Whether `seen` is the file as recorded, so what the store recorded of it can be trusted without reading it:
    /// its device, inode, size, modification time and change time all match. A file renamed into place over it, or
    /// rewritten in place with its size and modification time put back, moves its inode or change time.
    pub fn unchanged(&self, seen: &Seen) -> bool {
        seen.file == self.file && self.stamp == Some((seen.identity, seen.ctime_ns))
    }
}

fn read_originals(c: &Connection, folder: i64) -> Result<HashSet<(String, String, Identity)>> {
    let mut stmt = c.prepare(
        "SELECT target, converts_to, dev, ino FROM conversion_originals WHERE folder_id = ?1",
    )?;
    let rows = stmt.query_map([folder], |r| {
        Ok((
            r.get(0)?,
            r.get(1)?,
            Identity::from_sql(r.get(2)?, r.get(3)?),
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether `a` and `b` list the same ROMs: the same names, sizes and every hash. Only a file of the same ROMs in the
/// other format is a conversion; anything else replaces it.
fn same_roms(a: &[ExpectedRom], b: &[ExpectedRom]) -> bool {
    let sorted = |roms: &[ExpectedRom]| {
        let mut roms = roms.to_vec();
        roms.sort_by(|x, y| x.name.cmp(&y.name));
        roms
    };
    a.len() == b.len() && sorted(a) == sorted(b)
}

pub(super) fn read_built(c: &Connection, folder: i64) -> Result<BTreeMap<String, Built>> {
    let mut stmt = c.prepare(
        "SELECT target, game, roms, size, mtime_ns, build_id, sha256, torrentzip, loose, chd, chd_sha1,
                chd_raw_sha1, disk, addition_id, dev, ino, ctime_ns
         FROM built_files
         WHERE folder_id = ?1",
    )?;
    let rows = stmt.query_map([folder], |r| {
        Ok((
            r.get::<_, String>(0)?,
            Built {
                game: r.get(1)?,
                roms: json(r, 2)?,
                file: FileStat {
                    size: r.get::<_, i64>(3)? as u64,
                    mtime_ns: r.get::<_, i64>(4)? as i128,
                },
                stamp: match (r.get(14)?, r.get(15)?, r.get::<_, Option<i64>>(16)?) {
                    (Some(dev), Some(ino), Some(ctime_ns)) => {
                        Some((Identity::from_sql(dev, ino), ctime_ns as i128))
                    }
                    _ => None,
                },
                build: r.get(5)?,
                sha256: r.get(6)?,
                torrentzip: r.get(7)?,
                loose: r.get(8)?,
                chd: r.get(9)?,
                chd_sha1: r.get(10)?,
                chd_raw_sha1: r.get(11)?,
                disk: r.get(12)?,
                addition: r.get(13)?,
            },
        ))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(super) fn json<T: serde::de::DeserializeOwned>(row: &Row, i: usize) -> rusqlite::Result<T> {
    let text: String = row.get(i)?;
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub(super) fn to_json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("store values always serialize")
}

/// What an approval binds a plan by: the SHA-256 of its canonical JSON, compact, with fields in declaration order
/// and items in plan order, leaving out what Stage Select repaired of the
/// folder's own entries, which is reported with the plan and added to as it is computed again, never approved.
pub(super) fn digest(content: &PlanContent) -> String {
    let bytes = if content.repaired.is_empty() {
        serde_json::to_vec(content)
    } else {
        serde_json::to_vec(&PlanContent {
            repaired: Vec::new(),
            ..content.clone()
        })
    }
    .expect("a plan always serializes");
    sha256_hex(&bytes)
}

/// Nanoseconds since the Unix epoch.
pub(super) fn mtime_ns(meta: &Metadata) -> i128 {
    match meta.modified() {
        Ok(at) => match at.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        },
        Err(_) => 0,
    }
}

pub(super) fn stat(meta: &Metadata) -> FileStat {
    FileStat {
        size: meta.len(),
        mtime_ns: mtime_ns(meta),
    }
}

/// What the folder's current Build was made from.
struct Previous {
    selection: i64,
    rows: Vec<ReleaseRow>,
    profile_version: i64,
    revision: i64,
}

/// Everything a plan reads from the store, read in one transaction.
struct Inputs {
    store: String,
    folder: FolderRow,
    set_root: String,
    set_path: String,
    /// Where the Source Set's latest Audit stamped each Placed file by its identity, as
    /// [`crate::checks::Home::by_identity`].
    by_identity: HashMap<String, String>,
    selection_id: i64,
    selection: Selection,
    rows: Vec<ReleaseRow>,
    profile_version: i64,
    revision_id: i64,
    revision: DatRevisionRecord,
    /// The Source Set's latest Audit and its DAT Revision.
    audit: Option<(i64, i64, String)>,
    /// That Audit's Entries the plan may read from, when it is against the Selection's DAT Revision.
    candidates: Candidates,
    /// Whether that Audit read each ZIP archive holding one, read in full, as TorrentZip, by path, with the stamp it
    /// read it at: an Audit made by an earlier release recorded none (#525).
    torrentzip: HashMap<String, (FileStamp, bool)>,
    built: BTreeMap<String, Built>,
    previous: Option<Previous>,
    /// The folder's earliest Build that ended without its folder being cleaned up, and why recovery left it.
    unrecovered: Option<(i64, Option<String>)>,
    choices: PlanChoices,
    /// The selected Games, by their target's lowercased name.
    selected: HashMap<String, String>,
    /// What earlier checks of the folder read, by name.
    cached: HashMap<String, (Seen, Probe)>,
    /// The directories Builds created in the folder that outlive them, such as the retention area, by name.
    dirs: HashMap<String, Identity>,
    /// The entries Stage Select did not build that you acknowledged, by name.
    acks: HashMap<String, Ack>,
    /// What the storage policy says for the folder's system.
    storage: Storage,
    /// What it says for its Source Set: the format a Placed Game goes back to its folder in.
    set_storage: Storage,
    /// The games the storage policy stores as CHD that stay TorrentZip, as the maker refuses their cue sheets, with
    /// why: but for those of `in_place`.
    refused: HashMap<String, String>,
    /// The games the maker refuses whose CHD is in place in the folder, recorded as built and matching the DAT, with
    /// why ([`take_in_place`]): each stays a CHD, so long as it is still the file built.
    in_place: HashMap<String, String>,
    /// The originals conversions recorded before they put their converted files in place: by name, the name each
    /// was converted to, and the original's identity.
    originals: HashSet<(String, String, Identity)>,
    /// The active Additions of the folder's system, when its Selection Profile opts in to them.
    additions: Vec<crate::additions::AdditionRow>,
    /// The system's latest SBI pack, when the storage policy puts each disc's SBI file beside it.
    sbi: Option<crate::sbi_packs::SbiPack>,
    /// The files of the Placed Games the folder holds, which a plan never writes over or keeps aside.
    placed: Vec<stage_select_api::build::PlacedFile>,
    /// The Library Folder holding the Source Set's Placed Games, if one does.
    holding: Option<i64>,
    /// The Library Folders the Source Set's Placed Games are in, by id: their Root and path.
    placed_rows: HashMap<i64, (String, String)>,
    /// Whether a test has said to treat the Source Set and the folder as on different filesystems.
    copy_across: bool,
    /// Each file of the Source Set's own folder read again as the plan was made, its stamp having moved only in its
    /// change time since the latest Audit: with the stamp it was confirmed at, or none where it couldn't be. A rename
    /// places a file unread, so one is placed only while it is still as confirmed.
    reread: HashMap<String, Option<FileStamp>>,
    /// The games removed from the folder, and those this plan removes, with what becomes of their files.
    removed: BTreeMap<String, RemoveAction>,
    /// The games this plan removes that its Selection or Additions would otherwise build, so removing them leaves
    /// something out.
    left_out: BTreeSet<String>,
}

fn load(
    c: &Connection,
    folder_id: i64,
    selection_id: i64,
    choices: &PlanChoices,
) -> Result<Inputs> {
    let folder = folder_by_id(c, folder_id)?;
    folder.check_registered()?;
    let (set_id, revision_id, profile_version, profile_id, pruned): (i64, i64, i64, i64, bool) = c
        .query_row(
            "SELECT sel.source_set_id, sel.dat_revision_id, sel.profile_version_id, v.profile_id,
                    sel.pruned_at IS NOT NULL
             FROM selections sel JOIN profile_versions v ON v.id = sel.profile_version_id
             WHERE sel.id = ?1",
            [selection_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("no selection {selection_id}")))?;
    // Removing every built file reads the Selection the folder was last built from, whatever it is bound to now.
    if choices.remove_all {
        let built_from: Option<i64> = match folder.current_build {
            Some(build) => Some(c.query_row(
                "SELECT selection_id FROM builds WHERE id = ?1",
                [build],
                |r| r.get(0),
            )?),
            None => None,
        };
        if built_from != Some(selection_id) {
            return Err(Error::Refused(format!(
                "removing every built file of library folder {} reads the selection it was last built from, not \
                 selection {selection_id}",
                folder.id
            )));
        }
    } else if set_id != folder.source_set_id || profile_id != folder.profile_id {
        let record = record_by_id(c, selection_id)?;
        return Err(Error::Refused(format!(
            "selection {selection_id} was made for source set {} with profile {}, but library folder {} builds \
             source set {} with profile {}",
            record.source_set, record.profile.name, folder.id, folder.source_set, folder.profile
        )));
    }
    if pruned {
        return Err(Error::Refused(format!(
            "selection {selection_id} was pruned and only its summary is kept; make a new selection to build"
        )));
    }
    // A game removed from the folder, or that this plan removes, is left out as if the Selection hadn't selected it.
    // Removing every built file removes them all alike.
    let mut removed = match choices.remove_all {
        true => BTreeMap::new(),
        false => crate::removed::removed_actions(c, folder.id)?,
    };
    removed.extend(choices.remove.iter().map(|r| (r.game.clone(), r.action)));
    let mut selection = read_selection(c, selection_id)?;
    let mut left_out: BTreeSet<String> = choices
        .remove
        .iter()
        .filter(|r| {
            selection
                .groups
                .iter()
                .any(|g| g.kept.iter().any(|w| w.title == r.game))
        })
        .map(|r| r.game.clone())
        .collect();
    for group in &mut selection.groups {
        group.kept.retain(|w| !removed.contains_key(&w.title));
    }
    let rows = read_rows(c, selection_id)?;
    let (_, revision) = revision_by_id(c, revision_id)?;
    let set = set_by_id(c, set_id)?;
    // Removing every built file reads only what the folder's current Build recorded, never a Source Set's latest
    // Audit, which may since be of another Source Set or DAT Revision.
    let audit: Option<(i64, i64, String)> = match (choices.remove_all, folder.current_build) {
        (true, Some(build)) => c
            .query_row(
                "SELECT b.audit_id, b.dat_revision_id, r.sha256
                 FROM builds b JOIN dat_revisions r ON r.id = b.dat_revision_id WHERE b.id = ?1",
                [build],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?,
        _ => c.query_row(
            "SELECT a.id, a.dat_revision_id, r.sha256 FROM audits a JOIN dat_revisions r ON r.id = a.dat_revision_id
             WHERE a.source_set_id = ?1 AND a.status = 'finished' AND a.pruned_at IS NULL
             ORDER BY a.finish_seq DESC LIMIT 1",
            [set_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?,
    };
    // Nothing is planned from an Audit made by an earlier version, whose Entries listed every ROM their payload
    // matched (#499).
    if let Some((id, ..)) = &audit
        && !choices.remove_all
        && crate::audits::is_earlier_report(c, *id)?
    {
        return Err(Error::Refused(crate::audits::audit_again_before(
            &set.record.name,
            "build",
        )));
    }
    let previous = match folder.current_build {
        Some(build) => {
            let (selection, profile_version, revision): (i64, i64, i64) = c.query_row(
                "SELECT b.selection_id, sel.profile_version_id, sel.dat_revision_id
                 FROM builds b JOIN selections sel ON sel.id = b.selection_id WHERE b.id = ?1",
                [build],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            Some(Previous {
                selection,
                rows: read_rows(c, selection)?,
                profile_version,
                revision,
            })
        }
        None => None,
    };
    let unrecovered = c
        .query_row(
            "SELECT id, recovery_error FROM builds
             WHERE folder_id = ?1 AND cleaned_at IS NULL AND state IN ('failed', 'interrupted')
             ORDER BY id LIMIT 1",
            [folder.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let mut selected = HashMap::new();
    for group in &selection.groups {
        for winner in &group.kept {
            selected.insert(
                format!("{}.zip", winner.title).to_lowercase(),
                winner.title.clone(),
            );
        }
    }
    let storage = crate::storage::policy(c, StorageScope::PlayLibraries, &folder.system)?;
    let set_storage = crate::storage::policy(c, StorageScope::SourceSets, &folder.system)?;
    let profile: String = c.query_row(
        "SELECT json FROM profile_versions WHERE id = ?1",
        [profile_version],
        |r| r.get(0),
    )?;
    let opted = serde_json::from_str::<SelectionProfile>(&profile)
        .ok()
        .and_then(|p| p.systems.get(&selection.system).map(|s| s.additions))
        .unwrap_or(false);
    let mut additions = match opted {
        true => crate::additions::active_additions(c, folder.dat_id)?,
        false => Vec::new(),
    };
    left_out.extend(
        additions
            .iter()
            .filter(|a| choices.remove.iter().any(|r| r.game == a.addition.name))
            .map(|a| a.addition.name.clone()),
    );
    additions.retain(|a| !removed.contains_key(&a.addition.name));
    for addition in &additions {
        selected
            .entry(
                crate::additions::built_target(storage, &addition.addition)
                    .0
                    .to_lowercase(),
            )
            .or_insert_with(|| addition.addition.name.clone());
    }
    let placed = crate::placements::placed_files_in(c, folder.id)?;
    Ok(Inputs {
        removed,
        left_out,
        storage,
        set_storage,
        refused: HashMap::new(),
        in_place: HashMap::new(),
        additions,
        sbi: None,
        unrecovered,
        choices: choices.clone(),
        selected,
        cached: read_probes(c, folder.id)?,
        acks: read_acks(c, folder.id)?,
        dirs: folder_dirs(c, folder.id)?,
        store: store_id(c)?,
        built: read_built(c, folder.id)?,
        originals: read_originals(c, folder.id)?,
        by_identity: crate::placements::stamped_home(c, folder.source_set_id, &placed)?,
        placed,
        holding: crate::placements::holding_folder(c, folder.source_set_id)?,
        placed_rows: c
            .prepare(
                "SELECT DISTINCT f.id, f.root, f.path FROM placed_games p JOIN library_folders f ON f.id = p.folder_id
                 WHERE p.source_set_id = ?1",
            )?
            .query_map([folder.source_set_id], |r| {
                Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
            })?
            .collect::<rusqlite::Result<_>>()?,
        copy_across: false,
        reread: HashMap::new(),
        folder,
        set_root: set.record.root,
        set_path: set.record.path,
        selection_id,
        selection,
        rows,
        profile_version,
        revision_id,
        revision,
        audit,
        candidates: Candidates::default(),
        torrentzip: HashMap::new(),
        previous,
    })
}

/// Reads the latest Audit's Entries that hold one of `wanted`, ROMs of `dat`, the Selection's DAT Revision, into
/// `inputs`, in the transaction [`load`] read the rest in: none of an Audit against another DAT Revision, and none to
/// remove every built file.
fn load_candidates(c: &Connection, inputs: &mut Inputs, dat: &Dat, wanted: &Wanted) -> Result<()> {
    let Some((audit, revision, _)) = &inputs.audit else {
        return Ok(());
    };
    if *revision != inputs.revision_id || inputs.choices.remove_all {
        return Ok(());
    }
    let titles = (inputs.selection.groups.iter()).flat_map(|g| &g.kept);
    inputs.candidates = Candidates::load(
        c,
        inputs.folder.source_set_id,
        *audit,
        dat,
        wanted,
        titles.map(|w| format!("{}.zip", w.title)),
    )?;
    inputs.torrentzip = torrentzip_read(c, *audit, &inputs.candidates)?;
    Ok(())
}

/// The ROMs a plan of `inputs` may look for a source of: those of each selected Game and of its group's clones, as a
/// plan would build each.
fn wanted<'d>(inputs: &Inputs, dat: &'d Dat) -> Wanted<'d> {
    let groups = (inputs.selection.groups.iter()).filter(|g| !g.kept.is_empty());
    let titles = groups.flat_map(|g| {
        let clones = g.clones.iter().map(|c| c.title.as_str());
        g.kept.iter().map(|w| w.title.as_str()).chain(clones)
    });
    let mut wanted = Wanted::new(dat);
    for title in titles.collect::<BTreeSet<_>>() {
        wanted.game(title, |_| true);
    }
    wanted
}

/// Whether Audit `audit` read each ZIP archive that is one of the files of `candidates`, and that it read in full, as
/// TorrentZip, by path, with the stamp it read it at.
fn torrentzip_read(
    c: &Connection,
    audit: i64,
    candidates: &Candidates,
) -> Result<HashMap<String, (FileStamp, bool)>> {
    let mut stmt = c.prepare(
        "SELECT path, dev, ino, size, mtime_ns, ctime_ns, torrentzip FROM audit_stamps
         WHERE audit_id = ?1 AND unreadable = 0 AND torrentzip IS NOT NULL",
    )?;
    let mut found = HashMap::new();
    let mut rows = stmt.query([audit])?;
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        if candidates.file(&path).is_none() {
            continue;
        }
        let stamp = FileStamp {
            dev: r.get::<_, i64>(1)? as u64,
            ino: r.get::<_, i64>(2)? as u64,
            size: r.get::<_, i64>(3)? as u64,
            mtime_ns: r.get::<_, i64>(4)? as i128,
            ctime_ns: r.get::<_, i64>(5)? as i128,
        };
        found.insert(path, (stamp, r.get::<_, bool>(6)?));
    }
    Ok(found)
}

/// A plan before it is stored.
pub(super) struct Planned {
    pub content: PlanContent,
    pub previous: Option<i64>,
    pub changes: Vec<PlanChange>,
    /// The check of the folder the plan was made with, when the folder could be opened.
    pub check: Option<FolderCheck>,
    /// The targets of unresolved items whose earlier built file the check found still holds the ROMs the DAT
    /// revision now expects for the item's game.
    pub retained: HashSet<String>,
    pub scan: Option<Scan>,
    /// The selected discs the maker refuses, with why, recorded with the plan for checks and cleanups of its folder
    /// once its Build is the folder's current one.
    pub refused: HashMap<String, String>,
}

fn blocker(kind: BlockerKind, message: impl Into<String>) -> Blocker {
    Blocker {
        kind,
        message: message.into(),
        group: None,
        target: None,
    }
}

/// An entry in a Library Folder, as `lstat` found it.
struct Found {
    /// Its name as it is.
    name: String,
    file: FileStat,
    identity: Identity,
    ctime_ns: i128,
    regular: bool,
    directory: bool,
}

impl Found {
    /// It as `lstat` found it, to compare with a record.
    fn seen(&self) -> Seen {
        Seen {
            file: self.file.clone(),
            identity: self.identity,
            ctime_ns: self.ctime_ns,
        }
    }
}

/// The entries in a Library Folder, other than its own, by lowercased name; a disc layout folder's by its path in
/// the folder, as `<folder>/<entry>`.
type Files = HashMap<String, Found>;

/// What the folder holds inside each of its folders, by the folder's [`name_key`], in the order of [`Files`]: what
/// is in the way of a file going where one is, found without reading every file for each.
type Within<'a> = HashMap<&'a str, Vec<&'a Found>>;

fn within(files: Option<&Files>) -> Within<'_> {
    let mut within: Within = HashMap::new();
    for (name, found) in files.into_iter().flatten() {
        if let Some((dir, _)) = name.split_once('/') {
            within.entry(dir).or_default().push(found);
        }
    }
    within
}

/// The folder as a plan found it.
struct Folder {
    dir: FolderDir,
    files: Files,
    /// The check of its entries, made when its marker shows it is this store's folder.
    scan: Option<Scan>,
    /// Why its marker does not.
    marker: Option<String>,
}

/// The folder's state, from a stat of it and its marker and a check of its entries: its files by lowercased name, or
/// why it cannot be built into.
fn check_folder(
    roots: &crate::roots::Roots,
    inputs: &Inputs,
    dat: Option<&Dat>,
    blockers: &mut Vec<Blocker>,
    meter: &PlanMeter,
) -> Option<Folder> {
    let folder = &inputs.folder;
    if !roots.root(&folder.root).is_some_and(|r| r.writable) {
        blockers.push(blocker(
            BlockerKind::ReadOnlyRoot,
            format!(
                "root {} is not writable; make it a library root in your roots to build into it",
                folder.root
            ),
        ));
    }
    let dir = match open_folder(roots, &folder.root, &folder.path) {
        Ok(dir) => dir,
        Err(reason) => {
            blockers.push(blocker(
                BlockerKind::FolderMissing,
                crate::recreate::unopened(
                    roots,
                    &folder.root,
                    &folder.path,
                    &reason,
                    &inputs.placed,
                ),
            ));
            return None;
        }
    };
    let listing = match dir.entries() {
        Ok(listing) => listing,
        Err(e) => {
            blockers.push(blocker(BlockerKind::FolderMissing, e.to_string()));
            return None;
        }
    };
    let mut files = HashMap::new();
    let mut leftovers = Vec::new();
    let mut names = Vec::new();
    for (name, _) in &listing {
        if is_own(name) {
            let own = match dir.sub(STATE).and_then(|state| state.entries()) {
                Ok(own) => own,
                // Not Stage Select's own private folder: its marker cannot be trusted either.
                Err(e) => {
                    blockers.push(blocker(BlockerKind::Marker, e.to_string()));
                    return None;
                }
            };
            for (entry, _) in own {
                let name = format!("{STATE}/{entry}");
                // A folder Stage Select was creating that was never renamed into place is recorded, and left.
                let recorded_leftover = || matches!(dir.stat(&name), Ok(Some(st)) if inputs.dirs.get(&name) == Some(&Identity::of(&st)));
                if name == STAGING
                    || name == MARKER_NEW
                    || (is_dir_temp(&name) && !recorded_leftover())
                {
                    leftovers.push(name);
                }
            }
            continue;
        }
        names.push(name.clone());
    }
    // A disc layout folder is listed itself as well as by what it holds, so that the plan knows whether a build
    // made it.
    let layout_dirs: Vec<String> = names
        .iter()
        .filter(|n| crate::checks::is_layout_dir(n))
        .cloned()
        .collect();
    // So is each folder of a Game's Disks, as built or as a plan for an Arcade DAT lays them out.
    let mut disks = crate::checks::disk_dirs(&inputs.built);
    if dat.is_some_and(Dat::is_arcade) {
        disks.extend(inputs.selected.values().cloned());
    }
    let mut entries = crate::checks::deepen(&dir, names, &disks);
    entries.sort();
    for name in entries.iter().chain(&layout_dirs) {
        let Ok(Some(st)) = dir.stat(name) else {
            continue;
        };
        files.insert(
            name_key(name),
            Found {
                name: name.clone(),
                file: file_stat(&st),
                identity: Identity::of(&st),
                ctime_ns: crate::folder_dir::ctime_ns(&st),
                regular: FolderDir::kind(&st) == rustix::fs::FileType::RegularFile,
                directory: FolderDir::kind(&st) == rustix::fs::FileType::Directory,
            },
        );
    }
    check_recovery(inputs, &dir, &leftovers, blockers);
    check_retention(inputs, &dir, blockers);
    let problem = marker_problem(
        &dir,
        &inputs.store,
        folder.id,
        folder.generation,
        files.is_empty(),
    );
    let scan = match &problem {
        Some(problem) => {
            let lost =
                crate::recreate::lost_note(crate::recreate::lost_in(Some(&dir), &inputs.placed));
            blockers.push(blocker(
                BlockerKind::Marker,
                match lost {
                    Some(lost) => format!("{problem}. {lost}"),
                    None => problem.clone(),
                },
            ));
            None
        }
        None => Some({
            let home = match inputs.placed.is_empty() {
                true => None,
                false => open_folder(roots, &inputs.set_root, &inputs.set_path)
                    .ok()
                    .map(|dir| crate::checks::Home {
                        dir,
                        by_identity: inputs.by_identity.clone(),
                    }),
            };
            meter.start(
                PlanStep::Walking,
                (inputs.built.len() + inputs.placed.len() + entries.len()) as u64,
            );
            scan(
                &dir,
                &entries,
                &ScanInput {
                    built: &inputs.built,
                    selected: &inputs.selected,
                    dat,
                    storage: inputs.storage,
                    refused: &inputs.refused,
                    sbi: inputs.sbi.as_ref(),
                    cached: &inputs.cached,
                    acks: &inputs.acks,
                    // Counted when a Job plans, as a Build does again before it writes; not when you do.
                    tally: &stage_select_engine::meter::Tally::of_this_thread(Some(&folder.root)),
                    placed: &inputs.placed,
                    home: home.as_ref(),
                },
                Some(&|p: stage_select_engine::Progress| meter.count(p.files_done as u64)),
            )
        }),
    };
    Some(Folder {
        dir,
        files,
        scan,
        marker: problem,
    })
}

/// Blocks on an earlier Build whose folder recovery has not cleaned up, or on a staging directory or half-written
/// marker that no Build of this store accounts for.
fn check_recovery(
    inputs: &Inputs,
    dir: &FolderDir,
    leftovers: &[String],
    blockers: &mut Vec<Blocker>,
) {
    if let Some((build, reason)) = &inputs.unrecovered {
        blockers.push(blocker(
            BlockerKind::Recovery,
            format!(
                "build {build} stopped, and its folder has not been cleaned up since{}. Plan again to retry its \
                 cleanup once you've fixed the folder, or once it is as build {build} left it",
                reason
                    .as_deref()
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default()
            ),
        ));
    } else if !leftovers.is_empty() && inputs.folder.active_job.is_none() {
        blockers.push(blocker(
            BlockerKind::Recovery,
            format!(
                "{} holds {}, which no build of this store left there; remove {} to build here",
                dir.path().display(),
                leftovers.join(" and "),
                if leftovers.len() == 1 { "it" } else { "them" }
            ),
        ));
    }
}

/// Blocks on a retention area that no Build of this store created: anything at its name that is not the directory
/// a Build recorded creating there.
fn check_retention(inputs: &Inputs, dir: &FolderDir, blockers: &mut Vec<Blocker>) {
    let found = match dir.stat(RETENTION) {
        Ok(found) => found,
        Err(e) => {
            blockers.push(blocker(BlockerKind::Recovery, e.to_string()));
            return;
        }
    };
    let Some(st) = found else {
        return;
    };
    let ours = FolderDir::kind(&st) == rustix::fs::FileType::Directory
        && inputs.dirs.get(RETENTION) == Some(&Identity::of(&st));
    if !ours {
        blockers.push(blocker(
            BlockerKind::Recovery,
            format!(
                "{} holds {RETENTION}, which no build of this store created; move it out of the folder to build here",
                dir.path().display()
            ),
        ));
    }
}

/// The file `found` to keep aside for `reason`, with its SHA-256: what the plan's check read of it while it is the
/// same file, or else `recorded`, what the store recorded of the file a Build wrote there.
fn keep_of(
    reason: KeepReason,
    found: &Found,
    scan: Option<&Scan>,
    recorded: Option<&String>,
) -> KeepAside {
    let probed = scan
        .and_then(|s| s.probes.get(&found.name))
        .filter(|(seen, _)| seen.identity == found.identity && seen.file == found.file)
        .map(|(_, probe)| probe.sha256.clone());
    KeepAside {
        reason,
        name: found.name.clone(),
        file: found.file.clone(),
        identity: found.identity.into(),
        sha256: probed.or_else(|| recorded.cloned()),
        directory: false,
    }
}

/// What the plan does with each file built into the folder whose game is no longer selected: one the check found
/// as built is kept aside, one gone is forgotten, and one changed since is left as it is. A file of a Game selected
/// but with nothing to build, one `nothing` leaves in place, and every file of a release it holds back, is left as it
/// is. Files of `untouched` releases are skipped.
fn removals(
    inputs: &Inputs,
    folder: &Folder,
    items: &[PlanItem],
    nothing: &NothingToBuild,
    untouched: &BTreeSet<String>,
    returned: &HashSet<String>,
) -> Vec<PlanRemoval> {
    let Some(scan) = &folder.scan else {
        return Vec::new();
    };
    let targets: HashSet<&str> = items.iter().map(|i| i.target.as_str()).collect();
    let lowered: HashSet<String> = items.iter().map(|i| name_key(&i.target)).collect();
    // Files a selected game's new files convert, kept aside once every one of them is written.
    let converted: HashSet<&str> = items
        .iter()
        .flat_map(|i| i.converts.iter().map(|k| k.name.as_str()))
        .collect();
    // The game's files in a disc layout the storage policy no longer says: where a format or a layout moved them.
    let moved = |built: &Built, target: &str, item: &PlanItem| {
        !built.stored_as(item) || target.contains('/') || item.target.contains('/')
    };
    let mut out = Vec::new();
    for (target, built) in &inputs.built {
        // A placed file is its Source Set's only copy, never kept aside: it goes home with its release, or stays.
        if returned.contains(target) && !targets.contains(target.as_str()) {
            continue;
        }
        let leave = |reason: String| PlanRemoval {
            target: target.clone(),
            game: built.game.clone(),
            kind: RemovalKind::Leave,
            reason,
            keep: None,
            converts_to: None,
            addition_id: built.addition,
        };
        // A placed game you removed to delete is kept aside, then deleted, as any other built file; one converted
        // where it is placed is disposed of as any other original of a Conversion.
        if let Some(placed) = inputs.placed.iter().find(|p| p.path == *target)
            && !targets.contains(target.as_str())
            && removed_as(inputs, &placed.game) != Some(RemoveAction::Delete)
            && !converted.contains(target.as_str())
            && !intact(folder, scan, target)
                .is_some_and(|found| left_by_conversion(inputs, items, target, built, found))
        {
            let missing = scan
                .files
                .iter()
                .any(|f| f.target == *target && f.outcome == FileOutcome::Missing);
            out.push(leave(match nothing.games.contains(&placed.game) {
                // Giving up a lost Placement is the Operator's to do, apart from any plan: its record stays.
                _ if missing => format!(
                    "{target} is gone; it was the only copy of {} Stage Select knew of, placed here from source set \
                     {}, so its placement is kept",
                    placed.game, inputs.folder.source_set
                ),
                true => format!(
                    "{} has nothing to build now, so {target}, placed here from source set {}, is left as it is",
                    placed.game, inputs.folder.source_set
                ),
                false => format!(
                    "{target} is the only copy of {}, placed here from source set {}; it stays as it is until it can \
                     go back there",
                    placed.game, inputs.folder.source_set
                ),
            }));
            continue;
        }
        if targets.contains(target.as_str())
            || untouched.contains(target)
            || converted.contains(target.as_str())
        {
            continue;
        }
        if nothing.left.contains(target) {
            out.push(leave(format!(
                "{} has nothing to build at {target} now, so {target} is left as it is",
                built.game
            )));
            continue;
        }
        let release = release_of(&built.game);
        if let Some(why) = nothing.held.get(&release) {
            out.push(leave(format!(
                "{release} is left as it is, as {why}, so {target} stays"
            )));
            continue;
        }
        // A file generated beside its discs that the plan no longer writes, an SBI file or an `.m3u`, is no longer
        // needed, whether or not its games are still selected.
        let generated = built.roms.is_empty();
        // A disc's SBI file is an item of its game too, but never replaces a file of the disc's ROMs.
        if let Some(item) = items
            .iter()
            .find(|i| GameId::of(i) == GameId::of_built(built) && i.generated.is_none())
            .filter(|_| !generated)
        {
            let outcome = scan
                .files
                .iter()
                .find(|f| f.target == *target)
                .map(|c| c.outcome);
            let mut removal = PlanRemoval {
                target: target.clone(),
                game: built.game.clone(),
                kind: RemovalKind::Leave,
                reason: format!(
                    "{target} stays until {} can be written as the storage policy says",
                    item.target
                ),
                keep: None,
                converts_to: None,
                addition_id: built.addition,
            };
            let found_intact = intact(folder, scan, target);
            let recorded = |found: &Found| left_by_conversion(inputs, items, target, built, found);
            let of_game = files_of_game(items, GameId::of_built(built));
            let (names, verb) = named_files(&of_game, ("is", "are"));
            if outcome == Some(FileOutcome::Missing) {
                removal.kind = RemovalKind::Forget;
                removal.reason = format!("{target} is gone already; its record is dropped");
            } else if let Some(found) = found_intact.filter(|f| recorded(f)) {
                removal.kind = RemovalKind::Keep;
                removal.reason = format!(
                    "{target} was converted to {names}, in place already; it is set aside{}",
                    match inputs.storage.delete_originals {
                        true => format!(", then deleted once {names} {verb} verified"),
                        false => String::new(),
                    }
                );
                removal.keep = Some(keep_of(
                    KeepReason::Replacement,
                    found,
                    Some(scan),
                    built.sha256.as_ref(),
                ));
                removal.converts_to = Some(item.target.clone());
            } else if let Some(found) = found_intact.filter(|_| {
                moved(built, target, item)
                    && (item.kind == ItemKind::Unchanged || item.kind.writes())
            }) {
                // Another file for the game, not a conversion of this one: it is replaced, and only ever kept.
                removal.kind = RemovalKind::Keep;
                removal.reason = format!(
                    "{target} is replaced by {}; it is set aside once {} is in place",
                    item.target, item.target
                );
                removal.keep = Some(keep_of(
                    KeepReason::Replacement,
                    found,
                    Some(scan),
                    built.sha256.as_ref(),
                ));
            }
            out.push(removal);
            continue;
        }
        // A selected game with nothing to build keeps the file built for it before: it may hold a ROM the game
        // doesn't need, which counts when present (ADR 0025).
        if !generated && nothing.games.contains(&built.game) {
            out.push(leave(format!(
                "{} has nothing to build now, so {target} is left as it is",
                built.game
            )));
            continue;
        }
        let lower = name_key(target);
        let checked = scan.files.iter().find(|f| f.target == *target);
        let found = folder.files.get(&lower);
        let mut removal = PlanRemoval {
            target: target.clone(),
            game: built.game.clone(),
            kind: RemovalKind::Leave,
            reason: String::new(),
            keep: None,
            converts_to: None,
            addition_id: built.addition,
        };
        let outcome = checked.map(|c| c.outcome);
        let removed = removed_as(inputs, &built.game);
        let gone = match (removed, generated) {
            (Some(_), _) => format!("you removed {} from this folder", built.game),
            (None, true) => format!("{target} is no longer needed"),
            (None, false) => format!("{} is no longer selected", built.game),
        };
        // A generated file of a release the plan writes goes with the release's unit, so only once all of it can
        // be written. A release written as it was, or no longer selected, needs it no more.
        let of_release: Vec<&PlanItem> = items
            .iter()
            .filter(|i| generated && i.addition_of().is_none() && release_of(&i.game) == release)
            .collect();
        let held = of_release.iter().find(|i| !builds(i.kind));
        let replaced = of_release.iter().any(|i| i.kind != ItemKind::Unchanged);
        if lowered.contains(&name_key(target)) {
            removal.reason = format!(
                "{target} differs from a selected game's file only in case; it is left as it is"
            );
        } else if let Some(item) = held {
            removal.reason = format!(
                "{target} stays until {} can be written as the storage policy says",
                item.target
            );
        } else if outcome == Some(FileOutcome::Missing) {
            removal.kind = RemovalKind::Forget;
            removal.reason = format!("{gone}, and {target} is gone already; its record is dropped");
        } else if let Some(found) = found.filter(|f| {
            f.regular
                && f.name == *target
                && matches!(
                    outcome,
                    Some(FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked)
                )
        }) {
            removal.kind = RemovalKind::Keep;
            removal.reason = format!(
                "{gone}; {target} is set aside in the folder's retention area{}",
                // Only a game this plan removes to delete is deleted once its Build sets it aside: one an earlier
                // plan removed is only kept.
                match deletes(inputs, &built.game) {
                    true if inputs.placed.iter().any(|p| p.path == *target) => format!(
                        ", then deleted; it is the only copy of {}, placed here from source set {}, so the game is \
                         lost, not returned there",
                        built.game, inputs.folder.source_set
                    ),
                    true => ", then deleted".to_owned(),
                    false => String::new(),
                }
            );
            removal.keep = Some(keep_of(
                if replaced {
                    KeepReason::Replacement
                } else {
                    KeepReason::Removal
                },
                found,
                Some(scan),
                built.sha256.as_ref(),
            ));
        } else {
            removal.reason = format!(
                "{gone}, but {target} changed since it was built{}; it is left as it is",
                checked
                    .and_then(|c| c.detail.as_deref())
                    .map(|d| format!(" ({d})"))
                    .unwrap_or_default()
            );
        }
        out.push(removal);
    }
    out
}

/// The regular file at `target` in the folder, when the check found it as built or holding the same ROMs.
fn intact<'a>(folder: &'a Folder, scan: &Scan, target: &str) -> Option<&'a Found> {
    let outcome = scan
        .files
        .iter()
        .find(|f| f.target == target)
        .map(|c| c.outcome);
    folder.files.get(&name_key(target)).filter(|f| {
        f.regular
            && f.name == target
            && matches!(
                outcome,
                Some(FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked)
            )
    })
}

/// Whether `built`, the file at `target` found as `found`, is the original of a Conversion that put every file of its
/// Game in place, then stopped before it disposed of it: only the Game's own ROMs, every file of the Game in place,
/// and only the very file the Conversion recorded, for each of them, before it wrote any. A stop between two of a
/// Game's originals leaves the rest holding only part of its ROMs, so each is held to the Game's ROMs alone, as the
/// Conversion compared them all.
fn left_by_conversion(
    inputs: &Inputs,
    items: &[PlanItem],
    target: &str,
    built: &Built,
    found: &Found,
) -> bool {
    let of_game = files_of_game(items, GameId::of_built(built));
    of_game.iter().all(|i| i.kind == ItemKind::Unchanged)
        && of_game.first().is_some_and(|first| !built.stored_as(first))
        && !built.disk
        && !built.roms.is_empty()
        && built
            .roms
            .iter()
            .all(|rom| of_game.iter().any(|i| i.roms.contains(rom)))
        && of_game.iter().all(|i| {
            inputs
                .originals
                .contains(&(target.to_owned(), i.target.clone(), found.identity))
        })
}

/// Whether the Build of this plan deletes the files of `game` once it sets them aside: when the plan deletes the
/// folder, or removes `game` to delete, by its name or, when the file is its release's, by one of its discs.
fn deletes(inputs: &Inputs, game: &str) -> bool {
    inputs.choices.delete_folder
        || inputs.choices.remove.iter().any(|r| {
            r.action == RemoveAction::Delete && (r.game == game || release_of(&r.game) == game)
        })
}

/// What becomes of the files of `game` if you removed it from the folder, or this plan removes it: by its name, or,
/// for a file of a whole release, such as a playlist, by any of the release's games.
fn removed_as(inputs: &Inputs, game: &str) -> Option<RemoveAction> {
    inputs.removed.get(game).copied().or_else(|| {
        inputs
            .removed
            .iter()
            .find(|(g, _)| release_of(g) == game)
            .map(|(_, a)| *a)
    })
}

/// One Entry that holds a ROM's payload.
struct Candidate<'a> {
    entry: &'a Held,
    file: FileStat,
    identity: FileIdentity,
    ctime_ns: i128,
    copyable: bool,
}

/// Finds and ranks the Entries that hold each ROM, reading each source's metadata once. Whether an archive is
/// TorrentZip is what the Audit recorded while the file's stamp is the one it recorded; otherwise its central directory
/// is read, at most once, and only for an archive that could be copied as a Game's file (#525). Only an Entry with
/// Payload Evidence is a source: a Claim says nothing of whether its payload is intact.
struct Sources<'a> {
    set_dir: Option<(PathBuf, PathBuf)>,
    /// Each Library Folder holding Placed Games of the Source Set, opened without following a symlink below its Root,
    /// or none where it can't be.
    placed_dirs: HashMap<i64, Option<FolderDir>>,
    dat: &'a Dat,
    candidates: &'a Candidates,
    stats: HashMap<&'a str, Option<(FileStat, FileIdentity, i128)>>,
    copyable: HashMap<(&'a str, String), bool>,
    /// Whether the Audit read each ZIP archive as TorrentZip, with the stamp it read it at ([`Inputs::torrentzip`]).
    recorded: &'a HashMap<String, (FileStamp, bool)>,
    /// Whether each archive the Audit holds no answer for, or whose stamp has moved since, is TorrentZip, read once.
    torrentzip: HashMap<&'a str, bool>,
    /// For a selected Game of an Arcade DAT, each ROM its self-contained ZIP holds and each of its Disks, with the ROM
    /// it shares at the top of its `merge=` chain, by their indices: an Audit may have found the ROM under the Game
    /// that lists it, a Dependency for a device's ROM, or as that shared ROM, which a split or merged set keeps in its
    /// parent's or BIOS's ZIP (ADR 0026). Any other ROM is found under its Game's own name for it.
    keys: HashMap<String, Vec<(usize, usize)>>,
    /// Counts each source file opened to read whether it is TorrentZip.
    meter: &'a PlanMeter,
}

impl<'a> Sources<'a> {
    fn new(
        roots: &crate::roots::Roots,
        inputs: &'a Inputs,
        dat: &'a Dat,
        meter: &'a PlanMeter,
    ) -> Sources<'a> {
        let set_dir = resolve(roots, &inputs.set_root, &inputs.set_path)
            .ok()
            .map(|r| (r.path, r.canonical_root));
        let placed_dirs = inputs
            .placed_rows
            .iter()
            .map(|(id, (root, path))| (*id, open_folder(roots, root, path).ok()))
            .collect();
        Sources {
            set_dir,
            placed_dirs,
            dat,
            candidates: &inputs.candidates,
            stats: HashMap::new(),
            copyable: HashMap::new(),
            recorded: &inputs.torrentzip,
            torrentzip: HashMap::new(),
            keys: HashMap::new(),
            meter,
        }
    }

    /// The Games and names an Audit may have found `game`'s ROM `rom` under ([`Sources::keys`]).
    fn keys_of<'k>(&'k self, game: &'k str, rom: &'k str) -> Vec<(&'k str, &'k str)> {
        let dat = self.dat;
        let listed = |r: usize| (dat.games[dat.roms[r].game].as_str(), &*dat.roms[r].name);
        let held = self
            .keys
            .get(game)
            .and_then(|held| (held.iter().rev()).find(|(r, _)| dat.roms[*r].name == rom));
        match held {
            Some(&(r, root)) if listed(r) == listed(root) => vec![listed(r)],
            Some(&(r, root)) => vec![listed(r), listed(root)],
            None => vec![(game, rom)],
        }
    }

    /// The Entries an Audit read the payload of that hold `game`'s ROM `rom`, under any of its keys, each once.
    fn entries_of(&self, game: &str, rom: &str) -> Vec<&'a Held> {
        let (mut out, mut seen): (Vec<&'a Held>, HashSet<usize>) = Default::default();
        for (g, n) in self.keys_of(game, rom) {
            let mut of_key: Vec<usize> = Vec::new();
            for r in roms_named(self.dat, g, n) {
                of_key.extend(self.candidates.holding(self.dat, r));
            }
            // In the order the Audit listed them, each once, whichever ROM of the key it holds.
            of_key.sort_unstable();
            out.extend(
                (of_key.into_iter())
                    .filter(|&n| seen.insert(n))
                    .map(|n| self.candidates.held(n)),
            );
        }
        out
    }

    /// Whether only Claim Evidence holds `game`'s ROM `rom`, under any of its keys.
    fn only_claimed(&self, game: &str, rom: &str) -> bool {
        (self.keys_of(game, rom).iter())
            .any(|(g, n)| roms_named(self.dat, g, n).any(|r| self.candidates.claimed(self.dat, r)))
    }

    /// The Placed Game's file at `path`, as its Source Set's Audits name it, opened in the Library Folder holding it
    /// without following a symlink, and counted; none for a file in the Source Set's own folder, or one that can't be
    /// opened.
    fn open_placed(&self, path: &str) -> Option<std::fs::File> {
        let (folder, rel) = stage_select_api::storage::split_placed(path)?;
        let dir = self.placed_dirs.get(&folder)?.as_ref()?;
        self.meter.file_opened();
        dir.open_file(rel).ok()
    }

    /// The source file at `path`, confined to the Source Set's Root, or for a Placed Game's file to the Library Folder
    /// holding it, its identity and its status change time.
    fn file(&mut self, path: &'a str) -> Option<(FileStat, FileIdentity, i128)> {
        if let Some((folder, rel)) = stage_select_api::storage::split_placed(path) {
            if let Some(known) = self.stats.get(path) {
                return known.clone();
            }
            // Statted where it is, without following a symlink, never opened (#525).
            let found = (self.placed_dirs.get(&folder))
                .and_then(|dir| dir.as_ref()?.stat(rel).ok().flatten())
                .filter(|st| FolderDir::kind(st) == rustix::fs::FileType::RegularFile)
                .map(|st| {
                    let id = Identity::of(&st);
                    (
                        file_stat(&st),
                        FileIdentity {
                            dev: id.dev,
                            ino: id.ino,
                        },
                        crate::folder_dir::ctime_ns(&st),
                    )
                });
            return self.stats.entry(path).or_insert(found).clone();
        }
        let set_dir = &self.set_dir;
        self.stats
            .entry(path)
            .or_insert_with(|| {
                let (dir, root) = set_dir.as_ref()?;
                let full = dir.join(path);
                let real = full.canonicalize().ok()?;
                if !real.starts_with(root) {
                    return None;
                }
                std::fs::metadata(&real)
                    .ok()
                    .filter(Metadata::is_file)
                    .map(|m| {
                        use std::os::unix::fs::MetadataExt;
                        (
                            stat(&m),
                            FileIdentity {
                                dev: m.dev(),
                                ino: m.ino(),
                            },
                            i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
                        )
                    })
            })
            .clone()
    }

    /// Whether the archive at `path` can be copied as `game`'s file as it is: its members are exactly the Game's
    /// ROMs under their names, each Matched on its payload, and it is already TorrentZip.
    fn copyable(&mut self, path: &'a str, game: &str, roms: &[ExpectedRom]) -> bool {
        // Told at once of most: an archive holding more or fewer members than the Game's ROMs, or one that holds none
        // of them, is never copied. Remembering that of each would grow as the square of a family sharing a ROM.
        let candidates = self.candidates;
        let Some(file) = candidates.file(path).filter(|file| {
            file.entries == roms.len() && file.held.len() == roms.len() && file.sound
        }) else {
            return false;
        };
        if let Some(&known) = self.copyable.get(&(path, game.to_owned())) {
            return known;
        }
        let members: Vec<&Held> = file.held.iter().map(|&n| candidates.held(n)).collect();
        let names: BTreeSet<&str> = roms.iter().map(|r| r.name.as_str()).collect();
        // Told by their names alone, so not remembered either.
        let named: BTreeSet<&str> = members.iter().filter_map(|e| e.member.as_deref()).collect();
        if names.len() != roms.len() || named != names {
            return false;
        }
        let exact = members.iter().all(|e| {
            e.member.as_deref().is_some_and(|m| {
                let keys = self.keys_of(game, m);
                (keys.iter()).any(|(g, n)| {
                    roms_named(self.dat, g, n).any(|r| candidates.holds(e, &self.dat.roms[r]))
                })
            })
        });
        let copyable = exact && self.torrentzip(path);
        self.copyable.insert((path, game.to_owned()), copyable);
        copyable
    }

    /// Whether the archive at `path`, a file still there, is TorrentZip: as the Audit recorded while its stamp holds,
    /// else read from its central directory, once.
    fn torrentzip(&mut self, path: &'a str) -> bool {
        let Some((file, identity, ctime_ns)) = self.file(path) else {
            return false;
        };
        let now = FileStamp {
            dev: identity.dev,
            ino: identity.ino,
            size: file.size,
            mtime_ns: file.mtime_ns,
            ctime_ns,
        };
        if let Some(&(stamp, torrentzip)) = self.recorded.get(path)
            && stamp == now
        {
            return torrentzip;
        }
        if let Some(&known) = self.torrentzip.get(path) {
            return known;
        }
        let torrentzip = match stage_select_api::storage::split_placed(path) {
            Some(_) => self.open_placed(path).is_some_and(|file| {
                stage_select_engine::torrentzip::central(&mut std::io::BufReader::new(file)).is_ok()
            }),
            None => self.set_dir.as_ref().is_some_and(|(dir, _)| {
                self.meter.file_opened();
                is_torrentzip(&dir.join(path))
            }),
        };
        self.torrentzip.insert(path, torrentzip);
        torrentzip
    }

    /// Where the best Entry holding `game`'s ROM `rom` is, to read it by descriptor: only while it is still the file
    /// found there.
    fn source_of(&mut self, game: &str, rom: &ExpectedRom) -> Option<PlanSource> {
        let chosen = self.choose(game, std::slice::from_ref(rom)).ok()?;
        let c = chosen.first()?;
        Some(PlanSource {
            rom: rom.name.clone(),
            path: c.entry.path.to_string(),
            member: c.entry.member.as_deref().map(str::to_owned),
            finding: Some(c.entry.finding),
            evidence: c.entry.evidence,
            file: c.file.clone(),
            identity: Some(c.identity),
            ctime_ns: Some(c.ctime_ns),
        })
    }

    /// Whether an Entry the plan can read from holds `game`'s ROM `rom`, with its payload read.
    fn holds(&mut self, game: &str, rom: &ExpectedRom) -> bool {
        let entries = self.entries_of(game, &rom.name);
        entries.iter().any(|entry| self.file(&entry.path).is_some())
    }

    /// The best Entry for each ROM, in ROM order, or the ROMs no Entry holds.
    fn choose(
        &mut self,
        game: &str,
        roms: &[ExpectedRom],
    ) -> std::result::Result<Vec<Candidate<'a>>, Vec<String>> {
        let mut chosen = Vec::new();
        let mut missing = Vec::new();
        for rom in roms {
            let mut best: Option<Candidate> = None;
            let disk = (self.dat.lists_disk(game, &rom.name)).then_some(rom.name.as_str());
            for entry in self.entries_of(game, &rom.name) {
                let copyable = entry.member.is_some() && self.copyable(&entry.path, game, roms);
                // A file is statted only to see whether one that would come first is still there.
                if (best.as_ref())
                    .is_some_and(|b| rank(b.entry, b.copyable, disk) <= rank(entry, copyable, disk))
                {
                    continue;
                }
                if let Some((file, identity, ctime_ns)) = self.file(&entry.path) {
                    best = Some(Candidate {
                        entry,
                        file,
                        identity,
                        ctime_ns,
                        copyable,
                    });
                }
            }
            match best {
                Some(best) => chosen.push(best),
                None => missing.push(rom.name.clone()),
            }
        }
        if missing.is_empty() {
            Ok(chosen)
        } else {
            Err(missing)
        }
    }
}

/// Whether the latest Audit read, with its payload, a source for every ROM Game `title` needs, as a plan would build
/// it: for an Arcade DAT, self-contained, with its Disks. It trusts the Audit: naming a Game that isn't built opens,
/// stats and ranks no file.
fn sourced_whole(sources: &mut Sources, dat: &Dat, arcade: bool, title: &str) -> bool {
    let Some(g) = dat.game_index(title) else {
        return false;
    };
    let own = dat.roms_of_game(g);
    let held: Vec<usize> = match arcade {
        true => {
            let mut held = dat.self_contained(g);
            held.extend(own.filter(|&r| dat.roms[r].disk));
            sources.keys.entry(title.to_owned()).or_insert_with(|| {
                let shared = held.iter().map(|&r| (r, dat.shared_root(r)));
                shared.collect()
            });
            held
        }
        false => own.collect(),
    };
    let needed: Vec<ExpectedRom> = held
        .into_iter()
        .filter(|&r| dat.roms[r].needed())
        .map(|r| dat.expected(&dat.roms[r]))
        .collect();
    !needed.is_empty()
        && needed
            .iter()
            .all(|rom| !sources.entries_of(title, &rom.name).is_empty())
}

/// Matched over Misnamed or Conflicting; a source that can be copied as it is; for `disk`, the name of a Disk of the
/// DAT when the ROM is one, a CHD named for it over one the Audit counted for it under another name, such as a
/// sibling's; then path order.
fn rank<'e>(
    entry: &'e Held,
    copyable: bool,
    disk: Option<&str>,
) -> (bool, bool, bool, &'e str, Option<&'e str>) {
    let named_otherwise =
        disk.is_some_and(|disk| entry_name(&entry.path, entry.member.as_deref()) != disk);
    (
        entry.finding != Finding::Matched,
        !copyable,
        named_otherwise,
        &entry.path,
        entry.member.as_deref(),
    )
}

fn compute(
    roots: &crate::roots::Roots,
    inputs: &Inputs,
    dat: Option<&Dat>,
    meter: &PlanMeter,
) -> Planned {
    let mut blockers = Vec::new();
    let usable_audit = match &inputs.audit {
        // A Selection of the DAT its Source Set was bound to before is built no more; removing every built file
        // still is.
        _ if inputs.revision.dat != inputs.folder.system && !inputs.choices.remove_all => {
            blockers.push(blocker(
                BlockerKind::RevisionMismatch,
                format!(
                    "the selection is of {}, but source set {} is now bound to {}; audit it, select it again and \
                     build that selection",
                    inputs.revision.dat, inputs.folder.source_set, inputs.folder.system
                ),
            ));
            None
        }
        None => {
            blockers.push(blocker(
                BlockerKind::NoAudit,
                format!(
                    "source set {} has no audit to take sources from; audit it first",
                    inputs.folder.source_set
                ),
            ));
            None
        }
        Some((_, revision, sha256)) if *revision != inputs.revision_id => {
            blockers.push(blocker(
                BlockerKind::RevisionMismatch,
                format!(
                    "the latest audit of source set {} is against DAT revision {}, but the selection is against {}; \
                     audit it against {} first",
                    inputs.folder.source_set,
                    short(sha256),
                    short(&inputs.revision.sha256),
                    short(&inputs.revision.sha256)
                ),
            ));
            None
        }
        Some((id, _, _)) => Some(*id),
    };
    // Building the resolved groups only leaves every release of an unresolved group untouched: its winner is not
    // built, and a file built for any of its releases is neither replaced nor removed.
    let mut unresolved = BTreeSet::new();
    let mut untouched = BTreeSet::new();
    for group in &inputs.selection.groups {
        if !group.unresolved || inputs.choices.remove_all {
            continue;
        }
        if inputs.choices.resolved_only {
            unresolved.insert(group.group.as_str());
            let titles = group
                .kept
                .iter()
                .map(|w| &w.title)
                .chain(group.clones.iter().map(|a| &a.title))
                .chain(group.left_out.iter().map(|e| &e.title));
            let titles: HashSet<&String> = titles.collect();
            let releases: HashSet<String> = titles.iter().map(|t| release_of(t)).collect();
            untouched.extend(titles.iter().map(|t| format!("{t}.zip")));
            // A file built for one of them in either format, under its own name.
            untouched.extend(
                inputs
                    .built
                    .iter()
                    .filter(|(_, b)| titles.contains(&b.game) || releases.contains(&b.game))
                    .map(|(target, _)| target.clone()),
            );
        } else {
            blockers.push(Blocker {
                kind: BlockerKind::Unresolved,
                message: format!(
                    "the group {} is unresolved{}; confirm a choice for it in the selection, or build the resolved \
                     groups only",
                    group.group,
                    stage_select_api::discs::unresolved_reason(group)
                        .map(|reason| format!(": {reason}"))
                        .unwrap_or_default()
                ),
                group: Some(group.group.clone()),
                target: None,
            });
        }
    }
    let folder = check_folder(roots, inputs, dat, &mut blockers, meter);
    let mut standing = still_refused(inputs, dat, folder.as_ref());
    let standing_notes = std::mem::take(&mut standing.notes);

    let mut items = Vec::new();
    let mut placing = Vec::new();
    let mut nothing = NothingToBuild::default();
    if let (Some(dat), Some(_), false) = (dat, usable_audit, inputs.choices.remove_all) {
        items = plan_items(
            roots,
            inputs,
            &standing,
            dat,
            folder.as_ref(),
            &unresolved,
            &mut placing,
            &mut nothing,
            meter,
        );
    }
    meter.start(PlanStep::Finishing, 0);
    let returning = folder.is_some()
        && (inputs.choices.remove_all || (dat.is_some() && usable_audit.is_some()));
    let (returns, returned) = match returning {
        true => returns::returns(
            roots,
            inputs,
            folder.as_ref(),
            dat,
            &nothing.held,
            &mut placing,
        ),
        false => Default::default(),
    };
    let removals = match (&folder, dat, usable_audit) {
        (Some(folder), _, _) if inputs.choices.remove_all => {
            removals(inputs, folder, &items, &nothing, &untouched, &returned)
        }
        (Some(folder), Some(_), Some(_)) => {
            removals(inputs, folder, &items, &nothing, &untouched, &returned)
        }
        _ => Vec::new(),
    };
    let (previous, changes) = match &inputs.previous {
        Some(previous) => (Some(previous.selection), changes(inputs, previous)),
        None => (None, Vec::new()),
    };
    let (check, scan) = match folder {
        Some(folder) => {
            let mut check = FolderCheck {
                folder: inputs.folder.id,
                summary: CheckSummary {
                    marker: folder.marker,
                    ..CheckSummary::default()
                },
                generation: inputs.folder.generation,
                selection: Some(inputs.selection_id),
                dat_revision: Some(inputs.revision.sha256.clone()),
                files: Vec::new(),
                drift: Vec::new(),
                acknowledged: Vec::new(),
            };
            if let Some(scan) = &folder.scan {
                check.summary = scan.summary();
                check.files = scan.files.clone();
                check.drift = scan.drift.clone();
                check.acknowledged = scan.acknowledged.clone();
            }
            (Some(check), folder.scan)
        }
        None => (None, None),
    };
    let retained = retained(inputs, &items, check.as_ref());
    let places_nothing = place::places_nothing(roots, inputs, &items);
    let mut notes = storage_notes(inputs.storage, dat, &standing.refused, &items);
    notes.extend(
        standing_notes
            .into_iter()
            .filter(|(game, _)| items.iter().any(|i| i.game == *game))
            .map(|(_, note)| note),
    );
    notes.extend(placing);
    Planned {
        content: PlanContent {
            folder: inputs.folder.id,
            generation: inputs.folder.generation,
            selection: inputs.selection_id,
            audit: usable_audit,
            dat_revision: inputs.revision.sha256.clone(),
            choices: inputs.choices.clone(),
            items,
            removals,
            returns,
            blockers,
            cleanup: None,
            storage: inputs.storage,
            notes,
            places_nothing,
            repaired: Vec::new(),
            sbi_pack: inputs.sbi.as_ref().map(|p| p.sha256.clone()),
            folder_deletion: None,
        },
        previous,
        changes,
        check,
        retained,
        scan,
        refused: HashMap::new(),
    }
}

/// The targets of the unresolved `items` the folder still satisfies: `check` found the file built there unchanged,
/// or holding the same ROMs, and it was built for the item's game with the ROMs the item now expects.
fn retained(inputs: &Inputs, items: &[PlanItem], check: Option<&FolderCheck>) -> HashSet<String> {
    let intact: HashSet<&str> = check
        .iter()
        .flat_map(|c| &c.files)
        .filter(|f| {
            matches!(
                f.outcome,
                FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked
            )
        })
        .map(|f| f.target.as_str())
        .collect();
    items
        .iter()
        .filter(|item| item.kind == ItemKind::Unresolved && !item.roms.is_empty())
        .filter(|item| intact.contains(item.target.as_str()))
        .filter(|item| {
            inputs
                .built
                .get(&item.target)
                .is_some_and(|b| b.game == item.game && b.roms == item.roms)
        })
        .map(|item| item.target.clone())
        .collect()
}

fn short(sha256: &str) -> &str {
    &sha256[..sha256.len().min(12)]
}

#[allow(clippy::too_many_arguments)]
fn plan_items(
    roots: &crate::roots::Roots,
    inputs: &Inputs,
    standing: &Standing,
    dat: &Dat,
    folder: Option<&Folder>,
    unresolved: &BTreeSet<&str>,
    notes: &mut Vec<String>,
    nothing: &mut NothingToBuild,
    meter: &PlanMeter,
) -> Vec<PlanItem> {
    let (refused, found_chds) = (&standing.refused, &standing.found);
    let files = folder.map(|f| &f.files);
    let within = within(files);
    let scan = folder.and_then(|f| f.scan.as_ref());
    let mut selected: Vec<(&str, &str)> = Vec::new();
    let mut seen = BTreeSet::new();
    for group in &inputs.selection.groups {
        for winner in &group.kept {
            if seen.insert(winner.title.as_str()) {
                selected.push((&group.group, &winner.title));
            }
        }
    }
    // An Arcade DAT's Game is built self-contained, whatever the storage policy says (ADR 0026): `<game>.zip` holds
    // its own ROMs and its Dependencies', and each of its Disks is copied into `<game>/`.
    let arcade = dat.is_arcade();
    let laid = match arcade {
        true => BTreeMap::new(),
        false => laid_out(inputs.storage, dat, refused),
    };
    let mut contained: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut disks: HashMap<&str, Vec<usize>> = HashMap::new();
    if arcade {
        for (_, title) in &selected {
            if let Some(g) = dat.game_index(title) {
                contained.insert(title, dat.self_contained(g));
            }
        }
        for (r, rom) in dat.roms.iter().enumerate() {
            let game = dat.games[rom.game].as_str();
            if rom.disk && contained.contains_key(game) {
                disks.entry(game).or_default().push(r);
            }
        }
    }
    // Each file the storage policy stores a game as: its target, whether loose, whether a CHD, and which of the
    // game's ROMs it holds, when it holds one of several. A Disk of an Arcade DAT's Game is a CHD, and the Disk it
    // holds is by its index among the Game's Disks.
    let files_of =
        |game: &str| -> Vec<(String, bool, bool, Option<usize>)> {
            if arcade {
                let zip = (format!("{game}.zip"), false, false, None);
                let disks = disks.get(game).into_iter().flatten().enumerate();
                return std::iter::once(zip)
                    .chain(disks.map(|(k, &r)| {
                        (format!("{game}/{}", dat.roms[r].name), false, true, Some(k))
                    }))
                    .collect();
            }
            match laid.get(game) {
                Some(l) if l.files.len() > 1 => l
                    .files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| (f.clone(), true, false, Some(i)))
                    .collect(),
                Some(l) => vec![(
                    l.files[0].clone(),
                    l.format == StorageFormat::Loose,
                    l.format == StorageFormat::Chd,
                    None,
                )],
                None => vec![(format!("{game}.zip"), false, false, None)],
            }
        };
    // Each selected Multi-disc Game's release, listed by its `.m3u`, with its discs in disc order; and each disc's
    // SBI file, where the system opts in.
    let playlists = match arcade {
        true => BTreeMap::new(),
        false => playlists(&laid, selected.iter().map(|(_, title)| *title)),
    };
    let mut sbis: Vec<(&str, &str, String, GeneratedFile)> = Vec::new();
    for (group, title) in selected.iter().filter(|_| !arcade) {
        if let Some((target, file)) = sbi_of(&laid, title, inputs.sbi.as_ref()) {
            sbis.push((group, title, target, file));
        }
    }
    // Every file and every disc layout folder the plan lays out, by the key names collide by on a share.
    let mut lowered: HashMap<String, usize> = HashMap::new();
    let mut folders: HashMap<String, String> = HashMap::new();
    let mut reserve = |target: &str| {
        *lowered.entry(name_key(target)).or_default() += 1;
        if let Some((dir, _)) = target.rsplit_once('/') {
            folders.insert(name_key(dir), dir.to_owned());
        }
    };
    for (_, title) in &selected {
        for (target, ..) in files_of(title) {
            reserve(&target);
        }
    }
    for release in playlists.keys() {
        reserve(&playlist_name(release));
    }
    for (_, _, target, _) in &sbis {
        reserve(target);
    }
    // An Addition is built under its own name, after every selected Game: one whose file name a Game's
    // differs from only in case is blocked, never the Game.
    let mut added: HashMap<String, usize> = HashMap::new();
    for a in &inputs.additions {
        *added
            .entry(name_key(
                &crate::additions::built_target(inputs.storage, &a.addition).0,
            ))
            .or_default() += 1;
    }
    let wanted = selected
        .iter()
        .flat_map(|&(group, game)| {
            files_of(game)
                .into_iter()
                .map(move |file| (group, game, None, Some(file)))
        })
        .chain(inputs.additions.iter().map(|a| {
            (
                a.addition.name.as_str(),
                a.addition.name.as_str(),
                Some(a),
                None,
            )
        }))
        .collect::<Vec<_>>();
    let mut sources = Sources::new(roots, inputs, dat, meter);
    for (title, roms) in &contained {
        let held = roms.iter().chain(disks.get(title).into_iter().flatten());
        let shared = held.map(|&r| (r, dat.shared_root(r)));
        sources.keys.insert((*title).to_owned(), shared.collect());
    }
    // Each group's clones, any of which the Operator could choose for it in the Selection; and whether the latest
    // Audit read a source for each clone asked about.
    let clones_of: HashMap<&str, Vec<&str>> = inputs
        .selection
        .groups
        .iter()
        .map(|g| {
            let clones = g.clones.iter().map(|c| c.title.as_str()).collect();
            (g.group.as_str(), clones)
        })
        .collect();
    let mut sourced: HashMap<&str, bool> = HashMap::new();
    let mut items = Vec::new();
    // The files of selected Games with nothing to build there: no item writes them.
    let mut unbuilt: HashSet<String> = HashSet::new();
    // The additions come after every selected game, one item each: they are set apart below, whatever became of
    // them, so that an addition only ever blocks itself.
    let officials = wanted.iter().filter(|w| w.2.is_none()).count();
    let wanted_len = wanted.len();
    meter.start(PlanStep::Planning, wanted_len as u64);
    for (group, game, addition, file) in wanted {
        meter.tick();
        let (target, loose, chd, part) = match (addition, file) {
            (Some(a), _) => {
                let (target, loose) = crate::additions::built_target(inputs.storage, &a.addition);
                (target, loose, false, None)
            }
            (None, Some(file)) => file,
            (None, None) => unreachable!("every selected game has its files"),
        };
        let roms: Vec<ExpectedRom> = match addition {
            Some(a) => a.addition.rom.iter().cloned().collect(),
            None => {
                // Each ROM, and whether the Game needs it (ADR 0025).
                let held = |r: &usize| (dat.expected(&dat.roms[*r]), dat.roms[*r].needed());
                let listed: Vec<(ExpectedRom, bool)> = match (contained.get(game), part) {
                    (Some(_), Some(k)) => disks[game].get(k).map(held).into_iter().collect(),
                    (Some(roms), None) => roms.iter().map(held).collect(),
                    (None, _) => {
                        let all: Vec<(ExpectedRom, bool)> = (dat.game_index(game).into_iter())
                            .flat_map(|g| dat.roms_of_game(g))
                            .map(|r| held(&r))
                            .collect();
                        match part {
                            Some(i) => all.into_iter().skip(i).take(1).collect(),
                            None => all,
                        }
                    }
                };
                // A ROM the Game doesn't need is built in when the Audit read it, and left out when it found none:
                // its absence is no gap. One a quick inventory only claims is kept, so the item asks for a read.
                listed
                    .into_iter()
                    .filter(|(rom, needed)| {
                        *needed || sources.holds(game, rom) || sources.only_claimed(game, &rom.name)
                    })
                    .map(|(rom, _)| rom)
                    .collect()
            }
        };
        if addition.is_none() && roms.is_empty() {
            notes.push(format!(
                "{game} has nothing to build at {target}: it needs none of the ROMs the DAT lists there, and the \
                 audit read none of them in a file"
            ));
            nothing.games.push(game.to_owned());
            unbuilt.insert(target);
            continue;
        }
        // A disc layout folder at the target holds the release's files in its other layout: they are kept aside
        // before the target is written, and the folder goes with them.
        let existing = files
            .and_then(|f| f.get(&name_key(&target)))
            .filter(|found| {
                let inside = format!("{}/", name_key(&target));
                !(found.directory
                    && files.is_some_and(|f| f.keys().any(|k| k.starts_with(&inside))))
            });
        let mut item = PlanItem {
            group: group.to_owned(),
            game: game.to_owned(),
            target: target.clone(),
            kind: ItemKind::Blocked,
            loose,
            chd,
            roms,
            sources: Vec::new(),
            reason: None,
            existing: existing.map(|found| found.file.clone()),
            adoptable: false,
            keepable: false,
            keep: None,
            converts: Vec::new(),
            addition: None,
            // An Addition's id is its identity whatever becomes of it, so it is known before anything is decided.
            addition_id: addition.map(|a| a.addition.id),
            generated: None,
            place: None,
            changes_source_set: false,
            disk: arcade && chd,
            missing_dependencies: Vec::new(),
            available: None,
        };
        if addition.is_none() && unresolved.contains(group) {
            item.kind = ItemKind::Unresolved;
            item.reason = Some(format!(
                "the group {group} is unresolved, and you build the resolved groups only; whatever is at {target} \
                 is left untouched"
            ));
            items.push(item);
            continue;
        }
        // A Game placed in this folder is its Source Set's only copy: it stays as it is placed. Nothing is written
        // over it or kept aside, and a file another game needs at its name is blocked.
        if addition.is_none()
            && let Some(placed) = placed_here(
                inputs,
                scan,
                game,
                &target,
                inputs.built.get(&target),
                &item,
            )
        {
            match placed {
                Ok(()) => item.kind = ItemKind::Unchanged,
                Err((kind, why)) => {
                    item.kind = kind;
                    item.reason = Some(why);
                }
            }
            items.push(item);
            continue;
        }
        let duplicate = {
            let mut names = BTreeSet::new();
            item.roms
                .iter()
                .find(|r| !names.insert(name_key(&r.name)))
                .map(|r| r.name.clone())
        };
        let built = inputs.built.get(&target);
        let blocked = if let Some(a) = addition {
            let lower = name_key(&target);
            if lowered.contains_key(&lower) || folders.contains_key(&lower) {
                Some(format!(
                    "a selected game's file is {target}, or differs from it only in case; rename the addition"
                ))
            } else if added[&lower] > 1 {
                Some(format!(
                    "another addition's file differs from {target} only in case, which Windows and SMB \
                     cannot tell apart"
                ))
            } else if a.published().is_none() || item.roms.len() != 1 {
                Some("the addition is not published".into())
            } else {
                invalid_name(&target)
            }
        } else if dat.game_index(game).is_none() {
            Some(format!("the DAT revision lists no game named {game}"))
        } else if let Some(reason) = invalid_game(game) {
            Some(reason)
        } else if let Some(reason) = invalid_path(&target, item.disk) {
            Some(reason)
        } else if let Some(reason) = in_the_way(inputs, files, &within, scan, &target, game) {
            Some(reason)
        } else if let Some(reason) = item
            .roms
            .iter()
            .find_map(|r| invalid_name(&r.name).map(|why| format!("a ROM's name: {why}")))
        {
            Some(reason)
        } else if let Some(reason) = clash(&lowered, &folders, &target) {
            Some(reason)
        } else {
            duplicate.map(|name| format!("the DAT lists two ROMs named {name} in it"))
        };
        if let Some(reason) = blocked {
            item.reason = Some(reason);
            items.push(item);
            continue;
        }
        // A CHD no build made, of a DVD over the limit. Chosen to be set aside, its game is laid out TorrentZip instead.
        let found_chd = item.chd && found_chds.contains(&item.game);
        let keep_chosen = inputs.choices.keep_aside.contains(&target);
        if let Some(built) = built {
            // The check read a file whose stamp changed: it is as built while it is still the file the build wrote,
            // or holds the same ROMs. With no check, only a file whose whole stamp is as recorded is.
            let as_built = |found: &Found| match scan
                .and_then(|s| s.files.iter().find(|f| f.target == target))
            {
                Some(checked) => matches!(
                    checked.outcome,
                    FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked
                ),
                None => built.unchanged(&found.seen()),
            };
            let replacing =
                built.game != item.game || built.roms != item.roms || !built.stored_as(&item);
            match existing {
                Some(found) if found.name == target && as_built(found) => {
                    if !replacing {
                        item.kind = ItemKind::Unchanged;
                        items.push(item);
                        continue;
                    }
                    // Built from other ROMs: kept aside, then written again.
                    item.keep = Some(keep_of(
                        KeepReason::Replacement,
                        found,
                        scan,
                        built.sha256.as_ref(),
                    ));
                }
                Some(found) => {
                    let changed = format!("{target} changed since it was built");
                    if !conflict(&mut item, found, keep_chosen, scan, &changed) {
                        items.push(item);
                        continue;
                    }
                }
                // A built file that is gone is written again.
                None => {}
            }
        } else if let Some(found) = existing {
            // A CHD it did not build is not adopted: only its extraction could show what it holds.
            item.adoptable = found.name == target
                && !item.chd
                && !item.roms.is_empty()
                && scan
                    .and_then(|s| s.probes.get(&found.name))
                    .is_some_and(|(at, probe)| {
                        Some(&at.file) == item.existing.as_ref()
                            && holds_as(probe, &item.roms, item.loose)
                    });
            let name = &found.name;
            let chosen = inputs.choices.adopt.contains(&target);
            if item.adoptable && chosen {
                item.kind = ItemKind::Adopt;
                item.reason = Some(format!(
                    "you adopt {name}: it holds the ROMs the DAT expects there, so it is recorded as built and \
                     nothing is written"
                ));
                items.push(item);
                continue;
            }
            let why = if chosen {
                format!(
                    "you chose to adopt {name}, but it does not hold exactly the ROMs the DAT expects there"
                )
            } else if item.adoptable {
                format!(
                    "{name} is in the folder and was not built by Stage Select, but holds the ROMs the DAT expects \
                     there; leave it, adopt it as built, or set it aside and rebuild"
                )
            } else if found_chd {
                format!(
                    "{name} is in the folder and was not built by Stage Select, and a build can't make a CHD of \
                     this image; adopt it in a cleanup to keep it as built once it gives back the DAT's image, or \
                     set it aside, and the plan builds the image as TorrentZip and sets it aside once that is written"
                )
            } else {
                format!("{name} is in the folder and was not built by Stage Select")
            };
            if !conflict(&mut item, found, keep_chosen && !chosen, scan, &why) {
                items.push(item);
                continue;
            }
        }
        if let Some(a) = addition {
            let (identity, file, sha256) = a.published().expect("checked as published");
            item.kind = ItemKind::Copy;
            item.sources = vec![PlanSource {
                rom: item.roms[0].name.clone(),
                path: a.addition.file_name.clone(),
                member: None,
                finding: None,
                evidence: None,
                file,
                identity: None,
                ctime_ns: None,
            }];
            item.addition = Some(PlanAddition {
                id: a.addition.id,
                additions_set: a.set_id,
                identity: identity.into(),
                sha256: sha256.to_owned(),
                parent: a.addition.parent.clone(),
                loose: a.addition.loose,
            });
            items.push(item);
            continue;
        }
        match sources.choose(game, &item.roms) {
            Err(missing) => {
                item.kind = ItemKind::NoSource;
                let claimed = missing.iter().any(|rom| sources.only_claimed(game, rom));
                // A ROM a Dependency lists, a device's, or a BIOS's the Game shares by `merge=`, is the Dependency's:
                // a Game that lacks no other lacks those Dependencies (ADR 0025).
                let dependencies: Vec<&str> = match dat.game_index(game) {
                    Some(g) if arcade => dat
                        .dependencies(g)
                        .into_iter()
                        .map(|d| dat.games[d].as_str())
                        .collect(),
                    _ => Vec::new(),
                };
                let mut needs: BTreeMap<String, Vec<&str>> = BTreeMap::new();
                for rom in &missing {
                    let keys = sources.keys_of(game, rom);
                    let owner = keys
                        .iter()
                        .find(|(g, _)| dependencies.contains(g))
                        .unwrap_or(&keys[0]);
                    needs.entry(owner.0.to_owned()).or_default().push(rom);
                }
                if !claimed && !needs.contains_key(game) {
                    item.missing_dependencies = needs.keys().cloned().collect();
                }
                item.reason = Some(if !item.missing_dependencies.is_empty() {
                    let each: Vec<String> = needs
                        .iter()
                        .map(|(dep, roms)| format!("{dep} ({})", roms.join(", ")))
                        .collect();
                    format!(
                        "it needs {}, which the latest audit found no source for, so it can't run",
                        each.join(" and ")
                    )
                } else if claimed {
                    format!(
                        "the latest audit found no payload-verified source for {}: a quick inventory has only \
                         claim evidence for it, so audit the source set incrementally or in full first",
                        missing.join(", ")
                    )
                } else {
                    format!(
                        "the latest audit found no source for {}",
                        missing.join(", ")
                    )
                });
                // A clone the Source Set holds is named, never built in its place: the Selection stays as it is.
                if item.missing_dependencies.is_empty() {
                    item.available = clones_of
                        .get(group)
                        .into_iter()
                        .flatten()
                        .copied()
                        .find(|&clone| {
                            *sourced
                                .entry(clone)
                                .or_insert_with(|| sourced_whole(&mut sources, dat, arcade, clone))
                        })
                        .map(str::to_owned);
                }
                unkeep(&mut item);
            }
            Ok(chosen) => {
                let first = &chosen[0];
                let copy = !item.loose
                    && !item.chd
                    && first.copyable
                    && chosen
                        .iter()
                        .all(|c| c.copyable && c.entry.path == first.entry.path);
                // A Disk is the CHD its Source Set keeps, copied as it is.
                item.kind = if copy || item.disk {
                    ItemKind::Copy
                } else {
                    ItemKind::Repack
                };
                // Only a loose file or a CHD, or a file read in part from where a Game is placed, is written from the
                // sources the plan found, by descriptor.
                let by_fd = item.loose
                    || item.chd
                    || chosen
                        .iter()
                        .any(|c| stage_select_api::storage::split_placed(&c.entry.path).is_some());
                item.sources = chosen
                    .iter()
                    .zip(&item.roms)
                    .map(|(c, rom)| PlanSource {
                        rom: rom.name.clone(),
                        path: c.entry.path.to_string(),
                        member: c.entry.member.as_deref().map(str::to_owned),
                        finding: Some(c.entry.finding),
                        evidence: c.entry.evidence,
                        file: c.file.clone(),
                        identity: Some(c.identity),
                        ctime_ns: by_fd.then_some(c.ctime_ns),
                    })
                    .collect();
            }
        }
        items.push(item);
    }
    debug_assert_eq!(
        items.len() + nothing.games.len(),
        wanted_len,
        "one item for each file wanted with something to build"
    );
    let mut additions = items.split_off(officials - nothing.games.len());
    let unbuilt_of = |title: &str| -> Vec<String> {
        files_of(title)
            .into_iter()
            .map(|(target, ..)| target)
            .filter(|target| unbuilt.contains(target))
            .collect()
    };
    // A selected Game with nothing to build at a file of it, whose files from an earlier Build are still there in a
    // format or layout the plan no longer lays it out in, holds its release back: those files stay, so nothing else of
    // the release is written, moved, placed or kept aside, and its `.m3u` and SBI files stay as they are. A disc's SBI
    // file is generated beside it, never one of its files. A release only goes on as it was while the check finds
    // every file built for it there: one with a file gone is built from what is left, as any other is.
    for (_, title) in &selected {
        let Some(at) = unbuilt_of(title).into_iter().next() else {
            continue;
        };
        let release = release_of(title);
        let targets: Vec<String> = files_of(title).into_iter().map(|(t, ..)| t).collect();
        let earlier = inputs.built.iter().find(|(target, b)| {
            b.game == *title
                && !b.roms.is_empty()
                && !targets.contains(target)
                && found(scan, target)
        });
        let Some((from, _)) = earlier else {
            continue;
        };
        let whole = inputs
            .built
            .iter()
            .filter(|(_, b)| release_of(&b.game) == release)
            .all(|(target, _)| found(scan, target));
        if whole {
            nothing.held.entry(release.clone()).or_insert_with(|| {
                let why = format!(
                    "{title} has nothing to build at {at}, and {from}, built for it before, is still there"
                );
                notes.push(format!(
                    "{release} is left as it is: {why}. Nothing of {release} is written, moved or set aside until an \
                     audit finds a ROM of {title}, or you move {from} out of the folder to build {release} without \
                     {title}"
                ));
                why
            });
        }
    }
    // A disc with nothing to build at a file of it is left out of its release's `.m3u` and has no SBI file, unless it
    // is left in place: a Build wrote each such file for it there, and the check found each as built. Those files stay.
    // The `.m3u` lists only discs in the folder, and none is written for a release with none or one held back.
    let left_in_place = |title: &str| {
        let unbuilt = unbuilt_of(title);
        !unbuilt.is_empty()
            && unbuilt
                .iter()
                .all(|f| inputs.built.get(f).is_some_and(|b| b.game == title) && as_built(scan, f))
    };
    for (_, title) in &selected {
        if left_in_place(title) {
            nothing.left.extend(unbuilt_of(title));
        }
    }
    let in_folder = |title: &str| {
        !nothing.held.contains_key(&release_of(title))
            && (unbuilt_of(title).is_empty() || left_in_place(title))
    };
    let parts_of = |items: &[PlanItem], games: &[&str]| -> Vec<(ItemKind, String)> {
        items
            .iter()
            .filter(|i| games.contains(&i.game.as_str()))
            .map(|i| (i.kind, i.group.clone()))
            .chain(
                selected
                    .iter()
                    .filter(|(_, t)| games.contains(t) && left_in_place(t))
                    .map(|(g, _)| (ItemKind::Unchanged, (*g).to_owned())),
            )
            .collect()
    };
    let mut generated = Vec::new();
    for (release, discs) in &playlists {
        let discs: Vec<(u32, &str)> = discs
            .iter()
            .copied()
            .filter(|(_, title)| in_folder(title))
            .collect();
        if discs.is_empty() {
            continue;
        }
        let file = m3u(&laid, &discs);
        let games: Vec<&str> = discs.iter().map(|(_, t)| *t).collect();
        let group = selected
            .iter()
            .find(|(_, t)| *t == games[0])
            .map_or(release.as_str(), |(g, _)| *g);
        let parts = parts_of(&items, &games);
        generated.push((
            games,
            generate(
                &GeneratedAt {
                    inputs,
                    files,
                    within: &within,
                    scan,
                    lowered: &lowered,
                    folders: &folders,
                    unresolved,
                },
                group,
                release,
                playlist_name(release),
                file,
                &parts,
            ),
        ));
    }
    for (group, game, target, file) in sbis.into_iter().filter(|s| in_folder(s.1)) {
        let parts = parts_of(&items, &[game]);
        generated.push((
            vec![game],
            generate(
                &GeneratedAt {
                    inputs,
                    files,
                    within: &within,
                    scan,
                    lowered: &lowered,
                    folders: &folders,
                    unresolved,
                },
                group,
                game,
                target,
                file,
                &parts,
            ),
        ));
    }
    // Each generated file follows the last file of its games, so that it is written with them.
    for (games, item) in generated {
        let at = items
            .iter()
            .rposition(|i| games.contains(&i.game.as_str()))
            .map_or(items.len(), |i| i + 1);
        let at = items[at..]
            .iter()
            .position(|i| i.generated.is_none())
            .map_or(items.len(), |n| at + n);
        items.insert(at, item);
    }
    whole_releases(&mut items, &nothing.held);
    conversions(inputs, files, scan, &mut items);
    set_aside_found(&standing.set_aside, (files, scan), &mut items, notes);
    if placed_conversions(inputs, &mut items, notes) {
        whole_releases(&mut items, &nothing.held);
    }
    conversions(inputs, files, scan, &mut additions);
    place::place(
        roots,
        inputs,
        folder,
        &mut sources,
        &mut items,
        &nothing.held,
        notes,
    );
    items.extend(additions);
    items
}

/// What becomes of `item`, a file of `game` at `target`, when a Placed Game's file is there or `game` is placed in this
/// folder: `Ok` when it is one of the game's placed files, at its target and as the plan stores it, and the check made
/// with the plan found it as it was placed, so in place already; else what the item is and why. It is never written
/// over or kept aside: a placed file the check found missing or changed is reported, and left as it is. None when
/// neither is so. A Disk of an Arcade DAT's Game is always the folder's own copy, never placed: only another placed
/// file at its name stands in its way.
fn placed_here(
    inputs: &Inputs,
    scan: Option<&Scan>,
    game: &str,
    target: &str,
    built: Option<&Built>,
    item: &PlanItem,
) -> Option<std::result::Result<(), (ItemKind, String)>> {
    let of_game: Vec<&str> = match item.disk {
        true => Vec::new(),
        false => inputs
            .placed
            .iter()
            .filter(|p| p.game == game)
            .map(|p| p.path.as_str())
            .collect(),
    };
    let set = &inputs.folder.source_set;
    if of_game.is_empty() {
        let other = inputs
            .placed
            .iter()
            .find(|p| name_key(&p.path) == name_key(target))?;
        return Some(Err((
            ItemKind::Blocked,
            format!(
                "{} is the only copy of {}, placed here from source set {set}, so it stays and this file can't go \
                 there",
                other.path, other.game
            ),
        )));
    }
    let replacing =
        built.is_some_and(|b| b.game != item.game || b.roms != item.roms || !b.stored_as(item));
    // A file of it in another format or layout than it is placed in: the plan writes it from its placed files, so that
    // the Game converts where it is placed, or blocks it once it knows the Game can't ([`placed_conversions`]).
    if !of_game.contains(&target) && !replacing {
        return None;
    }
    if replacing {
        return Some(Err((ItemKind::Blocked, stays_placed(game, &of_game))));
    }
    let found = scan.and_then(|s| s.files.iter().find(|f| f.target == target));
    Some(match found.map(|f| (f.outcome, f.detail.as_deref())) {
        Some((FileOutcome::Missing, Some(home))) if crate::checks::is_found_home(home) => Err((
            ItemKind::Blocked,
            format!(
                "{target} is the only copy of {game}, placed here from source set {set}, and the check didn't find \
                 it here: {home}. Nothing is written in its place until then"
            ),
        )),
        Some((FileOutcome::Missing, _)) => Err((
            ItemKind::Blocked,
            format!(
                "{target} is the only copy of {game}, placed here from source set {set}, and the check found it \
                 missing; nothing is written in its place. Find it and put it back, or repair the source set"
            ),
        )),
        Some((FileOutcome::Conflict | FileOutcome::Unreadable, _)) => Err((
            ItemKind::Conflict,
            format!(
                "{target} is the only copy of {game}, placed here from source set {set}, and the check found it \
                 changed or unreadable; it is left as it is. Audit the source set to see what it holds"
            ),
        )),
        _ => Ok(()),
    })
}

/// Why `game`, placed in this folder as `of_game`, stays as it is placed.
fn stays_placed(game: &str, of_game: &[&str]) -> String {
    format!(
        "{game} is placed in this folder as {}, its source set's only copy, so it stays as it is placed",
        of_game.join(" and ")
    )
}

/// Each Game placed in this folder in another format or layout than the plan lays it out in converts where it is
/// placed (ADR 0032), its Placement following its new files: every one of its placed files the plan doesn't keep as
/// it is is the original of a Conversion of it. A Game whose files can't all be written so, or whose ROMs differ from
/// its placed files', stays as it is placed, and each file the plan would write for it says why. Returns whether any
/// did. `notes` says how many convert.
fn placed_conversions(inputs: &Inputs, items: &mut [PlanItem], notes: &mut Vec<String>) -> bool {
    let mut games: Vec<&str> = Vec::new();
    for p in &inputs.placed {
        if !games.contains(&p.game.as_str()) {
            games.push(&p.game);
        }
    }
    // A Game the plan returns to its Source Set's folder, as Single Copy is off or another folder holds its Games,
    // goes home from its placed files, and the files the plan writes here are copies of it, converting nothing.
    if !inputs.storage.single_copy || inputs.holding != Some(inputs.folder.id) {
        for item in items
            .iter_mut()
            .filter(|i| i.addition_of().is_none() && games.contains(&i.game.as_str()))
        {
            item.converts.clear();
        }
        return false;
    }
    let mut stayed = false;
    let (mut converting, mut renaming) = (0, 0);
    for game in games {
        let of_game: Vec<&str> = inputs
            .placed
            .iter()
            .filter(|p| p.game == game)
            .map(|p| p.path.as_str())
            .collect();
        let id = GameId {
            name: game,
            addition: None,
        };
        let files = files_of_game(items, id);
        let converted: HashSet<&str> = files
            .iter()
            .flat_map(|i| i.converts.iter().map(|k| k.name.as_str()))
            .collect();
        // A CHD is placed only as a Build places a Game from its Source Set, which records what its header held as it
        // was checked: one written where the Game is placed isn't.
        let chd = files.iter().any(|i| i.chd && i.kind.writes());
        let converts = !converted.is_empty()
            && !chd
            && of_game.iter().all(|p| {
                converted.contains(p)
                    || files
                        .iter()
                        .any(|i| i.target == *p && i.kind == ItemKind::Unchanged)
            });
        if converts {
            let writes = files.iter().any(|i| i.kind.writes());
            // Only a disc system's Game is laid out anew, and its release goes in place as a unit a Build renames.
            let renamed = stage_select_api::storage::is_disc_system(&inputs.folder.system)
                && renames(inputs.folder.id, items, id).is_some();
            match renamed {
                true => renaming += usize::from(writes),
                false => converting += usize::from(writes),
            }
            continue;
        }
        for item in items.iter_mut().filter(|i| {
            GameId::of(i) == id
                && i.generated.is_none()
                && !i.disk
                && i.kind != ItemKind::Unchanged
                && builds(i.kind)
        }) {
            item.kind = ItemKind::Blocked;
            item.reason = Some(match chd {
                true => format!(
                    "{}; a placed game isn't converted to CHD where it is placed",
                    stays_placed(game, &of_game)
                ),
                false => stays_placed(game, &of_game),
            });
            item.keep = None;
            item.converts.clear();
            stayed = true;
        }
    }
    let agree = |n: usize| match n {
        1 => ("is", "it is", "its"),
        _ => ("are", "they are", "their"),
    };
    if renaming > 0 {
        let (verb, pronoun, their) = agree(renaming);
        notes.push(format!(
            "{} placed here from source set {} {verb} renamed where {pronoun} placed, into the layout the storage \
             policy now gives this folder. Your source set keeps each one here under its new names: {their} files \
             are renamed, not copied",
            crate::placements::games(renaming as i64),
            inputs.folder.source_set,
        ));
    }
    if converting > 0 {
        let (verb, pronoun, _) = agree(converting);
        notes.push(format!(
            "{} placed here from source set {} {verb} converted where {pronoun} placed, into the format the storage \
             policy now gives this folder. Your source set keeps each one here, in its new files, and its old files \
             are set aside{} once all its new files are verified",
            crate::placements::games(converting as i64),
            inputs.folder.source_set,
            match inputs.storage.delete_originals {
                true => ", then deleted,",
                false => "",
            },
        ));
    }
    stayed
}

/// Whether an item of `kind` is in place once its unit commits.
fn builds(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Copy | ItemKind::Repack | ItemKind::Unchanged | ItemKind::Adopt | ItemKind::Place
    )
}

/// The files of selected Games a plan has nothing to build at (ADR 0025), and what becomes of them.
#[derive(Default)]
struct NothingToBuild {
    /// Each selected Game with nothing to build at a file of it, once for each such file.
    games: Vec<String>,
    /// The files a Build wrote for a disc there, with nothing to build at them now, that stay with it in its release.
    left: HashSet<String>,
    /// Each release held back, left as it is whole, with why.
    held: BTreeMap<String, String>,
}

/// Whether `scan` found a file at `target`, as built or not.
fn found(scan: Option<&Scan>, target: &str) -> bool {
    scan.is_some_and(|s| {
        s.files
            .iter()
            .any(|f| f.target == target && f.outcome != FileOutcome::Missing)
    })
}

/// Whether `scan` found the file built at `target` as the build wrote it, or holding the same ROMs.
fn as_built(scan: Option<&Scan>, target: &str) -> bool {
    scan.is_some_and(|s| {
        s.files.iter().any(|f| {
            f.target == target
                && matches!(
                    f.outcome,
                    FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked
                )
        })
    })
}

/// A release goes in place whole or not at all: every disc, every track, its `.m3u` and its SBI files. Once one of
/// them can't be built, or is left as it is, or the release is `held` back, nothing else of the release is written,
/// and each says why.
fn whole_releases(items: &mut [PlanItem], held: &BTreeMap<String, String>) {
    let mut stopped: HashMap<String, String> = held
        .iter()
        .map(|(release, why)| {
            (
                release.clone(),
                format!("{release} is left as it is: {why}"),
            )
        })
        .collect();
    for item in items.iter().filter(|i| !builds(i.kind)) {
        stopped
            .entry(release_of(&item.game))
            .or_insert_with(|| match &item.reason {
                Some(why) => format!("{} can't be built: {why}", item.target),
                None => format!("{} can't be built", item.target),
            });
    }
    for item in items
        .iter_mut()
        .filter(|i| i.kind != ItemKind::Unchanged && builds(i.kind))
    {
        if let Some(why) = stopped.get(&release_of(&item.game)) {
            item.kind = ItemKind::Blocked;
            item.reason = Some(format!(
                "{} goes in place only with every file of its game, and {why}",
                item.target
            ));
            item.keep = None;
            item.converts.clear();
        }
    }
}

/// Why `game`, a name from the DAT, can't name what a play library lays out for it: it must be one name, not one
/// Stage Select keeps its own work under, as every file and folder the layout makes from it is.
fn invalid_game(game: &str) -> Option<String> {
    invalid_name(game)
        .or_else(|| {
            stage_select_api::storage::is_reserved_name(game)
                .then(|| format!("{game} is a name Stage Select keeps its own work under"))
        })
        .map(|why| format!("the game's name: {why}"))
}

/// Why `target`, a path in the folder, cannot be written: why one of its names cannot, or why it is in a folder no
/// disc layout makes. A disc layout makes only `<game>.cue/` and `<release>.m3u/`, one level deep.
fn invalid_path(target: &str, disk: bool) -> Option<String> {
    let reserved = |name: &str| {
        stage_select_api::storage::is_reserved_name(name)
            .then(|| format!("{name} is a name Stage Select keeps its own work under"))
    };
    if let Some(why) = target
        .split('/')
        .find_map(|name| invalid_name(name).or_else(|| reserved(name)))
    {
        return Some(why);
    }
    match target.split('/').collect::<Vec<_>>().as_slice() {
        [_] => None,
        [dir, _] if disk || crate::checks::is_layout_dir(dir) => None,
        _ => Some(format!("{target} is in a folder no disc layout makes")),
    }
}

/// Why `target` clashes with another file or folder the plan lays out, as a share that ignores case and Unicode
/// normalization sees them: two files at one name, or a file where a disc layout folder would be.
fn clash(
    lowered: &HashMap<String, usize>,
    folders: &HashMap<String, String>,
    target: &str,
) -> Option<String> {
    let key = name_key(target);
    if lowered.get(&key).is_some_and(|n| *n > 1) {
        return Some(format!(
            "another selected game's file differs from {target} only in case or Unicode form, which Windows and SMB \
             cannot tell apart"
        ));
    }
    if let Some(dir) = folders.get(&key) {
        return Some(format!(
            "the folder {dir} holds another selected game's files where this file would be"
        ));
    }
    let (dir, _) = target.rsplit_once('/')?;
    lowered
        .contains_key(&name_key(dir))
        .then(|| format!("another selected game's file is where the folder {dir} would be"))
}

/// Why something in the folder is in the way of `target`, a file of `game`: a file where its disc layout folder
/// would be, or a disc layout folder holding files where it would be. A file of `game`'s own release, still as a
/// Build wrote it, is not: the release's other layout moved it, and it is kept aside as its unit goes in place.
fn in_the_way(
    inputs: &Inputs,
    files: Option<&Files>,
    within: &Within,
    scan: Option<&Scan>,
    target: &str,
    game: &str,
) -> Option<String> {
    let files = files?;
    let release = stage_select_api::storage::release_of(game);
    // A file the release's unit keeps aside before it puts its own files in place.
    let ours = |found: &Found| {
        found.regular
            && inputs
                .built
                .get(&found.name)
                .is_some_and(|b| stage_select_api::storage::release_of(&b.game) == release)
            && as_built(scan, &found.name)
    };
    if let Some((dir, _)) = target.split_once('/') {
        let found = files.get(&name_key(dir))?;
        if (found.directory && found.name == dir) || ours(found) {
            return None;
        }
        return Some(format!(
            "{} is in the folder where the folder {dir} would be; move it out of the folder to build here",
            found.name
        ));
    }
    // A folder where the file goes is cleared only if a build made it: it is one the build can remove once empty.
    if let Some(found) = files.get(&name_key(target))
        && found.directory
        && inputs.dirs.get(&found.name) != Some(&found.identity)
    {
        return Some(format!(
            "the folder {} is one you made, not one a build made, so it stays and this file can't go there; move \
             it out of the play library to build here",
            found.name
        ));
    }
    let held = within.get(name_key(target).as_str())?;
    held.iter()
        .find(|found| !found.directory && !ours(found))
        .or_else(|| held.iter().find(|found| found.directory))
        .map(|found| {
            format!(
                "the folder {target} holds {}, which is not this game's file as a build wrote it, where this file \
                 would be; move it out of the folder to build here",
                found.name
            )
        })
}

/// Whether the build keeps `removal`, a file a Build wrote, aside before it puts `target` in place: it is at, or
/// in a folder at, a path `target` needs.
pub(crate) fn clears(removal: &str, target: &str) -> bool {
    let (removal, target) = (name_key(removal), name_key(target));
    removal.starts_with(&format!("{target}/"))
        || target
            .split_once('/')
            .is_some_and(|(dir, _)| removal == dir)
}

/// What a generated file is planned beside.
struct GeneratedAt<'a> {
    inputs: &'a Inputs,
    files: Option<&'a Files>,
    within: &'a Within<'a>,
    scan: Option<&'a Scan>,
    lowered: &'a HashMap<String, usize>,
    folders: &'a HashMap<String, String>,
    unresolved: &'a BTreeSet<&'a str>,
}

/// The item that writes `file`, generated for `game` at `target`, given its `parts`: the kind and group of each
/// item of the games it belongs with. It is written only when all of them can be.
fn generate(
    at: &GeneratedAt,
    group: &str,
    game: &str,
    target: String,
    file: GeneratedFile,
    parts: &[(ItemKind, String)],
) -> PlanItem {
    let existing = at.files.and_then(|f| f.get(&name_key(&target)));
    let mut item = PlanItem {
        group: group.to_owned(),
        game: game.to_owned(),
        target: target.clone(),
        kind: ItemKind::Blocked,
        loose: true,
        chd: false,
        roms: Vec::new(),
        sources: Vec::new(),
        reason: None,
        existing: existing.map(|found| found.file.clone()),
        adoptable: false,
        keepable: false,
        keep: None,
        converts: Vec::new(),
        addition: None,
        addition_id: None,
        generated: Some(file),
        place: None,
        changes_source_set: false,
        disk: false,
        missing_dependencies: Vec::new(),
        available: None,
    };
    let what = match item.generated.as_ref().map(|g| g.kind) {
        Some(GeneratedKind::Sbi) => "its disc",
        _ => "every disc it lists",
    };
    if parts.iter().any(|(kind, group)| {
        *kind == ItemKind::Unresolved || at.unresolved.contains(group.as_str())
    }) {
        item.kind = ItemKind::Unresolved;
        item.reason = Some(format!(
            "the group {group} is unresolved, and you build the resolved groups only; whatever is at {target} is \
             left untouched"
        ));
        return item;
    }
    let blocked = if let Some(reason) = invalid_game(game) {
        Some(reason)
    } else if let Some(reason) = invalid_path(&target, false) {
        Some(reason)
    } else if let Some(reason) = in_the_way(at.inputs, at.files, at.within, at.scan, &target, game)
    {
        Some(reason)
    } else if let Some(reason) = clash(at.lowered, at.folders, &target) {
        Some(reason)
    } else if parts.is_empty()
        || parts.iter().any(|(kind, _)| {
            !matches!(
                kind,
                ItemKind::Copy | ItemKind::Repack | ItemKind::Unchanged | ItemKind::Adopt
            )
        })
    {
        Some(format!(
            "it is written only with {what}, and not all of them can be built"
        ))
    } else {
        None
    };
    if let Some(reason) = blocked {
        item.reason = Some(reason);
        return item;
    }
    let sha256 = item.generated.as_ref().map(|g| g.sha256.clone());
    let keep_chosen = at.inputs.choices.keep_aside.contains(&target);
    if let Some(built) = at.inputs.built.get(&target) {
        let intact = at.scan.is_some_and(|s| {
            s.files.iter().any(|c| {
                c.target == target
                    && matches!(c.outcome, FileOutcome::Unchanged | FileOutcome::Refreshed)
            })
        });
        match existing {
            Some(found) if found.name == target && intact => {
                if built.sha256 == sha256 && built.game == item.game && built.stored_as(&item) {
                    item.kind = ItemKind::Unchanged;
                    return item;
                }
                item.keep = Some(keep_of(
                    KeepReason::Replacement,
                    found,
                    at.scan,
                    built.sha256.as_ref(),
                ));
            }
            Some(found) => {
                let changed = format!("{target} changed since it was built");
                if !conflict(&mut item, found, keep_chosen, at.scan, &changed) {
                    return item;
                }
            }
            None => {}
        }
    } else if let Some(found) = existing {
        // An `.m3u` you made is adopted only when it holds exactly what a build writes there.
        item.adoptable = found.name == target
            && item.generated.as_ref().is_some_and(|g| {
                at.scan
                    .and_then(|s| s.probes.get(&found.name))
                    .is_some_and(|(seen, probe)| {
                        Some(&seen.file) == item.existing.as_ref() && probe.sha256 == g.sha256
                    })
            });
        let chosen = at.inputs.choices.adopt.contains(&target);
        if item.adoptable && chosen {
            item.kind = ItemKind::Adopt;
            item.reason = Some(format!(
                "you adopt {}: it is exactly the file a build writes there, so it is recorded as built and nothing \
                 is written",
                found.name
            ));
            return item;
        }
        let why = if chosen {
            format!(
                "you chose to adopt {}, but it is not exactly the file a build writes there",
                found.name
            )
        } else if item.adoptable {
            format!(
                "{} is in the folder and was not built by Stage Select, but is exactly the file a build writes \
                 there; leave it, adopt it as built, or set it aside and rebuild",
                found.name
            )
        } else {
            format!(
                "{} is in the folder and was not built by Stage Select",
                found.name
            )
        };
        if !conflict(&mut item, found, keep_chosen && !chosen, at.scan, &why) {
            return item;
        }
    }
    item.kind = ItemKind::Repack;
    item
}

/// The files built for the Game of `items`, its files as the plan lays it out, in another format and under other
/// names, whose ROMs are exactly the ones `items` hold, however many files hold them on either side (ADR 0032): the
/// files the Game's new files convert. A disc system's Placed Game's files in the same format count too, in another
/// disc layout: its new files are only those files renamed ([`renames`]). None when no file was built for it so, or the ROMs differ: the
/// new files then replace them. A Disk of an Arcade DAT's Game is copied as it is, never converted, so it counts on
/// neither side.
fn originals_of<'a>(
    inputs: &'a Inputs,
    items: &[&PlanItem],
) -> Option<Vec<(&'a String, &'a Built)>> {
    let first = items.first()?;
    let targets: HashSet<&str> = items.iter().map(|i| i.target.as_str()).collect();
    // A disc system's Placed Game in the format the plan stores it in, at other names: in another disc layout.
    let laid_out_anew = |target: &str| {
        stage_select_api::storage::is_disc_system(&inputs.folder.system)
            && inputs.placed.iter().any(|p| p.path == target)
    };
    let originals: Vec<(&String, &Built)> = inputs
        .built
        .iter()
        .filter(|(target, b)| {
            GameId::of_built(b) == GameId::of(first)
                && !b.roms.is_empty()
                && !b.disk
                && !targets.contains(target.as_str())
                && (!b.stored_as(first) || laid_out_anew(target.as_str()))
        })
        .collect();
    let held: Vec<ExpectedRom> = originals
        .iter()
        .flat_map(|(_, b)| b.roms.iter().cloned())
        .collect();
    let wanted: Vec<ExpectedRom> = items.iter().flat_map(|i| i.roms.iter().cloned()).collect();
    (!originals.is_empty() && same_roms(&held, &wanted)).then_some(originals)
}

/// Settles which Addition each file built before builds recorded it was built from: the one active Addition of the
/// folder's system named as its Game, with the very ROM it holds. When `dat` lists a Game of that name too, either
/// could have built it, so it stays a file of no Addition.
fn identify_additions(
    built: &mut BTreeMap<String, Built>,
    known: &[crate::additions::AdditionRow],
    dat: &Dat,
) {
    let listed: HashSet<&str> = dat.games.iter().map(String::as_str).collect();
    for b in built.values_mut() {
        if b.addition.is_some() || b.roms.len() != 1 || listed.contains(b.game.as_str()) {
            continue;
        }
        let mut named = known
            .iter()
            .filter(|a| a.addition.name == b.game && a.addition.rom.as_ref() == b.roms.first());
        if let (Some(a), None) = (named.next(), named.next()) {
            b.addition = Some(a.addition.id);
        }
    }
}

/// Which Game a file is of: a DAT's Game by its name, or an Addition by its id, so that an Addition named as a Game
/// is never one of that Game's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameId<'a> {
    name: &'a str,
    addition: Option<i64>,
}

impl<'a> GameId<'a> {
    pub(crate) fn of(item: &'a PlanItem) -> Self {
        GameId {
            name: &item.game,
            addition: item.addition_of(),
        }
    }

    fn of_built(built: &'a Built) -> Self {
        GameId {
            name: &built.game,
            addition: built.addition,
        }
    }
}

/// The files of the Game `game` in `items` that a Conversion of it converts: every one but those generated beside
/// them and its Disks, which are copied as they are.
pub(crate) fn files_of_game<'a>(items: &'a [PlanItem], game: GameId) -> Vec<&'a PlanItem> {
    items
        .iter()
        .filter(|i| GameId::of(i) == game && i.generated.is_none() && !i.disk)
        .collect()
}

/// The original that `item`, a loose file of a Game placed in Library Folder `folder`, is that file renamed: its one
/// source, a whole loose file placed in this folder under another name, one of `converts`, the originals of the Game's
/// Conversion. None for any other file.
pub(crate) fn renamed_from<'k>(
    folder: i64,
    item: &PlanItem,
    converts: &[&'k KeepAside],
) -> Option<&'k KeepAside> {
    if !matches!(item.kind, ItemKind::Copy | ItemKind::Repack)
        || !item.loose
        || item.chd
        || item.disk
        || item.generated.is_some()
    {
        return None;
    }
    let [source] = item.sources.as_slice() else {
        return None;
    };
    if source.member.is_some() {
        return None;
    }
    let (from, rel) = stage_select_api::storage::split_placed(&source.path)?;
    if from != folder || rel == item.target {
        return None;
    }
    converts.iter().copied().find(|k| k.name == rel)
}

/// The renames that carry out the Conversion of `game`, placed in Library Folder `folder` and only laid out anew
/// (ADR 0032: a file that a rename alone corrects is renamed, not rewritten): each file of it the plan writes, with
/// the original it renames. None unless every file of it the plan writes renames one of its originals, and every
/// original is renamed once; the Game's files are then written, and its originals disposed of, as any other
/// Conversion's.
pub(crate) fn renames<'a>(
    folder: i64,
    items: &'a [PlanItem],
    game: GameId,
) -> Option<Vec<(&'a PlanItem, &'a KeepAside)>> {
    let of_game = files_of_game(items, game);
    let converts: Vec<&KeepAside> = of_game.iter().flat_map(|i| &i.converts).collect();
    let written: Vec<&PlanItem> = of_game
        .iter()
        .copied()
        .filter(|i| i.kind.writes())
        .collect();
    if converts.is_empty() || written.len() != converts.len() {
        return None;
    }
    let pairs: Vec<(&PlanItem, &KeepAside)> = written
        .iter()
        .map(|i| renamed_from(folder, i, &converts).map(|k| (*i, k)))
        .collect::<Option<_>>()?;
    let mut names: Vec<&str> = pairs.iter().map(|(_, k)| k.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    (names.len() == converts.len()).then_some(pairs)
}

/// The files of a Game, `of_game`, as a note names them: the one file, or how many there are, with the verb that
/// agrees, `one` or `many`.
pub(crate) fn named_files(
    of_game: &[&PlanItem],
    (one, many): (&'static str, &'static str),
) -> (String, &'static str) {
    match of_game {
        [only] => (only.target.clone(), one),
        _ => (
            format!(
                "the {} files of {}",
                of_game.len(),
                of_game.first().map_or("", |i| i.game.as_str())
            ),
            many,
        ),
    }
}

/// Makes each Game of `items` that changes format with exactly the same ROMs a Conversion (ADR 0032): the files built
/// for it in the other format go on the first of its files the plan writes, to be read before any is written and
/// kept aside once all are in place. Only while every file of the Game is written or in place already, and the check
/// found each original as it was built, so that it can be kept aside.
fn conversions(
    inputs: &Inputs,
    files: Option<&Files>,
    scan: Option<&Scan>,
    items: &mut [PlanItem],
) {
    let mut games: Vec<GameId> = Vec::new();
    for item in items.iter().filter(|i| i.generated.is_none()) {
        if !games.contains(&GameId::of(item)) {
            games.push(GameId::of(item));
        }
    }
    let mut converting: Vec<(usize, Vec<KeepAside>)> = Vec::new();
    for game in games {
        let of_game = files_of_game(items, game);
        let converts = |i: &&PlanItem| matches!(i.kind, ItemKind::Copy | ItemKind::Repack);
        if !of_game.iter().any(converts)
            || !of_game
                .iter()
                .all(|i| converts(i) || i.kind == ItemKind::Unchanged)
        {
            continue;
        }
        let Some(originals) = originals_of(inputs, &of_game) else {
            continue;
        };
        let kept: Option<Vec<KeepAside>> = originals
            .iter()
            .map(|(target, built)| {
                let found = files?
                    .get(&name_key(target))
                    .filter(|f| f.regular && f.name == **target)?;
                as_built(scan, target)
                    .then(|| keep_of(KeepReason::Replacement, found, scan, built.sha256.as_ref()))
            })
            .collect();
        let Some(kept) = kept else {
            continue;
        };
        let first = items
            .iter()
            .position(|i| GameId::of(i) == game && i.generated.is_none() && !i.disk && converts(&i))
            .expect("one is written");
        converting.push((first, kept));
    }
    for (at, kept) in converting {
        items[at].converts = kept;
    }
}

/// Each of `set_aside`, a DVD over the limit whose CHD no build made you chose to set aside, with that CHD's name: the
/// CHD goes on the first file of its game the plan writes, its TorrentZip, as a Conversion's original does, to be read
/// before that is written and set aside once it is in place; never deleted, as you chose to set it aside (#565). A game
/// the plan writes no file of, as you chose to adopt its TorrentZip, sets nothing aside: a note says so.
fn set_aside_found(
    set_aside: &[(String, String)],
    (files, scan): (Option<&Files>, Option<&Scan>),
    items: &mut [PlanItem],
    notes: &mut Vec<String>,
) {
    for (game, target) in set_aside {
        let Some(found) = files
            .and_then(|f| f.get(&name_key(target)))
            .filter(|f| f.regular && f.name == *target)
        else {
            continue;
        };
        if let Some(item) = items.iter_mut().find(|i| {
            i.game == *game
                && i.generated.is_none()
                && !i.disk
                && matches!(i.kind, ItemKind::Copy | ItemKind::Repack)
        }) {
            item.converts
                .push(keep_of(KeepReason::Conflict, found, scan, None));
        } else {
            notes.push(format!(
                "{target} stays where it is, though you chose to set it aside: this plan writes no file of {game} to \
                 set it aside after. A check then shows it, for a cleanup to set aside"
            ));
        }
    }
}

/// How the storage policy stores each game of `dat`, as [`lay_out`] decides, but each of `refused`, a disc whose cue
/// sheet the maker refuses, kept TorrentZip.
pub(crate) fn laid_out(
    storage: Storage,
    dat: &Dat,
    refused: &HashMap<String, String>,
) -> BTreeMap<String, Laid> {
    let mut laid = policy_laid_out(storage, dat);
    crate::cue_verdicts::keep_refused(&mut laid, refused);
    laid
}

/// The CHD target the storage policy gives `game` in `policy`, if it stores it as CHD.
fn chd_target<'a>(policy: &'a BTreeMap<String, Laid>, game: &str) -> Option<&'a String> {
    policy
        .get(game)
        .filter(|l| l.format == StorageFormat::Chd)
        .and_then(|l| l.files.first())
}

/// Takes from `refused`, the games the maker refuses, those whose CHD is in place in a Library Folder as `built`
/// records it, and gives them back with why. A CHD is in place when `built` records it at the target the storage
/// policy gives its game, as a CHD with the header SHA-1 its extraction matched, built for that game from the DAT's
/// ROMs. Each stays a CHD (#520): a refusal stops a CHD being made, never converts one there is. A release stays CHD
/// only while every disc of it the maker refuses is in place, as its discs are stored alike: once one has no CHD, the
/// release goes TorrentZip, as it would with none. Its file must also be as built by `as_built`, given its target and
/// record: a plan sees that from its own check ([`still_refused`]), so asks nothing more here.
///
/// A DVD refused as its image is larger than a CHD is made of (#565) is in place too while a file no build recorded
/// sits at its CHD target, `found` says, and no other file of it is recorded in the folder ([`found_in_place`]): a
/// CHD you made yourself, which a cleanup adopts once its extraction gives back the DAT's image, as any DVD's. A
/// cue sheet the maker refuses has no CHD a build makes, so a CHD found for it never counts.
pub(crate) fn take_in_place(
    refused: &mut HashMap<String, String>,
    built: &BTreeMap<String, Built>,
    storage: Storage,
    dat: &Dat,
    as_built: &dyn Fn(&str, &Built) -> bool,
    found: &dyn Fn(&str) -> bool,
) -> HashMap<String, String> {
    if refused.is_empty() {
        return HashMap::new();
    }
    let policy = policy_laid_out(storage, dat);
    let recorded = |game: &str| {
        let Some(target) = chd_target(&policy, game) else {
            return false;
        };
        match built.get_key_value(target) {
            Some((target, b)) => {
                b.chd
                    && b.chd_sha1.is_some()
                    && b.game == game
                    && same_roms(&b.roms, &roms_of(dat, game))
                    && as_built(target, b)
            }
            None => found_in_place(dat, built, game) && found(target),
        }
    };
    let in_place = in_place_whole(
        refused
            .iter()
            .map(|(game, why)| (game.clone(), why.clone(), recorded(game))),
    );
    refused.retain(|game, _| !in_place.contains_key(game));
    in_place
}

/// Whether a file no build recorded at the CHD target of `game` may stand as its CHD in place: only for a DVD, refused
/// as its image is larger than a CHD is made of, while no file of it is recorded in the folder, so that a CHD left
/// where it is once a build wrote its TorrentZip stays a file no build made, not the game's.
fn found_in_place(dat: &Dat, built: &BTreeMap<String, Built>, game: &str) -> bool {
    crate::cue_verdicts::cue_of(&roms_of(dat, game)).is_none()
        && !built.values().any(|b| b.game == game)
}

/// Each of `judged`, a refused game with why and whether its CHD is in place, that is in place, where every refused
/// game of its release is.
fn in_place_whole(judged: impl Iterator<Item = (String, String, bool)>) -> HashMap<String, String> {
    let mut lost = BTreeSet::new();
    let mut in_place = HashMap::new();
    for (game, why, good) in judged {
        match good {
            true => {
                in_place.insert(game, why);
            }
            false => {
                lost.insert(release_of(&game));
            }
        }
    }
    in_place.retain(|game, _| !lost.contains(&release_of(game)));
    in_place
}

/// The games of the folder's DAT the storage policy stores as CHD that stay TorrentZip, as its latest plan found
/// ([`folder_refused`]), with why: but for those whose CHD is in place ([`take_in_place`]), as a folder check and a
/// cleanup lay them out. In place is what a plan takes it to be: at its target in `dir`, the folder, and as built
/// ([`super::checks::chd_as_built`]); none is while the folder can't be opened.
pub(crate) fn refused_here(
    c: &Connection,
    folder: i64,
    storage: Storage,
    dat: &Dat,
    dir: Option<&FolderDir>,
) -> Result<HashMap<String, String>> {
    let mut refused = folder_refused(c, folder, storage, dat)?;
    let as_built = |target: &str, b: &Built| {
        dir.is_some_and(|dir| super::checks::chd_as_built(dir, target, b))
    };
    let found = |target: &str| {
        dir.is_some_and(|dir| {
            matches!(dir.stat(target), Ok(Some(st)) if FolderDir::kind(&st) == rustix::fs::FileType::RegularFile)
        })
    };
    take_in_place(
        &mut refused,
        &read_built(c, folder)?,
        storage,
        dat,
        &as_built,
        &found,
    );
    Ok(refused)
}

/// What a plan lays out of the games the maker refuses ([`still_refused`]).
#[derive(Default)]
struct Standing {
    /// Those that stay TorrentZip, with why.
    refused: HashMap<String, String>,
    /// A note for each whose CHD stays.
    notes: Vec<(String, String)>,
    /// Those whose CHD that stays no build made: a DVD over the limit, its CHD a file you laid out yourself.
    found: HashSet<String>,
    /// Each such game whose CHD you chose to set aside, with that CHD's name: it is set aside once its TorrentZip, which
    /// the plan builds in its place, is written.
    set_aside: Vec<(String, String)>,
}

/// The games a plan lays out TorrentZip as the maker refuses them: `inputs.refused`, and each game of
/// `inputs.in_place` whose CHD at its target isn't the file built, as the plan's check of `folder` finds it, with
/// every other such disc of its release. And a note for each game whose CHD stays, and which of those no build made.
fn still_refused(inputs: &Inputs, dat: Option<&Dat>, folder: Option<&Folder>) -> Standing {
    let mut refused = inputs.refused.clone();
    let Some(dat) = dat.filter(|_| !inputs.in_place.is_empty()) else {
        return Standing {
            refused,
            ..Standing::default()
        };
    };
    let policy = policy_laid_out(inputs.storage, dat);
    let files = folder.map(|f| &f.files);
    let scan = folder.and_then(|f| f.scan.as_ref());
    // A file no build recorded at the CHD target of a DVD over the limit, as you laid it out yourself.
    let found = |game: &str| {
        chd_target(&policy, game).is_some_and(|target| {
            !inputs.built.contains_key(target)
                && found_in_place(dat, &inputs.built, game)
                && files
                    .and_then(|f| f.get(&name_key(target)))
                    .is_some_and(|found| found.name == *target && found.regular)
        })
    };
    // You chose to set it aside: no CHD of it can be made, so it is built as TorrentZip in its place.
    let chosen = |game: &str| {
        chd_target(&policy, game).is_some_and(|target| inputs.choices.keep_aside.contains(target))
    };
    let as_built = |game: &str| {
        let Some((target, b)) =
            chd_target(&policy, game).and_then(|target| inputs.built.get_key_value(target))
        else {
            return found(game) && !chosen(game);
        };
        b.game == game
            && b.chd
            && files
                .and_then(|f| f.get(&name_key(target)))
                .is_some_and(|found| {
                    found.name == *target
                        && match scan.and_then(|s| s.files.iter().find(|f| f.target == *target)) {
                            Some(checked) => matches!(
                                checked.outcome,
                                FileOutcome::Unchanged
                                    | FileOutcome::Refreshed
                                    | FileOutcome::Repacked
                            ),
                            None => b.unchanged(&found.seen()),
                        }
                })
    };
    let standing = in_place_whole(
        (inputs.in_place.iter()).map(|(game, why)| (game.clone(), why.clone(), as_built(game))),
    );
    let mut notes = Vec::new();
    for (game, why) in &inputs.in_place {
        match standing.contains_key(game) {
            true if found(game) => notes.push((
                game.clone(),
                format!(
                    "{game} stays laid out as CHD, as a CHD no build made is at its name in this folder, and a build \
                     can't make one of it again: adopt that CHD in a cleanup to keep it, or set it aside and it is \
                     built as TorrentZip: {why}"
                ),
            )),
            true => notes.push((
                game.clone(),
                format!(
                    "{game} stays CHD, as its CHD in this folder matches the DAT, but a CHD of it couldn't be made \
                     again, so if that CHD changes or is lost, it is built again as TorrentZip: {why}"
                ),
            )),
            false => {
                refused.insert(game.clone(), why.clone());
            }
        }
    }
    notes.sort();
    let set_aside = (inputs.in_place.keys())
        .filter(|game| found(game) && chosen(game))
        .filter_map(|game| Some((game.clone(), chd_target(&policy, game)?.clone())))
        .collect();
    Standing {
        refused,
        notes,
        found: (standing.keys())
            .filter(|game| found(game))
            .cloned()
            .collect(),
        set_aside,
    }
}

/// How the storage policy stores each game of `dat`, as [`lay_out`] decides, whatever the maker says of its discs.
pub(crate) fn policy_laid_out(storage: Storage, dat: &Dat) -> BTreeMap<String, Laid> {
    let mut roms: Vec<Vec<(&str, u64)>> = vec![Vec::new(); dat.games.len()];
    for rom in &dat.roms {
        roms[rom.game].push((&rom.name, rom.size));
    }
    lay_out(storage, dat.games.iter().map(String::as_str).zip(roms))
}

/// The games of `dat` the storage policy `storage` stores as CHD that stay TorrentZip in Library Folder `folder`, as
/// its latest plan found the maker refuses them among the discs it selects, with why.
pub(crate) fn folder_refused(
    c: &Connection,
    folder: i64,
    storage: Storage,
    dat: &Dat,
) -> Result<HashMap<String, String>> {
    if dat.is_arcade() || storage.format != StorageFormat::Chd {
        return Ok(HashMap::new());
    }
    crate::cue_verdicts::of_folder(c, folder, &policy_laid_out(storage, dat))
}

/// What a plan knows of cue sheets as it judges them ([`Store::judge_cues`]): the verdicts and reads recorded, those
/// it finds, the discs placed as CHD, and each folder it opens.
struct Judged {
    verdicts: HashMap<String, Option<String>>,
    reads: HashMap<String, (String, String)>,
    new_verdicts: Vec<(String, Option<String>)>,
    new_reads: Vec<(String, String, String)>,
    placed_chds: Vec<crate::placements::PlacedChd>,
    dirs: HashMap<Option<i64>, std::result::Result<FolderDir, String>>,
}

impl Judged {
    /// The maker's verdict on the cue sheet whose bytes hash to `sha256`, of the disc whose ROMs are `roms`: as
    /// recorded, else judged from its bytes, which `bytes` gives, and recorded by what they hash to.
    fn verdict(
        &mut self,
        store: &Store,
        sha256: &str,
        bytes: &dyn Fn() -> std::result::Result<Vec<u8>, String>,
        roms: &[ExpectedRom],
    ) -> std::result::Result<Option<String>, String> {
        if let Some(verdict) = self.verdicts.get(&crate::cue_verdicts::key(sha256, roms)) {
            return Ok(verdict.clone());
        }
        let bytes = bytes()?;
        let key = crate::cue_verdicts::key(&stage_select_engine::sha256_hex(&bytes), roms);
        let cue = crate::cue_verdicts::cue_of(roms).expect("a disc with a cue sheet");
        let verdict = match store.cue_refusal_override(&cue.name) {
            Some(why) => Some(why),
            None => stage_select_engine::chd::cue_refusal(&bytes, roms).err(),
        };
        self.verdicts.insert(key.clone(), verdict.clone());
        self.new_verdicts.push((key, verdict.clone()));
        Ok(verdict)
    }
}

/// The ROMs the DAT lists for `game`, in DAT order.
pub(crate) fn roms_of(dat: &Dat, game: &str) -> Vec<ExpectedRom> {
    let Some(i) = dat.games.iter().position(|g| g == game) else {
        return Vec::new();
    };
    dat.roms
        .iter()
        .filter(|r| r.game == i)
        .map(|rom| dat.expected(rom))
        .collect()
}

/// Each Multi-disc Game's release among `titles`, as `laid` lays them out, listed by its `.m3u`: its discs in
/// disc order.
fn playlists<'a>(
    laid: &BTreeMap<String, Laid>,
    titles: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, Vec<(u32, &'a str)>> {
    let mut out: BTreeMap<String, Vec<(u32, &str)>> = BTreeMap::new();
    for title in titles {
        let Some(entry) = laid.get(title).and_then(|l| l.entry.as_ref()) else {
            continue;
        };
        let release = release_of(title);
        if entry.starts_with(&format!("{}/", multidisc_dir(&release)))
            && let Some(disc) = stage_select_api::discs::disc(title)
        {
            out.entry(release).or_default().push((disc.number, title));
        }
    }
    for discs in out.values_mut() {
        discs.sort();
    }
    out
}

/// The `.m3u` a build writes for a release of `discs`, in disc order: each one's entry file, as `laid` lays it out.
fn m3u(laid: &BTreeMap<String, Laid>, discs: &[(u32, &str)]) -> GeneratedFile {
    let entries: Vec<&str> = discs
        .iter()
        .filter_map(|(_, t)| laid[*t].entry.as_deref())
        .collect();
    let text = playlist(&entries);
    GeneratedFile {
        kind: GeneratedKind::M3u,
        sha256: sha256_hex(text.as_bytes()),
        size: text.len() as u64,
        text: Some(text),
        pack: None,
        member: None,
    }
}

/// What a generated file of `kind` is called, for what you read.
pub(crate) fn generated_what(kind: GeneratedKind) -> &'static str {
    match kind {
        GeneratedKind::M3u => ".m3u",
        GeneratedKind::Sbi => "SBI file",
    }
}

/// The SBI file a build places beside `title`'s disc from `pack`, the system's latest SBI pack when the storage policy
/// puts SBI files beside discs: its target, and the file.
fn sbi_of(
    laid: &BTreeMap<String, Laid>,
    title: &str,
    pack: Option<&crate::sbi_packs::SbiPack>,
) -> Option<(String, GeneratedFile)> {
    let entry = laid.get(title)?.entry.as_ref()?;
    let (pack, target) = (pack?, sbi_beside(entry)?);
    let stem = entry
        .rsplit('/')
        .next()
        .and_then(|leaf| leaf.rsplit_once('.'))
        .map(|(stem, _)| stem.to_lowercase())
        .unwrap_or_default();
    let member = pack.members.get(&stem)?;
    Some((
        target,
        GeneratedFile {
            kind: GeneratedKind::Sbi,
            sha256: member.sha256.clone(),
            size: member.size,
            text: None,
            pack: Some(pack.sha256.clone()),
            member: Some(member.name.clone()),
        },
    ))
}

/// A file a disc layout lays out for a selected game that its ROMs alone do not name a game by, and that a cleanup
/// may adopt where it is: a file of a disc in a layout folder, a CHD, a release's `.m3u`, or a disc's SBI file.
#[derive(Debug, Clone)]
pub(crate) enum LaidFile {
    /// One file of a disc laid out in a disc layout folder: the disc's game, and the one ROM it holds.
    Part { game: String, rom: ExpectedRom },
    /// A disc stored as a CHD: its game, and the ROMs its extraction gives back.
    Chd {
        game: String,
        roms: Vec<ExpectedRom>,
    },
    /// A file a build generates: a Multi-disc Game's `.m3u`, for its release, or a disc's SBI file, for its game.
    Generated { owner: String, file: GeneratedFile },
}

impl LaidFile {
    /// The game, or for an `.m3u` the release, it is recorded as built for.
    pub fn game(&self) -> &str {
        match self {
            LaidFile::Part { game, .. } | LaidFile::Chd { game, .. } => game,
            LaidFile::Generated { owner, .. } => owner,
        }
    }

    /// Whether the check's `probe` of the file shows it is the one laid out: a part holding its ROM, or a generated
    /// file holding exactly what a build writes. A CHD is shown so only by its extraction, once you adopt it.
    pub fn holds(&self, probe: &Probe) -> bool {
        match self {
            LaidFile::Part { rom, .. } => holds_as(probe, std::slice::from_ref(rom), true),
            LaidFile::Chd { .. } => false,
            LaidFile::Generated { file, .. } => probe.sha256 == file.sha256,
        }
    }
}

/// Each [`LaidFile`] the storage policy lays out for the selected games `titles` of `dat`, by its exact target.
pub(crate) fn laid_files<'a>(
    storage: Storage,
    dat: &Dat,
    refused: &HashMap<String, String>,
    sbi: Option<&crate::sbi_packs::SbiPack>,
    titles: impl IntoIterator<Item = &'a str>,
) -> HashMap<String, LaidFile> {
    // An Arcade DAT's Games are laid out by no disc layout, whatever the storage policy says.
    if dat.is_arcade() {
        return HashMap::new();
    }
    let laid = laid_out(storage, dat, refused);
    let titles: BTreeSet<&str> = titles.into_iter().collect();
    let mut out = HashMap::new();
    for title in &titles {
        let Some(l) = laid.get(*title) else {
            continue;
        };
        match l.format {
            StorageFormat::Chd => {
                out.insert(
                    l.files[0].clone(),
                    LaidFile::Chd {
                        game: (*title).to_owned(),
                        roms: roms_of(dat, title),
                    },
                );
            }
            StorageFormat::TorrentZip => {}
            _ if l.files.len() > 1 || l.files.iter().any(|f| f.contains('/')) => {
                for (file, rom) in l.files.iter().zip(roms_of(dat, title)) {
                    out.insert(
                        file.clone(),
                        LaidFile::Part {
                            game: (*title).to_owned(),
                            rom,
                        },
                    );
                }
            }
            _ => {}
        }
    }
    for title in &titles {
        if let Some((target, file)) = sbi_of(&laid, title, sbi) {
            let owner = (*title).to_owned();
            out.insert(target, LaidFile::Generated { owner, file });
        }
    }
    for (release, discs) in playlists(&laid, titles) {
        out.insert(
            playlist_name(&release),
            LaidFile::Generated {
                file: m3u(&laid, &discs),
                owner: release,
            },
        );
    }
    out
}

/// Why games the storage policy would store loose or as CHD stay TorrentZip, with how many each reason covers.
fn storage_notes(
    storage: Storage,
    dat: Option<&Dat>,
    refused: &HashMap<String, String>,
    items: &[PlanItem],
) -> Vec<String> {
    // An Arcade DAT's Games are self-contained ZIPs, whatever the storage policy says (ADR 0026).
    if dat.is_some_and(Dat::is_arcade) {
        return match storage.format {
            StorageFormat::TorrentZip => Vec::new(),
            _ => vec![
                "each arcade game is built as one ZIP, with its disks in a folder named for it, whatever format the \
                 storage policy gives your play libraries: that is what arcade emulators read"
                    .into(),
            ],
        };
    }
    let laid = dat
        .map(|d| laid_out(storage, d, refused))
        .unwrap_or_default();
    let mut kept: BTreeMap<&str, &str> = BTreeMap::new();
    for item in items.iter().filter(|i| !i.chd && i.addition_of().is_none()) {
        if let Some(why) = refused.get(&item.game) {
            kept.insert(&item.game, why);
        }
    }
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for item in items
        .iter()
        .filter(|i| !i.loose && !i.chd && !i.roms.is_empty())
    {
        let why = match item.addition_of() {
            Some(_) => {
                let names: Vec<&str> = item.roms.iter().map(|r| r.name.as_str()).collect();
                stage_select_api::storage::target_of(storage, &item.game, &names).2
            }
            None => laid.get(&item.game).and_then(|l| l.note),
        };
        if let Some(why) = why {
            *counts.entry(why).or_default() += 1;
        }
    }
    let stored = match storage.format {
        StorageFormat::Chd => "as CHD",
        _ => "loose",
    };
    counts
        .into_iter()
        .map(|(why, n)| match n {
            1 => format!("1 game is not stored {stored}: {why}"),
            n => format!("{n} games are not stored {stored}, each because {why}"),
        })
        .chain(
            kept.into_iter()
                .map(|(game, why)| crate::cue_verdicts::note(game, why)),
        )
        .collect()
}

/// Makes `item` a conflict with `found` at its target, `why`, unless you chose to `keep` it aside and it can be:
/// then the item is built with `found` kept aside first, and this returns true.
fn conflict(
    item: &mut PlanItem,
    found: &Found,
    keep: bool,
    scan: Option<&Scan>,
    why: &str,
) -> bool {
    item.kind = ItemKind::Conflict;
    item.keepable = found.regular;
    if keep && found.regular {
        item.keep = Some(keep_of(KeepReason::Conflict, found, scan, None));
        return true;
    }
    item.reason = Some(if keep {
        format!(
            "{why}; you chose to set it aside, but it is not a regular file, so it is never moved. It is left as it is"
        )
    } else {
        format!("{why}; it is never overwritten")
    });
    false
}

/// Undoes keeping aside the file at `item`'s target when there is nothing to build in its place: a replacement's
/// file stays as it is, and a conflict you chose to keep aside stays a conflict.
fn unkeep(item: &mut PlanItem) {
    let Some(keep) = item.keep.take() else {
        return;
    };
    let why = item.reason.take().unwrap_or_default();
    match keep.reason {
        KeepReason::Conflict => {
            item.kind = ItemKind::Conflict;
            item.reason = Some(format!(
                "you chose to set {} aside and rebuild, but there is nothing to build it from ({why}); it is left \
                 as it is",
                keep.name
            ));
        }
        _ => {
            item.reason = Some(format!(
                "{why}; the file built there from other ROMs is left as it is"
            ));
        }
    }
}

/// What changes from the folder's current Build, and why: releases that become or stop being winners.
fn changes(inputs: &Inputs, previous: &Previous) -> Vec<PlanChange> {
    diff_rows(&previous.rows, &inputs.rows)
        .into_iter()
        .filter(|c| c.before == Some(Outcome::Kept) || c.after == Some(Outcome::Kept))
        .map(|c| {
            let rule_of = |rows: &[ReleaseRow]| {
                rows.iter()
                    .find(|r| r.group == c.group && r.title == c.title)
                    .map(|r| r.rule.is_choice())
                    .unwrap_or(false)
            };
            let cause = if c.before.is_none() || c.after.is_none() {
                Cause::DatRevision
            } else if rule_of(&previous.rows) || rule_of(&inputs.rows) {
                Cause::Choices
            } else if previous.profile_version != inputs.profile_version {
                Cause::Settings
            } else if previous.revision != inputs.revision_id {
                Cause::DatRevision
            } else {
                Cause::Settings
            };
            PlanChange {
                group: c.group,
                title: c.title,
                before: c.before,
                after: c.after,
                cause,
            }
        })
        .collect()
}

const PLAN_QUERY: &str =
    "SELECT p.id, p.digest, p.created_at, p.content, p.previous_selection_id, p.changes,
            a.digest, a.actor, a.approved_at, (SELECT max(j.id) FROM jobs j WHERE j.plan_id = p.id), p.check_id,
            fd.plan_id, fd.finished_at, fd.removed, fd.left, fd.detail
     FROM plans p LEFT JOIN plan_approvals a ON a.plan_id = p.id
     LEFT JOIN folder_deletions fd ON fd.plan_id = p.id";

fn plan_from_row(r: &Row) -> rusqlite::Result<Plan> {
    let content: PlanContent = json(r, 3)?;
    let approval = match r.get::<_, Option<String>>(6)? {
        Some(digest) => Some(Approval {
            digest,
            actor: r.get(7)?,
            at: r.get(8)?,
        }),
        None => None,
    };
    Ok(Plan {
        id: r.get(0)?,
        digest: r.get(1)?,
        created_at: r.get(2)?,
        summary: content.summary(),
        content,
        previous_selection: r.get(4)?,
        changes: json(r, 5)?,
        approval,
        job: r.get(9)?,
        check: r.get(10)?,
        folder_deleted: crate::folder_deletion::outcome_from_row(r, 11)?,
    })
}

pub(super) fn plan_by_id(c: &Connection, id: i64) -> Result<Plan> {
    c.query_row(
        &format!("{PLAN_QUERY} WHERE p.id = ?1"),
        [id],
        plan_from_row,
    )
    .optional()?
    .ok_or_else(|| Error::NotFound(format!("no plan {id}")))
}

pub(super) fn insert_plan(tx: &Transaction, planned: &Planned, check: Option<i64>) -> Result<Plan> {
    let content = &planned.content;
    tx.execute(
        "INSERT INTO plans (folder_id, selection_id, audit_id, generation, content, digest, previous_selection_id,
                            changes, created_at, check_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            content.folder,
            content.selection,
            content.audit,
            content.generation as i64,
            to_json(content),
            digest(content),
            planned.previous,
            to_json(&planned.changes),
            now(),
            check
        ],
    )?;
    let id = tx.last_insert_rowid();
    crate::cue_verdicts::record_plan(tx, id, &planned.refused)?;
    plan_by_id(tx, id)
}

impl Store {
    /// Under Single Copy, where this folder holds the Source Set's Placed Games, reads again each file of its own
    /// folder a selected Game could be placed from whose stamp moved only in its change time since the latest Audit,
    /// as a change of permissions or owner moves it ([`Store::confirm_unchanged`]). A rename places a file unread, on
    /// the strength of that Audit's read: one that holds what it read is placed as read, and one that holds other
    /// bytes is recorded as changed and is not used as a source by this plan. One that can't be read again is copied,
    /// not placed ([`Inputs::reread`]). Returns the paths of those that changed, for the plan's notes.
    fn reread_placed_sources(
        &self,
        roots: &crate::roots::Roots,
        inputs: &mut Inputs,
        dat: Option<&Dat>,
        meter: &PlanMeter,
    ) -> Result<Vec<String>> {
        // Without the DAT nothing is built.
        let (Some((audit, ..)), Some(dat)) = (&inputs.audit, dat) else {
            return Ok(Vec::new());
        };
        let audit = *audit;
        if !inputs.storage.single_copy || inputs.holding != Some(inputs.folder.id) {
            return Ok(Vec::new());
        }
        let Ok(dir) = resolve(roots, &inputs.set_root, &inputs.set_path) else {
            return Ok(Vec::new());
        };
        let titles: HashSet<&str> = (inputs.selection.groups.iter())
            .flat_map(|g| g.kept.iter().map(|w| w.title.as_str()))
            .collect();
        // Those holding a ROM of a selected Game, looked up in the DAT, and each named for one.
        let holding = (inputs.candidates)
            .paths_holding(dat, |rom| titles.contains(dat.games[rom.game].as_str()));
        let named = (inputs.candidates.paths())
            .filter(|path| (path.strip_suffix(".zip")).is_some_and(|game| titles.contains(game)));
        let paths: BTreeSet<&str> = (holding.into_iter().chain(named))
            .filter(|path| stage_select_api::storage::split_placed(path).is_none())
            .collect();
        let stamps: HashMap<&str, FileStamp> = self.read(|c| {
            (paths.iter())
                .filter_map(|&path| {
                    let stamp = crate::repairs::audit_stamp(c, audit, path).transpose()?;
                    Some(stamp.map(|stamp| (path, stamp)))
                })
                .collect()
        })?;
        let moved: Vec<(String, FileStamp)> = paths
            .into_iter()
            .filter_map(|path| {
                use std::os::unix::fs::MetadataExt;
                let stamp = stamps.get(path)?;
                let m = std::fs::symlink_metadata(dir.path.join(path)).ok()?;
                if !m.is_file() {
                    return None;
                }
                let file = stat(&m);
                let now = FileStamp {
                    dev: m.dev(),
                    ino: m.ino(),
                    size: file.size,
                    mtime_ns: file.mtime_ns,
                    ctime_ns: i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
                };
                crate::stale::only_ctime_moved(stamp, &now).then(|| (path.to_owned(), *stamp))
            })
            .collect();
        if moved.is_empty() {
            return Ok(Vec::new());
        }
        let moved: Vec<(&str, FileStamp)> = moved.iter().map(|(p, s)| (p.as_str(), *s)).collect();
        let reread =
            self.confirm_unchanged((inputs.folder.source_set_id, audit), &dir.path, &moved)?;
        inputs.candidates.forget(&reread.changed);
        inputs.reread = moved.iter().map(|(p, _)| ((*p).to_owned(), None)).collect();
        meter.files_opened_by(reread.opened);
        // Whether a file confirmed unchanged is TorrentZip is what it was read again as, at its new stamp.
        for (path, now) in &reread.confirmed {
            match reread.torrentzip.get(path).copied().flatten() {
                Some(torrentzip) => inputs.torrentzip.insert(path.clone(), (*now, torrentzip)),
                None => inputs.torrentzip.remove(path),
            };
        }
        inputs
            .reread
            .extend(reread.confirmed.into_iter().map(|(p, s)| (p, Some(s))));
        Ok(reread.changed)
    }

    /// The DAT of revision `revision`, while its file is kept.
    fn kept_dat(&self, revision: &DatRevisionRecord) -> Result<Option<Dat>> {
        Ok(match revision.blob_present {
            true => Some(Dat::read(&self.blob_path(&revision.sha256))?),
            false => None,
        })
    }

    /// The selected games the storage policy stores as CHD that stay TorrentZip, as the maker refuses their cue
    /// sheets or, for a DVD, its image is larger than a CHD is made of, with why; and a note for each whose cue sheet no
    /// file gives now. Each selected disc's cue sheet is
    /// judged from a file the Audit found holding it ([`Store::judge_cue`]), and only those: a disc the folder doesn't
    /// select has no say in its layout. What is recorded only saves reading or judging a sheet again. One that no file
    /// holds leaves its game
    /// unbuildable anyway; one that none can be read from now has no verdict, and its game is laid out as the policy
    /// says, with a note saying why: its Build reads it again, and fails, saying why, if it can't.
    fn judge_cues(
        &self,
        inputs: &Inputs,
        dat: &Dat,
    ) -> Result<(HashMap<String, String>, Vec<String>)> {
        let mut refused = HashMap::new();
        let mut unread = Vec::new();
        if dat.is_arcade() || inputs.storage.format != StorageFormat::Chd {
            return Ok((refused, unread));
        }
        let laid = policy_laid_out(inputs.storage, dat);
        let mut judged = Judged {
            verdicts: self.read(crate::cue_verdicts::verdicts)?,
            reads: self.read(crate::cue_verdicts::reads)?,
            new_verdicts: Vec::new(),
            new_reads: Vec::new(),
            placed_chds: self
                .read(|c| crate::placements::placed_chds_of(c, inputs.folder.source_set_id))?,
            dirs: HashMap::new(),
        };
        let titles =
            (inputs.selection.groups.iter()).flat_map(|g| g.kept.iter().map(|w| w.title.as_str()));
        for title in titles.collect::<BTreeSet<_>>() {
            if laid
                .get(title)
                .is_none_or(|l| l.format != StorageFormat::Chd)
            {
                continue;
            }
            let roms = roms_of(dat, title);
            if crate::cue_verdicts::cue_of(&roms).is_none() {
                // A DVD, judged by the DAT's size of its image alone (#565).
                if let Err(why) =
                    stage_select_engine::chd::image_refusal(&roms, self.dvd_image_limit())
                {
                    refused.insert(title.to_owned(), why);
                }
                continue;
            }
            match self.judge_cue(inputs, dat, title, &roms, &mut judged)? {
                Some(Ok(Some(why))) => {
                    refused.insert(title.to_owned(), why);
                }
                Some(Ok(None)) | None => {}
                Some(Err(why)) => unread.push(format!(
                    "{title}'s cue sheet can't be read now to tell whether a CHD of it can be made, so the plan \
                     can't say; if it can't, its build fails and says why: {why}"
                )),
            }
        }
        self.write(|tx| {
            crate::cue_verdicts::record(tx, &judged.new_verdicts)?;
            crate::cue_verdicts::record_reads(tx, &judged.new_reads)
        })?;
        Ok((refused, unread))
    }

    /// The maker's verdict on the cue sheet of the game `title`, whose ROMs are `roms`: why it refuses it, or none. The
    /// sheet is read from the first file the Audit found holding it that reads as the DAT has it: in the Source Set's
    /// folder, or placed in a Library Folder; or, held by a disc placed as CHD, the copy of it the store keeps. A file
    /// read before, and unchanged since, isn't read again, nor a sheet judged before judged again: `judged` keeps what
    /// is known, and what is found. None when no file holds it; why not, for each file, when none gives it.
    fn judge_cue(
        &self,
        inputs: &Inputs,
        dat: &Dat,
        title: &str,
        roms: &[ExpectedRom],
        judged: &mut Judged,
    ) -> Result<Option<std::result::Result<Option<String>, String>>> {
        let cue = crate::cue_verdicts::cue_of(roms).expect("a disc with a cue sheet");
        let Some(r) = dat
            .game_index(title)
            .and_then(|g| (dat.roms.iter()).position(|rom| rom.game == g && rom.name == cue.name))
        else {
            return Ok(None);
        };
        let mut why = Vec::new();
        for n in inputs.candidates.holding(dat, r) {
            let held = inputs.candidates.held(n);
            let (folder, path) = match stage_select_api::storage::split_placed(&held.path) {
                Some((folder, rel)) => (Some(folder), rel),
                None => (None, &held.path[..]),
            };
            // A CHD holds no cue sheet: the store keeps the one it was placed with, by its SHA-256.
            let placed = folder.and_then(|f| {
                (judged.placed_chds.iter()).find(|p| p.folder == f && p.path == path)
            });
            let verdict = match placed {
                // The kept copy is small and in the store: it is read, and checked against the DAT, each time.
                Some(chd) => match &chd.cue {
                    Some(sha256) => self
                        .kept_cue(sha256)
                        .map_err(|e| e.to_string())
                        .and_then(|bytes| stage_select_engine::build::checked_rom(bytes, cue))
                        .and_then(|bytes| {
                            let sha256 = stage_select_engine::sha256_hex(&bytes);
                            judged.verdict(self, &sha256, &|| Ok(bytes.clone()), roms)
                        }),
                    None => Err("no copy of it is kept in the store".into()),
                },
                None => self.judge_held(inputs, held, folder, path, roms, judged)?,
            };
            match verdict {
                Ok(verdict) => return Ok(Some(Ok(verdict))),
                Err(e) => why.push(format!("{path}: {e}")),
            }
        }
        Ok((!why.is_empty()).then(|| Err(why.join("; "))))
    }

    /// The maker's verdict on the cue sheet of the disc whose ROMs are `roms`, held at `path` in `folder` (none for the
    /// Source Set's) as `held`: read, and checked against the DAT's entry, only if it wasn't read and checked against
    /// that entry before while the file was as it is now.
    fn judge_held(
        &self,
        inputs: &Inputs,
        held: &candidates::Held,
        folder: Option<i64>,
        path: &str,
        roms: &[ExpectedRom],
        judged: &mut Judged,
    ) -> Result<std::result::Result<Option<String>, String>> {
        let cue = crate::cue_verdicts::cue_of(roms).expect("a disc with a cue sheet");
        let dir = match judged.dirs.entry(folder) {
            std::collections::hash_map::Entry::Occupied(held) => held.into_mut(),
            std::collections::hash_map::Entry::Vacant(empty) => empty.insert(match folder {
                None => self.set_folder_dir(inputs.folder.source_set_id)?,
                Some(f) => {
                    let row = self.read(|c| folder_by_id(c, f))?;
                    open_folder(&self.roots(), &row.root, &row.path)
                }
            }),
        };
        let file = match dir
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|dir| open_in(dir, path).map_err(|e| e.to_string()))
        {
            Ok(file) => file,
            Err(why) => return Ok(Err(why)),
        };
        let member = held.member.as_deref();
        let read = || {
            stage_select_engine::build::read_rom(
                &file,
                member,
                cue,
                stage_select_engine::chd::CUE_MAX,
            )
        };
        let sum = |s: &Option<String>| s.clone().unwrap_or_default();
        let holder = format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            inputs.folder.source_set_id,
            held.path,
            member.unwrap_or_default(),
            cue.name,
            cue.size,
            sum(&cue.crc),
            sum(&cue.md5),
            sum(&cue.sha1),
            sum(&cue.sha256)
        );
        let stamp = (file.metadata().ok())
            .and_then(|m| stage_select_engine::FileStamp::from_metadata(&m))
            .map(|s| {
                format!(
                    "{}:{}:{}:{}:{}",
                    s.dev, s.ino, s.size, s.mtime_ns, s.ctime_ns
                )
            });
        let known = (judged.reads.get(&holder))
            .filter(|(was, _)| stamp.as_ref() == Some(was))
            .map(|(_, sha256)| sha256.clone());
        if let Some(sha256) = known {
            return Ok(judged.verdict(self, &sha256, &read, roms));
        }
        let bytes = match read() {
            Ok(bytes) => bytes,
            Err(why) => return Ok(Err(why)),
        };
        let sha256 = stage_select_engine::sha256_hex(&bytes);
        if let Some(stamp) = stamp {
            judged
                .reads
                .insert(holder.clone(), (stamp.clone(), sha256.clone()));
            judged.new_reads.push((holder, stamp, sha256.clone()));
        }
        Ok(judged.verdict(self, &sha256, &|| Ok(bytes.clone()), roms))
    }

    /// Computes what building `selection` into the Library Folder would do, with your `choices`.
    pub(super) fn compute_plan(
        &self,
        folder: i64,
        selection: i64,
        choices: &PlanChoices,
        meter: &PlanMeter,
    ) -> Result<Planned> {
        self.retry_recovery(folder)?;
        let roots = &*self.roots();
        let (mut inputs, dat) = self.read(|c| {
            let tx = c.unchecked_transaction()?;
            let mut inputs = load(&tx, folder, selection, choices)?;
            if !choices.remove_all && inputs.revision.format == DatFormat::SoftwareList {
                return Err(Error::Refused(
                    stage_select_api::selection::SOFTWARE_LIST_REFUSAL.to_owned(),
                ));
            }
            let dat = self.kept_dat(&inputs.revision)?;
            if let Some(dat) = &dat {
                let wanted = wanted(&inputs, dat);
                load_candidates(&tx, &mut inputs, dat, &wanted)?;
            }
            Ok((inputs, dat))
        })?;
        for removal in &choices.remove {
            let built = inputs.built.values().any(|b| b.game == removal.game);
            let placed = inputs.placed.iter().any(|p| p.game == removal.game);
            if let Some(why) = crate::removed::refusal(removal, built, placed) {
                return Err(Error::Refused(why));
            }
            if !inputs.left_out.contains(&removal.game) {
                return Err(Error::Refused(format!(
                    "{} isn't a game this folder's selection builds, so removing it leaves nothing out",
                    removal.game
                )));
            }
        }
        inputs.copy_across = self.across_filesystems(None);
        if inputs.storage.sbi {
            inputs.sbi = self.latest_sbi_pack(&inputs.folder.system)?;
        }
        if let Some(dat) = &dat {
            let known =
                self.read(|c| crate::additions::active_additions(c, inputs.folder.dat_id))?;
            identify_additions(&mut inputs.built, &known, dat);
        }
        for removal in &choices.remove {
            let placed = inputs.placed.iter().any(|p| p.game == removal.game);
            if removal.action == RemoveAction::Delete && placed {
                let sharing = dat
                    .as_ref()
                    .map(|d| crate::removed::sharing(d, &removal.game));
                if let Some(why) = crate::removed::shared_refusal(&removal.game, sharing.as_deref())
                {
                    return Err(Error::Refused(why));
                }
            }
        }
        let mut unread = Vec::new();
        let mut refused = HashMap::new();
        if let Some(dat) = &dat {
            (inputs.refused, unread) = self.judge_cues(&inputs, dat)?;
            refused = inputs.refused.clone();
            inputs.in_place = take_in_place(
                &mut inputs.refused,
                &inputs.built,
                inputs.storage,
                dat,
                &|_, _| true,
                &|_| true,
            );
        }
        let reread = self.reread_placed_sources(roots, &mut inputs, dat.as_ref(), meter)?;
        let mut planned = compute(roots, &inputs, dat.as_ref(), meter);
        planned.content.notes.extend(unread);
        planned.refused = refused;
        for path in reread {
            planned.content.notes.push(format!(
                "{path} changed since the audit read it, so nothing is built from it; audit again to build from it"
            ));
        }
        for game in inputs.removed.keys() {
            if !choices.remove.iter().any(|r| r.game == *game) {
                planned.content.notes.push(format!(
                    "you removed {game} from this folder, so it isn't built here; restore it to build it again"
                ));
            }
        }
        // A Placed Game's file is its only copy: never a kept file of the folder. Removing every built file returns
        // each Placed Game to its Source Set's folder first, and is refused while one can't go.
        let games = |n: u64| match n {
            1 => "1 game".to_owned(),
            n => format!("{n} games"),
        };
        if choices.remove_all {
            let going: BTreeSet<&str> = planned
                .content
                .returns
                .iter()
                .flat_map(|r| r.games.iter().map(String::as_str))
                .collect();
            let held: BTreeSet<&str> = inputs
                .placed
                .iter()
                .map(|p| p.game.as_str())
                .filter(|g| !going.contains(g))
                .collect();
            if !held.is_empty() {
                return Err(Error::Refused(format!(
                    "this play library folder holds {} of source set {}, placed there as their only copy, that \
                     can't go back to the source set's folder now, and removing the folder would remove them; \
                     nothing was planned. {}",
                    games(held.len() as u64),
                    inputs.folder.source_set,
                    planned
                        .content
                        .notes
                        .iter()
                        .filter(|n| n.contains(" stays placed here: "))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(". ")
                )));
            }
        }
        // Returns are refused before they run when their Source Set's Root hasn't the space they need.
        let needs: u64 = planned.content.returns.iter().map(|r| r.needs).sum();
        if needs > 0 {
            let free = self.free_space(&inputs.set_root, &inputs.set_path);
            let short = match free {
                Ok(free) if free >= needs => None,
                Ok(free) => Some(format!("it has {} free", returns::bytes(free))),
                Err(e) => Some(format!("its free space can't be read ({e})")),
            };
            if let Some(short) = short {
                planned.content.blockers.push(blocker(
                    BlockerKind::Space,
                    format!(
                        "returning the placed games to source set {} needs up to {} in root {}, and {short}. Free \
                         some space there, or return fewer games, then plan again",
                        inputs.folder.source_set,
                        returns::bytes(needs),
                        inputs.set_root
                    ),
                ));
            }
        }
        if choices.delete_folder {
            planned.content.folder_deletion = Some(self.folder_deletion_of(
                &inputs.folder.root,
                &inputs.folder.path,
                folder,
                &planned.content,
            )?);
        }
        if dat.is_none() && !choices.remove_all {
            planned.content.blockers.push(blocker(
                BlockerKind::RevisionMismatch,
                format!(
                    "DAT revision {} is no longer kept; import its file ({}) again to build from it",
                    short(&inputs.revision.sha256),
                    inputs.revision.file
                ),
            ));
        }
        Ok(planned)
    }

    /// Computes again the plan whose content is `content`, a cleanup or a build, as it would be now. Its `repaired`
    /// is what computing it again repaired, for [`Store::note_repaired`] to add to the plan.
    pub(super) fn recompute(&self, content: &PlanContent) -> Result<Planned> {
        let mut planned = match &content.cleanup {
            Some(cleanup) => self.compute_cleanup(content.folder, &cleanup.choices),
            None => self.compute_plan(
                content.folder,
                content.selection,
                &content.choices,
                &PlanMeter::default(),
            ),
        }?;
        planned.content.repaired = self.repaired_in(content.folder)?;
        Ok(planned)
    }

    /// Adds `repaired`, what computing plan `id` again repaired, to what the plan says it repaired, so that the plan
    /// says so whenever it is read, across a restart too.
    pub(super) fn note_repaired(&self, id: i64, repaired: &[String]) -> Result<()> {
        if repaired.is_empty() {
            return Ok(());
        }
        self.write(|tx| {
            let mut content = plan_by_id(tx, id)?.content;
            content.repaired.extend_from_slice(repaired);
            tx.execute(
                "UPDATE plans SET content = ?2 WHERE id = ?1",
                params![id, to_json(&content)],
            )?;
            Ok(())
        })
    }

    /// What Stage Select changed of the permissions of Library Folder `folder`'s own entries since a plan of it last
    /// said so, for its plan to say.
    pub(super) fn repaired_in(&self, folder: i64) -> Result<Vec<String>> {
        let row = self.read(|c| folder_by_id(c, folder))?;
        Ok(match self.roots().root(&row.root) {
            Some(root) => crate::folder_dir::take_repaired(&root.path.join(&row.path)),
            None => Vec::new(),
        })
    }

    /// Plans building `selection` into Library Folder `folder`, and stores the plan for review.
    pub fn plan_build(&self, folder: i64, selection: i64) -> Result<Plan> {
        self.plan_build_with(folder, &PlanBuild::new(selection))
    }

    /// Plans building `request.selection` into Library Folder `folder` with your choices, and stores the plan for
    /// review with the check of the folder it was made with. While a Build or Check of the folder is queued or
    /// running, or a Build of it that places, returns or renames Placed Games is unfinished, the check is not stored
    /// and nothing it found is recorded.
    pub fn plan_build_with(&self, folder: i64, request: &PlanBuild) -> Result<Plan> {
        self.plan_build_metered(folder, request, &PlanMeter::default())
    }

    /// [`Store::plan_build_with`], counting in `meter` how far it has got: the files found in the folder, then the
    /// selected Games' files planned.
    pub fn plan_build_metered(
        &self,
        folder: i64,
        request: &PlanBuild,
        meter: &PlanMeter,
    ) -> Result<Plan> {
        let mut choices = request.choices.clone();
        if choices.delete_folder && !choices.remove_all {
            return Err(Error::Refused(
                "deleting the folder removes every built file in it; choose both".into(),
            ));
        }
        crate::removed::normalize(&mut choices.remove, choices.remove_all)?;
        if !choices.remove.is_empty() {
            // A multi-disc release's name stands for its discs, the games its Selection keeps.
            let titles: BTreeSet<String> = self.read(|c| {
                Ok(read_selection(c, request.selection)?
                    .groups
                    .into_iter()
                    .flat_map(|g| g.kept.into_iter().map(|w| w.title))
                    .collect())
            })?;
            choices.remove =
                crate::removed::expand_releases(std::mem::take(&mut choices.remove), &titles);
            crate::removed::normalize(&mut choices.remove, choices.remove_all)?;
        }
        choices.adopt.sort();
        choices.adopt.dedup();
        choices.keep_aside.sort();
        choices.keep_aside.dedup();
        if let Some(both) = choices
            .keep_aside
            .iter()
            .find(|t| choices.adopt.contains(t))
        {
            return Err(Error::Refused(format!(
                "you chose both to adopt {both} and to set it aside; choose one"
            )));
        }
        let mut planned = self.compute_plan(folder, request.selection, &choices, meter)?;
        planned.content.repaired = self.repaired_in(folder)?;
        self.write(|tx| {
            let active = folder_by_id(tx, folder)?.active_job;
            // Nor while a Build of the folder that changes where its Placed Games are is unfinished: their records
            // may name files its recovery has yet to put in place.
            let unfinished = crate::placements::unfinished_placing_in(tx, folder)?.is_some();
            let check = match (&planned.check, active) {
                (Some(check), None) if !unfinished => Some(
                    store_check(tx, folder, None, planned.scan.as_ref(), check.clone())?
                        .summary
                        .id,
                ),
                _ => None,
            };
            insert_plan(tx, &planned, check)
        })
    }

    /// Plans removing every file built in Library Folder `folder`, keeping each aside in its retention area, after
    /// which the folder is unregistered. It is planned from the Selection of the folder's current Build.
    pub fn plan_library_removal(&self, folder: i64) -> Result<Plan> {
        let selection: Option<i64> = self.read(|c| {
            folder_by_id(c, folder)?.check_registered()?;
            Ok(c.query_row(
                "SELECT b.selection_id FROM library_folders f JOIN builds b ON b.id = f.current_build_id
                 WHERE f.id = ?1",
                [folder],
                |r| r.get(0),
            )
            .optional()?)
        })?;
        let selection = selection.ok_or_else(|| {
            Error::Refused(
                "nothing was built in this play library folder; unregister it instead".into(),
            )
        })?;
        let mut request = PlanBuild::new(selection);
        request.choices.remove_all = true;
        self.plan_build_with(folder, &request)
    }

    pub fn plan(&self, id: i64) -> Result<Plan> {
        self.read(|c| plan_by_id(c, id))
    }

    /// Approves plan `id` as reviewed with `digest`, and queues the Build Job that carries it out. The plan is
    /// computed again first: when the store or the folder changed since, the new plan is stored and the approval
    /// refused, naming it.
    pub fn approve_plan(
        &self,
        id: i64,
        digest_reviewed: &str,
        actor: &str,
        workers: Workers,
    ) -> Result<Job> {
        let plan = self.plan(id)?;
        if plan.approval.is_some() {
            return Err(Error::Refused(format!("plan {id} is already approved")));
        }
        if digest_reviewed != plan.digest {
            return Err(Error::Conflict(format!(
                "you reviewed a different version of plan {id}; review it again"
            )));
        }
        if !plan.approvable() {
            return Err(Error::Refused(format!(
                "plan {id} has blockers; resolve them and plan again"
            )));
        }
        let content = &plan.content;
        let roots = self.roots();
        let again = self.recompute(content)?;
        if digest(&again.content) != plan.digest {
            let newer = self.write(|tx| insert_plan(tx, &again, None))?;
            return Err(Error::Conflict(format!(
                "the plan changed since you reviewed it; review plan {}",
                newer.id
            )));
        }
        self.note_repaired(id, &again.content.repaired)?;
        let _lifecycle = self.lock_roots_unchanged(&roots)?;
        self.write(|tx| {
            let active: Option<i64> = tx
                .query_row(
                    "SELECT id FROM jobs WHERE library_folder_id = ?1 AND kind IN ('build', 'check')
                     AND state IN ('queued', 'running')",
                    [content.folder],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(job) = active {
                return Err(Error::Conflict(format!(
                    "library folder {} already has a build or check queued or running: job {job}",
                    content.folder
                )));
            }
            if let Some(busy) = deletion_active(tx, content.folder)? {
                return Err(Error::Conflict(busy));
            }
            if let Some(busy) = crate::folder_deletion::unfinished(tx, content.folder)? {
                return Err(Error::Conflict(busy));
            }
            // A kept file an Addition is still being added from is not put back until its Additions Job ends.
            for restore in content.cleanup.iter().flat_map(|c| &c.restores) {
                if let Some(why) = crate::additions::managed_kept_reserved(tx, restore.kept.id)? {
                    return Err(Error::Conflict(why));
                }
            }
            let folder = folder_by_id(tx, content.folder)?;
            folder.check_registered()?;
            let set = crate::sets::set_by_id(tx, folder.source_set_id)?;
            crate::repairs::check_no_repair(tx, set.id, &set.record.name)?;
            crate::placements::check_no_audit_reading(tx, folder.id)?;
            // One Build at a time changes a Source Set's folder: another folder's may be placing or returning its Games.
            let changes_set = !content.returns.is_empty()
                || content.items.iter().any(|i| i.kind == ItemKind::Place);
            if changes_set && let Some(why) = crate::placements::placing_build(tx, set.id)? {
                return Err(Error::Conflict(format!(
                    "this plan changes source set {}'s folder, and {why}",
                    set.record.name
                )));
            }
            let revision_id: i64 = tx.query_row(
                "SELECT dat_revision_id FROM selections WHERE id = ?1",
                [content.selection],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO plan_approvals (plan_id, digest, actor, approved_at) VALUES (?1, ?2, ?3, ?4)",
                params![id, plan.digest, actor, now()],
            )?;
            crate::removed::record_removals(tx, folder.id, id, actor, &content.choices.remove)?;
            if content.choices.delete_folder {
                crate::folder_deletion::record(tx, folder.id, id, actor)?;
            }
            tx.execute(
                "INSERT INTO jobs (state, kind, source_set_id, dat_revision_id, actor, readers, hashers, created_at,
                                   library_folder_id, plan_id)
                 VALUES ('queued', 'build', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    folder.source_set_id,
                    revision_id,
                    actor,
                    workers.readers.max(1) as i64,
                    workers.hashers.max(1) as i64,
                    now(),
                    folder.id,
                    id
                ],
            )?;
            let job = tx.last_insert_rowid();
            // Each entry added as an Addition is published from the kept file the cleanup makes of it.
            for entry in content.cleanup.iter().flat_map(|c| &c.entries) {
                if let (Some(CleanupAction::AddAddition), Some(new)) = (entry.action, &entry.addition) {
                    let rom = entry.roms.first().ok_or_else(|| {
                        Error::Refused(format!("{} records no ROM to add; plan it again", entry.name))
                    })?;
                    crate::additions::insert_addition(
                        tx,
                        new,
                        &entry.name,
                        crate::additions::Link::Drift(id),
                        rom,
                        entry.addition_target.as_ref(),
                        actor,
                    )?;
                }
            }
            // The Selection and Audit are held from pruning until the Job ends, in the transaction that queues it.
            let pruned: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM selections WHERE id = ?1 AND pruned_at IS NOT NULL)
                     OR EXISTS (SELECT 1 FROM audits WHERE id = ?2 AND pruned_at IS NOT NULL)",
                params![content.selection, content.audit],
                |r| r.get(0),
            )?;
            if pruned {
                return Err(Error::Refused(format!(
                    "plan {id}'s selection or audit was pruned; plan again"
                )));
            }
            let hold = build_hold(job);
            tx.execute(
                "INSERT INTO selection_citations (selection_id, cited_by) VALUES (?1, ?2)",
                params![content.selection, hold],
            )?;
            if let Some(audit) = content.audit {
                tx.execute(
                    "INSERT INTO audit_citations (audit_id, cited_by) VALUES (?1, ?2)",
                    params![audit, hold],
                )?;
            }
            // So are those of each built file the plan keeps aside, which its kept file's record cites once kept.
            let kept = content
                .items
                .iter()
                .filter_map(|i| i.keep.as_ref().map(|k| &k.name))
                .chain(content.removals.iter().filter_map(|r| r.keep.as_ref().map(|k| &k.name)))
                .chain(content.cleanup.iter().flat_map(|c| c.repacks.iter().map(|r| &r.target)));
            for name in kept {
                tx.execute(
                    "INSERT OR IGNORE INTO selection_citations (selection_id, cited_by)
                     SELECT f.selection_id, ?3 FROM built_files f JOIN selections s ON s.id = f.selection_id
                     WHERE f.folder_id = ?1 AND f.target = ?2 AND s.pruned_at IS NULL",
                    params![content.folder, name, hold],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO audit_citations (audit_id, cited_by)
                     SELECT f.audit_id, ?3 FROM built_files f JOIN audits a ON a.id = f.audit_id
                     WHERE f.folder_id = ?1 AND f.target = ?2 AND a.pruned_at IS NULL",
                    params![content.folder, name, hold],
                )?;
            }
            job_by_id(tx, job)
        })
    }
}

/// Opens the file at `path`, relative to the folder `dir`, without following a link.
fn open_in(dir: &FolderDir, path: &str) -> std::io::Result<std::fs::File> {
    let mut parts: Vec<&str> = path.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let mut held: Option<FolderDir> = None;
    for part in parts {
        let sub = held.as_ref().unwrap_or(dir).sub(part)?;
        held = Some(sub);
    }
    held.as_ref().unwrap_or(dir).open_file(name)
}

#[cfg(test)]
mod digest_tests {
    use super::digest;

    #[test]
    fn a_plan_digest_is_the_sha256_of_its_compact_json() {
        let json = r#"{"folder":1,"generation":2,"selection":3,"audit":4,"dat_revision":"abc","items":[],"blockers":[]}"#;
        let content: stage_select_api::build::PlanContent = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&content).unwrap(), json);
        assert_eq!(
            digest(&content),
            "2fdd832e813acc66d5552d86218c38bce39e261cc2f85bdaa20782df04f4b33d"
        );
    }

    #[test]
    fn what_was_repaired_is_no_part_of_a_plan_digest() {
        let json = r#"{"folder":1,"generation":2,"selection":3,"audit":4,"dat_revision":"abc","items":[],"blockers":[],"repaired":["Others had access."]}"#;
        let content: stage_select_api::build::PlanContent = serde_json::from_str(json).unwrap();
        assert_eq!(
            digest(&content),
            "2fdd832e813acc66d5552d86218c38bce39e261cc2f85bdaa20782df04f4b33d"
        );
    }

    #[test]
    fn a_cleanup_plan_digest_is_the_sha256_of_its_compact_json() {
        let json = r#"{"folder":1,"generation":2,"selection":3,"audit":null,"dat_revision":"abc","items":[],"blockers":[],"cleanup":{"build":5,"choices":{"restore":[7]},"entries":[],"fingerprint":"f"}}"#;
        let content: stage_select_api::build::PlanContent = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&content).unwrap(), json);
        assert_eq!(
            digest(&content),
            "c7098d417e48e7893bb8cf53fb00402f4d86467d67d283904ef39b96ae0e2168"
        );
    }
}
