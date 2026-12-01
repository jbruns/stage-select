//! Restoring kept files, once you approve it: a Source Set's (#463), each back to where it was, its `name`, in place
//! of what the repair wrote, and an Ingest Folder's (#464), each item back into the folder for its next scan to assess
//! again. Each goes back by one rename out of the retention area that never replaces anything, and only while that
//! name is free and the kept file is still as you reviewed it. As for a deletion (ADR 0033), the plan reads no payload
//! and the approval opens each file once and compares its stamps; what came back is read by the Source Set's next
//! Audit, or the Ingest Folder's next scan. A restore of a Source Set changes it, so it honours the same locks as a
//! Repair of it; one of an Ingest Folder waits, as a deletion of its kept files does, for its plans to finish moving.

use std::collections::{BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, Row, params};
use rustix::fs::FileType;
use stage_select_api::build::{Approval, KeptRestoreOutcome, PlanKeptRestore};
use stage_select_api::repair::{
    KeptFileReviewed, KeptRestoreRefusal, SourceKeptFile, SourceKeptRestore,
    SourceKeptRestoreContent,
};

use super::deletion::{Owner, all_still_kept, kept_of};
use super::reserved;
use crate::folder_dir::{FolderDir, Identity, ctime_ns, file_stat, parent_made};
use crate::kept::settle_dir_temps;
use crate::kept::{Generations, review_kept};
use crate::kept_jobs::{CANCELLED_FILE, Steps, cancelled_by_job, place_of};
use crate::plans::{json, to_json};
use crate::sets::set_by_name;
use crate::{Error, Fault, Result, Store, now};
use stage_select_api::kept::KeptOperation;
use stage_select_api::lifecycle::RegistrationKind;

/// Whose kept files a restore puts back: a Source Set's, kept by its repairs, or an Ingest Folder's, kept by its
/// plans.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Source,
    Ingest,
}

impl Place {
    const ALL: [Place; 2] = [Place::Source, Place::Ingest];

    /// The same kept files, as a deletion knows them.
    pub(crate) fn owner(self) -> Owner {
        match self {
            Place::Source => Owner::Source,
            Place::Ingest => Owner::Ingest,
        }
    }

    /// `sql` with `{restores}` naming this place's restores and `{kept}` and `{owner}` as [`Owner::sql`] names them.
    fn sql(self, sql: &str) -> String {
        let restores = match self {
            Place::Source => "source_kept_restores",
            Place::Ingest => "ingest_kept_restores",
        };
        self.owner().sql(&sql.replace("{restores}", restores))
    }

    /// The kind of folder its kept files are of, with its article: "a source set".
    fn a_what(self) -> &'static str {
        match self {
            Place::Source => "a source set",
            Place::Ingest => "an ingest folder",
        }
    }

    /// Why `name` in this place's folder, opened as `dir`, can't take its kept file back now: [`taken`], or, in an
    /// Ingest Folder, a scan wouldn't see it there. `None` while it can.
    fn refusal(self, dir: &FolderDir, name: &str) -> Option<String> {
        taken(dir, name, self.owner().what()).or_else(|| match self {
            Place::Source => None,
            Place::Ingest => crate::ingest::unseen_by_scan(dir, name),
        })
    }

    fn kind(self) -> RegistrationKind {
        match self {
            Place::Source => RegistrationKind::SourceSet,
            Place::Ingest => RegistrationKind::IngestFolder,
        }
    }

    fn moved(self, kept: i64) -> Fault {
        match self {
            Place::Source => Fault::SourceKeptRestoreMoved(kept),
            Place::Ingest => Fault::IngestKeptRestoreMoved(kept),
        }
    }

    /// Why no restore of the kept files of `set` can be approved now, or `None`: for a Source Set, what holds off a
    /// Repair's approval; for an Ingest Folder, what holds off a deletion of its kept files, or another restore of
    /// them unfinished.
    fn busy(self, c: &Connection, set: i64) -> Result<Option<String>> {
        match self {
            Place::Source => Ok(match reserved(c, set)? {
                Some(why) => Some(why),
                None => crate::placements::placing_build(c, set)?,
            }),
            Place::Ingest => self.owner().busy(c, set),
        }
    }
}

