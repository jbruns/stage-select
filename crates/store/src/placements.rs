//! Placements (ADR 0023): where a Source Set keeps each of its Games, in its own folder or in the Library Folder that
//! holds its Placed Games. A Placed Game stays its Source Set's: its Audits read its recorded files where they are
//! placed, a Repair renames, repacks or replaces them there or keeps them aside into the Source Set's kept files, and
//! while any Game is placed neither the Library Folder nor the Source Set can be unregistered. A Build under Single
//! Copy places them (see `builds::place`); [`Store::record_placement`] records one for tests.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use rustix::fs::Stat;
use stage_select_api::build::{FileStat, PlacedFile};
use stage_select_api::paths::relative_path;
use stage_select_api::storage::is_reserved_name;
use stage_select_engine::FileStamp;
use stage_select_engine::meter::Tally;

use crate::beneath::resolve_beneath;
use crate::builds::sha256_of;
use crate::folder_dir::{FolderDir, Identity, ctime_ns, file_stat};
use crate::folders::{folder_by_id, open_folder};
use crate::sets::{Resolved, set_by_id, set_by_name};
use crate::{Error, Result, Store, now};

/// The Library Folder holding Source Set `set`'s Placed Games: the one it names, while that is registered and bound
/// to it, or else the only registered Library Folder bound to it. None when it names none and several, or none, are
/// bound to it.
pub(crate) fn holding_folder(c: &Connection, set: i64) -> Result<Option<i64>> {
    let named: Option<i64> = c
        .query_row(
            "SELECT f.id FROM source_sets s JOIN library_folders f ON f.id = s.holding_folder_id
             WHERE s.id = ?1 AND f.source_set_id = s.id AND f.unregistered_at IS NULL",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    if named.is_some() {
        return Ok(named);
    }
    let bound: Vec<i64> = c
        .prepare(
            "SELECT id FROM library_folders WHERE source_set_id = ?1 AND unregistered_at IS NULL
             ORDER BY id LIMIT 2",
        )?
        .query_map([set], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(match bound.as_slice() {
        [only] => Some(*only),
        _ => None,
    })
}

const PLACED_QUERY: &str =
    "SELECT game, folder_id, path, size, mtime_ns, dev, ino, ctime_ns, sha256,
                                   chd_roms IS NOT NULL FROM placed_files";

fn placed_from_row(r: &rusqlite::Row) -> rusqlite::Result<PlacedFile> {
    Ok(PlacedFile {
        game: r.get(0)?,
        library_folder: r.get(1)?,
        path: r.get(2)?,
        file: FileStat {
            size: r.get::<_, i64>(3)? as u64,
            mtime_ns: r.get::<_, i64>(4)? as i128,
        },
        dev: r.get::<_, i64>(5)? as u64,
        ino: r.get::<_, i64>(6)? as u64,
        ctime_ns: r.get::<_, i64>(7)? as i128,
        sha256: r.get(8)?,
        chd: r.get(9)?,
    })
}

/// Whether the file statted as `st` is the Placed Game's file `placed` as recorded: the same size and modification
/// time, and the same file, unchanged since, by its device, inode and status change time. Only then is it trusted
/// without being read again.
pub(crate) fn unchanged(placed: &PlacedFile, st: &Stat) -> bool {
    let identity = Identity::of(st);
    file_stat(st) == placed.file
        && (identity.dev, identity.ino) == (placed.dev, placed.ino)
        && ctime_ns(st) == placed.ctime_ns
}

/// Records the Placed Game's file `path` in Library Folder `folder` as stamped `now` and read as `sha256`, while it is
/// still recorded as `was`: what a check that read it again, or an Audit that verified it, and found it holding what it
/// did, records.
pub(crate) fn restamp(
    tx: &Transaction,
    folder: i64,
    path: &str,
    was: &PlacedFile,
    (now, sha256): (&FileStamp, &str),
) -> Result<()> {
    tx.execute(
        "UPDATE placed_files SET size = ?8, mtime_ns = ?9, dev = ?10, ino = ?11, ctime_ns = ?12, sha256 = ?13
         WHERE folder_id = ?1 AND path = ?2
         AND size = ?3 AND mtime_ns = ?4 AND dev = ?5 AND ino = ?6 AND ctime_ns = ?7",
        params![
            folder,
            path,
            was.file.size as i64,
            was.file.mtime_ns as i64,
            was.dev as i64,
            was.ino as i64,
            was.ctime_ns as i64,
            now.size as i64,
            now.mtime_ns as i64,
            now.dev as i64,
            now.ino as i64,
            now.ctime_ns as i64,
            sha256
        ],
    )?;
    Ok(())
}

/// Records the Placed Game's file `path` in Library Folder `folder`, recorded as `identity` and `file`, as statted as
/// `now` and read as `sha256`: what a return that put the file back where it was placed records, once it has read it
/// again whole there, holding what it did as it was set aside, or verified against the DAT after a rename home. Moving
/// it changed its change time, which alone stood for it while it was never read.
pub(crate) fn reread(
    tx: &Transaction,
    folder: i64,
    path: &str,
    (identity, file): (Identity, &FileStat),
    now: &Stat,
    sha256: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE placed_files SET ctime_ns = ?7, sha256 = ?8
         WHERE folder_id = ?1 AND path = ?2 AND dev = ?3 AND ino = ?4 AND size = ?5 AND mtime_ns = ?6",
        params![
            folder,
            path,
            identity.dev as i64,
            identity.ino as i64,
            file.size as i64,
            file.mtime_ns as i64,
            ctime_ns(now) as i64,
            sha256
        ],
    )?;
    Ok(())
}

