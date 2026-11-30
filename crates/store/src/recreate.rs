//! Recreating a Library Folder whose folder or marker is gone (#400): a plan the Operator approves by its digest,
//! confirming each Placed Game it abandons, carried out before the approval answers. It creates the folder and the
//! folders above it that are missing, forgets what the store recorded of the folder's files and Kept Files that are
//! gone from their paths, abandons each Placed Game whose only copy was lost there, and writes a new marker last. A
//! file there that isn't as recorded is not forgotten: the folder's check says what changed. With the marker back, it
//! recovers each Build left unrecovered, and gives one up only when nothing of it is left to settle. The registration,
//! its Removed Games and its Selection Profile stay, and the next Build writes the folder again. While a deletion of
//! its Kept Files is unfinished, it writes the marker alone, for that deletion's recovery to settle it.
//!
//! It refuses while the Root is missing, and where the folder would be made on another device than the one the store
//! recorded its files on, unless a folder between the Root and it, the Root included, is a mount point: both are how
//! a share that isn't mounted looks, and a folder made there would hide it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use stage_select_api::build::Marker;
use stage_select_api::lifecycle::{
    AbandonedFile, AbandonedGame, ApproveRecreation, RecreateGone, Recreation,
};

use crate::folder_dir::{FolderDir, Identity};
use crate::folders::{
    MARKER_LIMIT, MARKER_NEW, MarkerState, folder_by_id, read_marker, store_id, write_marker,
};
use crate::kept::generation_dir;
use crate::{Error, Result, Store, now};

/// What a Recreate does, as planned: what its digest binds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Content {
    folder: i64,
    root: String,
    path: String,
    generation: u64,
    gone: RecreateGone,
    creates: Vec<String>,
    /// The identity of the folder, or of the folder its missing part is created in.
    anchor: (i64, i64),
    built_files: Vec<String>,
    kept_files: Vec<i64>,
    builds: Vec<i64>,
    abandons: Vec<AbandonedGame>,
    /// The identity of a marker temp file left in the folder that is removed before anything else changes: one a
    /// Build of this store wrote, or one that holds no marker.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clears: Option<(i64, i64)>,
}

impl Content {
    fn digest(&self) -> String {
        stage_select_engine::sha256_hex(&serde_json::to_vec(self).expect("a recreation serializes"))
    }
}

/// What the store recorded of a Library Folder that a Recreate looks for there.
struct Recorded {
    /// Each built file, by name, with its device and inode.
    built: Vec<(String, Option<Identity>)>,
    /// Each kept file still kept, by id, with where it is kept and its identity.
    kept: Vec<(i64, String, Identity)>,
    /// Each Placed Game's file, by Source Set name, Game and path, with its identity.
    placed: Vec<(String, String, String, Identity)>,
    builds: Vec<i64>,
    /// Every device the store recorded a file of the folder on.
    devices: BTreeSet<u64>,
    /// What Builds and their recovery created in the folder, by name.
    temps: std::collections::HashMap<String, Identity>,
}

