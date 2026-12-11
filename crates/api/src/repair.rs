//! Repairing a Source Set: a Change Plan proposed from its latest Audit and the assessed items of Ingest Folders,
//! which you review, change and approve before anything in the Source Set changes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::additions::NewAddition;
use crate::build::{
    Approval, ExpectedRom, FileIdentity, FileStat, KeptDeletionOutcome, KeptRestoreOutcome,
};
use crate::ingest::FolderEntry;
use crate::storage::Storage;

/// What a Source Set's marker says: that it is this store's Source Set `source_set`. Its fields differ from those of
/// a Library Folder's or an Ingest Folder's marker, so none is ever read as another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSetMarker {
    pub store: String,
    pub source_set: i64,
}

/// The kind of a repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairKind {
    /// A Game whose ROMs are present under names other than the DAT's: written under the DAT's names.
    Rename,
    /// A Game whose ROMs are present but not stored as the format repairs store Games in: repacked.
    Repack,
    /// A Missing Game filled from an Ingest Folder, or a Game's missing `.cue` filled from a cue pack.
    Fill,
    /// A Game with a Mismatched or Unreadable Entry, replaced from an Ingest Folder; or a Game's Mismatched `.cue`
    /// replaced from a cue pack.
    Replace,
    /// An Entry whose payload is one ROM while its name gives another.
    Conflict,
    /// A file holding nothing a Game needs: Unmatched Entries or duplicates; or a Mismatched Entry no item replaces.
    KeepAside,
    /// A Game's file, exactly its ROMs, stored in the format the Storage Policy no longer gives it: rewritten in the
    /// one it does.
    Convert,
}

impl RepairKind {
    pub fn label(self) -> &'static str {
        match self {
            RepairKind::Rename => "rename",
            RepairKind::Repack => "repack",
            RepairKind::Fill => "fill",
            RepairKind::Replace => "replace",
            RepairKind::Conflict => "conflict",
            RepairKind::KeepAside => "set aside",
            RepairKind::Convert => "convert",
        }
    }
}

/// What to do with one repair item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairChoice {
    /// Carry out the repair the item proposes; for a Conflicting Entry, take its payload as the ROM it matches.
    Apply,
    /// Change nothing.
    Leave,
    /// Keep the file aside in the Source Set's kept files.
    KeepAside,
    /// Keep the file aside, then add its one ROM as an Addition.
    AddAddition,
}

impl RepairChoice {
    pub fn label(self) -> &'static str {
        match self {
            RepairChoice::Apply => "Apply",
            RepairChoice::Leave => "Leave",
            RepairChoice::KeepAside => "Set aside",
            RepairChoice::AddAddition => "Add to additions",
        }
    }
}

/// One thing a repair plan proposes, with the choices you have and the one it carries out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairItem {
    /// Stable across plans of the same Audit: `game:<name>`, `entry:<path>` or `entry:<path>#<member>`, or
    /// `file:<path>`.
    pub key: String,
    pub kind: RepairKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// The file the item is about, relative to the Source Set's folder. For a Game, the file it is written as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// For a Game, the files of the Source Set it is in now, which the repair reads, renames or sets aside: each
    /// relative to its folder, or `<folder>/` for the files of one folder. Empty for anything else, for a Game with no
    /// file in the Source Set, and in a plan made before it was recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
    /// For a Game, what it is read from outside the Source Set: an ingest item, as `<name> in ingest folder <root>`,
    /// or a cue pack, as `cue pack <file>`. Empty for anything else, and in a plan made before it was recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from_outside: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    pub summary: String,
    pub choices: Vec<RepairChoice>,
    pub default: RepairChoice,
    pub chosen: RepairChoice,
    /// Why the chosen repair cannot be carried out, or anything else to know about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// When it is added as an Addition: its system, name and parent Game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addition: Option<NewAddition>,
    /// When it is added as an Addition: the one ROM its file held, with its hashes, read through a
    /// descriptor while the file held still when the plan was made. It is published only while it still holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addition_rom: Option<crate::build::ExpectedRom>,
    /// When it is added as an Addition: where it is published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addition_target: Option<crate::additions::AdditionTarget>,
}

/// A file as the plan saw it, which a step changes only while it is still so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenFile {
    pub identity: FileIdentity,
    pub file: FileStat,
    pub ctime_ns: i128,
}