/// The files of Source Set `set`'s Placed Games, by Library Folder and path.
pub(crate) fn placed_files_of(c: &Connection, set: i64) -> Result<Vec<PlacedFile>> {
    let mut stmt = c.prepare(&format!(
        "{PLACED_QUERY} WHERE source_set_id = ?1 ORDER BY folder_id, path"
    ))?;
    let rows = stmt.query_map([set], placed_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The files of the Placed Games that Library Folder `folder` holds, by path.
pub(crate) fn placed_files_in(c: &Connection, folder: i64) -> Result<Vec<PlacedFile>> {
    let mut stmt = c.prepare(&format!(
        "{PLACED_QUERY} WHERE folder_id = ?1 ORDER BY path"
    ))?;
    let rows = stmt.query_map([folder], placed_from_row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Why Source Set `set` can't be unregistered while Games of it are placed, saying how many; none while none is.
pub(crate) fn set_hold(c: &Connection, set: i64) -> Result<Option<String>> {
    let placed: i64 = c.query_row(
        "SELECT count(*) FROM placed_games WHERE source_set_id = ?1",
        [set],
        |r| r.get(0),
    )?;
    Ok((placed > 0).then(|| {
        format!(
            "{} placed in a play library folder; they must be back in the source set's folder first",
            games(placed)
        )
    }))
}

/// Why Library Folder `folder` can't be unregistered, or bound to another Source Set, while it holds Placed Games,
/// saying how many; none while it holds none.
pub(crate) fn folder_hold(c: &Connection, folder: i64) -> Result<Option<String>> {
    let held: Option<(i64, String)> = c
        .query_row(
            "SELECT count(*), s.name FROM placed_games p JOIN source_sets s ON s.id = p.source_set_id
             WHERE p.folder_id = ?1 GROUP BY s.id",
            [folder],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(held.map(|(placed, set)| {
        format!(
            "it holds {} of source set {set}, placed there as their only copy; they must be back in the source \
             set's folder first",
            games(placed)
        )
    }))
}

pub(crate) fn games(n: i64) -> String {
    match n {
        1 => "1 game".to_owned(),
        n => format!("{n} games"),
    }
}

/// Records that the Placed Game's file `from` in Library Folder `folder` is now `to` there, statted as `now`: as a
/// Repair renamed it, read again as exactly `roms`. It stays a file of the Game it was placed as.
pub(crate) fn move_placed(
    tx: &Transaction,
    folder: i64,
    (from, to): (&str, &str),
    now: &Stat,
    roms: &[stage_select_api::build::ExpectedRom],
) -> Result<()> {
    let (file, identity) = (file_stat(now), Identity::of(now));
    tx.execute(
        "UPDATE placed_files SET path = ?3, size = ?4, mtime_ns = ?5, dev = ?6, ino = ?7, ctime_ns = ?8
         WHERE folder_id = ?1 AND path = ?2",
        params![
            folder,
            from,
            to,
            file.size as i64,
            file.mtime_ns as i64,
            identity.dev as i64,
            identity.ino as i64,
            ctime_ns(now) as i64
        ],
    )?;
    tx.execute(
        "UPDATE review_flags SET path = ?2 WHERE path = ?1",
        params![
            stage_select_api::storage::placed_path(folder, from),
            stage_select_api::storage::placed_path(folder, to)
        ],
    )?;
    // What the Build that placed it recorded moves with it: the same bytes, under its new name, holding the ROMs the
    // Repair read it as, named as they are now.
    if from != to {
        tx.execute(
            "DELETE FROM built_files WHERE folder_id = ?1 AND target = ?2
             AND EXISTS (SELECT 1 FROM built_files WHERE folder_id = ?1 AND target = ?3)",
            params![folder, to, from],
        )?;
    }
    let roms = serde_json::to_string(roms).map_err(|e| Error::Io(e.to_string()))?;
    tx.execute(
        "UPDATE built_files SET target = ?3, roms = ?4 WHERE folder_id = ?1 AND target = ?2 AND chd = 0",
        params![folder, from, to, roms],
    )?;
    Ok(())
}

/// A file a Repair wrote where its Game is placed: Library Folder `folder`'s `path`, holding `roms` (`loose`, the one
/// of them), statted as `st` and read as `sha256`, in place of the Game's files `replaced` there.
pub(crate) struct RepairWrote<'a> {
    pub folder: i64,
    pub path: &'a str,
    pub game: &'a str,
    pub roms: &'a [stage_select_api::build::ExpectedRom],
    pub loose: bool,
    pub st: &'a Stat,
    pub sha256: &'a str,
    pub replaced: &'a [&'a str],
}

/// Records in the Build record of `w.folder` that a Repair wrote `w.path`, as [`RepairWrote`] says: what a check
/// compares it with, and what proves it home, are then what it holds now, not what the Build that placed the Game
/// wrote. It keeps that Build's provenance, from the record of `w.path`, else of one of the files it replaced, and the
/// records of the files it replaced go; with none of them recorded, nothing is, and its SHA-256 alone proves it.
pub(crate) fn record_rewritten(tx: &Transaction, w: &RepairWrote) -> Result<()> {
    // Nothing says what it holds: its SHA-256 alone proves it.
    if w.roms.is_empty() {
        return Ok(());
    }
    let mut candidates = vec![w.path];
    candidates.extend(w.replaced.iter().copied());
    // The record whose Build provenance the new one keeps.
    let mut provenance: Option<String> = None;
    for at in candidates {
        provenance = tx
            .query_row(
                "SELECT target FROM built_files WHERE folder_id = ?1 AND target = ?2 AND game = ?3 AND chd = 0",
                params![w.folder, at, w.game],
                |r| r.get(0),
            )
            .optional()?;
        if provenance.is_some() {
            break;
        }
    }
    let Some(provenance) = provenance else {
        return Ok(());
    };
    let roms = serde_json::to_string(w.roms).map_err(|e| Error::Io(e.to_string()))?;
    let (file, identity) = (file_stat(w.st), Identity::of(w.st));
    tx.execute(
        "INSERT INTO built_files (folder_id, target, game, kind, build_id, selection_id, audit_id, dat_revision_id,
                                  roms, sources, size, mtime_ns, sha256, torrentzip, loose, addition_id, chd,
                                  chd_sha1, chd_raw_sha1, disk, dev, ino, ctime_ns)
         SELECT folder_id, ?3, game, kind, build_id, selection_id, audit_id, dat_revision_id, ?4, sources, ?5, ?6,
                ?7, NOT ?8, ?8, addition_id, 0, NULL, NULL, disk, ?9, ?10, ?11
         FROM built_files WHERE folder_id = ?1 AND target = ?2
         ON CONFLICT (folder_id, target) DO UPDATE SET
             roms = excluded.roms, size = excluded.size, mtime_ns = excluded.mtime_ns, dev = excluded.dev,
             ino = excluded.ino, ctime_ns = excluded.ctime_ns, sha256 = excluded.sha256,
             torrentzip = excluded.torrentzip, loose = excluded.loose",
        params![
            w.folder,
            provenance,
            w.path,
            roms,
            file.size as i64,
            file.mtime_ns as i64,
            w.sha256,
            w.loose,
            identity.to_sql().0,
            identity.to_sql().1,
            ctime_ns(w.st) as i64
        ],
    )?;
    for gone in w.replaced.iter().filter(|r| **r != w.path) {
        tx.execute(
            "DELETE FROM built_files WHERE folder_id = ?1 AND target = ?2 AND game = ?3",
            params![w.folder, gone, w.game],
        )?;
    }
    Ok(())
}

/// Records the file `path` in Library Folder `folder`, statted as `st` and read as `sha256`, as a file of Source Set
/// `set`'s Placed Game `game`: one a Repair wrote there.
pub(crate) fn place_file(
    tx: &Transaction,
    set: i64,
    folder: i64,
    path: &str,
    game: &str,
    st: &Stat,
    sha256: &str,
) -> Result<()> {
    place_file_as(tx, set, folder, path, game, st, Some(sha256))
}

/// As [`place_file`], for a file that may not have been read: one a Build placed by a rename, whose Audit's payload
/// Evidence stands for it.
pub(crate) fn place_file_as(
    tx: &Transaction,
    set: i64,
    folder: i64,
    path: &str,
    game: &str,
    st: &Stat,
    sha256: Option<&str>,
) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO placed_games (source_set_id, game, folder_id, placed_at) VALUES (?1, ?2, ?3, ?4)",
        params![set, game, folder, now()],
    )?;
    let (file, identity) = (file_stat(st), Identity::of(st));
    tx.execute(
        "INSERT OR REPLACE INTO placed_files
         (folder_id, path, source_set_id, game, size, mtime_ns, dev, ino, ctime_ns, sha256)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            folder,
            path,
            set,
            game,
            file.size as i64,
            file.mtime_ns as i64,
            identity.dev as i64,
            identity.ino as i64,
            ctime_ns(st) as i64,
            sha256
        ],
    )?;
    Ok(())
}

/// Records the Placed Game's file `path` in Library Folder `folder`, recorded placed in this transaction, as a CHD of
/// the disc whose ROMs are `roms`: one whose header held `sha1` when extracting it gave back every track exactly, and
/// for a CD whose DAT-exact cue sheet is kept in the store as `cue`, which the blob must already be, written and synced.
pub(crate) fn place_chd(
    tx: &Transaction,
    folder: i64,
    path: &str,
    sha1: &str,
    roms: &[stage_select_api::build::ExpectedRom],
    cue: Option<&str>,
) -> Result<()> {
    let roms = serde_json::to_string(roms).map_err(|e| Error::Io(e.to_string()))?;
    tx.execute(
        "UPDATE placed_files SET chd_sha1 = ?3, chd_roms = ?4, cue_sha256 = ?5 WHERE folder_id = ?1 AND path = ?2",
        params![folder, path, sha1, roms, cue],
    )?;
    Ok(())
}

/// A Placed Game's file that is a CHD, as [`place_chd`] recorded it.
#[derive(Debug, Clone)]
pub(crate) struct PlacedChd {
    pub folder: i64,
    pub path: String,
    pub game: String,
    pub sha1: String,
    pub roms: Vec<stage_select_api::build::ExpectedRom>,
    pub cue: Option<String>,
    /// The SHA-256 of the file, as placed or last read whole and checked.
    pub sha256: Option<String>,
}

/// The files of Source Set `set`'s Placed Games that are CHDs, by Library Folder and path.
pub(crate) fn placed_chds_of(c: &Connection, set: i64) -> Result<Vec<PlacedChd>> {
    let mut stmt = c.prepare(
        "SELECT folder_id, path, game, chd_sha1, chd_roms, cue_sha256, sha256 FROM placed_files
         WHERE source_set_id = ?1 AND chd_roms IS NOT NULL ORDER BY folder_id, path",
    )?;
    let rows = stmt
        .query_map([set], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(folder, path, game, sha1, roms, cue, sha256)| {
            Ok(PlacedChd {
                folder,
                path,
                game,
                sha1: sha1.unwrap_or_default(),
                roms: serde_json::from_str(&roms).map_err(|e| Error::Io(e.to_string()))?,
                cue,
                sha256,
            })
        })
        .collect()
}

/// The files a Build laid out beside Source Set `set`'s placed CHDs, such as a release's `.m3u` or a disc's SBI file,
/// that are no placed file: each by its Library Folder and path there, with the release of the CHDs it is laid out
/// for. They are found by what each is recorded built for, the release or one of its discs, wherever the layout put
/// them, the system folder itself included.
pub(crate) fn laid_beside(c: &Connection, set: i64) -> Result<Vec<(i64, String, String)>> {
    use stage_select_api::storage::release_of;
    let placed: std::collections::HashSet<(i64, String)> = placed_files_of(c, set)?
        .into_iter()
        .map(|p| (p.library_folder, p.path))
        .collect();
    let mut releases: std::collections::BTreeMap<i64, std::collections::BTreeSet<String>> =
        Default::default();
    for chd in placed_chds_of(c, set)? {
        releases
            .entry(chd.folder)
            .or_default()
            .insert(release_of(&chd.game));
    }
    let mut found = Vec::new();
    let mut stmt = c.prepare(
        "SELECT target, game FROM built_files WHERE folder_id = ?1 AND chd = 0 ORDER BY target",
    )?;
    for (folder, releases) in releases {
        let built = stmt
            .query_map([folder], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (target, owner) in built {
            // An `.m3u` is built for its release, an SBI file for its disc.
            let release = release_of(&owner);
            if releases.contains(&release) && !placed.contains(&(folder, target.clone())) {
                found.push((folder, target, release));
            }
        }
    }
    Ok(found)
}

/// The Source Set and Game the Placed Game's file `path` in Library Folder `folder` is a file of; none when it is no
/// such file.
pub(crate) fn placed_owner(
    c: &Connection,
    folder: i64,
    path: &str,
) -> Result<Option<(i64, String)>> {
    Ok(c.query_row(
        "SELECT source_set_id, game FROM placed_files WHERE folder_id = ?1 AND path = ?2",
        params![folder, path],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?)
}

/// The Game the Placed Game's file `path` in Library Folder `folder` is a file of; none when it is no such file.
pub(crate) fn placed_game_of(c: &Connection, folder: i64, path: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT game FROM placed_files WHERE folder_id = ?1 AND path = ?2",
        params![folder, path],
        |r| r.get(0),
    )
    .optional()?)
}