fn recorded(c: &Connection, folder: i64) -> Result<Recorded> {
    let mut stmt = c.prepare(
        "SELECT target, dev, ino FROM built_files WHERE folder_id = ?1 ORDER BY target",
    )?;
    let built = stmt
        .query_map([folder], |r| {
            let dev: Option<i64> = r.get(1)?;
            let ino: Option<i64> = r.get(2)?;
            Ok((
                r.get::<_, String>(0)?,
                dev.zip(ino).map(|(dev, ino)| Identity::from_sql(dev, ino)),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut stmt = c.prepare(
        "SELECT id, generation, kept_name, dev, ino FROM kept_files
         WHERE folder_id = ?1 AND state IN ('keeping', 'kept', 'restoring', 'deleting', 'quarantined')
         ORDER BY id",
    )?;
    let kept = stmt
        .query_map([folder], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                format!(
                    "{}/{}",
                    generation_dir(r.get::<_, i64>(1)? as u64),
                    r.get::<_, String>(2)?
                ),
                Identity::from_sql(r.get(3)?, r.get(4)?),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut stmt = c.prepare(
        "SELECT s.name, p.game, p.path, p.dev, p.ino FROM placed_files p
         JOIN source_sets s ON s.id = p.source_set_id
         WHERE p.folder_id = ?1 ORDER BY s.name, p.game, p.path",
    )?;
    let placed = stmt
        .query_map([folder], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                Identity::from_sql(r.get(3)?, r.get(4)?),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut stmt = c.prepare(
        "SELECT id FROM builds WHERE folder_id = ?1 AND cleaned_at IS NULL AND state IN ('failed', 'interrupted')
         ORDER BY id",
    )?;
    let builds = stmt
        .query_map([folder], |r| r.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let devices = built
        .iter()
        .filter_map(|(_, id)| id.map(|id| id.dev))
        .chain(kept.iter().map(|(_, _, id)| id.dev))
        .chain(placed.iter().map(|(.., id)| id.dev))
        .collect();
    Ok(Recorded {
        built,
        kept,
        placed,
        builds,
        devices,
        temps: crate::builds::temps(c, folder)?,
    })
}

/// Whether `name` is gone from `dir`, the folder if it is there: nothing is at its path. A file that is there but
/// isn't as recorded, as one put back or one on a share mounted again, is not gone, nor is one whose `lstat` fails:
/// the store keeps its record, for the folder's check to say what changed.
fn missing(dir: Option<&FolderDir>, name: &str) -> bool {
    dir.is_none_or(|dir| matches!(dir.stat(name), Ok(None)))
}

/// How many of the Placed Games whose files are `placed` lost a file in their folder, `dir`: every one when the folder
/// isn't there to look in.
pub(crate) fn lost_in(
    dir: Option<&FolderDir>,
    placed: &[stage_select_api::build::PlacedFile],
) -> u64 {
    placed
        .iter()
        .filter(|p| missing(dir, &p.path))
        .map(|p| p.game.as_str())
        .collect::<BTreeSet<_>>()
        .len() as u64
}

/// What a plan or a check says of `lost` Placed Games that lost their only copy in a folder: the two ways out.
pub(crate) fn lost_note(lost: u64) -> Option<String> {
    match lost {
        0 => None,
        1 => Some(
            "1 placed game lost its only copy here. Add it to an ingest folder and plan a repair, or recreate the \
             folder to give it up."
                .into(),
        ),
        n => Some(format!(
            "{n} placed games lost their only copy here. Add them to an ingest folder and plan a repair, or recreate \
             the folder to give them up."
        )),
    }
}

/// The identity of the marker temp file left in `dir`, a folder with no marker, if there is one Recreate may remove:
/// one a Build or its recovery created, by the identities in `temps`, or a file that holds no marker. Refused when
/// what is there is a marker Stage Select didn't leave, or not a file.
fn leftover_marker(
    dir: &FolderDir,
    temps: &std::collections::HashMap<String, Identity>,
) -> Result<Option<Identity>> {
    let refused = |what: &str| {
        Error::Refused(format!(
            "{}: {MARKER_NEW} is {what}, which no build of this store left there; move it out of the folder, then \
             plan again. Nothing was changed",
            dir.path().display()
        ))
    };
    let st = match dir.stat(MARKER_NEW) {
        Ok(None) => return Ok(None),
        Ok(Some(st)) => st,
        Err(e) => return Err(refused(&format!("there but can't be read ({e})"))),
    };
    let id = Identity::of(&st);
    if FolderDir::kind(&st) != rustix::fs::FileType::RegularFile {
        return Err(refused("not a file"));
    }
    if temps.get(MARKER_NEW) == Some(&id) {
        return Ok(Some(id));
    }
    match dir.read(MARKER_NEW, MARKER_LIMIT) {
        Ok(bytes) if serde_json::from_slice::<Marker>(&bytes).is_err() => Ok(Some(id)),
        Ok(_) => Err(refused("a marker")),
        Err(e) => Err(refused(&format!("there but can't be read ({e})"))),
    }
}

/// Why a Recreate is refused: the share looks unmounted, so check it is.
fn unmounted(what: String) -> Error {
    Error::Refused(format!(
        "{what}, as when its share isn't mounted; check that the share is mounted, then plan again. Nothing was \
         changed"
    ))
}

fn recreation_from(
    id: i64,
    content: &Content,
    (digest, created_at): (String, String),
    approval: (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ),
) -> Recreation {
    Recreation {
        id,
        folder: content.folder,
        root: content.root.clone(),
        path: content.path.clone(),
        gone: content.gone,
        creates: content.creates.clone(),
        built_files: content.built_files.clone(),
        kept_files: content.kept_files.clone(),
        builds: content.builds.clone(),
        abandons: content.abandons.clone(),
        digest,
        created_at,
        approved_by: approval.0,
        approved_at: approval.1,
        finished_at: approval.2,
        outcome: approval.3,
    }
}

fn recreation_by_id(c: &Connection, id: i64) -> Result<(Recreation, Content)> {
    let found = c
        .query_row(
            "SELECT content, digest, created_at, approved_by, approved_at, finished_at, outcome
             FROM library_folder_recreations WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    (r.get(1)?, r.get(2)?),
                    (r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?),
                ))
            },
        )
        .optional()?
        .ok_or_else(|| Error::NotFound(format!("no recreation {id} of a play library folder")))?;
    let content: Content = serde_json::from_str(&found.0)
        .map_err(|e| Error::Io(format!("recreation {id} can't be read: {e}")))?;
    Ok((recreation_from(id, &content, found.1, found.2), content))
}

fn insert(c: &Connection, content: &Content) -> Result<Recreation> {
    c.execute(
        "INSERT INTO library_folder_recreations (folder_id, content, digest, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            content.folder,
            serde_json::to_string(content).expect("a recreation serializes"),
            content.digest(),
            now()
        ],
    )?;
    Ok(recreation_by_id(c, c.last_insert_rowid())?.0)
}

fn finish(c: &Connection, id: i64, outcome: &str) -> Result<()> {
    c.execute(
        "UPDATE library_folder_recreations SET finished_at = ?2, outcome = ?3 WHERE id = ?1",
        params![id, now(), outcome],
    )?;
    Ok(())
}

/// Why nothing may change Library Folder `folder` now: a Job for it, or an approved deletion or move of it that isn't
/// finished. An unfinished kept-file deletion, which [`deleting`] names, leaves its marker alone to be recreated.
fn busy(c: &Connection, folder: i64) -> Result<Option<String>> {
    let job: Option<i64> = c
        .query_row(
            "SELECT id FROM jobs WHERE library_folder_id = ?1 AND state IN ('queued', 'running')",
            [folder],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(job) = job {
        return Ok(Some(format!(
            "job {job} is queued or running for it; wait for it to end"
        )));
    }
    if let Some(why) = crate::folder_deletion::unfinished(c, folder)? {
        return Ok(Some(why));
    }
    let unfinished: Option<String> = c
        .query_row(
            "SELECT 'its move to ' || to_path || ' is not finished' FROM library_folder_moves
             WHERE folder_id = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL",
            [folder],
            |r| r.get(0),
        )
        .optional()?;
    Ok(unfinished)
}

/// Why an approved deletion of Library Folder `folder`'s kept files isn't finished, if one isn't: its recovery needs
/// the folder's marker, so a Recreate then writes the marker and changes nothing else.
fn deleting(c: &Connection, folder: i64) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT 'deletion ' || id || ' of its kept files is not finished' FROM kept_deletions
         WHERE folder_id = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL",
        [folder],
        |r| r.get(0),
    )
    .optional()?)
}

impl Store {
    /// What recreating Library Folder `folder` would do now, or why it can't be recreated.
    fn recreation_content(&self, folder: i64) -> Result<Content> {
        let roots = &*self.roots();
        let (row, mut recorded, deleting) = self.read(|c| {
            let row = folder_by_id(c, folder)?;
            row.check_registered()?;
            if let Some(why) = busy(c, folder)? {
                return Err(Error::Conflict(format!(
                    "play library folder {folder} can't be recreated now: {why}"
                )));
            }
            Ok((row, recorded(c, folder)?, deleting(c, folder)?))
        })?;
        let root = roots.root(&row.root).ok_or_else(|| {
            Error::Refused(format!(
                "no root named {} is registered any more; nothing was changed",
                row.root
            ))
        })?;
        if !root.writable {
            return Err(Error::Refused(format!(
                "root {} is not writable; make it a library root in your roots to recreate the folder. Nothing was \
                 changed",
                row.root
            )));
        }
        let mut dir = FolderDir::open_in(root, "").map_err(|e| {
            unmounted(format!(
                "root {} is missing at {}: {e}",
                row.root,
                root.path.display()
            ))
        })?;
        // The device of each folder from the Root's parent down to the deepest folder of the path that is there.
        let device = |dir: &FolderDir| dir.device().map_err(|e| Error::Io(e.to_string()));
        let mut devices: Vec<u64> = (root.path.parent())
            .and_then(|parent| FolderDir::open(parent, "").ok())
            .and_then(|parent| parent.device().ok())
            .into_iter()
            .collect();
        devices.push(device(&dir)?);
        let mut creates = Vec::new();
        let mut at = String::new();
        for part in row.path.split('/') {
            at = match at.is_empty() {
                true => part.to_owned(),
                false => format!("{at}/{part}"),
            };
            if !creates.is_empty() {
                creates.push(at.clone());
                continue;
            }
            match dir.sub(part) {
                Ok(sub) => {
                    dir = sub;
                    devices.push(device(&dir)?);
                }
                Err(e) if e.kind() == ErrorKind::NotFound => creates.push(at.clone()),
                Err(e) => {
                    return Err(Error::Refused(format!(
                        "{e} (no part of a library folder's path inside its root may be a symlink); nothing was \
                         changed"
                    )));
                }
            }
        }
        let anchor = dir.identity().map_err(|e| Error::Io(e.to_string()))?;
        let gone = match creates.is_empty() {
            false => RecreateGone::Folder,
            true => match read_marker(&dir) {
                MarkerState::Absent => RecreateGone::Marker,
                MarkerState::Present(_) => {
                    return Err(Error::Refused(format!(
                        "{}: its .stage-select marker is there, so there is nothing to recreate; check the folder \
                         and plan a build instead",
                        dir.path().display()
                    )));
                }
                MarkerState::Unreadable(e) => {
                    return Err(Error::Refused(format!(
                        "{}: its .stage-select marker is there but can't be read ({e}); nothing was changed",
                        dir.path().display()
                    )));
                }
            },
        };
        // On another device than its files were on, the folder is accepted only where a filesystem is mounted
        // between the Root and it, the Root included: one mounted again, with a new device number. Where none is,
        // what is there is the filesystem below a share that isn't mounted.
        let remounted = devices.windows(2).any(|w| w[0] != w[1]);
        let on = *devices.last().expect("the root's device");
        if !recorded.devices.is_empty() && !recorded.devices.contains(&on) && !remounted {
            return Err(unmounted(format!(
                "{} is on another device than the one its files were on",
                dir.path().display()
            )));
        }
        if let Some(why) = deleting {
            if gone == RecreateGone::Folder {
                return Err(Error::Conflict(format!(
                    "play library folder {folder} can't be recreated now: {why}"
                )));
            }
            // Its marker alone is written back, for the deletion's recovery to settle it: nothing recorded is
            // forgotten, and no Build given up.
            recorded.built.clear();
            recorded.kept.clear();
            recorded.placed.clear();
            recorded.builds.clear();
        }
        // What is still there, as it was recorded, is kept; only a folder that is there is looked in.
        let folder_dir = creates.is_empty().then_some(&dir);
        let clears = match folder_dir {
            Some(dir) => leftover_marker(dir, &recorded.temps)?.map(Identity::to_sql),
            None => None,
        };
        let built_files = recorded
            .built
            .iter()
            .filter(|(name, ..)| missing(folder_dir, name))
            .map(|(name, ..)| name.clone())
            .collect();
        let kept_files = recorded
            .kept
            .iter()
            .filter(|(_, at, _)| missing(folder_dir, at))
            .map(|(id, ..)| *id)
            .collect();
        let mut games: BTreeMap<(String, String), Vec<AbandonedFile>> = BTreeMap::new();
        for (set, game, path, _) in &recorded.placed {
            games
                .entry((set.clone(), game.clone()))
                .or_default()
                .push(AbandonedFile {
                    there: !missing(folder_dir, path),
                    path: path.clone(),
                });
        }
        let abandons = games
            .into_iter()
            .filter(|(_, files)| files.iter().any(|f| !f.there))
            .map(|((source_set, game), files)| AbandonedGame {
                source_set,
                game,
                files,
            })
            .collect();
        Ok(Content {
            folder,
            root: row.root,
            path: row.path,
            generation: row.generation,
            gone,
            creates,
            anchor: anchor.to_sql(),
            built_files,
            kept_files,
            builds: recorded.builds,
            abandons,
            clears,
        })
    }

    /// Plans recreating Library Folder `folder`, whose folder or marker is gone. Nothing is changed until you approve
    /// it; it is refused while the folder and its marker are there, while its Root is missing, where the folder would
    /// be made on another device than its files were on with no mount point on the way, and while a marker temp file
    /// a Build didn't leave is there.
    pub fn plan_library_folder_recreation(&self, folder: i64) -> Result<Recreation> {
        let content = self.recreation_content(folder)?;
        self.write(|tx| insert(tx, &content))
    }

    /// The plan `id` to recreate a Library Folder.
    pub fn library_folder_recreation(&self, id: i64) -> Result<Recreation> {
        self.read(|c| Ok(recreation_by_id(c, id)?.0))
    }

    /// How many of the Placed Games whose files are `placed` lost their only copy in each Library Folder, by id, for
    /// each folder whose folder or marker is gone: every Game of a folder gone from its Root, and each Game missing a
    /// file of a folder with no marker. A folder that is there with its marker counts none here: its check says what
    /// it lacks.
    pub fn lost_placements(
        &self,
        placed: &[stage_select_api::build::PlacedFile],
    ) -> Result<BTreeMap<i64, u64>> {
        let mut by_folder: BTreeMap<i64, Vec<stage_select_api::build::PlacedFile>> =
            BTreeMap::new();
        for file in placed {
            by_folder
                .entry(file.library_folder)
                .or_default()
                .push(file.clone());
        }
        let roots = &*self.roots();
        let mut lost = BTreeMap::new();
        for (folder, files) in by_folder {
            let row = self.read(|c| folder_by_id(c, folder))?;
            let n = match (gone(roots, &row), roots.root(&row.root)) {
                (Some(RecreateGone::Folder), _) => lost_in(None, &files),
                (Some(RecreateGone::Marker), Some(root)) => {
                    match FolderDir::open_in(root, &row.path) {
                        Ok(dir) => lost_in(Some(&dir), &files),
                        Err(_) => 0,
                    }
                }
                _ => 0,
            };
            if n > 0 {
                lost.insert(folder, n);
            }
        }
        Ok(lost)
    }

    /// Approves and carries out the recreation `id`, while the folder is still as it was planned against and
    /// `approve` confirms each Placed Game it abandons. A plan that no longer holds is stored anew and named.
    pub fn approve_library_folder_recreation(
        &self,
        id: i64,
        approve: &ApproveRecreation,
        actor: &str,
    ) -> Result<Recreation> {
        // Serialized with registering, moving and unregistering folders, and with edits of Roots.
        let _lifecycle = self.lifecycle_lock();
        let roots = &*self.roots();
        let (planned, content) = self.read(|c| recreation_by_id(c, id))?;
        if planned.approved_at.is_some() {
            return Err(Error::Conflict(format!(
                "recreation {id} was already approved; plan it again"
            )));
        }
        if planned.digest != approve.digest {
            return Err(Error::Conflict(format!(
                "recreation {id} isn't the plan you reviewed; review it again"
            )));
        }
        let wanted: BTreeSet<&str> = content.abandons.iter().map(|g| g.game.as_str()).collect();
        let given: BTreeSet<&str> = approve.abandon.iter().map(String::as_str).collect();
        let unconfirmed: Vec<&str> = wanted.difference(&given).copied().collect();
        if !unconfirmed.is_empty() {
            return Err(Error::Refused(format!(
                "confirm each placed game the plan abandons; you didn't confirm {}. Nothing was changed",
                unconfirmed.join(", ")
            )));
        }
        if let Some(extra) = given.difference(&wanted).next() {
            return Err(Error::Refused(format!(
                "recreation {id} doesn't abandon {extra}; review it again"
            )));
        }
        let again = self.recreation_content(content.folder)?;
        if again != content {
            let newer = self.write(|tx| insert(tx, &again))?;
            return Err(Error::Conflict(format!(
                "the folder changed since the plan was made; review recreation {}",
                newer.id
            )));
        }
        let store = self.write(|tx| {
            tx.execute(
                "UPDATE library_folder_recreations SET approved_by = ?2, approved_at = ?3 WHERE id = ?1",
                params![id, actor, now()],
            )?;
            store_id(tx)
        })?;
        let root = roots
            .root(&content.root)
            .expect("a recreation's root was found");
        let made = (|| -> std::io::Result<FolderDir> {
            let mut dir = FolderDir::open_in(root, "")?;
            for part in content.path.split('/') {
                dir = match dir.sub(part) {
                    Ok(sub) => sub,
                    Err(e) if e.kind() == ErrorKind::NotFound => {
                        dir.mkdir(part)?;
                        dir.sub(part)?
                    }
                    Err(e) => return Err(e),
                };
            }
            Ok(dir)
        })();
        let dir = match made {
            Ok(dir) if matches!(read_marker(&dir), MarkerState::Absent) => dir,
            Ok(dir) => {
                return self.recreation_failed(
                    id,
                    format!(
                        "{}: a .stage-select marker appeared there; the folder was left as it is",
                        dir.path().display()
                    ),
                );
            }
            Err(e) => return self.recreation_failed(id, e.to_string()),
        };
        // A marker temp file left there would stop the marker being written: it goes before anything is forgotten.
        if let Some((dev, ino)) = content.clears {
            let own = Identity::from_sql(dev, ino);
            let removed = match dir.stat(MARKER_NEW) {
                Ok(Some(st)) if Identity::of(&st) == own => {
                    dir.unlink(MARKER_NEW).map_err(|e| e.to_string())
                }
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err(format!(
                    "{}: {MARKER_NEW} was replaced since the plan was made; the folder was left as it is",
                    dir.path().display()
                )),
                Err(e) => Err(e.to_string()),
            };
            if let Err(reason) = removed {
                return self.recreation_failed(id, reason);
            }
        }
        // The store forgets first: should the marker then not be written, the folder is planned to be recreated
        // again, with nothing left to forget.
        self.write(|tx| {
            for target in &content.built_files {
                tx.execute(
                    "DELETE FROM built_files WHERE folder_id = ?1 AND target = ?2",
                    params![content.folder, target],
                )?;
            }
            for kept in &content.kept_files {
                tx.execute(
                    "UPDATE kept_files SET state = 'lost', error = ?2 WHERE id = ?1",
                    params![kept, "it was gone when its folder was recreated"],
                )?;
            }
            if content.clears.is_some() {
                tx.execute(
                    "DELETE FROM folder_temps WHERE folder_id = ?1 AND name = ?2",
                    params![content.folder, MARKER_NEW],
                )?;
            }
            for game in &content.abandons {
                for file in &game.files {
                    crate::placements::forget_placed(tx, content.folder, &file.path)?;
                }
            }
            if content.gone == RecreateGone::Folder {
                // Nothing the store recorded made in the folder, or seen there, is in the new one.
                for table in [
                    "folder_temps",
                    "folder_temp_names",
                    "folder_dirs",
                    "folder_probes",
                    "drift_acks",
                ] {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE folder_id = ?1"),
                        [content.folder],
                    )?;
                }
            }
            Ok(())
        })?;
        let marker = Marker {
            store,
            folder: content.folder,
            generation: content.generation,
        };
        // Its temp file is recorded as it is made, so that one a stop leaves is the store's to remove.
        let record = &mut |tmp| crate::builds::record_temp(self, content.folder, MARKER_NEW, tmp);
        if let Err(e) = write_marker(&dir, &marker, record) {
            return self.recreation_failed(id, e.to_string());
        }
        let _ = dir.sync();
        self.write(|tx| finish(tx, id, "recreated"))?;
        self.settle_builds(&dir, &content)?;
        // A deletion of its kept files left unfinished for want of the marker is settled now that it is back.
        self.recover_kept_deletions_of(Some(content.folder))?;
        self.library_folder_recreation(id)
    }

    /// Settles each Build the recreation `content` found left unrecovered, through the folder `dir` with its marker
    /// back: recovered as when the service starts, which settles each release it was moving into the folder and
    /// removes its staging. One whose recovery still can't finish is given up only while nothing of it is left to
    /// settle: no release part way into the folder, whose only copy may be there, and no staging directory. Any other
    /// is left for recovery, which the folder's plan then names.
    fn settle_builds(&self, dir: &FolderDir, content: &Content) -> Result<()> {
        if content.builds.is_empty() {
            return Ok(());
        }
        self.retry_recovery(content.folder)?;
        let staging = dir
            .stat(stage_select_api::build::STAGING)
            .map_err(|e| Error::Io(e.to_string()))?
            .is_some();
        self.write(|tx| {
            for build in &content.builds {
                tx.execute(
                    "UPDATE builds SET cleaned_at = ?2, recovery_error = NULL
                     WHERE id = ?1 AND cleaned_at IS NULL AND NOT ?3
                       AND NOT EXISTS (SELECT 1 FROM build_items WHERE build_id = ?1
                                        AND place_state IN ('renaming', 'copying', 'converting', 'disposing'))",
                    params![build, now(), staging],
                )?;
            }
            Ok(())
        })
    }

    fn recreation_failed(&self, id: i64, reason: String) -> Result<Recreation> {
        self.write(|tx| finish(tx, id, &format!("failed: {reason}")))?;
        let folder = self.library_folder_recreation(id)?.folder;
        Err(Error::Refused(format!(
            "play library folder {folder} was not recreated: {reason}"
        )))
    }
}