/// A ROM a step writes, and the Entry it is read from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairRom {
    pub rom: ExpectedRom,
    /// The file it is read from, relative to the Source Set's folder.
    pub from: String,
    /// The member of `from` it is read from; none for a loose file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// The SHA-256 of the cue pack in the store it is read from, as its `member`, rather than a file of the Source
    /// Set; `from` then names the cue pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue_pack: Option<String>,
}

/// One change a repair makes, in the order it is made. Externally tagged: a buffered (internally tagged or flattened)
/// form cannot carry the 128-bit times a [`SeenFile`] holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepairStep {
    /// Writes `target` from `roms`, each read from a file the plan saw as in `sources`, under a staged name; it is
    /// published once every file it displaces is kept aside.
    Build {
        target: String,
        roms: Vec<RepairRom>,
        sources: BTreeMap<String, SeenFile>,
        /// Written as a loose file, its one ROM, rather than a TorrentZip.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loose: bool,
    },
    /// Moves `path` into the kept files as `kept_name` in this repair's generation, without replacing anything; only
    /// once each step it `needs` is done: each Build step that reads it or replaces it has staged its file, and, for
    /// an original rather than a file in the way, each step that puts its replacement in place has done so. Besides the item it
    /// belongs to, it displaces `path` for each item it `affects`, whose steps a cancellation then never skips once it
    /// has run.
    Keep {
        path: String,
        kept_name: String,
        reason: String,
        seen: SeenFile,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        affects: Vec<String>,
    },
    /// Renames `from` to `to` without replacing anything, once `from` is read again as exactly `roms`.
    Rename {
        from: String,
        to: String,
        seen: SeenFile,
        roms: Vec<ExpectedRom>,
        /// `from` is a loose file, its one ROM, rather than a TorrentZip.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loose: bool,
    },
    /// Publishes the staged file of the Build step `build` as its target, without replacing anything.
    Publish { build: u32, target: String },
    /// Moves the Ingest Folder item `item` into the Source Set as `target`, written as a Game is stored; its original
    /// is deleted only when `exact` is set and what was written reads as exactly that ROM, and kept in the Ingest
    /// Folder's kept files otherwise.
    Fill {
        target: String,
        ingest_root: String,
        item: i64,
        name: String,
        seen: SeenFile,
        sha256: Option<String>,
        roms: Vec<RepairRom>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exact: Option<ExpectedRom>,
        /// Written as a loose file, its one ROM, rather than a TorrentZip.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        loose: bool,
        /// The item is left where it is once this file is written, as another Fill step reads it too, such as a ZIP
        /// more files of a loose folder are extracted from, or a CHD more Disks are copied from. The last of them moves
        /// it, unless a fill from it is left, when every one copies it and it stays for that one.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        leave: bool,
    },
    /// Deletes `path`, the original a conversion read, kept aside by the Keep step `keep`, once the file the Build
    /// step `build` wrote and the Publish step `publish` put in place is verified, and only while the original still
    /// reads as the conversion read it. Otherwise it stays in the kept files. A conversion into a loose folder
    /// writes a file for each ROM: each other Build step and the Publish step that put its file in place are in
    /// `also`, and every one must verify.
    Delete {
        path: String,
        build: u32,
        keep: u32,
        publish: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<(u32, u32)>,
    },
}

impl RepairStep {
    /// What the step does, as one line.
    pub fn describe(&self) -> String {
        match self {
            RepairStep::Build { target, roms, .. } => {
                let mut from: Vec<&str> = roms.iter().map(|r| r.from.as_str()).collect();
                from.dedup();
                format!("write {target} from {}", from.join(", "))
            }
            RepairStep::Keep {
                path, kept_name, ..
            } => format!("set {path} aside as {kept_name}"),
            RepairStep::Rename { from, to, .. } => format!("rename {from} to {to}"),
            RepairStep::Publish { target, .. } => format!("put the new {target} in place"),
            RepairStep::Fill {
                target,
                ingest_root,
                name,
                ..
            } => format!("write {target} from {name} in ingest folder {ingest_root}"),
            RepairStep::Delete { path, .. } => {
                format!("delete the original {path} once its converted file is verified")
            }
        }
    }
}

/// A planned step, with the item it carries out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedStep {
    pub item: String,
    pub step: RepairStep,
}