const RESTORE_QUERY: &str = "SELECT id, digest, created_at, content, approved_digest, approved_by, approved_at, \
     finished_at, outcomes, recovery_error FROM {restores}";

fn restore_from_row(r: &Row) -> rusqlite::Result<SourceKeptRestore> {
    let outcomes: Option<String> = r.get(8)?;
    Ok(SourceKeptRestore {
        id: r.get(0)?,
        owner: None,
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
    })
}

fn restore_by_id(c: &Connection, place: Place, id: i64) -> Result<SourceKeptRestore> {
    let mut restore = c
        .query_row(
            &place.sql(&format!("{RESTORE_QUERY} WHERE id = ?1")),
            [id],
            restore_from_row,
        )
        .optional()?
        .ok_or_else(|| {
            Error::NotFound(format!(
                "no restore {id} of kept files of {}",
                place.a_what()
            ))
        })?;
    restore.owner = place
        .owner()
        .registered_name(c, restore.content.source_set)?;
    Ok(restore)
}

fn digest(content: &SourceKeptRestoreContent) -> String {
    let bytes = serde_json::to_vec(content).expect("a restore always serializes");
    stage_select_engine::sha256_hex(&bytes)
}

fn outcome(file: &SourceKeptFile, restored: bool, detail: Option<String>) -> KeptRestoreOutcome {
    KeptRestoreOutcome {
        id: file.id,
        name: file.name.clone(),
        kept_name: file.kept_name.clone(),
        generation: file.generation,
        restored,
        detail,
    }
}