/// Whether Library Folder `rel` in `root` is gone, as opposed to unreadable: its Root opens, and some part of its path
/// below it isn't there. A Root that doesn't open says nothing of the folder.
pub(crate) fn folder_gone(root: &crate::roots::Root, rel: &str) -> bool {
    let Ok(mut dir) = FolderDir::open_in(root, "") else {
        return false;
    };
    for part in rel.split('/') {
        match dir.sub(part) {
            Ok(sub) => dir = sub,
            Err(e) => return e.kind() == ErrorKind::NotFound,
        }
    }
    false
}

/// What a plan or a check says of a Library Folder at `path` in Root `root` that can't be opened, for `reason`: whether
/// its share may be unmounted, and, when the folder is gone from its Root, that it can be recreated and how many of
/// its `placed` Games lost their only copy there.
pub(crate) fn unopened(
    roots: &crate::roots::Roots,
    root: &str,
    path: &str,
    reason: &dyn std::fmt::Display,
    placed: &[stage_select_api::build::PlacedFile],
) -> String {
    let gone = roots.root(root).is_some_and(|root| folder_gone(root, path));
    let mut said = format!("the library folder cannot be opened: {reason}. Is its share mounted?");
    if gone {
        said.push_str(" If the folder was deleted, recreate it.");
        if let Some(lost) = lost_note(lost_in(None, placed)) {
            said.push(' ');
            said.push_str(&lost);
        }
    }
    said
}

