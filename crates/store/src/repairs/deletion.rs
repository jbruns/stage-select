//! Deleting kept files of a Source Set, an Additions Set or an Ingest Folder, once you approve it: as for a Library Folder, each file
//! is moved, by one rename that never replaces anything, into the private folder kept files are deleted from, and
//! deleted there only once it is found to be the file that was kept. Anything else moved there is moved back.

use std::collections::{BTreeSet, HashMap};

use rusqlite::{Connection, OptionalExtension, Row, params};
use rustix::fs::FileType;
use stage_select_api::build::{Approval, KeptDeletionOutcome, PlanKeptDeletion, RETENTION};
use stage_select_api::lifecycle::RegistrationKind;
use stage_select_api::repair::{
    KeptFileReviewed, SourceKeptDeletion, SourceKeptDeletionContent, SourceKeptFile,
};

use super::{MarkerRule, open_repairable, repair_active};
use crate::additions::{additions_kept_reservations, set_of_system, source_kept_reservations};
use crate::folder_dir::{FolderDir, Identity, ctime_ns, file_stat};
use crate::kept::settle_dir_temps;
use crate::kept::{
    DELETING, Generations, Proof, Scope, Unlinked, open_area_deleting, open_retention,
    reads_as_reviewed, review_kept, unlink_verified,
};
use crate::kept_jobs::{CANCELLED_FILE, Steps, cancelled_by_job, place_of};
use crate::plans::{json, to_json};
use crate::sets::set_by_name;
use crate::{Error, Result, Store, now};
use stage_select_api::kept::KeptOperation;
use stage_select_engine::meter::Tally;

/// Whose kept files: a Source Set's, kept by its repairs, an Additions Set's, kept as its additions retire, or an
/// Ingest Folder's, kept by its plans.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner {
    Source,
    Additions,
    Ingest,
}

impl Owner {
    /// `sql` with `{kept}`, `{owner}`, `{plan}`, `{build}` and `{deletions}` naming this owner's tables and columns.
    pub(super) fn sql(self, sql: &str) -> String {
        let (kept, owner, plan, build, deletions) = match self {
            Owner::Source => (
                "source_kept",
                "source_set_id",
                "plan_id",
                "build_id",
                "source_kept_deletions",
            ),
            Owner::Additions => (
                "additions_kept",
                "additions_set_id",
                "addition_id",
                "NULL",
                "additions_kept_deletions",
            ),
            Owner::Ingest => (
                "ingest_kept",
                "folder_id",
                "plan_id",
                "NULL",
                "ingest_kept_deletions",
            ),
        };
        sql.replace("{kept}", kept)
            .replace("{owner}", owner)
            .replace("{plan}", plan)
            .replace("{build}", build)
            .replace("{deletions}", deletions)
    }

    pub(super) fn scope(self, set: i64) -> Scope {
        match self {
            Owner::Source => Scope::Source(set),
            Owner::Additions => Scope::Additions(set),
            Owner::Ingest => Scope::Ingest(set),
        }
    }

    pub(crate) fn what(self) -> &'static str {
        match self {
            Owner::Source => "source set",
            Owner::Additions => "additions set",
            Owner::Ingest => "ingest folder",
        }
    }

    /// The name `set` is registered under: a Source Set's name, an Additions Set's system or an Ingest Folder's Root;
    /// `None` once it is unregistered.
    pub(crate) fn registered_name(self, c: &Connection, set: i64) -> Result<Option<String>> {
        let sql = match self {
            Owner::Source => {
                "SELECT name FROM source_sets WHERE id = ?1 AND unregistered_at IS NULL"
            }
            Owner::Additions => {
                "SELECT 1 FROM additions_sets WHERE id = ?1 AND unregistered_at IS NULL"
            }
            Owner::Ingest => {
                "SELECT root FROM ingest_folders WHERE id = ?1 AND unregistered_at IS NULL"
            }
        };
        if self == Owner::Additions {
            let registered: Option<i64> = c.query_row(sql, [set], |r| r.get(0)).optional()?;
            return match registered {
                Some(_) => Ok(Some(crate::additions::set_by_id(c, set)?.system)),
                None => Ok(None),
            };
        }
        Ok(c.query_row(sql, [set], |r| r.get(0)).optional()?)
    }

    /// Why each kept file that cannot be deleted now cannot, by its id.
    pub(super) fn reservations(self, c: &Connection) -> Result<HashMap<i64, String>> {
        match self {
            Owner::Source => source_kept_reservations(c),
            Owner::Additions => additions_kept_reservations(c),
            Owner::Ingest => Ok(HashMap::new()),
        }
    }

    /// Why no deletion of the kept files of `set` can be approved now, or `None`.
    pub(super) fn busy(self, c: &Connection, set: i64) -> Result<Option<String>> {
        if self == Owner::Source {
            return Ok(match repair_active(c, set)? {
                Some(why) => Some(why),
                None => crate::placements::placing_build(c, set)?,
            });
        }
        if self == Owner::Ingest {
            if let Some(why) = crate::ingest::ingest_busy(c, set)? {
                return Ok(Some(why));
            }
            if let Some(why) = crate::ingest::kept_restore_unfinished(c, set)? {
                return Ok(Some(why));
            }
        }
        let deletion: Option<i64> = c
            .query_row(
                &self.sql(
                    "SELECT id FROM {deletions}
                     WHERE {owner} = ?1 AND approved_at IS NOT NULL AND finished_at IS NULL",
                ),
                [set],
                |r| r.get(0),
            )
            .optional()?;
        Ok(deletion.map(|id| {
            format!(
                "deletion {id} of kept files of the {} is not finished; the service finishes it when it next starts",
                self.what()
            )
        }))
    }
}