/// Forgets the Placed Game's file `path` in Library Folder `folder`, which a Repair moved into its Source Set's kept
/// files. The Game is no longer placed once it has no file left.
pub(crate) fn forget_placed(tx: &Transaction, folder: i64, path: &str) -> Result<()> {
    let found: Option<(i64, String)> = tx
        .query_row(
            "SELECT source_set_id, game FROM placed_files WHERE folder_id = ?1 AND path = ?2",
            params![folder, path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((set, game)) = found else {
        return Ok(());
    };
    tx.execute(
        "DELETE FROM placed_files WHERE folder_id = ?1 AND path = ?2",
        params![folder, path],
    )?;
    // A file no longer placed needs no review as one.
    clear_review_at(
        tx,
        set,
        &stage_select_api::storage::placed_path(folder, path),
    )?;
    drop_unplaced(tx, set, &game)
}

/// Forgets that Source Set `set`'s Game `game` is placed once no file of it is.
fn drop_unplaced(tx: &Transaction, set: i64, game: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM placed_games WHERE source_set_id = ?1 AND game = ?2
         AND NOT EXISTS (SELECT 1 FROM placed_files f WHERE f.source_set_id = ?1 AND f.game = ?2)",
        params![set, game],
    )?;
    Ok(())
}

/// The Library Folder `rel` in the Root `root`, holding Placed Games. A folder through a symlink is left for the walk
/// that opens it, never following one, to report its files Unreadable. One that is otherwise not there, as when its
/// share is unmounted, refuses the Audit, so that its Placed Games never read Missing for it; unless it was `deleted`
/// ([`crate::recreate::deleted`]), when the walk finds its files gone.
fn placed_folder(
    roots: &crate::roots::Roots,
    root: &str,
    rel: &str,
    deleted: bool,
) -> Result<Resolved> {
    let root_config = roots
        .root(root)
        .ok_or_else(|| Error::Refused(format!("no root named {root} is registered")))?;
    let beneath = resolve_beneath(root_config, rel, "a library folder's path")?;
    if beneath.no_symlink().is_ok() && !deleted {
        beneath.existing_dir().map_err(|e| {
            let why = match e {
                Error::Refused(why) => why,
                e => e.to_string(),
            };
            Error::Refused(format!(
                "library folder {} in root {root} holds placed games of this source set and can't be read: {why}",
                beneath.rel
            ))
        })?;
    }
    Ok(Resolved {
        root: root.to_owned(),
        path: beneath.configured(),
        rel: beneath.rel,
        canonical_root: beneath.canonical_root,
    })
}

impl Store {
    /// The Library Folders holding Source Set `set`'s Placed Games, each with its folder resolved in its Root and the
    /// paths of the Placed Games' files in it.
    pub(crate) fn placed_folders(&self, set: i64) -> Result<Vec<(i64, Resolved, Vec<String>)>> {
        let roots = &*self.roots();
        let files = self.read(|c| placed_files_of(c, set))?;
        let mut folders: Vec<(i64, Resolved, Vec<String>)> = Vec::new();
        for file in files {
            match folders.last_mut() {
                Some((folder, _, paths)) if *folder == file.library_folder => paths.push(file.path),
                _ => {
                    let (row, deleted) = self.read(|c| {
                        Ok((
                            folder_by_id(c, file.library_folder)?,
                            crate::recreate::deleted(c, roots, file.library_folder)?,
                        ))
                    })?;
                    let resolved = placed_folder(roots, &row.root, &row.path, deleted)?;
                    folders.push((file.library_folder, resolved, vec![file.path]));
                }
            }
        }
        Ok(folders)
    }

    /// The Library Folder holding the Placed Games of Source Set `name`, if any: see [`holding_folder`].
    pub fn holding_folder(&self, name: &str) -> Result<Option<i64>> {
        self.read(|c| holding_folder(c, set_by_name(c, name)?.id))
    }

    /// Names Library Folder `folder`, which must be registered and bound to Source Set `name`, as the one holding its
    /// Placed Games; `None` names none. Refused while a Build placing its Games, or returning them, is queued or
    /// running. Changes no file: Games placed in another folder stay there until its next Build returns them, and the
    /// next Build of the folder named places them once they are home.
    pub fn set_holding_folder(&self, name: &str, folder: Option<i64>) -> Result<()> {
        self.write(|tx| {
            let set = set_by_name(tx, name)?;
            if let Some(folder) = folder {
                let row = folder_by_id(tx, folder)?;
                row.check_registered()?;
                if row.source_set_id != set.id {
                    return Err(Error::Refused(format!(
                        "play library folder {}/{} is bound to source set {}, not {name}; only a folder bound to \
                         it can hold its games",
                        row.root, row.path, row.source_set
                    )));
                }
            }
            // A Build placing its Games goes on into the folder it was approved for: the choice waits for it.
            if let Some(why) = placing_build(tx, set.id)? {
                return Err(Error::Conflict(format!(
                    "the folder holding source set {name}'s games can't change now: {why}"
                )));
            }
            tx.execute(
                "UPDATE source_sets SET holding_folder_id = ?2 WHERE id = ?1",
                params![set.id, folder],
            )?;
            Ok(())
        })
    }

    /// The files of the Placed Games of Source Set `name`, by Library Folder and path.
    pub fn placed_files(&self, name: &str) -> Result<Vec<PlacedFile>> {
        self.read(|c| placed_files_of(c, set_by_name(c, name)?.id))
    }

    /// The files of the Placed Games that Library Folder `folder` holds now, by path: each its Game's only copy.
    pub fn folder_placed_files(&self, folder: i64) -> Result<Vec<PlacedFile>> {
        self.read(|c| {
            folder_by_id(c, folder)?;
            placed_files_in(c, folder)
        })
    }

    /// The Games of Source Set `name` that a Build found need review, by name.
    pub fn review_flags(&self, name: &str) -> Result<Vec<stage_select_api::report::ReviewFlag>> {
        self.read(|c| {
            let set = set_by_name(c, name)?.id;
            let mut stmt = c.prepare(
                "SELECT game, path, reason, build_id, raised_at FROM review_flags WHERE source_set_id = ?1
                 ORDER BY game",
            )?;
            let rows = stmt.query_map([set], |r| {
                Ok(stage_select_api::report::ReviewFlag {
                    game: r.get(0)?,
                    path: r.get(1)?,
                    reason: r.get(2)?,
                    build: r.get(3)?,
                    raised_at: r.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Records Source Set `name`'s Game `game` as placed in Library Folder `folder`, the one holding its Placed Games,
    /// as the files at `paths` there, each relative to it; each is read whole to record its SHA-256. Moves no file:
    /// the Game's files must already be there. What a Build that places a Game records once it has moved it; for
    /// tests until one does.
    #[doc(hidden)]
    pub fn record_placement(
        &self,
        name: &str,
        game: &str,
        folder: i64,
        paths: &[&str],
    ) -> Result<()> {
        let roots = &*self.roots();
        let (set, row) = self.read(|c| Ok((set_by_name(c, name)?, folder_by_id(c, folder)?)))?;
        row.check_registered()?;
        if paths.is_empty() {
            return Err(Error::Refused(format!(
                "{game}: a placed game has at least one file"
            )));
        }
        let dir = open_folder(roots, &row.root, &row.path).map_err(Error::Refused)?;
        let mut files = Vec::new();
        for path in paths {
            let rel = relative_path(path).map_err(|e| Error::Refused(format!("{path}: {e}")))?;
            if rel.split('/').any(is_reserved_name) {
                return Err(Error::Refused(format!(
                    "{path} is under a name Stage Select keeps its own work under"
                )));
            }
            files.push((rel.clone(), read(&dir, &rel)?));
        }
        self.write(|tx| {
            if holding_folder(tx, set.id)? != Some(folder) {
                return Err(Error::Refused(format!(
                    "play library folder {}/{} does not hold source set {name}'s placed games",
                    row.root, row.path
                )));
            }
            set_by_id(tx, set.id)?;
            tx.execute(
                "INSERT INTO placed_games (source_set_id, game, folder_id, placed_at) VALUES (?1, ?2, ?3, ?4)",
                params![set.id, game, folder, now()],
            )
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                    Error::Conflict(format!("{game} of source set {name} is already placed"))
                }
                e => e.into(),
            })?;
            for (path, (st, sha256)) in &files {
                let (file, identity) = (file_stat(st), Identity::of(st));
                tx.execute(
                    "INSERT INTO placed_files
                     (folder_id, path, source_set_id, game, size, mtime_ns, dev, ino, ctime_ns, sha256)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        folder,
                        path,
                        set.id,
                        game,
                        file.size as i64,
                        file.mtime_ns as i64,
                        identity.dev as i64,
                        identity.ino as i64,
                        ctime_ns(st) as i64,
                        sha256
                    ],
                )
                .map_err(|e| match e {
                    rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
                        Error::Conflict(format!("{path} is already a file of a placed game"))
                    }
                    e => e.into(),
                })?;
            }
            Ok(())
        })
    }
}

/// The regular file `rel` in `dir`, statted as it is, with the SHA-256 of all of it.
fn read(dir: &FolderDir, rel: &str) -> Result<(Stat, String)> {
    let io = |e: std::io::Error| Error::Io(format!("{}: {e}", dir.path().join(rel).display()));
    let file = dir.open_file(rel).map_err(io)?;
    let st = rustix::fs::fstat(&file).map_err(|e| io(e.into()))?;
    // Recorded for you, by no Job: no Job's meter counts it.
    let (sha256, _) = sha256_of(&file, &Tally::default()).map_err(io)?;
    Ok((st, sha256))
}

/// A Placed Game's file an Audit verified, every Entry of it Matched on Payload Evidence, whose record lacked what the
/// Audit proved: as it was recorded, and as the Audit read it, with the SHA-256 of all of it then.
pub(crate) struct Verified {
    was: PlacedFile,
    stamp: FileStamp,
    sha256: String,
}

/// Records each of `verified` as the Audit read it, while it is still recorded as it was.
pub(crate) fn refresh_verified(tx: &Transaction, verified: &[Verified]) -> Result<()> {
    for v in verified {
        restamp(
            tx,
            v.was.library_folder,
            &v.was.path,
            &v.was,
            (&v.stamp, &v.sha256),
        )?;
    }
    Ok(())
}

/// The ROMs the Build that placed Library Folder `folder`'s file `path` recorded it holding, from that Build's DAT
/// revision, and whether it is one of them loose: what it was placed as. None when nothing records it.
pub(crate) fn placed_as(
    c: &Connection,
    folder: i64,
    path: &str,
) -> Result<Option<(Vec<stage_select_api::build::ExpectedRom>, bool)>> {
    let row: Option<(String, bool)> = c
        .query_row(
            "SELECT roms, loose FROM built_files WHERE folder_id = ?1 AND target = ?2",
            params![folder, path],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(roms, loose)| {
        serde_json::from_str(&roms)
            .map(|roms| (roms, loose))
            .map_err(|e| Error::Io(e.to_string()))
    })
    .transpose()
}

/// The Library Folders holding Source Set `set`'s Placed Games, each opened where it is registered; none for one that
/// can't be.
pub(crate) type PlacedFolders = std::collections::HashMap<i64, Option<(FolderDir, String)>>;

impl Store {
    /// The Library Folders holding Source Set `set`'s Placed Games, opened, as [`PlacedFolders`] says.
    pub(crate) fn opened_placed_folders(&self, set: i64) -> Result<PlacedFolders> {
        let roots = &*self.roots();
        let placed = self.read(|c| placed_files_of(c, set))?;
        let mut out = PlacedFolders::new();
        for p in placed {
            if out.contains_key(&p.library_folder) {
                continue;
            }
            let row = self.read(|c| folder_by_id(c, p.library_folder))?;
            let dir = open_folder(roots, &row.root, &row.path).ok();
            out.insert(p.library_folder, dir.map(|d| (d, row.root)));
        }
        Ok(out)
    }
}

/// Whether the Placed Game's file `f` is gone from its Library Folder, as `folders` opened it, now: none of its name
/// there, nor anything that can't be statted.
pub(crate) fn gone(folders: &PlacedFolders, f: &PlacedFile) -> bool {
    folders
        .get(&f.library_folder)
        .and_then(Option::as_ref)
        .is_some_and(|(dir, _)| matches!(dir.stat(&f.path), Ok(None)))
}

/// Ends the Placement of each of Source Set `set`'s Placed Games that its Audit `audit`, which found `report`, found
/// back in the Source Set's own folder: none of its Placed files found where it was placed, neither read nor
/// unreadable, and still gone just before this records it, as `gone` says; and each of those files found in the Source
/// Set's folder as the Audit read it there, on Payload Evidence: a loose file of its recorded SHA-256, or every ROM it
/// was placed holding by its payload, with a SHA-1 or SHA-256 the DAT lists for it, an optional ROM or a Dependency's
/// as well as the Game's own. Each payload there stands for one file or ROM alone. The store changes, not the disk:
/// its Library Folder then sees the Game as not yet placed, and its next Build places it again, from those files. A
/// Game found in both places stays placed.
pub(crate) fn record_home(
    tx: &Transaction,
    (set, audit): (i64, i64),
    report: &stage_select_engine::Report,
    gone: &dyn Fn(&PlacedFile) -> bool,
) -> Result<()> {
    use stage_select_api::storage::placed_path;
    let mut games: std::collections::BTreeMap<String, Vec<PlacedFile>> = Default::default();
    for p in placed_files_of(tx, set)? {
        games.entry(p.game.clone()).or_default().push(p);
    }
    let mut stamped = tx.prepare("SELECT 1 FROM audit_stamps WHERE audit_id = ?1 AND path = ?2")?;
    let mut home: Option<Vec<HomePayload>> = None;
    for (_, files) in games {
        let mut placed_found = false;
        for f in &files {
            let path = placed_path(f.library_folder, &f.path);
            placed_found |= report.entries.iter().any(|e| e.path == path)
                || stamped.exists(params![audit, path])?;
        }
        if placed_found {
            continue;
        }
        let home = match &home {
            Some(home) => home,
            None => home.insert(home_payloads(tx, (set, audit), report)?),
        };
        // Each payload home stands for one file or ROM alone, so that the next Build has a source for each.
        let mut taken = vec![false; home.len()];
        let mut all_home = true;
        for f in &files {
            let roms = placed_as(tx, f.library_folder, &f.path)?.map(|(roms, _)| roms);
            all_home &= home_by_sha256(home, &mut taken, f)
                || roms.is_some_and(|roms| home_by_roms(home, &mut taken, &roms));
        }
        if all_home && files.iter().all(gone) {
            for f in &files {
                forget_placed(tx, f.library_folder, &f.path)?;
            }
        }
    }
    Ok(())
}

/// A payload an Audit read in its Source Set's own folder: its checksums, and whether they are of all of a loose file,
/// with no Header left out, so that its SHA-256 is the file's.
struct HomePayload {
    sums: stage_select_engine::payload::Checksums,
    whole: bool,
}

/// Whether the Placed file `f` is home by its own SHA-256, as recorded: a loose file read whole there with it, not yet
/// `taken`, which it then takes.
fn home_by_sha256(home: &[HomePayload], taken: &mut [bool], f: &PlacedFile) -> bool {
    let Some(sha256) = &f.sha256 else {
        return false;
    };
    take(home, taken, |p| {
        p.whole && p.sums.size == f.file.size && p.sums.sha256.eq_ignore_ascii_case(sha256)
    })
}

/// Whether every one of `roms`, each listed with a SHA-1 or SHA-256, is home: each by a payload of its own, not yet
/// `taken`, which they then take. Takes none when one isn't.
fn home_by_roms(
    home: &[HomePayload],
    taken: &mut [bool],
    roms: &[stage_select_api::build::ExpectedRom],
) -> bool {
    if roms.is_empty() || !roms.iter().all(crate::checks::identified) {
        return false;
    }
    let mut tentative = taken.to_vec();
    let all = roms.iter().all(|rom| {
        take(home, &mut tentative, |p| {
            stage_select_engine::build::matches(&p.sums, rom)
        })
    });
    if all {
        taken.copy_from_slice(&tentative);
    }
    all
}

/// Takes the first of `home` not yet `taken` that is `wanted`; whether there is one.
fn take(home: &[HomePayload], taken: &mut [bool], wanted: impl Fn(&HomePayload) -> bool) -> bool {
    match (0..home.len()).find(|&i| !taken[i] && wanted(&home[i])) {
        Some(i) => {
            taken[i] = true;
            true
        }
        None => false,
    }
}

/// Each payload Audit `audit` of Source Set `set`, which found `report`, read or reused in the Source Set's own
/// folder, on Payload Evidence: each read recorded at the stamp the Audit recorded for its file.
fn home_payloads(
    tx: &Transaction,
    (set, audit): (i64, i64),
    report: &stage_select_engine::Report,
) -> Result<Vec<HomePayload>> {
    use stage_select_api::storage::split_placed;
    let read: std::collections::HashSet<(&str, Option<&str>)> = report
        .entries
        .iter()
        .filter(|e| split_placed(&e.path).is_none())
        .filter(|e| {
            e.evidence
                .as_ref()
                .is_some_and(|ev| ev.level == stage_select_engine::EvidenceLevel::Payload)
        })
        .map(|e| (e.path.as_str(), e.member.as_deref()))
        .collect();
    let mut stmt = tx.prepare(
        "SELECT r.path, r.members FROM payload_reads r
         JOIN audit_stamps s ON s.audit_id = ?2 AND s.path = r.path AND s.unreadable = 0
          AND s.dev = r.dev AND s.ino = r.ino AND s.size = r.size AND s.mtime_ns = r.mtime_ns
          AND s.ctime_ns = r.ctime_ns
         WHERE r.source_set_id = ?1 AND r.disk_sha1 IS NULL",
    )?;
    let rows = stmt.query_map(params![set, audit], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (path, members) = row?;
        let members: crate::audits::MemberSums =
            serde_json::from_str(&members).map_err(|e| Error::Io(e.to_string()))?;
        out.extend(
            members
                .into_iter()
                .filter(|(member, _)| read.contains(&(path.as_str(), member.as_deref())))
                .map(|(member, sums)| HomePayload {
                    whole: member.is_none() && sums.header.is_none(),
                    sums,
                }),
        );
    }
    Ok(out)
}

/// Whether every one of `entries`, an Audit's Entries of one file, is Matched on Payload Evidence, for its Game or a
/// Dependency's, and there is one: a file the Audit read, and found holding ROMs the DAT lists.
pub(crate) fn read_matched(entries: &[&stage_select_engine::Entry]) -> bool {
    !entries.is_empty()
        && entries.iter().all(|e| {
            e.finding == stage_select_engine::Finding::Matched
                && e.evidence
                    .as_ref()
                    .is_some_and(|ev| ev.level == stage_select_engine::EvidenceLevel::Payload)
        })
}

/// The regular file `rel` in `dir` read whole, its payloads' checksums leaving out the Header `rule` finds, only while
/// it is stamped `stamp`, before and after; none when it isn't, or can't be read. What it reads is counted to `tally`.
fn probe_stamped(
    dir: &FolderDir,
    rel: &str,
    stamp: &FileStamp,
    rule: Option<stage_select_engine::HeaderRule>,
    tally: &Tally,
) -> Option<stage_select_engine::build::Probe> {
    let file = dir.open_file(rel).ok()?;
    let held = |file: &std::fs::File| {
        rustix::fs::fstat(file).is_ok_and(|st| stamp_of(&st) == *stamp)
            && dir
                .stat(rel)
                .ok()
                .flatten()
                .is_some_and(|st| stamp_of(&st) == *stamp)
    };
    if !held(&file) {
        return None;
    }
    let probe = stage_select_engine::build::probe_under(&file, rule, tally).ok()?;
    held(&file).then_some(probe)
}

impl Store {
    /// The Placed Games' files of Source Set `set` that its Audit `audit`, which found `entries`, verified, and whose
    /// records lack what it proved, as [`Verified`] says: what the Audit refreshes their Placements with, so that a
    /// change of metadata alone, which an Audit reads again, leaves no Placed file a check can't prove. Each is read
    /// again whole, only while it is still as the Audit read it, before and after, through the descriptor it is read
    /// by, counted to `tally`, so that the SHA-256 recorded is of the file as stamped. One whose stamp is still as
    /// recorded is the file placed, and its SHA-256 is recorded where none was. One whose stamp moved is proven as a
    /// check proves it ([`crate::checks::proven`]), against the ROMs it was placed as, not the Audit's DAT revision: a
    /// payload that matches is not enough, and a file whose other bytes changed stays as recorded, for a check to
    /// flag. A CHD's Placement is left to its checks.
    pub(crate) fn verified_placements(
        &self,
        (set, audit): (i64, i64),
        entries: &[stage_select_engine::Entry],
        folders: &PlacedFolders,
        tally: impl Fn(&str) -> Tally,
    ) -> Result<Vec<Verified>> {
        let placed = self.read(|c| placed_files_of(c, set))?;
        let mut verified = Vec::new();
        for was in placed.into_iter().filter(|p| !p.chd) {
            let path = stage_select_api::storage::placed_path(was.library_folder, &was.path);
            let of: Vec<&stage_select_engine::Entry> =
                entries.iter().filter(|e| e.path == path).collect();
            if !read_matched(&of) {
                continue;
            }
            let Some(stamp) = self.read(|c| stamp_at(c, "audit_stamps", audit, &path))? else {
                continue;
            };
            let recorded = FileStamp {
                dev: was.dev,
                ino: was.ino,
                size: was.file.size,
                mtime_ns: was.file.mtime_ns,
                ctime_ns: was.ctime_ns,
            };
            let unchanged = stamp == recorded;
            if unchanged && was.sha256.is_some() {
                continue;
            }
            let Some(Some((dir, root))) = folders.get(&was.library_folder) else {
                continue;
            };
            let roms = self.read(|c| placed_as(c, was.library_folder, &was.path))?;
            let placed_as = roms.as_ref().map(|(roms, loose)| crate::checks::PlacedAs {
                roms,
                loose: *loose,
            });
            let tally = tally(root);
            let rule = placed_as.and_then(|p| p.header());
            let Some(probe) = probe_stamped(dir, &was.path, &stamp, rule, &tally) else {
                continue;
            };
            let proof = match unchanged {
                true => Ok(()),
                false => crate::checks::proven(&was, &probe, placed_as),
            };
            if proof.is_ok() {
                verified.push(Verified {
                    was,
                    stamp,
                    sha256: probe.sha256,
                });
            }
        }
        Ok(verified)
    }
}

/// The Library Folders an Audit of Source Set `set` reads besides its own folder, or is to: the one holding its
/// Placed Games, whether or not it holds one yet, and any other that holds one of them.
fn read_folders(c: &Connection, set: i64) -> Result<Vec<i64>> {
    let mut folders: Vec<i64> = c
        .prepare("SELECT DISTINCT folder_id FROM placed_games WHERE source_set_id = ?1")?
        .query_map([set], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if let Some(holding) = holding_folder(c, set)?
        && !folders.contains(&holding)
    {
        folders.push(holding);
    }
    Ok(folders)
}

/// The Build or cleanup Job of a Library Folder holding Source Set `set`'s Placed Games, or to hold them, that is
/// queued or running: it may place them, which changes the Source Set's folder, or change the files placed there.
fn holding_build(c: &Connection, set: i64) -> Result<Option<i64>> {
    for folder in read_folders(c, set)? {
        let job: Option<i64> = c
            .query_row(
                "SELECT id FROM jobs WHERE library_folder_id = ?1 AND kind = 'build'
                 AND state IN ('queued', 'running')",
                [folder],
                |r| r.get(0),
            )
            .optional()?;
        if job.is_some() {
            return Ok(job);
        }
    }
    Ok(None)
}

/// Refuses to start an Audit of Source Set `set_name` (`set`) while a Build placing its Games, or a Build or cleanup of
/// a Library Folder holding its Placed Games, is queued or running: it would change files the Audit reads. Called in the transaction that
/// queues or starts the Audit.
pub(crate) fn check_no_holding_build(c: &Connection, set: i64, set_name: &str) -> Result<()> {
    // A Build placing its Games changes the Source Set's folder, whichever folder holds its Games now.
    if let Some(why) = placing_build(c, set)? {
        return Err(Error::Conflict(format!(
            "source set {set_name} can't be audited now: {why}"
        )));
    }
    match holding_build(c, set)? {
        Some(job) => Err(Error::Conflict(format!(
            "build job {job} of the play library folder holding source set {set_name}'s placed games is queued \
             or running; audit the source set once it ends"
        ))),
        None => Ok(()),
    }
}

/// Whether the plan `p` places Games or returns them to their Source Set's folder, so that carrying it out changes
/// the Source Set.
const CHANGES_SET: &str = "(EXISTS (SELECT 1 FROM json_each(p.content, '$.items')
                                WHERE json_extract(value, '$.kind') = 'place')
          OR coalesce(json_array_length(p.content, '$.returns'), 0) > 0)";

/// Whether the Build `b` committed a unit that renames a Placed Game where it is placed: an item of a plan that is
/// not a cleanup records the name its file is renamed from.
const RENAMED: &str = "(json_type(p.content, '$.cleanup') IS NULL
          AND EXISTS (SELECT 1 FROM build_items i
                      WHERE i.build_id = b.id AND i.kind <> 'remove' AND i.origin IS NOT NULL))";

/// Why nothing else may change Source Set `set`'s folder now, when a Build whose plan places its Games, or returns
/// them home, is queued or running, or one that places, returns or renames them stopped and is not yet recovered:
/// the Source Set is locked as for a repair.
pub(crate) fn placing_build(c: &Connection, set: i64) -> Result<Option<String>> {
    let job: Option<i64> = c
        .query_row(
            &format!(
                "SELECT j.id FROM jobs j
             JOIN library_folders f ON f.id = j.library_folder_id
             JOIN plans p ON p.id = j.plan_id
             WHERE f.source_set_id = ?1 AND j.kind = 'build' AND j.state IN ('queued', 'running')
               AND {CHANGES_SET}"
            ),
            [set],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(job) = job {
        return Ok(Some(format!(
            "build job {job} places the source set's games, or returns them, and is queued or running; try again \
             once it ends"
        )));
    }
    unfinished_placing(c, set)
}

/// Why nothing may read or change Source Set `set`'s Placed Games now, when a Build that places them, returns them
/// home, or renames them where they are placed stopped part way and is not yet recovered.
pub(crate) fn unfinished_placing(c: &Connection, set: i64) -> Result<Option<String>> {
    unfinished_placing_by(c, "f.source_set_id", set)
}

/// As [`unfinished_placing`], for a Build of Library Folder `folder`.
pub(crate) fn unfinished_placing_in(c: &Connection, folder: i64) -> Result<Option<String>> {
    unfinished_placing_by(c, "b.folder_id", folder)
}

fn unfinished_placing_by(c: &Connection, column: &str, id: i64) -> Result<Option<String>> {
    // One that stopped part way, until recovery finishes it: its Games may be part moved. So may a Placed Game it
    // renames where it is placed: once the unit renaming it commits, its records name its new files, which recovery
    // puts there.
    let build: Option<(i64, Option<String>)> = c
        .query_row(
            &format!(
                "SELECT b.id, b.recovery_error FROM builds b
             JOIN library_folders f ON f.id = b.folder_id
             JOIN plans p ON p.id = b.plan_id
             WHERE {column} = ?1 AND b.cleaned_at IS NULL
               AND ({CHANGES_SET} OR {RENAMED})"
            ),
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(build.map(|(build, why)| match why {
        Some(why) => format!(
            "build {build}, which places the source set's games, returns them or renames them where they are placed, \
             is unfinished: {why}"
        ),
        None => format!(
            "build {build}, which places the source set's games, returns them or renames them where they are placed, \
             is unfinished; the service finishes it when it next starts"
        ),
    }))
}

/// Refuses to queue a Build or cleanup of Library Folder `folder` while it holds, or is to hold, the Placed Games of
/// a Source Set an Audit is queued for or reading: it would change files the Audit reads. Called in the transaction
/// that queues the Build.
pub(crate) fn check_no_audit_reading(c: &Connection, folder: i64) -> Result<()> {
    let set: i64 = c.query_row(
        "SELECT source_set_id FROM library_folders WHERE id = ?1",
        [folder],
        |r| r.get(0),
    )?;
    if !read_folders(c, set)?.contains(&folder) {
        return Ok(());
    }
    let audit: Option<String> = c
        .query_row(
            "SELECT 'audit job ' || id || ' of source set ' || (SELECT name FROM source_sets WHERE id = ?1)
             FROM jobs WHERE source_set_id = ?1 AND kind = 'audit' AND state IN ('queued', 'running')
             UNION ALL
             SELECT 'audit ' || id || ' of source set ' || (SELECT name FROM source_sets WHERE id = ?1)
             FROM audits WHERE source_set_id = ?1 AND status = 'running'
             LIMIT 1",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    match audit {
        Some(audit) => Err(Error::Conflict(format!(
            "{audit}, whose placed games this folder holds, is queued or running; build once it ends"
        ))),
        None => Ok(()),
    }
}

/// Records, in Source Set `set`'s Audit `audit`, that its file `from`, found as `was`, is now its Placed Game's file
/// `to`, as Audits name it ([`stage_select_api::storage::placed_path`]): moved by a Build that didn't change it,
/// renamed or copied and read back. Its Entries follow it with their Evidence. Statted as `now`, known to be the file
/// as moved, its stamps follow it ([`carry_stamps`]), and so does the payload read an Incremental Audit reuses, but only
/// while it was of the file as `was` found it. With `now` unknown, as when recovery finds a rename done after a stop,
/// its stamps and payload read are forgotten, so that it looks changed until it is audited again.
pub(crate) fn moved_entries(
    tx: &Transaction,
    (set, audit): (i64, i64),
    from: &str,
    to: &str,
    was: &stage_select_api::build::PlacedOriginal,
    now: Option<&Stat>,
) -> Result<()> {
    tx.execute(
        "UPDATE audit_entries SET path = ?3 WHERE audit_id = ?1 AND path = ?2",
        params![audit, from, to],
    )?;
    crate::audits::forget_content_sha256(tx, audit)?;
    let Some(now) = now else {
        tx.execute(
            "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
            params![set, from],
        )?;
        return carry_stamps(tx, audit, &[(from, original_stamp(was))], &[(to, None)]);
    };
    let (file, identity) = (file_stat(now), Identity::of(now));
    tx.execute(
        "UPDATE OR REPLACE payload_reads SET path = ?8, dev = ?9, ino = ?10, size = ?11, mtime_ns = ?12, ctime_ns = ?13
         WHERE source_set_id = ?1 AND path = ?2 AND dev = ?3 AND ino = ?4 AND size = ?5 AND mtime_ns = ?6
           AND ctime_ns = ?7",
        params![
            set,
            from,
            was.identity.dev as i64,
            was.identity.ino as i64,
            was.file.size as i64,
            was.file.mtime_ns as i64,
            was.ctime_ns as i64,
            to,
            identity.dev as i64,
            identity.ino as i64,
            file.size as i64,
            file.mtime_ns as i64,
            ctime_ns(now) as i64
        ],
    )?;
    tx.execute(
        "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
        params![set, from],
    )?;
    // The same bytes, so whether it is TorrentZip follows its stamp, where its stamp follows it (#525).
    let torrentzip: Option<bool> = tx
        .query_row(
            "SELECT torrentzip FROM audit_stamps WHERE audit_id = ?1 AND path = ?2 AND unreadable = 0",
            params![audit, from],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    carry_stamps(
        tx,
        audit,
        &[(from, original_stamp(was))],
        &[(to, Some(now))],
    )?;
    tx.execute(
        "UPDATE audit_stamps SET torrentzip = ?3 WHERE audit_id = ?1 AND path = ?2 AND unreadable = 0",
        params![audit, to, torrentzip],
    )?;
    Ok(())
}

/// For each of `placed`, Source Set `set`'s Placed files, by its path in its Library Folder: the path in the Source
/// Set's own folder where the Source Set's latest Audit stamped a file of its recorded device and inode, if any. A
/// store lookup: nothing is walked.
pub(crate) fn stamped_home(
    c: &Connection,
    set: i64,
    placed: &[PlacedFile],
) -> Result<std::collections::HashMap<String, String>> {
    let mut out = std::collections::HashMap::new();
    if placed.is_empty() {
        return Ok(out);
    }
    let Some(audit) = c
        .query_row(
            "SELECT id FROM audits WHERE source_set_id = ?1 AND status = 'finished'
             ORDER BY finish_seq DESC LIMIT 1",
            [set],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(out);
    };
    let mut stmt = c.prepare(
        "SELECT dev, ino, path FROM audit_stamps
         WHERE audit_id = ?1 AND unreadable = 0 AND path NOT LIKE '.stage-select/%'
         ORDER BY path DESC",
    )?;
    // By identity, the first path of each, as later rows overwrite earlier.
    let by_identity: std::collections::HashMap<(i64, i64), String> = stmt
        .query_map([audit], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for p in placed {
        if let Some(at) = by_identity.get(&(p.dev as i64, p.ino as i64)) {
            out.insert(p.path.clone(), at.clone());
        }
    }
    Ok(out)
}

/// The SHA-256 of all of Source Set `set`'s file `path` that its Audits verified, read while it was stamped `was`:
/// known only where that read was of the whole file, a loose file with no Header left out. A ZIP's read is of its
/// members, which say nothing of the SHA-256 of the archive that holds them.
pub(crate) fn audited_sha256(
    c: &Connection,
    set: i64,
    path: &str,
    was: &FileStamp,
) -> Result<Option<String>> {
    let members: Option<String> = c
        .query_row(
            "SELECT members FROM payload_reads
             WHERE source_set_id = ?1 AND path = ?2 AND dev = ?3 AND ino = ?4 AND size = ?5 AND mtime_ns = ?6
               AND ctime_ns = ?7 AND disk_sha1 IS NULL",
            params![
                set,
                path,
                was.dev as i64,
                was.ino as i64,
                was.size as i64,
                was.mtime_ns as i64,
                was.ctime_ns as i64
            ],
            |r| r.get(0),
        )
        .optional()?;
    let Some(members) = members else {
        return Ok(None);
    };
    let members: crate::audits::MemberSums =
        serde_json::from_str(&members).map_err(|e| Error::Io(e.to_string()))?;
    Ok(match members.as_slice() {
        [(None, sums)] if sums.header.is_none() && sums.size == was.size => {
            Some(sums.sha256.clone())
        }
        _ => None,
    })
}

/// A file's stamp, as statted as `st`.
pub(crate) fn stamp_of(st: &Stat) -> FileStamp {
    let (file, identity) = (file_stat(st), Identity::of(st));
    FileStamp {
        dev: identity.dev,
        ino: identity.ino,
        size: file.size,
        mtime_ns: file.mtime_ns,
        ctime_ns: ctime_ns(st),
    }
}

/// The stamp of a Source Set's file a placement consumes, as its plan found it.
pub(crate) fn original_stamp(o: &stage_select_api::build::PlacedOriginal) -> FileStamp {
    FileStamp {
        dev: o.identity.dev,
        ino: o.identity.ino,
        size: o.file.size,
        mtime_ns: o.file.mtime_ns,
        ctime_ns: o.ctime_ns,
    }
}

/// How an Audit stamped a file, by the weakest of several: not at all, or not as a Build found it; by a quick
/// inventory's claim; or by reading it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stamped {
    No,
    Claim,
    Read,
}

/// The stamp Audit `audit` recorded of the file at `path` in `table`, if any.
fn stamp_at(c: &Connection, table: &str, audit: i64, path: &str) -> Result<Option<FileStamp>> {
    let unreadable = match table {
        "audit_stamps" => " AND unreadable = 0",
        _ => "",
    };
    Ok(c.query_row(
        &format!(
            "SELECT dev, ino, size, mtime_ns, ctime_ns FROM {table} WHERE audit_id = ?1 AND path = ?2{unreadable}"
        ),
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

/// Carries Audit `audit`'s stamps of the files `from`, each as the Build found it, over to the files `to` it moved,
/// copied or wrote them as, each statted as the Build found it holding what it was to hold: so that a stat walk finds
/// them as the Audit's, unchanged, and finds a later edit. One not known to hold it, `None`, gets no stamp, and looks
/// changed until it is audited again. The stamps of `from`, no longer there, are forgotten.
fn carry_stamps(
    tx: &Transaction,
    audit: i64,
    from: &[(&str, FileStamp)],
    to: &[(&str, Option<&Stat>)],
) -> Result<()> {
    let stamped = stamped(tx, audit, from)?;
    forget_stamps(tx, audit, from.iter().map(|(path, _)| *path))?;
    for (path, now) in to {
        match now {
            Some(now) => stamp(tx, audit, path, now, stamped)?,
            None => forget_stamps(tx, audit, [*path])?,
        }
    }
    Ok(())
}

/// How Audit `audit` stamped every file of `from`, each as a Build found it: by reading each, by claiming or reading
/// each, or else not.
fn stamped(c: &Connection, audit: i64, from: &[(&str, FileStamp)]) -> Result<Stamped> {
    let mut stamped = match from {
        [] => Stamped::No,
        _ => Stamped::Read,
    };
    for (path, found) in from {
        // A read's stamp wins over a claim's, as a stat walk compares them.
        let was = match stamp_at(c, "audit_stamps", audit, path)? {
            Some(read) => (read == *found).then_some(Stamped::Read),
            None => stamp_at(c, "audit_claim_stamps", audit, path)?
                .and_then(|claim| (claim == *found).then_some(Stamped::Claim)),
        };
        stamped = stamped.min(was.unwrap_or(Stamped::No));
    }
    Ok(stamped)
}

/// Forgets every stamp Audit `audit` recorded of the files at `paths`.
fn forget_stamps<'p>(
    tx: &Transaction,
    audit: i64,
    paths: impl IntoIterator<Item = &'p str>,
) -> Result<()> {
    for path in paths {
        for table in ["audit_stamps", "audit_claim_stamps"] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE audit_id = ?1 AND path = ?2"),
                params![audit, path],
            )?;
        }
    }
    Ok(())
}

/// Records, as Audit `audit`'s, the file at `path` statted as `now`, stamped as `stamped`: as read, as claimed, or,
/// with no stamp, as a file that looks changed until the next Audit, as what it was written from did.
fn stamp(tx: &Transaction, audit: i64, path: &str, now: &Stat, stamped: Stamped) -> Result<()> {
    forget_stamps(tx, audit, [path])?;
    let insert = match stamped {
        Stamped::No => return Ok(()),
        Stamped::Claim => {
            "INSERT INTO audit_claim_stamps (audit_id, path, dev, ino, size, mtime_ns, ctime_ns)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
        }
        Stamped::Read => {
            "INSERT INTO audit_stamps (audit_id, path, unreadable, dev, ino, size, mtime_ns, ctime_ns)
             VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7)"
        }
    };
    let st = stamp_of(now);
    tx.execute(
        insert,
        params![
            audit,
            path,
            st.dev as i64,
            st.ino as i64,
            st.size as i64,
            st.mtime_ns as i64,
            st.ctime_ns as i64
        ],
    )?;
    Ok(())
}

/// A placed file whose Entries [`rewritten_entries`] or [`converted_entries`] writes: its path as an Audit names it,
/// the ROMs of `game` it holds, as members of an archive or, `loose`, as the file itself, and for each ROM the Source
/// Set's Entry it was written from, none for a file the plan keeps as it is.
pub(crate) struct Rewritten<'a> {
    pub path: &'a str,
    pub game: &'a str,
    pub roms: &'a [stage_select_api::build::ExpectedRom],
    pub sources: &'a [stage_select_api::build::PlanSource],
    pub loose: bool,
}

/// An Entry a file written from other files' Entries gets: one for each ROM it holds, with the ROMs of the Entry it was
/// written from that the file's Game lists ([`carried_roms`]), and that Entry's Evidence. A self-contained ZIP of an
/// Arcade DAT's Game holds its parent's, BIOS's and devices' ROMs too (ADR 0026), which its Audit found under those
/// Games.
pub(crate) struct Carried {
    path: String,
    member: Option<String>,
    roms: Vec<stage_select_api::report::RomRef>,
    evidence: stage_select_api::report::Evidence,
}

/// Audit `audit`'s Entries of the file at `path`, in order.
fn entries_at(
    c: &Connection,
    audit: i64,
    path: &str,
) -> Result<Vec<stage_select_api::report::Entry>> {
    let mut stmt = c.prepare(&format!(
        "SELECT {} FROM audit_entries WHERE audit_id = ?1 AND path = ?2 ORDER BY seq",
        crate::audits::ENTRY_COLUMNS
    ))?;
    let mut rows = stmt.query(params![audit, path])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(crate::audits::entry_from_row(row)?);
    }
    Ok(out)
}

/// What an Entry carried from `roms`, those an Entry written from lists, lists in Game `game`'s file: those of `roms`
/// that are `game`'s, as it Counts Towards those, never another Game's in its file (ADR 0017's amendment of
/// 2026-12-07); or, when none is, `roms` as written, which tell its payload until an Audit reads the file. So an Entry
/// of a BIOS's ZIP, which Counts Towards the BIOS's ROM of every Game on it, gives each Game's file that Game's alone.
fn carried_roms(
    roms: &[stage_select_api::report::RomRef],
    game: &str,
) -> Vec<stage_select_api::report::RomRef> {
    let own: Vec<_> = roms.iter().filter(|r| r.game == game).cloned().collect();
    match own.is_empty() {
        true => roms.to_vec(),
        false => own,
    }
}

/// The Entries Game `game`'s file at `path` gets, one for each of its ROMs `roms`, as a member unless `loose`: each
/// carried from the matched Entry of `was` that its source in `sources` names, at the path `at` gives the source's,
/// listing what [`carried_roms`] gives; or the first ROM with no such Entry, or none with Evidence.
fn carry<'r>(
    was: &[stage_select_api::report::Entry],
    game: &str,
    (path, loose): (&str, bool),
    roms: &'r [stage_select_api::build::ExpectedRom],
    sources: &[stage_select_api::build::PlanSource],
    at: impl Fn(&str) -> String,
) -> std::result::Result<Vec<Carried>, &'r str> {
    let mut out = Vec::new();
    for rom in roms {
        let entry = sources.iter().find(|s| s.rom == rom.name).and_then(|s| {
            let source = at(&s.path);
            // A Matched Entry's payload matched the ROMs with its name, whichever of them it lists.
            was.iter().find(|e| {
                e.path == source
                    && e.member == s.member
                    && e.finding == stage_select_api::report::Finding::Matched
            })
        });
        let Some((e, evidence)) = entry.and_then(|e| Some((e, e.evidence.clone()?))) else {
            return Err(&rom.name);
        };
        out.push(Carried {
            path: path.to_owned(),
            member: (!loose).then(|| rom.name.clone()),
            roms: carried_roms(&e.roms, game),
            evidence,
        });
    }
    Ok(out)
}