/// Why `name` cannot take a kept file back now: something is there, a folder on its path is something other than a
/// folder, or its path can't be followed. `None` while it is free. `what` is the kind of folder `dir` is.
fn taken(dir: &FolderDir, name: &str, what: &str) -> Option<String> {
    let mut at = 0;
    while let Some(slash) = name[at..].find('/') {
        let folder = &name[..at + slash];
        match dir.stat(folder) {
            Ok(Some(st)) if FolderDir::kind(&st) != FileType::Directory => {
                return Some(format!(
                    "the folder {folder} that {name} goes back into is blocked by a file in the {what}, so its \
                     kept file can't go back there"
                ));
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(e) => return Some(format!("{name} can't take its kept file back: {e}")),
        }
        at += slash + 1;
    }
    match dir.stat(name) {
        Ok(None) => None,
        Ok(Some(_)) => Some(format!(
            "{name} is taken in the {what}, so its kept file can't go back there"
        )),
        // A missing folder on its path is made when it goes back.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("{name} can't take its kept file back: {e}")),
    }
}

/// Whether `name` in `dir` is, without following a symlink, the regular file kept as `file`.
fn is_back(dir: &FolderDir, name: &str, file: &SourceKeptFile) -> bool {
    dir.stat(name).ok().flatten().is_some_and(|st| {
        FolderDir::kind(&st) == FileType::RegularFile
            && Identity::of(&st) == Identity::from(file.identity)
            && file_stat(&st) == file.file
    })
}

/// Makes each folder on the path to `name` in `dir` that is missing, as the file it holds was kept from it.
fn make_parents(dir: &FolderDir, name: &str) -> std::io::Result<()> {
    parent_made(dir, name).map(|_| ())
}

const CHANGED: &str = "it changed since you reviewed its restore, so it was left kept";

/// Whether kept file `file` is still at its kept entry.
fn still_kept(generations: &mut Generations, file: &SourceKeptFile) -> Result<bool> {
    Ok(match generations.get(file.generation)? {
        Ok(Some((_, generation))) => (generation.stat(&file.kept_name))
            .map_err(|e| Error::Io(e.to_string()))?
            .is_some(),
        _ => false,
    })
}

impl Store {
    /// Plans restoring the kept files of Source Set `name` that `request` picks, each back to where it was, and stores
    /// the plan for review. Nothing moves until you approve it. Each is seen through a descriptor, by `fstat`, and
    /// nothing of it is read. Refused when Stage Select may not change the Source Set, and for a kept file whose name
    /// is taken in the Source Set, that is no longer the file kept, or that an Addition is still being added from.
    pub fn plan_source_kept_restore(
        &self,
        name: &str,
        request: &PlanKeptRestore,
    ) -> Result<SourceKeptRestore> {
        let set = self.read(|c| Ok(set_by_name(c, name)?.id))?;
        self.plan_kept_restore_of(Place::Source, set, name, request)
    }

    pub fn source_kept_restore(&self, id: i64) -> Result<SourceKeptRestore> {
        self.read(|c| restore_by_id(c, Place::Source, id))
    }

    /// Approves restoring kept files of Source Set `owner_reviewed` as reviewed with `digest`, and carries it out
    /// before it returns; a restore of another set's kept files is refused. Each file goes back only while its name is
    /// free and it is still as reviewed; anything else is left kept, and its outcome says why. Refused, as a Repair's
    /// approval is, when Stage Select may not change the Source Set and while an Audit, Build, repair, deletion or
    /// restore of it is queued, running or unfinished, or its repair's Audit is owed; and when its kept files changed
    /// since the plan.
    pub fn approve_source_kept_restore(
        &self,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptRestore> {
        self.approve_kept_restore_of(Place::Source, id, owner_reviewed, digest_reviewed, actor)
    }

    /// Plans restoring the kept files of the Ingest Folder of Root `root` that `request` picks, each item back into
    /// the folder where it was, as for a Source Set. Nothing moves until you approve it. Refused for a kept file whose
    /// name is taken in the folder, or that is no longer the file kept.
    pub fn plan_ingest_kept_restore(
        &self,
        root: &str,
        request: &PlanKeptRestore,
    ) -> Result<SourceKeptRestore> {
        let folder = self.read(|c| crate::ingest::registered_id(c, root))?;
        self.plan_kept_restore_of(Place::Ingest, folder, root, request)
    }

    pub fn ingest_kept_restore(&self, id: i64) -> Result<SourceKeptRestore> {
        self.read(|c| restore_by_id(c, Place::Ingest, id))
    }

    /// Approves restoring kept files of Ingest Folder `owner_reviewed` as reviewed with `digest`, and carries it out
    /// before it returns, as for a Source Set: the next scan assesses each item that went back again. Refused while a
    /// plan of the folder is still moving its items, or a deletion or restore of its kept files is unfinished.
    pub fn approve_ingest_kept_restore(
        &self,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptRestore> {
        self.approve_kept_restore_of(Place::Ingest, id, owner_reviewed, digest_reviewed, actor)
    }

    fn plan_kept_restore_of(
        &self,
        place: Place,
        set: i64,
        name: &str,
        request: &PlanKeptRestore,
    ) -> Result<SourceKeptRestore> {
        let owner = place.owner();
        let picked = self.read(|c| {
            let mut by_id: HashMap<i64, SourceKeptFile> = kept_of(c, owner, set, "kept")?
                .into_iter()
                .map(|k| (k.id, k))
                .collect();
            let reserved = owner.reservations(c)?;
            let mut files = Vec::new();
            for id in request.ids.iter().collect::<BTreeSet<_>>() {
                let Some(file) = by_id.remove(id) else {
                    return Err(Error::Refused(format!(
                        "{} {name} has no kept file {id}",
                        owner.what()
                    )));
                };
                if let Some(why) = reserved.get(id) {
                    return Err(Error::Conflict(why.clone()));
                }
                files.push(file);
            }
            Ok(files)
        })?;
        if picked.is_empty() {
            return Err(Error::Refused(
                "pick at least one kept file to restore".into(),
            ));
        }
        let dir = self.open_owner(owner, set)?.map_err(Error::Refused)?;
        let mut generations = Generations::new(self, owner.scope(set), &dir);
        let (mut reviewed, mut refused) = (Vec::new(), Vec::new());
        let mut names = BTreeSet::new();
        for file in &picked {
            // A file that can't go back is refused on its own, with why; the rest of the plan stands.
            let why = if !names.insert(file.name.as_str()) {
                Some(format!(
                    "you picked more than one kept file from {}; only one can go back there",
                    file.name
                ))
            } else {
                place.refusal(&dir, &file.name)
            };
            if let Some(why) = why {
                refused.push(KeptRestoreRefusal { id: file.id, why });
                continue;
            }
            let generation = match generations.get(file.generation)? {
                Ok(Some((_, generation))) => generation,
                Ok(None) => {
                    return Err(Error::Refused(format!(
                        "the kept files folder holding {} is missing",
                        file.kept_name
                    )));
                }
                Err(why) => return Err(Error::Refused(why)),
            };
            let seen = review_kept(
                generation,
                file.id,
                &file.kept_name,
                (Identity::from(file.identity), &file.file),
                file.sha256.as_deref(),
            )?
            .map_err(Error::Refused)?;
            reviewed.push(seen);
        }
        self.write(|tx| {
            if !all_still_kept(&kept_of(tx, owner, set, "kept")?, &picked) {
                return Err(Error::Conflict(
                    "the kept files changed while the restore was planned; plan it again".into(),
                ));
            }
            let content = SourceKeptRestoreContent {
                source_set: set,
                files: picked,
                reviewed,
                refused,
            };
            tx.execute(
                &place.sql(
                    "INSERT INTO {restores} ({owner}, content, digest, created_at) VALUES (?1, ?2, ?3, ?4)",
                ),
                params![set, to_json(&content), digest(&content), now()],
            )?;
            restore_by_id(tx, place, tx.last_insert_rowid())
        })
    }

    fn approve_kept_restore_of(
        &self,
        place: Place,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptRestore> {
        self.record_kept_restore_of(place, id, owner_reviewed, digest_reviewed, actor)?;
        if let Err(why) = self.carry_out_kept_restore(place, id, Steps::NONE)? {
            return Err(Error::Refused(why));
        }
        self.read(|c| restore_by_id(c, place, id))
    }

    /// The restore of kept files of `place` by `id`.
    pub(crate) fn kept_restore_of(&self, place: Place, id: i64) -> Result<SourceKeptRestore> {
        self.read(|c| restore_by_id(c, place, id))
    }

    /// Carries out restore `id`, approved. `steps` is told of each file, and may stop it between two. `Err` says why
    /// it was left unfinished.
    pub(crate) fn finish_kept_restore_of(
        &self,
        place: Place,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        self.carry_out_kept_restore(place, id, steps)
    }

    /// Records your approval of restore `id`, as [`Store::approve_source_kept_restore`] does, without carrying it out.
    pub(crate) fn record_kept_restore_of(
        &self,
        place: Place,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<()> {
        let owner = place.owner();
        let plan = self.read(|c| restore_by_id(c, place, id))?;
        if plan.approval.is_some() {
            return Err(Error::Conflict(format!("restore {id} is already approved")));
        }
        if digest_reviewed != plan.digest {
            return Err(Error::Conflict(format!(
                "you reviewed a different version of restore {id}; review it again"
            )));
        }
        let content = &plan.content;
        let set = content.source_set;
        if owner_reviewed != set {
            return Err(Error::Conflict(format!(
                "restore {id} restores kept files of another {}; review it there",
                owner.what()
            )));
        }
        // Only the files it puts back are its to restore: one planning refused stays kept as it is, whatever has
        // become of it since.
        let refused: BTreeSet<i64> = content.refused.iter().map(|r| r.id).collect();
        let restoring: Vec<SourceKeptFile> = (content.files.iter())
            .filter(|f| !refused.contains(&f.id))
            .cloned()
            .collect();
        let roots = self.roots();
        self.open_owner(owner, set)?.map_err(Error::Refused)?;
        let lifecycle = self.lock_roots_unchanged(&roots)?;
        self.write(|tx| {
            crate::lifecycle::check_live(tx, place.kind(), set)?;
            if let Some(busy) = place.busy(tx, set)? {
                return Err(Error::Conflict(busy));
            }
            let reservations = owner.reservations(tx)?;
            if let Some(why) = restoring.iter().find_map(|f| reservations.get(&f.id)) {
                return Err(Error::Conflict(why.clone()));
            }
            if !all_still_kept(&kept_of(tx, owner, set, "kept")?, &restoring) {
                return Err(Error::Conflict(format!(
                    "the kept files changed since you reviewed restore {id}; plan it again"
                )));
            }
            let approved = tx.execute(
                &place.sql(
                    "UPDATE {restores} SET approved_digest = ?2, approved_by = ?3, approved_at = ?4
                     WHERE id = ?1 AND approved_at IS NULL",
                ),
                params![id, plan.digest, actor, now()],
            )?;
            // Approved meanwhile by another request, which carries it out.
            if approved != 1 {
                return Err(Error::Conflict(format!("restore {id} is already approved")));
            }
            if place == Place::Source {
                // The Source Set is Stale over this restore while this Audit is still its latest.
                let audit: Option<i64> = tx
                    .query_row(
                        "SELECT id FROM audits WHERE source_set_id = ?1 AND status = 'finished'
                         ORDER BY finish_seq DESC LIMIT 1",
                        [set],
                        |r| r.get(0),
                    )
                    .optional()?;
                tx.execute(
                    "UPDATE source_kept_restores SET audit_id = ?2 WHERE id = ?1",
                    params![id, audit],
                )?;
            }
            for file in &restoring {
                tx.execute(
                    &place.sql(
                        "UPDATE {kept} SET restore_id = ?2, error = NULL WHERE id = ?1 AND state = 'kept'",
                    ),
                    params![file.id, id],
                )?;
            }
            Ok(())
        })?;
        drop(lifecycle);
        Ok(())
    }

    /// Finishes each approved restore of kept files of a Source Set or an Ingest Folder that a stop interrupted.
    /// Returns each left unfinished: what kind of folder its kept files are of, with its article ("a source set"),
    /// its id, and why.
    pub fn recover_kept_restores(&self) -> Result<Vec<(&'static str, i64, String)>> {
        let mut left = Vec::new();
        for place in Place::ALL {
            let unfinished: Vec<i64> = self.read(|c| {
                let mut stmt = c.prepare(&place.sql(
                    "SELECT id FROM {restores} WHERE approved_at IS NOT NULL AND finished_at IS NULL ORDER BY id",
                ))?;
                Ok(stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            for id in unfinished {
                // Whatever stops one restore stays with it: the service starts, and the others are finished.
                let what = place.a_what();
                match self.recover_kept_restore(place, id) {
                    Ok(Ok(())) => {}
                    Ok(Err(why)) => left.push((what, id, why)),
                    Err(e) => left.push((what, id, e.to_string())),
                }
            }
        }
        Ok(left)
    }

    /// Finishes restore `id`, which a stop interrupted. A folder a stop left under its temporary name is settled
    /// first, by the identity recorded for it. Once the Kept Files Job that approved it was cancelled, the file it was
    /// putting back is settled and the rest stay kept, as the Job would have left them.
    fn recover_kept_restore(
        &self,
        place: Place,
        id: i64,
    ) -> Result<std::result::Result<(), String>> {
        let owner = place.owner();
        let set = self
            .read(|c| restore_by_id(c, place, id))?
            .content
            .source_set;
        if let Ok(dir) = self.open_owner(owner, set)?
            && let Err(why) = settle_dir_temps(self, owner.scope(set), &dir)?
        {
            self.restore_unfinished(place, id, &why)?;
            return Ok(Err(why));
        }
        let cancelled =
            self.read(|c| cancelled_by_job(c, KeptOperation::Restore, place_of(owner), id))?;
        self.carry_out_kept_restore(place, id, Steps::recovering(cancelled))
    }

    /// Records why restore `id` is left unfinished, for the next start to try again.
    fn restore_unfinished(&self, place: Place, id: i64, why: &str) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                &place.sql("UPDATE {restores} SET recovery_error = ?2 WHERE id = ?1"),
                params![id, why],
            )?;
            Ok(())
        })
    }

    /// Puts back each file of restore `id` still recorded as being restored, then records it finished. `Err` says why
    /// it was left unfinished.
    fn carry_out_kept_restore(
        &self,
        place: Place,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        match self.carry_out_kept_restore_files(place, id, steps) {
            Err(e) => {
                // Left unfinished, saying why, for the next start to try again; nothing else waits on it.
                let why = e.to_string();
                self.restore_unfinished(place, id, &why)?;
                Ok(Err(why))
            }
            done => done,
        }
    }

    /// [`Store::carry_out_kept_restore`], but for recording why it failed.
    fn carry_out_kept_restore_files(
        &self,
        place: Place,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        let owner = place.owner();
        let plan = self.read(|c| restore_by_id(c, place, id))?;
        let set = plan.content.source_set;
        let dir = match self.open_owner(owner, set)? {
            Ok(dir) => dir,
            Err(why) => {
                self.restore_unfinished(place, id, &why)?;
                return Ok(Err(why));
            }
        };
        // Each file's state, when it was restored, and why it was left kept, once that was decided.
        type Row = (String, Option<String>, Option<String>);
        let states: HashMap<i64, Row> = self.read(|c| {
            let mut stmt = c
                .prepare(&place.sql(
                    "SELECT id, state, restored_at, error FROM {kept} WHERE restore_id = ?1",
                ))?;
            let rows =
                stmt.query_map([id], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        let reviewed: HashMap<i64, &KeptFileReviewed> =
            plan.content.reviewed.iter().map(|r| (r.id, r)).collect();
        let refused: HashMap<i64, &str> = (plan.content.refused.iter())
            .map(|r| (r.id, r.why.as_str()))
            .collect();
        let mut generations = Generations::new(self, owner.scope(set), &dir);
        let mut outcomes = Vec::new();
        for file in &plan.content.files {
            if let Some(why) = refused.get(&file.id) {
                let _step = steps.step();
                outcomes.push(outcome(file, false, Some((*why).to_owned())));
                continue;
            }
            let untouched =
                matches!(states.get(&file.id), Some((state, None, None)) if state == "kept");
            // Still among the kept files, not moved back: nothing of its restore was done.
            if untouched && steps.stopped() && still_kept(&mut generations, file)? {
                outcomes.push(self.left_kept(place, file, CANCELLED_FILE.into())?);
                continue;
            }
            let _step = steps.step();
            let done = match states.get(&file.id) {
                Some((_, Some(_), _)) => outcome(file, true, None),
                Some((state, None, Some(why))) if state == "kept" => {
                    outcome(file, false, Some(why.clone()))
                }
                Some((state, None, None)) if state == "kept" => self.restore_kept(
                    place,
                    (&dir, &mut generations),
                    file,
                    reviewed.get(&file.id).copied(),
                )?,
                _ => outcome(file, false, Some("it was left kept".into())),
            };
            outcomes.push(done);
        }
        let restored = outcomes.iter().filter(|o| o.restored).count() as i64;
        self.write(|tx| {
            // Only a Source Set is Stale over what a restore put back.
            let watch = match place {
                Place::Source => Some(crate::observe::StaleWatch::start(tx)?),
                Place::Ingest => None,
            };
            tx.execute(
                &place.sql(
                    "UPDATE {restores} SET finished_at = ?2, outcomes = ?3, restored = ?4, recovery_error = NULL
                     WHERE id = ?1",
                ),
                params![id, now(), to_json(&outcomes), restored],
            )?;
            if let Some(watch) = watch {
                watch.finish(tx)?;
            }
            Ok(())
        })?;
        Ok(Ok(()))
    }

    /// Records kept file `file` left kept by the restore putting it back, saying why.
    fn left_kept(
        &self,
        place: Place,
        file: &SourceKeptFile,
        why: String,
    ) -> Result<KeptRestoreOutcome> {
        self.write(|tx| {
            tx.execute(
                &place.sql("UPDATE {kept} SET error = ?2 WHERE id = ?1 AND state = 'kept'"),
                params![file.id, why],
            )?;
            Ok(())
        })?;
        Ok(outcome(file, false, Some(why)))
    }

    fn back_in_place(&self, place: Place, file: &SourceKeptFile) -> Result<KeptRestoreOutcome> {
        self.write(|tx| {
            tx.execute(
                &place.sql(
                    "UPDATE {kept} SET state = 'gone', restored_at = ?2, error = NULL WHERE id = ?1",
                ),
                params![file.id, now()],
            )?;
            Ok(())
        })?;
        Ok(outcome(file, true, None))
    }

    /// Moves kept file `file`, recorded as being restored, from its kept entry back to its name in the folder opened
    /// as `dir`, by one rename that never replaces anything: only while that name is free and the descriptor opened on
    /// it shows, by `fstat`, the identity, size, modification time and change time you reviewed. Found already back
    /// there, as a stop after the rename leaves it, it is recorded restored.
    fn restore_kept(
        &self,
        place: Place,
        (dir, generations): (&FolderDir, &mut Generations),
        file: &SourceKeptFile,
        reviewed: Option<&KeptFileReviewed>,
    ) -> Result<KeptRestoreOutcome> {
        let what = place.owner().what();
        let io = |e: std::io::Error| Error::Io(e.to_string());
        let generation = match generations.get(file.generation)? {
            Ok(Some((_, generation))) => generation,
            Ok(None) => {
                return self.left_kept(
                    place,
                    file,
                    format!(
                        "the kept files folder holding {} is missing",
                        file.kept_name
                    ),
                );
            }
            Err(why) => return self.left_kept(place, file, why),
        };
        // A stop may have left the rename unsynced: nothing is decided until both folders are.
        generation.sync().map_err(io)?;
        // A folder of its path that is missing, or blocked by a file, holds nothing to sync: `taken` says why below.
        dir.sync_holding(&file.name).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Ok(()),
            _ => Err(io(e)),
        })?;
        if is_back(dir, &file.name, file) && generation.stat(&file.kept_name).map_err(io)?.is_none()
        {
            return self.back_in_place(place, file);
        }
        if let Some(why) = place.refusal(dir, &file.name) {
            // Moved out of the kept files but not proven back, as a stop while returning what wasn't the file leaves
            // it: said as it is, never recorded restored.
            if generation.stat(&file.kept_name).map_err(io)?.is_none() {
                return self.left_kept(
                    place,
                    file,
                    format!(
                        "{} is gone from the kept files, and {} holds something that isn't the file that was kept; \
                         check what is there",
                        file.kept_name, file.name
                    ),
                );
            }
            return self.left_kept(
                place,
                file,
                format!("{why}: something was put there since you reviewed the restore, so it was left kept"),
            );
        }
        let Some(reviewed) = reviewed else {
            return self.left_kept(place, file, CHANGED.into());
        };
        let held = match generation.open_file(&file.kept_name) {
            Ok(held) => held,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return self.left_kept(
                    place,
                    file,
                    format!("{} is gone from the kept files", file.kept_name),
                );
            }
            Err(_) => return self.left_kept(place, file, CHANGED.into()),
        };
        let st = rustix::fs::fstat(&held).map_err(|e| io(e.into()))?;
        if FolderDir::kind(&st) != FileType::RegularFile
            || Identity::of(&st) != Identity::from(file.identity)
            || file_stat(&st) != file.file
            || ctime_ns(&st) != reviewed.ctime_ns
        {
            return self.left_kept(place, file, CHANGED.into());
        }
        if let Err(e) = make_parents(dir, &file.name) {
            return self.left_kept(
                place,
                file,
                format!(
                    "the folder {} goes back into could not be made ({e}), so it was left kept",
                    file.name
                ),
            );
        }
        if let Err(e) = generation.rename_new(&file.kept_name, dir, &file.name) {
            let why = match e.kind() {
                std::io::ErrorKind::AlreadyExists => format!(
                    "{} is taken in the {what}: something was put there while it was restored, so it was left kept",
                    file.name
                ),
                _ => format!("it could not be moved back ({e}), so it was left kept"),
            };
            return self.left_kept(place, file, why);
        }
        self.fault_point(place.moved(file.id));
        generation.sync().map_err(io)?;
        dir.sync_holding(&file.name).map_err(io)?;
        let moved = rustix::fs::fstat(&held).map_err(|e| io(e.into()))?;
        if Identity::of(&moved) == Identity::from(file.identity) && is_back(dir, &file.name, file) {
            return self.back_in_place(place, file);
        }
        // What the rename moved is not the file reviewed: it goes back among the kept files, never left in the folder.
        match dir.rename_new(&file.name, generation, &file.kept_name) {
            Ok(()) => {
                dir.sync_holding(&file.name).map_err(io)?;
                generation.sync().map_err(io)?;
                self.left_kept(
                    place,
                    file,
                    "what was moved back was not the file that was kept, so it was returned to the kept files"
                        .into(),
                )
            }
            Err(e) => Err(Error::Io(format!(
                "what was moved back to {}, in place of kept file {}, is not that file and could not be returned \
                 to the kept files ({e})",
                file.name, file.id
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::digest;

    #[test]
    fn a_restore_digest_is_the_sha256_of_its_compact_json() {
        let json = r#"{"source_set":1,"files":[],"reviewed":[{"id":2,"ctime_ns":3}]}"#;
        let content: stage_select_api::repair::SourceKeptRestoreContent =
            serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&content).unwrap(), json);
        assert_eq!(
            digest(&content),
            stage_select_engine::sha256_hex(json.as_bytes())
        );
    }
}