const KEPT_QUERY: &str = "SELECT id, {owner}, {plan}, generation, name, kept_name, reason, sha256, size, \
     mtime_ns, dev, ino, kept_at, {build} FROM {kept}";

fn kept_from_row(r: &Row) -> rusqlite::Result<SourceKeptFile> {
    let mtime: String = r.get(9)?;
    Ok(SourceKeptFile {
        id: r.get(0)?,
        source_set: r.get(1)?,
        plan: r.get(2)?,
        build: r.get(13)?,
        generation: r.get::<_, i64>(3)? as u64,
        name: r.get(4)?,
        kept_name: r.get(5)?,
        reason: r.get(6)?,
        sha256: r.get(7)?,
        file: stage_select_api::build::FileStat {
            size: r.get::<_, i64>(8)? as u64,
            mtime_ns: mtime.parse().unwrap_or_default(),
        },
        identity: Identity::from_sql(r.get(10)?, r.get(11)?).into(),
        kept_at: r.get(12)?,
    })
}

pub(super) fn kept_of(
    c: &Connection,
    owner: Owner,
    set: i64,
    state: &str,
) -> Result<Vec<SourceKeptFile>> {
    let mut stmt = c.prepare(&owner.sql(&format!(
        "{KEPT_QUERY} WHERE {{owner}} = ?1 AND state = ?2 ORDER BY generation DESC, id"
    )))?;
    Ok(stmt
        .query_map(params![set, state], kept_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

/// The kept files of Additions Set `set`, newest generation first.
pub(crate) fn additions_kept_of(c: &Connection, set: i64) -> Result<Vec<SourceKeptFile>> {
    kept_of(c, Owner::Additions, set, "kept")
}

const DELETION_QUERY: &str = "SELECT id, digest, created_at, content, approved_digest, approved_by, approved_at, \
     finished_at, outcomes, recovery_error FROM {deletions}";

fn deletion_from_row(r: &Row) -> rusqlite::Result<SourceKeptDeletion> {
    let outcomes: Option<String> = r.get(8)?;
    Ok(SourceKeptDeletion {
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

fn deletion_by_id(c: &Connection, owner: Owner, id: i64) -> Result<SourceKeptDeletion> {
    c.query_row(
        &owner.sql(&format!("{DELETION_QUERY} WHERE id = ?1")),
        [id],
        deletion_from_row,
    )
    .optional()?
    .ok_or_else(|| {
        Error::NotFound(format!(
            "no deletion {id} of kept files of an {}",
            owner.what()
        ))
    })
    .and_then(|mut d| {
        d.owner = owner.registered_name(c, d.content.source_set)?;
        Ok(d)
    })
}

/// Whether each of `files` is among `kept`, as it was recorded.
pub(super) fn all_still_kept(kept: &[SourceKeptFile], files: &[SourceKeptFile]) -> bool {
    let by_id: HashMap<i64, &SourceKeptFile> = kept.iter().map(|k| (k.id, k)).collect();
    files.iter().all(|f| by_id.get(&f.id) == Some(&f))
}

fn digest(content: &SourceKeptDeletionContent) -> String {
    let bytes = serde_json::to_vec(content).expect("a deletion always serializes");
    stage_select_engine::sha256_hex(&bytes)
}

fn outcome(file: &SourceKeptFile, deleted: bool, detail: Option<String>) -> KeptDeletionOutcome {
    KeptDeletionOutcome {
        id: file.id,
        kept_name: file.kept_name.clone(),
        generation: file.generation,
        deleted,
        detail,
    }
}

/// Whether `name` in `dir` is, without following a symlink, the regular file kept as `file`.
fn is_kept(dir: &FolderDir, name: &str, file: &SourceKeptFile) -> Result<bool> {
    let found = dir.stat(name).map_err(|e| Error::Io(e.to_string()))?;
    Ok(found.is_some_and(|st| {
        FolderDir::kind(&st) == FileType::RegularFile
            && Identity::of(&st) == Identity::from(file.identity)
            && file_stat(&st) == file.file
    }))
}

/// Kept file `file` as seen now through `held`, opened on it: whether it is still the file kept, has ctime `ctime`
/// and, by [`Proof::Hash`], hashes as `reviewed` says ([`reads_as_reviewed`]). What it reads is counted to the tally
/// beside `held`.
fn reads_as(
    held: (&std::fs::File, &Tally),
    file: &SourceKeptFile,
    proof: (Proof, Option<&KeptFileReviewed>),
    ctime: Option<i128>,
) -> Result<bool> {
    reads_as_reviewed(
        held,
        Identity::from(file.identity),
        &file.file,
        proof,
        ctime,
    )
}

/// Kept file `file` of the folder whose generations are `generations`, as `fstat` shows it through a descriptor, for
/// you to review its deletion ([`review_kept`]): nothing of it is read. `Err` says why it cannot be deleted: it is no
/// longer the file that was kept, or cannot be opened.
fn review(
    owner: Owner,
    generations: &mut Generations,
    file: &SourceKeptFile,
) -> Result<std::result::Result<KeptFileReviewed, String>> {
    let kept = &file.kept_name;
    // A kept file of an Additions Set is deleted only on the hash recorded when Stage Select kept it.
    if owner == Owner::Additions && file.sha256.is_none() {
        return Ok(Err(format!(
            "{kept} was found in place of the file kept, so it is never deleted"
        )));
    }
    let generation = match generations.get(file.generation)? {
        Ok(Some((_, generation))) => generation,
        Ok(None) => {
            return Ok(Err(format!(
                "the kept files folder holding {kept} is missing"
            )));
        }
        Err(why) => return Ok(Err(why)),
    };
    review_kept(
        generation,
        file.id,
        kept,
        (Identity::from(file.identity), &file.file),
        file.sha256.as_deref(),
    )
}

const CHANGED: &str = "it changed since you reviewed its deletion";

/// Whether kept file `file`, recorded as being deleted, is still where it was kept, and not in its slot in
/// `deleting`: nothing of its deletion was done.
fn untouched(
    owner: Owner,
    (generations, deleting): (&mut Generations, &FolderDir),
    file: &SourceKeptFile,
) -> Result<bool> {
    let io = |e: std::io::Error| Error::Io(e.to_string());
    if deleting.stat(&slot(owner, file)).map_err(io)?.is_some() {
        return Ok(false);
    }
    Ok(match generations.get(file.generation)? {
        Ok(Some((_, generation))) => generation.stat(&file.kept_name).map_err(io)?.is_some(),
        _ => false,
    })
}

fn slot(owner: Owner, file: &SourceKeptFile) -> String {
    match owner {
        Owner::Source => format!("source-kept-{}", file.id),
        Owner::Additions => format!("additions-kept-{}", file.id),
        Owner::Ingest => format!("ingest-kept-{}", file.id),
    }
}

impl Store {
    /// The kept files of Source Set `name`, newest generation first.
    pub fn source_kept_files(&self, name: &str) -> Result<Vec<SourceKeptFile>> {
        self.read(|c| kept_of(c, Owner::Source, set_by_name(c, name)?.id, "kept"))
    }

    /// Plans deleting the kept files of Source Set `name` that `request` picks, each read through a descriptor so
    /// the plan binds what it holds, and stores the plan for review. Nothing is deleted until you approve it. A kept
    /// file that is no longer the file kept is left out of "all", and refuses a plan that picks it; so does one an
    /// Addition is still being added from.
    pub fn plan_source_kept_deletion(
        &self,
        name: &str,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let set = self.read(|c| Ok(set_by_name(c, name)?.id))?;
        self.plan_kept_deletion_of(Owner::Source, set, name, request)
    }

    pub fn source_kept_deletion(&self, id: i64) -> Result<SourceKeptDeletion> {
        self.read(|c| deletion_by_id(c, Owner::Source, id))
    }

    /// Approves deleting kept files of Source Set `owner_reviewed` as reviewed with `digest`, and carries it out; a
    /// deletion of another set's kept files is refused. Each file is
    /// deleted only while its kept entry is the file that was kept; anything else is left, and its outcome says why.
    /// Refused while a repair or another deletion of the Source Set is unfinished, while an Addition is
    /// still being added from a file it picks, and when its kept files changed since the plan.
    pub fn approve_source_kept_deletion(
        &self,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptDeletion> {
        self.approve_kept_deletion_of(Owner::Source, id, owner_reviewed, digest_reviewed, actor)
    }

    /// The kept files of Source Set `set`, registered or not, newest generation first.
    pub fn source_kept_files_by_id(&self, set: i64) -> Result<Vec<SourceKeptFile>> {
        self.read(|c| kept_of(c, Owner::Source, crate::sets::set_by_id(c, set)?.id, "kept"))
    }

    /// Plans deleting kept files of Source Set `set`, registered or not, as [`Store::plan_source_kept_deletion`].
    pub fn plan_source_kept_deletion_by_id(
        &self,
        set: i64,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let name = self.read(|c| Ok(crate::sets::set_by_id(c, set)?.record.name))?;
        self.plan_kept_deletion_of(Owner::Source, set, &name, request)
    }

    /// The kept files of the Additions Set of `system`, newest generation first: the files of retired additions.
    pub fn additions_kept_files(&self, system: &str) -> Result<Vec<SourceKeptFile>> {
        self.read(|c| additions_kept_of(c, set_of_system(c, system)?.id))
    }

    /// Plans deleting the kept files of the Additions Set of `system` that `request` picks, as for a Source Set. A
    /// file kept with no hash recorded, or one whose addition is being restored, is never picked.
    pub fn plan_additions_kept_deletion(
        &self,
        system: &str,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let set = self.read(|c| Ok(set_of_system(c, system)?.id))?;
        self.plan_kept_deletion_of(Owner::Additions, set, system, request)
    }

    pub fn additions_kept_deletion(&self, id: i64) -> Result<SourceKeptDeletion> {
        self.read(|c| deletion_by_id(c, Owner::Additions, id))
    }

    /// Approves deleting kept files of an Additions Set as reviewed with `digest`, and carries it out, as for a
    /// Source Set.
    pub fn approve_additions_kept_deletion(
        &self,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptDeletion> {
        self.approve_kept_deletion_of(Owner::Additions, id, owner_reviewed, digest_reviewed, actor)
    }

    /// The kept files of Additions Set `set`, registered or not, newest generation first.
    pub fn additions_kept_files_by_id(&self, set: i64) -> Result<Vec<SourceKeptFile>> {
        self.read(|c| additions_kept_of(c, crate::additions::set_by_id(c, set)?.id))
    }

    /// Plans deleting kept files of Additions Set `set`, registered or not, as
    /// [`Store::plan_additions_kept_deletion`].
    pub fn plan_additions_kept_deletion_by_id(
        &self,
        set: i64,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let system = self.read(|c| Ok(crate::additions::set_by_id(c, set)?.system))?;
        self.plan_kept_deletion_of(Owner::Additions, set, &system, request)
    }

    /// Plans deleting the kept files of the Ingest Folder of Root `root` that `request` picks, as for a Source Set.
    /// Nothing is deleted until you approve it.
    pub fn plan_ingest_kept_deletion(
        &self,
        root: &str,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let folder = self.read(|c| crate::ingest::registered_id(c, root))?;
        self.plan_kept_deletion_of(Owner::Ingest, folder, root, request)
    }

    pub fn ingest_kept_deletion(&self, id: i64) -> Result<SourceKeptDeletion> {
        self.read(|c| deletion_by_id(c, Owner::Ingest, id))
    }

    /// Approves deleting kept files of an Ingest Folder as reviewed with `digest`, and carries it out, as for a
    /// Source Set. Refused while a plan of the folder is still moving its items.
    pub fn approve_ingest_kept_deletion(
        &self,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptDeletion> {
        self.approve_kept_deletion_of(Owner::Ingest, id, owner_reviewed, digest_reviewed, actor)
    }

    /// Opens the folder of `owner`'s set `set`, which must be in place and this store's.
    pub(super) fn open_owner(
        &self,
        owner: Owner,
        set: i64,
    ) -> Result<std::result::Result<FolderDir, String>> {
        let roots = &*self.roots();
        match owner {
            Owner::Source => open_repairable(self, roots, set, MarkerRule::Required),
            Owner::Additions => self.open_additions(set),
            Owner::Ingest => crate::ingest::open_by_id(self, roots, set),
        }
    }

    fn plan_kept_deletion_of(
        &self,
        owner: Owner,
        set: i64,
        name: &str,
        request: &PlanKeptDeletion,
    ) -> Result<SourceKeptDeletion> {
        let picked = self.read(|c| {
            let kept = kept_of(c, owner, set, "kept")?;
            let files: Vec<SourceKeptFile> = if request.all {
                kept
            } else {
                let mut by_id: HashMap<i64, SourceKeptFile> =
                    kept.into_iter().map(|k| (k.id, k)).collect();
                let mut files = Vec::new();
                for id in request.ids.iter().collect::<BTreeSet<_>>() {
                    match by_id.remove(id) {
                        Some(k) => files.push(k),
                        None => {
                            return Err(Error::Refused(format!(
                                "{} {name} has no kept file {id}",
                                owner.what()
                            )));
                        }
                    }
                }
                files
            };
            let reserved = owner.reservations(c)?;
            let mut free = Vec::new();
            for file in files {
                match reserved.get(&file.id) {
                    None => free.push(file),
                    Some(_) if request.all => {}
                    Some(why) => return Err(Error::Conflict(why.clone())),
                }
            }
            Ok(free)
        })?;
        let dir = self.open_owner(owner, set)?.map_err(Error::Refused)?;
        let mut generations = Generations::new(self, owner.scope(set), &dir);
        let (mut files, mut reviewed) = (Vec::new(), Vec::new());
        for file in picked {
            match review(owner, &mut generations, &file)? {
                Ok(seen) => {
                    files.push(file);
                    reviewed.push(seen);
                }
                Err(_) if request.all => {}
                Err(why) => return Err(Error::Refused(why)),
            }
        }
        if files.is_empty() {
            return Err(Error::Refused(
                "pick at least one kept file to delete".into(),
            ));
        }
        self.write(|tx| {
            if !all_still_kept(&kept_of(tx, owner, set, "kept")?, &files) {
                return Err(Error::Conflict(
                    "the kept files changed while the deletion was planned; plan it again".into(),
                ));
            }
            let content = SourceKeptDeletionContent {
                source_set: set,
                files,
                reviewed,
            };
            tx.execute(
                &owner.sql(
                    "INSERT INTO {deletions} ({owner}, content, digest, created_at) VALUES (?1, ?2, ?3, ?4)",
                ),
                params![set, to_json(&content), digest(&content), now()],
            )?;
            deletion_by_id(tx, owner, tx.last_insert_rowid())
        })
    }

    fn approve_kept_deletion_of(
        &self,
        owner: Owner,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<SourceKeptDeletion> {
        self.record_kept_deletion_of(owner, id, owner_reviewed, digest_reviewed, actor)?;
        if let Err(why) = self.finish_kept_deletion_of(owner, id, Steps::NONE)? {
            return Err(Error::Refused(why));
        }
        self.read(|c| deletion_by_id(c, owner, id))
    }

    /// Carries out deletion `id`, approved, and settles its folder's marker. `steps` is told of each file, and may
    /// stop it between two. `Err` says why it was left unfinished.
    pub(crate) fn finish_kept_deletion_of(
        &self,
        owner: Owner,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        if let Err(why) = self.carry_out_kept_deletion(owner, id, steps)? {
            return Ok(Err(why));
        }
        let set = self
            .read(|c| deletion_by_id(c, owner, id))?
            .content
            .source_set;
        let kind = match owner {
            Owner::Source => RegistrationKind::SourceSet,
            Owner::Additions => RegistrationKind::AdditionsSet,
            Owner::Ingest => RegistrationKind::IngestFolder,
        };
        self.settle_marker(kind, set)?;
        Ok(Ok(()))
    }

    /// The deletion of kept files of `owner`'s set by `id`.
    pub(crate) fn source_kept_deletion_of(
        &self,
        owner: Owner,
        id: i64,
    ) -> Result<SourceKeptDeletion> {
        self.read(|c| deletion_by_id(c, owner, id))
    }

    /// Records your approval of deletion `id`, as [`Store::approve_source_kept_deletion`] does, without carrying it
    /// out.
    pub(crate) fn record_kept_deletion_of(
        &self,
        owner: Owner,
        id: i64,
        owner_reviewed: i64,
        digest_reviewed: &str,
        actor: &str,
    ) -> Result<()> {
        let plan = self.read(|c| deletion_by_id(c, owner, id))?;
        if plan.approval.is_some() {
            return Err(Error::Conflict(format!(
                "deletion {id} is already approved"
            )));
        }
        if digest_reviewed != plan.digest {
            return Err(Error::Conflict(format!(
                "you reviewed a different version of deletion {id}; review it again"
            )));
        }
        let content = &plan.content;
        let set = content.source_set;
        if owner_reviewed != set {
            return Err(Error::Conflict(format!(
                "deletion {id} deletes kept files of another {}; review it there",
                owner.what()
            )));
        }
        let roots = self.roots();
        self.open_owner(owner, set)?.map_err(Error::Refused)?;
        let lifecycle = self.lock_roots_unchanged(&roots)?;
        self.write(|tx| {
            if let Some(busy) = owner.busy(tx, set)? {
                return Err(Error::Conflict(busy));
            }
            let reserved = owner.reservations(tx)?;
            if let Some(why) = content.files.iter().find_map(|f| reserved.get(&f.id)) {
                return Err(Error::Conflict(why.clone()));
            }
            if !all_still_kept(&kept_of(tx, owner, set, "kept")?, &content.files) {
                return Err(Error::Conflict(format!(
                    "the kept files changed since you reviewed deletion {id}; plan it again"
                )));
            }
            let approved = tx.execute(
                &owner.sql(
                    "UPDATE {deletions} SET approved_digest = ?2, approved_by = ?3, approved_at = ?4
                     WHERE id = ?1 AND approved_at IS NULL",
                ),
                params![id, plan.digest, actor, now()],
            )?;
            // Approved meanwhile by another request, which carries it out.
            if approved != 1 {
                return Err(Error::Conflict(format!(
                    "deletion {id} is already approved"
                )));
            }
            for file in &content.files {
                tx.execute(
                    &owner.sql(
                        "UPDATE {kept} SET state = 'deleting', deletion_id = ?2 WHERE id = ?1 AND state = 'kept'",
                    ),
                    params![file.id, id],
                )?;
            }
            Ok(())
        })?;
        drop(lifecycle);
        Ok(())
    }

    /// Finishes each approved deletion of kept files of a Source Set, an Additions Set or an Ingest Folder that a stop
    /// interrupted.
    /// Returns each left unfinished, with why.
    pub fn recover_source_kept_deletions(&self) -> Result<Vec<(i64, String)>> {
        let mut left = Vec::new();
        for owner in [Owner::Source, Owner::Additions, Owner::Ingest] {
            let unfinished: Vec<i64> = self.read(|c| {
                let mut stmt = c.prepare(&owner.sql(
                    "SELECT id FROM {deletions} WHERE approved_at IS NOT NULL AND finished_at IS NULL ORDER BY id",
                ))?;
                Ok(stmt
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })?;
            for id in unfinished {
                // Whatever stops one deletion stays with it: the service starts, and the others are finished.
                match self.recover_kept_deletion(owner, id) {
                    Ok(Ok(())) => {}
                    Ok(Err(why)) => left.push((id, why)),
                    Err(e) => left.push((id, e.to_string())),
                }
            }
        }
        Ok(left)
    }

    /// Finishes deletion `id`, which a stop interrupted. A folder a stop left under its temporary name, such as the
    /// one kept files are deleted from as the first deletion made it, is settled first, by the identity recorded for
    /// it. Once the Kept Files Job that approved it was cancelled, the file it was deleting is settled and the rest stay
    /// kept, as the Job would have left them.
    fn recover_kept_deletion(
        &self,
        owner: Owner,
        id: i64,
    ) -> Result<std::result::Result<(), String>> {
        let set = self
            .read(|c| deletion_by_id(c, owner, id))?
            .content
            .source_set;
        if let Ok(dir) = self.open_owner(owner, set)?
            && let Err(why) = settle_dir_temps(self, owner.scope(set), &dir)?
        {
            return Ok(Err(why));
        }
        let cancelled =
            self.read(|c| cancelled_by_job(c, KeptOperation::Delete, place_of(owner), id))?;
        self.carry_out_kept_deletion(owner, id, Steps::recovering(cancelled))
    }

    /// Deletes each file of deletion `id` still recorded as being deleted, then records it finished. `Err` says why
    /// it was left unfinished.
    fn carry_out_kept_deletion(
        &self,
        owner: Owner,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        match self.carry_out_kept_deletion_files(owner, id, steps) {
            Err(e) => {
                // Left unfinished, saying why, for the next start to try again; nothing else waits on it.
                let why = e.to_string();
                self.write(|tx| {
                    tx.execute(
                        &owner.sql("UPDATE {deletions} SET recovery_error = ?2 WHERE id = ?1"),
                        params![id, why],
                    )?;
                    Ok(())
                })?;
                Ok(Err(why))
            }
            done => done,
        }
    }

    /// [`Store::carry_out_kept_deletion`], but for recording why it failed.
    fn carry_out_kept_deletion_files(
        &self,
        owner: Owner,
        id: i64,
        steps: Steps,
    ) -> Result<std::result::Result<(), String>> {
        let plan = self.read(|c| deletion_by_id(c, owner, id))?;
        let set = plan.content.source_set;
        let unfinished = |why: String| -> Result<std::result::Result<(), String>> {
            self.write(|tx| {
                tx.execute(
                    &owner.sql("UPDATE {deletions} SET recovery_error = ?2 WHERE id = ?1"),
                    params![id, why],
                )?;
                Ok(())
            })?;
            Ok(Err(why))
        };
        let dir = match self.open_owner(owner, set)? {
            Ok(dir) => dir,
            Err(why) => return unfinished(why),
        };
        let deleting = match open_area_deleting(self, owner.scope(set), &dir, true)? {
            Ok(Some(deleting)) => deleting,
            Ok(None) => {
                return unfinished("the folder kept files are deleted from is missing".into());
            }
            Err(why) => return unfinished(why),
        };
        let states: HashMap<i64, String> = self.read(|c| {
            let mut stmt =
                c.prepare(&owner.sql("SELECT id, state FROM {kept} WHERE deletion_id = ?1"))?;
            let rows = stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        let reviewed: HashMap<i64, &KeptFileReviewed> =
            plan.content.reviewed.iter().map(|r| (r.id, r)).collect();
        // A deletion you approved runs for no Job: no Job's meter counts what it reads.
        let tally = self.outside_jobs();
        let mut generations = Generations::new(self, owner.scope(set), &dir);
        let mut outcomes = Vec::new();
        for file in &plan.content.files {
            let state = states.get(&file.id).map_or("kept", String::as_str);
            if state == "deleting"
                && steps.stopped()
                && untouched(owner, (&mut generations, &deleting), file)?
            {
                // Not yet touched: it stays kept, as it was before you approved its deletion.
                self.settle_source_kept(owner, file, "kept", None)?;
                outcomes.push(outcome(file, false, Some(CANCELLED_FILE.into())));
                continue;
            }
            let _step = steps.step();
            let done = match state {
                "deleting" => {
                    let generation = generations.get(file.generation)?.map(|g| g.map(|(_, g)| g));
                    self.delete_kept_of(
                        owner,
                        (generation, &deleting, &tally),
                        (file, None),
                        (Proof::Stamps, reviewed.get(&file.id).copied()),
                    )?
                }
                "deleted" => outcome(file, true, None),
                "gone" => outcome(
                    file,
                    true,
                    Some("it was gone when its deletion was carried out".into()),
                ),
                _ => outcome(file, false, Some("it was left kept".into())),
            };
            outcomes.push(done);
        }
        self.write(|tx| {
            tx.execute(
                &owner.sql(
                    "UPDATE {deletions} SET finished_at = ?2, outcomes = ?3, recovery_error = NULL WHERE id = ?1",
                ),
                params![id, now(), to_json(&outcomes)],
            )?;
            Ok(())
        })?;
        Ok(Ok(()))
    }

    /// Deletes the original a conversion kept aside as kept file `id`, recorded as being deleted, as an approved
    /// deletion does: only while it still reads as `read`, the hash the conversion read it as and the ctime read
    /// through the descriptor held across the rename that kept it. Otherwise it stays kept. `held`, that descriptor,
    /// held since the conversion read it, proves it by that ctime alone, with nothing read again (ADR 0024); without
    /// it, it is hashed again through a fresh descriptor. What it reads is counted to `tally`, of the Repair's Job.
    pub(super) fn delete_converted(
        &self,
        (dir, tally): (&FolderDir, &Tally),
        id: i64,
        read: &KeptFileReviewed,
        held: Option<std::fs::File>,
    ) -> Result<KeptDeletionOutcome> {
        let file = self.read(|c| {
            Ok(c.query_row(
                &Owner::Source.sql(&format!("{KEPT_QUERY} WHERE id = ?1")),
                [id],
                kept_from_row,
            )?)
        })?;
        let scope = Scope::Source(file.source_set);
        let deleting = match open_area_deleting(self, scope, dir, true)? {
            Ok(Some(deleting)) => deleting,
            Ok(None) => {
                return Err(Error::Io(
                    "the folder kept files are deleted from is missing".into(),
                ));
            }
            Err(why) => return Err(Error::Io(why)),
        };
        let generation = open_retention(self, scope, dir, file.generation, false)?
            .map(|found| found.map(|r| r.generation));
        let proof = match held {
            Some(_) => Proof::Stamps,
            None => Proof::Hash,
        };
        self.delete_kept_of(
            Owner::Source,
            (
                generation
                    .as_ref()
                    .map(Option::as_ref)
                    .map_err(Clone::clone),
                &deleting,
                tally,
            ),
            (&file, held),
            (proof, Some(read)),
        )
    }

    fn set_slot_ctime(
        &self,
        owner: Owner,
        file: &SourceKeptFile,
        ctime: Option<i128>,
    ) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                &owner.sql("UPDATE {kept} SET slot_ctime_ns = ?2 WHERE id = ?1"),
                params![file.id, ctime.map(|c| c.to_string())],
            )?;
            Ok(())
        })
    }

    fn slot_ctime(&self, owner: Owner, file: &SourceKeptFile) -> Result<Option<i128>> {
        self.read(|c| {
            let at: Option<String> = c.query_row(
                &owner.sql("SELECT slot_ctime_ns FROM {kept} WHERE id = ?1"),
                [file.id],
                |r| r.get(0),
            )?;
            Ok(at.and_then(|at| at.parse().ok()))
        })
    }

    fn settle_source_kept(
        &self,
        owner: Owner,
        file: &SourceKeptFile,
        state: &str,
        error: Option<&str>,
    ) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                &owner.sql(
                    "UPDATE {kept} SET state = ?2, error = ?3, slot_ctime_ns = NULL,
                            deleted_at = CASE WHEN ?2 = 'kept' THEN NULL ELSE ?4 END,
                            deletion_id = CASE WHEN ?2 = 'kept' THEN NULL ELSE deletion_id END
                     WHERE id = ?1",
                ),
                params![file.id, state, error, now()],
            )?;
            Ok(())
        })
    }

    /// Deletes kept file `file`, recorded as being deleted, from wherever a stop left it: its kept entry in
    /// `generation`, its generation's folder, or its slot in `deleting`, the private folder kept files are deleted
    /// from. Moved from its kept entry, it is deleted only while `proof` shows, through the descriptor held across the
    /// move, that it is unchanged; found in its slot, as a stop left it, only once it hashes as `reviewed` through a
    /// fresh descriptor. `held`, a descriptor on it held since the read that recorded its ctime in `reviewed`, is the
    /// one moved across, in place of one opened now. What it reads is counted to `tally`.
    fn delete_kept_of(
        &self,
        owner: Owner,
        (generation, deleting, tally): (
            std::result::Result<Option<&FolderDir>, String>,
            &FolderDir,
            &Tally,
        ),
        (file, held_since): (&SourceKeptFile, Option<std::fs::File>),
        (proof, reviewed): (Proof, Option<&KeptFileReviewed>),
    ) -> Result<KeptDeletionOutcome> {
        let io = |e: std::io::Error| Error::Io(e.to_string());
        let slot = slot(owner, file);
        let generation = match generation {
            Ok(found) => found,
            Err(why) => return Ok(outcome(file, false, Some(why))),
        };
        // A stop may have left a rename unsynced: nothing is decided or recorded until both folders are synced.
        if let Some(generation) = generation {
            generation.sync().map_err(io)?;
        }
        deleting.sync().map_err(io)?;
        self.fault_point(crate::Fault::SourceKeptSynced(file.id));
        let in_slot = deleting.stat(&slot).map_err(io)?.is_some();
        let mut held = None;
        if !in_slot {
            let Some(generation) = generation else {
                self.settle_source_kept(
                    owner,
                    file,
                    "gone",
                    Some("it was gone when its deletion was carried out"),
                )?;
                return Ok(outcome(file, true, Some("it was already gone".into())));
            };
            if generation.stat(&file.kept_name).map_err(io)?.is_none() {
                self.settle_source_kept(
                    owner,
                    file,
                    "gone",
                    Some("it was gone when its deletion was carried out"),
                )?;
                return Ok(outcome(file, true, Some("it was already gone".into())));
            }
            if !is_kept(generation, &file.kept_name, file)? {
                let why = "it is no longer the file that was kept, so it is never deleted";
                self.settle_source_kept(owner, file, "kept", Some(why))?;
                return Ok(outcome(file, false, Some(why.into())));
            }
            // Read as reviewed before the rename, which moves its ctime, and held through it.
            let read = match held_since.map_or_else(|| generation.open_file(&file.kept_name), Ok) {
                Ok(read)
                    if reads_as(
                        (&read, tally),
                        file,
                        (proof, reviewed),
                        reviewed.map(|r| r.ctime_ns),
                    )? =>
                {
                    read
                }
                _ => {
                    let why = format!("{CHANGED}, so it was left kept");
                    self.settle_source_kept(owner, file, "kept", Some(&why))?;
                    return Ok(outcome(file, false, Some(why)));
                }
            };
            self.set_slot_ctime(owner, file, None)?;
            if let Err(e) = generation.rename_new(&file.kept_name, deleting, &slot) {
                let why =
                    format!("it could not be moved to be deleted ({e}), so it is never deleted");
                self.settle_source_kept(owner, file, "kept", Some(&why))?;
                return Ok(outcome(file, false, Some(why)));
            }
            let moved = rustix::fs::fstat(&read).map_err(|e| io(e.into()))?;
            if Identity::of(&moved) == Identity::from(file.identity) {
                self.set_slot_ctime(owner, file, Some(ctime_ns(&moved)))?;
            }
            held = Some(read);
            self.fault_point(crate::Fault::SourceKeptMoved(file.id));
            generation.sync().map_err(io)?;
            deleting.sync().map_err(io)?;
        }
        let kept = is_kept(deleting, &slot, file)?;
        // A descriptor opened now, not the one held across the move, proves nothing by its stamps alone.
        let (held, proof) = match held {
            Some(held) => (Some(held), proof),
            None if kept => (deleting.open_file(&slot).ok(), Proof::Hash),
            None => (None, Proof::Hash),
        };
        // Nothing to hash against: unproven, not changed.
        let unproven = proof == Proof::Hash && reviewed.and_then(|r| r.sha256.as_ref()).is_none();
        let unlinked = match &held {
            Some(held) if kept => unlink_verified(
                deleting,
                &slot,
                (held, tally),
                Identity::from(file.identity),
                &file.file,
                (proof, reviewed),
                self.slot_ctime(owner, file)?,
            )?,
            _ => Unlinked::NotTheFile,
        };
        match unlinked {
            Unlinked::Deleted => {
                deleting.sync().map_err(io)?;
                self.settle_source_kept(owner, file, "deleted", None)?;
                return Ok(outcome(file, true, None));
            }
            Unlinked::Failed(e) => {
                return Err(Error::Io(format!(
                    "{RETENTION}/{DELETING}/{slot} could not be deleted ({e})"
                )));
            }
            Unlinked::NotTheFile | Unlinked::Changed => {}
        }
        // Not the file that was kept, or changed since you reviewed it: put back, never deleted.
        let back = match generation {
            Some(generation) => deleting
                .rename_new(&slot, generation, &file.kept_name)
                .and_then(|()| generation.sync())
                .and_then(|()| deleting.sync()),
            None => Err(std::io::Error::other("its kept files folder is gone")),
        };
        match back {
            Ok(()) => {
                let why = if kept && unproven {
                    "the service stopped while deleting it, and no SHA-256 recorded when it was kept can show it is \
                     unchanged, so it was moved back and left kept; plan its deletion again"
                        .into()
                } else if kept {
                    format!("{CHANGED}, so it was moved back and left kept")
                } else {
                    "what was moved to be deleted was not the file that was kept, so it was moved back".into()
                };
                self.settle_source_kept(owner, file, "kept", Some(&why))?;
                Ok(outcome(file, false, Some(why)))
            }
            Err(e) => Err(Error::Io(format!(
                "what was moved to be deleted, at {RETENTION}/{DELETING}/{slot}, is not kept file {} and \
                 could not be moved back ({e})",
                file.id
            ))),
        }
    }
}

#[cfg(test)]
mod digest_tests {
    use super::digest;

    #[test]
    fn a_deletion_digest_is_the_sha256_of_its_compact_json() {
        let json =
            r#"{"source_set":1,"files":[],"reviewed":[{"id":2,"ctime_ns":3,"sha256":"abc"}]}"#;
        let content: stage_select_api::repair::SourceKeptDeletionContent =
            serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&content).unwrap(), json);
        assert_eq!(
            digest(&content),
            "92ff5e526f58009fd017a5ec0a238a33b38262169eb3df93d1dcab14c8d21f7d"
        );
    }
}