/// The Entries the files `to` of a Placed Game get once it is converted where it is placed from its placed files
/// `from`, in Audit `audit`: one for each ROM of each, carried from the matched Entry of `from` its source names, as
/// [`rewritten`] carries them. A file with no sources, one the plan keeps as it is once a stopped Build put it in place,
/// carries each ROM from the matched Entry of `from` that holds a ROM of its Game by that name. None when one ROM's
/// Entry can't be carried over.
fn converted(
    c: &Connection,
    audit: i64,
    from: &[&str],
    to: &[Rewritten],
) -> Result<Option<Vec<Carried>>> {
    let mut was = Vec::new();
    for path in from {
        was.extend(entries_at(c, audit, path)?);
    }
    let mut out = Vec::new();
    for t in to {
        if !t.sources.is_empty() {
            match carry(
                &was,
                t.game,
                (t.path, t.loose),
                t.roms,
                t.sources,
                str::to_owned,
            ) {
                Ok(carried) => out.extend(carried),
                Err(_) => return Ok(None),
            }
            continue;
        }
        for rom in t.roms {
            // The Placed Game's file is its own, so a Matched Entry of it Counts Towards the Game's ROM it is named
            // for: what it lists says so without asking the DAT.
            let held = was.iter().find_map(|e| {
                let holds = e.finding == stage_select_api::report::Finding::Matched
                    && (e.roms.iter()).any(|r| r.name == rom.name && r.game == t.game);
                Some((e, e.evidence.clone().filter(|_| holds)?))
            });
            let Some((e, evidence)) = held else {
                return Ok(None);
            };
            out.push(Carried {
                path: t.path.to_owned(),
                member: (!t.loose).then(|| rom.name.clone()),
                roms: carried_roms(&e.roms, t.game),
                evidence,
            });
        }
    }
    Ok(Some(out))
}