/// What a repair plan covers, in the order its digest is computed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairPlanContent {
    pub source_set: String,
    pub set_id: i64,
    pub root: String,
    pub path: String,
    /// The Audit the plan is proposed from; it must still be the Source Set's latest when you approve.
    pub audit: i64,
    pub dat_revision: String,
    /// The generation this repair keeps files under.
    pub generation: u64,
    /// Whether this repair writes the Source Set's marker, as the first repair of a Source Set does.
    pub creates_marker: bool,
    pub folder: FileIdentity,
    pub items: Vec<RepairItem>,
    pub steps: Vec<PlannedStep>,
    /// Every entry in the Source Set but Stage Select's own, by path relative to its folder, as it was when the plan
    /// was made. Anything changed since refuses the approval.
    pub fingerprint: Vec<FolderEntry>,
    /// What the plan leaves as it is, and why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Each Game the plan leaves Incomplete because no source holds a ROM it lacks: what it lacks, where Stage Select
    /// looked, and what would fill it. A Game with no file at all is Missing, and not listed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_incomplete: Vec<LeftIncomplete>,
    /// The Storage Policy the plan follows for the Source Set's system; it must still be the policy when you
    /// approve.
    #[serde(default, skip_serializing_if = "crate::storage::is_default")]
    pub storage: Storage,
    /// Sets the whole Source Set aside: every file is kept aside where it is, and once each is, the Source Set is
    /// unregistered.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub set_aside: bool,
    /// The Source Set's Coverage when the plan was made (ADR 0021): it proposes no fill for a Game outside it. None
    /// when the Source Set covers every Game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Vec<String>>,
    /// The most free space the plan needs in each Root it writes in to release placed CHDs (ADR 0023), by the Root's
    /// name: each CHD, and each file laid out beside it, set aside where no rename is proven to take it. It is refused
    /// before it runs unless each Root has that free. Empty when it releases none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub needs: BTreeMap<String, u64>,
}

/// A Game a repair leaves Incomplete because nothing it read holds a ROM the Game lacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftIncomplete {
    pub game: String,
    /// The DAT the Game is of, by its name: the one whose cue packs a `.cue` sheet is looked for in.
    pub dat: String,
    /// Each ROM the Game lacks that no source holds, in the DAT's order, with what would fill it.
    pub lacks: Vec<LackedRom>,
    /// Whether the Game is placed in a Library Folder (ADR 0023): then only its files there were looked in, not the
    /// Source Set's folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub placed: bool,
    /// Every Ingest Folder looked in, by its Root's name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ingest_folders: Vec<String>,
    /// Every cue pack of the DAT looked in, by its file name, as imported.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cue_packs: Vec<String>,
    /// Whether the Game is stored so that an Ingest Folder item fills it only when it holds the Game whole, as a ZIP
    /// is: then a `.cue` sheet no cue pack holds comes in an item holding the whole Game. A loose folder takes a ROM
    /// at a time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub whole: bool,
    /// The plan's item that fills what it can of the Game, by its key, when one does and its steps write something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// A ROM a Game left Incomplete lacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LackedRom {
    pub name: String,
    pub fill: Fill,
}

/// What would fill a ROM no source holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    /// An item holding the Game, added to an Ingest Folder.
    IngestItem,
    /// A `.cue` sheet, while no cue pack is imported for the DAT: a cue pack for it.
    ImportCuePack,
    /// A `.cue` sheet that no cue pack imported for the DAT holds: another cue pack, or an Ingest Folder item.
    NotInCuePacks,
    /// A MAME Disk (ADR 0026): its CHD, in a folder named for the Game, added to an Ingest Folder, as a file of its
    /// own rather than in an archive.
    IngestDisk,
    /// A ROM of a clone its parent's merged ZIP holds: a file holding the clone, added to the Source Set and audited,
    /// which a repair merges in. No Ingest Folder item fills a clone of a merged set.
    SourceSetFile,
}

impl Fill {
    /// Whether a cue pack would fill it.
    pub fn is_cue(self) -> bool {
        matches!(self, Fill::ImportCuePack | Fill::NotInCuePacks)
    }
}

/// How an item added to an Ingest Folder reaches a plan: a plan reads only the items a scan assessed.
const SCAN: &str = "Then choose Scan now on that ingest folder, and plan again once the item shows Matches \
                    source set";

impl LeftIncomplete {
    /// Whether a cue pack would fill some ROM it lacks: a `.cue` sheet.
    pub fn lacks_cue(&self) -> bool {
        self.lacks.iter().any(|r| r.fill.is_cue())
    }