/// Whether Library Folder `folder` was deleted, rather than its share unmounted: its Root opens, part of its path below
/// it isn't there, and what is there is on a device the store recorded the folder's files on. Its Placed Games' files
/// are then gone, and an Audit reads them Missing instead of refusing to read the Source Set.
pub(crate) fn deleted(c: &Connection, roots: &crate::roots::Roots, folder: i64) -> Result<bool> {
    let row = folder_by_id(c, folder)?;
    let Some(root) = roots.root(&row.root) else {
        return Ok(false);
    };
    let Ok(mut dir) = FolderDir::open_in(root, "") else {
        return Ok(false);
    };
    for part in row.path.split('/') {
        match dir.sub(part) {
            Ok(sub) => dir = sub,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let Ok(anchor) = dir.identity() else {
                    return Ok(false);
                };
                return Ok(recorded(c, folder)?.devices.contains(&anchor.dev));
            }
            Err(_) => return Ok(false),
        }
    }
    Ok(false)
}

/// What of Library Folder `row` is gone: the folder, when its Root opens and part of its path isn't there; its marker,
/// when the folder opens without one. None when neither is, or the Root can't be opened.
pub(crate) fn gone(
    roots: &crate::roots::Roots,
    row: &crate::folders::FolderRow,
) -> Option<RecreateGone> {
    let root = roots.root(&row.root)?;
    if folder_gone(root, &row.path) {
        return Some(RecreateGone::Folder);
    }
    let dir = FolderDir::open_in(root, &row.path).ok()?;
    matches!(read_marker(&dir), MarkerState::Absent).then_some(RecreateGone::Marker)
}