/// Writes `carried` into Audit `audit`, after its last Entry.
fn insert_carried(tx: &Transaction, audit: i64, carried: &[Carried]) -> Result<()> {
    use stage_select_api::report::Finding;
    let next: i64 = tx.query_row(
        "SELECT coalesce(max(seq), -1) + 1 FROM audit_entries WHERE audit_id = ?1",
        [audit],
        |r| r.get(0),
    )?;
    for (seq, c) in (next..).zip(carried) {
        let roms = serde_json::to_string(&c.roms).map_err(|e| Error::Io(e.to_string()))?;
        tx.execute(
            "INSERT INTO audit_entries (audit_id, seq, path, member, finding, roms, named_game, named_rom,
                                        evidence_level, algorithms, reason, read_at, reused, header_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7, ?8, NULL, ?9, 0, ?10)",
            params![
                audit,
                seq,
                c.path,
                c.member,
                Finding::Matched.as_str(),
                roms,
                c.evidence.level.as_str(),
                c.evidence.algorithms.join(","),
                c.evidence.read_at.map(|at| at.to_string()),
                c.evidence.header.map(|h| h.bytes as i64)
            ],
        )?;
    }
    Ok(())
}

/// The Entries Audit `audit` gets for the files `to`, written from its files `from` ([`rewritten_entries`]); or why
/// one ROM's Entry can't be carried over.
pub(crate) fn rewritten(
    c: &Connection,
    audit: i64,
    from: &[&str],
    to: &[Rewritten],
) -> Result<std::result::Result<Vec<Carried>, String>> {
    let mut was = Vec::new();
    for path in from {
        was.extend(entries_at(c, audit, path)?);
    }
    let mut out = Vec::new();
    for t in to {
        match carry(
            &was,
            t.game,
            (t.path, t.loose),
            t.roms,
            t.sources,
            str::to_owned,
        ) {
            Ok(carried) => out.extend(carried),
            Err(rom) => {
                return Ok(Err(format!(
                    "{}: the audit has no evidence for {rom} to carry over",
                    t.game
                )));
            }
        }
    }
    Ok(Ok(out))
}