    /// What the Game lacks: "Quest (USA) lacks Quest (USA).cue".
    pub fn lacks_line(&self) -> String {
        let names: Vec<&str> = self.lacks.iter().map(|r| r.name.as_str()).collect();
        format!("{} lacks {}", self.game, listed(&names))
    }

    /// Where Stage Select looked for what the Game lacks, and what it found nothing in, as sentences.
    pub fn looked_line(&self) -> String {
        let mut places = vec![match self.placed {
            true => "its files where it is placed".to_owned(),
            false => "your source set".to_owned(),
        }];
        match self.ingest_folders.as_slice() {
            [] => {}
            [one] => places.push(format!("ingest folder {one}")),
            many => places.push(format!("ingest folders {}", listed(many))),
        }
        let cue = self.lacks_cue();
        match self.cue_packs.as_slice() {
            _ if !cue => {}
            [] => {}
            [one] => places.push(format!("cue pack {one}")),
            many => places.push(format!("cue packs {}", listed(many))),
        }
        // Each place is its own phrase, as a place may name a list of its own.
        let places = match places.as_slice() {
            [one] => format!("in {one}"),
            [a, b] => format!("in {a} and in {b}"),
            [init @ .., last] => format!("in {}, and in {last}", init.join(", in ")),
            [] => unreachable!("the source set is always looked in"),
        };
        let mut line = format!("Stage Select looked {places}.");
        if self.ingest_folders.is_empty() {
            line.push_str(" You have no ingest folder.");
        }
        if cue && self.cue_packs.is_empty() {
            line.push_str(&format!(" You have imported no cue pack for {}.", self.dat));
        }
        line
    }

    /// What would fill the ROMs the Game lacks that `fill` fills, addressed to you.
    pub fn fill_line(&self, fill: Fill) -> String {
        match fill {
            Fill::IngestItem => format!(
                "Add an item holding {} to an ingest folder. {SCAN}.",
                self.game
            ),
            // A scan matches a Disk by its CHD's header alone, and never opens a CHD inside a ZIP or 7z.
            Fill::IngestDisk => format!(
                "Add a folder named {} holding its CHD to an ingest folder. Put the CHD itself in the folder, \
                 extracted from any ZIP or 7z: a scan reads only a CHD on its own. {SCAN}.",
                self.game
            ),
            Fill::SourceSetFile => format!(
                "Add a file holding {} to your source set, audit your source set, then plan again: the repair \
                 merges it into its parent's ZIP.",
                self.game
            ),
            Fill::ImportCuePack => format!("Import a cue pack for {}, then plan again.", self.dat),
            // A whole Game's item fills a ZIP; a loose folder takes the sheet alone.
            Fill::NotInCuePacks if self.whole => format!(
                "The cue packs you imported for {} don't hold this sheet: import one that does, then plan again. \
                 Or add an item holding the whole of {}, its sheet included, to an ingest folder. {SCAN}.",
                self.dat, self.game
            ),
            Fill::NotInCuePacks => format!(
                "The cue packs you imported for {} don't hold this sheet: import one that does, then plan again. \
                 Or add an item holding the sheet to an ingest folder. {SCAN}.",
                self.dat
            ),
        }
    }
}

/// `names` joined as a list: "a", "a and b", "a, b and c".
fn listed<S: AsRef<str>>(names: &[S]) -> String {
    match names {
        [] => String::new(),
        [one] => one.as_ref().to_owned(),
        [init @ .., last] => format!(
            "{} and {}",
            init.iter()
                .map(AsRef::as_ref)
                .collect::<Vec<_>>()
                .join(", "),
            last.as_ref()
        ),
    }
}

/// What a repair of one item did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairOutcome {
    pub item: String,
    pub done: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A repair Change Plan for a Source Set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairPlan {
    pub id: i64,
    /// The SHA-256 of the canonical JSON of `content`, which an approval binds to.
    pub digest: String,
    pub created_at: String,
    pub content: RepairPlanContent,
    pub approval: Option<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<RepairOutcome>,
    /// Why recovery could not finish it when the service last started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_error: Option<String>,
    /// The incremental Audit the repair queued once it finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_job: Option<i64>,
    /// Set while that Audit waits for another Job of the Source Set to end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub audit_owed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_error: Option<String>,
    /// The latest Repair Job that carries it out, once it is approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<i64>,
}