/// Records, in Source Set `set`'s Audit `audit`, that its Game `game`'s files `from`, as the plan found them, were
/// converted into, or are stood in for by, its Placed Game's file `to`, statted as `now`, holding `roms` loose or as a
/// TorrentZip and checked to hold exactly them: each ROM's Entry is now of `to`, with the ROMs and the Evidence of the
/// Entry it was written from, and the payload reads of `from` are forgotten, so that an Incremental Audit reads `to`.
/// The stamps of `from` wait, and `to` has none, until [`checked_rewrites`] finds what `to` holds. A ROM whose Entry can't be carried over fails it, changing
/// nothing: [`rewritten`] says so before anything is placed.
pub(crate) fn rewritten_entries(
    tx: &Transaction,
    (set, audit): (i64, i64),
    from: &[&stage_select_api::build::PlacedOriginal],
    to: &[Rewritten],
) -> Result<()> {
    let paths: Vec<&str> = from.iter().map(|o| o.path.as_str()).collect();
    let carried = rewritten(tx, audit, &paths, to)?.map_err(Error::Io)?;
    write_rewritten(tx, (set, audit), &paths, to, &carried)
}

/// Records, in Source Set `set`'s Audit `audit`, that its Placed Game's files `from` were converted where they are
/// placed into its files `to`: each ROM's Entry is now of the file of `to` that holds it, with the ROMs and the
/// Evidence of the Entry it was written from ([`converted`]), and `from`'s Entries and payload reads are forgotten.
/// Neither `from` nor `to` keeps a stamp, as nothing carries `from`'s on, so that an Incremental Audit reads `to`.
/// When one ROM's Entry can't be carried over, `from`'s Entries are forgotten all the same and `to` gets none: the
/// Audit no longer names a file that is going, and the next Audit finds the Game where it is placed.
pub(crate) fn converted_entries(
    tx: &Transaction,
    (set, audit): (i64, i64),
    from: &[&str],
    to: &[Rewritten],
) -> Result<()> {
    let carried = converted(tx, audit, from, to)?.unwrap_or_default();
    write_rewritten(tx, (set, audit), from, to, &carried)?;
    forget_stamps(tx, audit, from.iter().copied())
}

/// Replaces Audit `audit`'s Entries of the files `paths` with `carried`, of the files `to`, and forgets `paths`'
/// payload reads, `to`'s stamps and the Audit's content SHA-256s.
fn write_rewritten(
    tx: &Transaction,
    (set, audit): (i64, i64),
    paths: &[&str],
    to: &[Rewritten],
    carried: &[Carried],
) -> Result<()> {
    for path in paths {
        tx.execute(
            "DELETE FROM audit_entries WHERE audit_id = ?1 AND path = ?2",
            params![audit, path],
        )?;
        tx.execute(
            "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
            params![set, path],
        )?;
    }
    insert_carried(tx, audit, carried)?;
    crate::audits::forget_content_sha256(tx, audit)?;
    forget_stamps(tx, audit, to.iter().map(|t| t.path))
}

/// Whether Audit `audit` still keeps a stamp of one of the files `from` that [`rewritten_entries`] wrote others from,
/// for [`checked_rewrites`] to carry.
pub(crate) fn rewrites_unchecked(
    c: &Connection,
    audit: i64,
    from: &[&stage_select_api::build::PlacedOriginal],
) -> Result<bool> {
    for o in from {
        for table in ["audit_stamps", "audit_claim_stamps"] {
            if stamp_at(c, table, audit, &o.path)?.is_some() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Carries Audit `audit`'s stamps of the files `from` over to the files `to` [`rewritten_entries`] wrote from them
/// ([`carry_stamps`]): each statted as it was read back as what the Build wrote, or `None` when it no longer reads so.
pub(crate) fn checked_rewrites(
    tx: &Transaction,
    audit: i64,
    from: &[&stage_select_api::build::PlacedOriginal],
    to: &[(&str, Option<&Stat>)],
) -> Result<()> {
    let from: Vec<(&str, FileStamp)> = from
        .iter()
        .map(|o| (o.path.as_str(), original_stamp(o)))
        .collect();
    carry_stamps(tx, audit, &from, to)
}

/// The Entries Audit `audit` gets for each file the return `r` writes home from the ROMs of the release placed in
/// Library Folder `folder` ([`returned_entries`]); or why one ROM's Entry can't be carried home.
pub(crate) fn returned(
    c: &Connection,
    audit: i64,
    folder: i64,
    r: &stage_select_api::build::PlanReturn,
) -> Result<std::result::Result<Vec<Carried>, String>> {
    use stage_select_api::storage::placed_path;
    let mut was = Vec::new();
    for p in &r.placed {
        was.extend(entries_at(c, audit, &placed_path(folder, &p.path))?);
    }
    let mut out = Vec::new();
    for f in r.files.iter().filter(|f| f.from.is_none()) {
        let at = |path: &str| placed_path(folder, path);
        match carry(&was, &f.game, (&f.path, f.loose), &f.roms, &f.sources, at) {
            Ok(carried) => out.extend(carried),
            Err(rom) => {
                return Ok(Err(format!(
                    "{}: the latest audit has no evidence for {rom} to carry home; audit the source set, then plan \
                     again",
                    f.game
                )));
            }
        }
    }
    Ok(Ok(out))
}

/// Records, in Source Set `set`'s Audit `audit`, that the release `r` placed in Library Folder `folder` is back in the
/// Source Set's folder as its files, statted as `now`: each file put home whole takes the Entries of the placed file it
/// is, with their Evidence; each written from the ROMs gets an Entry for each ROM, with the ROMs and the Evidence of the
/// placed Entry it was written from. Each takes the stamps of what it was put home from ([`carry_stamps`]). Every
/// other Entry, and every payload read, of the placed files is forgotten, so that an Incremental Audit reads the files
/// home. A ROM whose Entry can't be carried home fails it, changing nothing: [`returned`] says so before anything is
/// written.
pub(crate) fn returned_entries(
    tx: &Transaction,
    (set, audit): (i64, i64),
    folder: i64,
    r: &stage_select_api::build::PlanReturn,
    now: &[&Stat],
) -> Result<()> {
    use stage_select_api::storage::placed_path;
    let carried = returned(tx, audit, folder, r)?.map_err(Error::Io)?;
    let placed: Vec<(String, FileStamp)> = (r.placed.iter())
        .map(|p| {
            let stamp = FileStamp {
                dev: p.identity.dev,
                ino: p.identity.ino,
                size: p.file.size,
                mtime_ns: p.file.mtime_ns,
                ctime_ns: p.ctime_ns,
            };
            (placed_path(folder, &p.path), stamp)
        })
        .collect();
    let all: Vec<(&str, FileStamp)> = placed.iter().map(|(p, st)| (p.as_str(), *st)).collect();
    // Each file put home whole is stamped as its placed file was; each written from the ROMs, as the release's were.
    let mut stamps = Vec::new();
    for f in &r.files {
        let from = match &f.from {
            Some(whole) => {
                let whole = placed_path(folder, whole);
                all.iter().filter(|(p, _)| *p == whole).copied().collect()
            }
            None => all.clone(),
        };
        stamps.push(stamped(tx, audit, &from)?);
    }
    forget_stamps(tx, audit, all.iter().map(|(p, _)| *p))?;
    for ((f, now), stamped) in r.files.iter().zip(now).zip(stamps) {
        stamp(tx, audit, &f.path, now, stamped)?;
    }
    for f in &r.files {
        if let Some(whole) = &f.from {
            tx.execute(
                "UPDATE audit_entries SET path = ?3 WHERE audit_id = ?1 AND path = ?2",
                params![audit, placed_path(folder, whole), f.path],
            )?;
        }
    }
    for p in &r.placed {
        let path = placed_path(folder, &p.path);
        tx.execute(
            "DELETE FROM audit_entries WHERE audit_id = ?1 AND path = ?2",
            params![audit, path],
        )?;
        tx.execute(
            "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
            params![set, path],
        )?;
    }
    insert_carried(tx, audit, &carried)?;
    crate::audits::forget_content_sha256(tx, audit)
}

/// Flags Game `game` of Source Set `set` as needing review, raised by Build `build`, its placed file `path` as Audits
/// name it, and why: what a Build proved of it by extracting it. No Audit's verdict changes; the payload read an
/// Incremental Audit would reuse is forgotten, so that the next Audit reads the file again, and verifies it, or not.
pub(crate) fn raise_review(
    tx: &Transaction,
    (set, game): (i64, &str),
    path: &str,
    why: &str,
    build: i64,
) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO review_flags (source_set_id, game, path, reason, build_id, raised_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![set, game, path, why, build, now()],
    )?;
    tx.execute(
        "DELETE FROM payload_reads WHERE source_set_id = ?1 AND path = ?2",
        params![set, path],
    )?;
    Ok(())
}

/// The placed files of Source Set `set` flagged for review, as Audits name them.
pub(crate) fn reviewed_paths(tx: &Transaction, set: i64) -> Result<Vec<String>> {
    let mut stmt =
        tx.prepare("SELECT path FROM review_flags WHERE source_set_id = ?1 ORDER BY path")?;
    let paths = stmt
        .query_map([set], |r| r.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(paths)
}

/// Clears the review flag of Source Set `set`'s placed file `path`, as Audits name it.
pub(crate) fn clear_review_at(tx: &Transaction, set: i64, path: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM review_flags WHERE source_set_id = ?1 AND path = ?2",
        params![set, path],
    )?;
    Ok(())
}

/// Clears the review flag of each of `games` of Source Set `set`, once each was verified home.
pub(crate) fn clear_reviews<'a>(
    tx: &Transaction,
    set: i64,
    games: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    for game in games {
        tx.execute(
            "DELETE FROM review_flags WHERE source_set_id = ?1 AND game = ?2",
            params![set, game],
        )?;
    }
    Ok(())
}