/// The body of a request for a repair plan: a choice for each item whose default you change, by its key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanRepair {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub choices: BTreeMap<String, RepairChoice>,
    /// For each item you add as an Addition: its system, name and parent Game, by its key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub additions: BTreeMap<String, NewAddition>,
}

/// A file a repair kept aside in a Source Set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceKeptFile {
    pub id: i64,
    /// The Source Set it was kept in; for a kept file of an Additions Set or an Ingest Folder, that set or folder.
    pub source_set: i64,
    /// The repair that kept it; for a kept file of an Additions Set, the Addition retired; for one of an Ingest Folder,
    /// the plan that kept it. None when a Build kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<i64>,
    /// The Build that kept it: an original a Build placing its Game could not prove unchanged (Single Copy, ADR 0023).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<i64>,
    pub generation: u64,
    /// Where it was, relative to the Source Set's folder.
    pub name: String,
    pub kept_name: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    pub file: FileStat,
    pub identity: FileIdentity,
    pub kept_at: String,
}

/// What deleting kept files of a Source Set covers: each file as the store recorded it, and as it was read when
/// the deletion was planned. A deletion of kept files of an Additions Set or an Ingest Folder has the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceKeptDeletionContent {
    /// The Source Set; for an Additions Set or an Ingest Folder, its id.
    pub source_set: i64,
    pub files: Vec<SourceKeptFile>,
    #[serde(default)]
    pub reviewed: Vec<KeptFileReviewed>,
}

/// A kept file as `fstat` showed it, through a descriptor, when its deletion was planned: its identity, size and mtime
/// are the ones it was kept with, and this is its ctime. It is deleted only while all four are still the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptFileReviewed {
    pub id: i64,
    /// Nanoseconds since the Unix epoch.
    pub ctime_ns: i128,
    /// The SHA-256 recorded when it was kept, if one was; a plan an earlier release made holds the one it read.
    /// Recovering the deletion after a stop deletes the file only once it hashes as this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

/// A plan to delete kept files of a Source Set, carried out once you approve it with its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceKeptDeletion {
    pub id: i64,
    /// The name of the Source Set, the system of the Additions Set, or the Root of the Ingest Folder whose kept
    /// files it deletes; none once that is forgotten. Not part of what the digest binds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub digest: String,
    pub created_at: String,
    pub content: SourceKeptDeletionContent,
    pub approval: Option<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<KeptDeletionOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_error: Option<String>,
}

/// What restoring kept files of a Source Set, or of an Ingest Folder (`source_set` then its id), covers: each file
/// picked as the store recorded it; as `fstat` showed each it will put back when the restore was planned; and each it
/// refuses to, with why, such as its name being taken. Each goes back to its `name` only while that name is free and
/// it is still as reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceKeptRestoreContent {
    pub source_set: i64,
    pub files: Vec<SourceKeptFile>,
    pub reviewed: Vec<KeptFileReviewed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused: Vec<KeptRestoreRefusal>,
}

/// A kept file a restore was planned with but won't put back, by its id, and why: its name is taken, a folder of its
/// path is blocked by a file, or a scan of its Ingest Folder couldn't see it there. Approving the restore leaves it
/// kept, and its outcome says why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptRestoreRefusal {
    pub id: i64,
    pub why: String,
}

/// A plan to restore kept files of a Source Set, each back to where it was, carried out once you approve it with its
/// digest. The Source Set is Stale once it restored any, until its next Audit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceKeptRestore {
    pub id: i64,
    /// The name of the Source Set whose kept files it restores; none once it is forgotten. Not part of what the
    /// digest binds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub digest: String,
    pub created_at: String,
    pub content: SourceKeptRestoreContent,
    pub approval: Option<Approval>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<KeptRestoreOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quest(lacks: &[(&str, Fill)], ingest: &[&str], packs: &[&str]) -> LeftIncomplete {
        LeftIncomplete {
            game: "Quest (USA)".into(),
            dat: "Redump/Test - System".into(),
            lacks: (lacks.iter())
                .map(|&(name, fill)| LackedRom {
                    name: name.into(),
                    fill,
                })
                .collect(),
            placed: false,
            ingest_folders: ingest.iter().map(|s| s.to_string()).collect(),
            cue_packs: packs.iter().map(|s| s.to_string()).collect(),
            whole: false,
            item: None,
        }
    }

    #[test]
    fn a_game_left_incomplete_names_what_it_lacks_where_stage_select_looked_and_what_fills_it() {
        let cue = ("Quest (USA).cue", Fill::ImportCuePack);
        let track = ("Quest (USA) (Track 3).bin", Fill::IngestItem);
        let q = quest(&[cue, track], &["in"], &[]);
        assert_eq!(
            q.lacks_line(),
            "Quest (USA) lacks Quest (USA).cue and Quest (USA) (Track 3).bin"
        );
        assert_eq!(
            q.looked_line(),
            "Stage Select looked in your source set and in ingest folder in. You have imported no cue pack for \
             Redump/Test - System."
        );
        assert_eq!(
            q.fill_line(Fill::ImportCuePack),
            "Import a cue pack for Redump/Test - System, then plan again."
        );
        assert_eq!(
            q.fill_line(Fill::IngestItem),
            "Add an item holding Quest (USA) to an ingest folder. Then choose Scan now on that ingest folder, and plan again once the item shows Matches source set."
        );
    }

    #[test]
    fn a_sheet_no_cue_pack_holds_comes_alone_for_a_loose_folder_and_with_the_whole_game_for_a_zip()
    {
        let loose = quest(
            &[("Quest (USA).cue", Fill::NotInCuePacks)],
            &["in"],
            &["a.zip"],
        );
        assert_eq!(
            loose.fill_line(Fill::NotInCuePacks),
            "The cue packs you imported for Redump/Test - System don't hold this sheet: import one that does, then \
             plan again. Or add an item holding the sheet to an ingest folder. Then choose Scan now on that ingest folder, and plan again once the item shows Matches source set."
        );
        let zip = LeftIncomplete {
            whole: true,
            ..loose
        };
        assert_eq!(
            zip.fill_line(Fill::NotInCuePacks),
            "The cue packs you imported for Redump/Test - System don't hold this sheet: import one that does, then \
             plan again. Or add an item holding the whole of Quest (USA), its sheet included, to an ingest folder. Then choose Scan now on that ingest folder, and plan again once the item shows Matches source set."
        );
    }

    #[test]
    fn a_disk_no_ingest_folder_holds_is_filled_by_its_chd_in_a_folder_named_for_the_game() {
        let mut q = quest(&[("quest.chd", Fill::IngestDisk)], &["in"], &[]);
        q.game = "blaster".into();
        assert!(!q.lacks_cue());
        assert_eq!(
            q.fill_line(Fill::SourceSetFile),
            "Add a file holding blaster to your source set, audit your source set, then plan again: the repair \
             merges it into its parent's ZIP."
        );
        assert_eq!(
            q.fill_line(Fill::IngestDisk),
            "Add a folder named blaster holding its CHD to an ingest folder. Put the CHD itself in the folder, \
             extracted from any ZIP or 7z: a scan reads only a CHD on its own. Then choose Scan now on that ingest \
             folder, and plan again once the item shows Matches source set."
        );
    }

    #[test]
    fn the_cue_packs_looked_in_are_named_only_when_a_cue_sheet_is_lacked() {
        let packs = ["a.zip", "b.zip"];
        let cue = quest(
            &[("Quest (USA).cue", Fill::NotInCuePacks)],
            &["in", "drop"],
            &packs,
        );
        assert_eq!(
            cue.looked_line(),
            "Stage Select looked in your source set, in ingest folders in and drop, and in cue packs a.zip and \
             b.zip."
        );
        assert!(cue.fill_line(Fill::NotInCuePacks).starts_with(
            "The cue packs you imported for Redump/Test - System don't hold this sheet"
        ));
        let track = quest(&[("Quest (USA).bin", Fill::IngestItem)], &[], &packs);
        assert_eq!(
            track.looked_line(),
            "Stage Select looked in your source set. You have no ingest folder."
        );
        let placed = LeftIncomplete {
            placed: true,
            ..quest(&[("Quest (USA).bin", Fill::IngestItem)], &["in"], &[])
        };
        assert_eq!(
            placed.looked_line(),
            "Stage Select looked in its files where it is placed and in ingest folder in."
        );
    }

    #[test]
    fn a_game_left_incomplete_records_only_what_it_says() {
        let q = quest(&[("Quest (USA).cue", Fill::ImportCuePack)], &[], &[]);
        let json = serde_json::to_value(&q).unwrap();
        assert_eq!(json["lacks"][0]["fill"], "import_cue_pack");
        assert!(json.get("placed").is_none() && json.get("item").is_none());
        assert!(json.get("whole").is_none());
    }
}
