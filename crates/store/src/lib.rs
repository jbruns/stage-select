//! The store (ADR 0003): one SQLite database in a store directory, with DAT blobs under `dats/<sha256>`.

mod additions;
mod audits;
mod beneath;
mod blobs;
mod builds;
pub mod calibration;
mod carry;
pub mod ceilings;
mod checks;
mod coverage;
mod cue_packs;
mod cue_verdicts;
mod dat_change;
mod dat_deletion;
mod dats;
mod exports;
pub mod fetch;
mod folder_deletion;
mod folder_dir;
mod folder_moves;
mod folders;
mod ingest;
mod jobs;
mod kept;
mod kept_jobs;
mod lifecycle;
mod made_folders;
mod migrations;
pub mod observe;
mod permissions;
mod placements;
pub mod plan_meter;
mod plans;
mod profiles;
mod recreate;
mod removed;
mod repairs;
pub mod romm;
mod romm_additions;
pub mod roots;
mod sbi_packs;
mod selections;
mod service;
mod sets;
pub mod settings;
mod stale;
mod storage;
mod support_files;

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

pub use audits::StoredAudit;
pub use coverage::RegionReader;
pub use cue_packs::{CUE_PACK_LIMIT, CUE_PACKS};
pub use exports::{Export, FixdatScope};
pub use ingest::OwedAudits;
pub use jobs::Interruption;
pub use plan_meter::PlanMeter;
pub use sbi_packs::SBI_PACKS;
pub use selections::SelectionInput;
pub use service::LastStop;
pub use stage_select_api::{
    AuditSummary, DatRevisionRecord, DeletedDatRevision, DeletionBlocker, DeletionBlockerKind,
    ImportOutcome, Job, JobState, LastVerified, SourceSetRecord, Workers,
};
pub use support_files::{SUPPORT_FILE_LIMIT, SUPPORT_FILES};

/// The database's file name in the store directory.
pub const DATABASE: &str = "stage-select.sqlite";
/// The directory, in the store directory, that holds DAT blobs.
pub const DATS: &str = "dats";
/// The directory, in the store directory, that holds the DAT-exact cue sheets of CDs placed as CHD, which a CHD doesn't
/// hold, as content-addressed blobs `cues/<sha256>` (ADR 0023).
pub const CUES: &str = "cues";
/// The directory, in the store directory, that holds the backups taken before migrations.
pub const BACKUPS: &str = "backups";
/// The directory, in the store directory, that holds per-run scratch folders, such as a Selection's Retool run.
/// Each run deletes its own folder.
pub const TMP: &str = "tmp";
/// The file, in the store directory, that an open store holds an exclusive lock on.
pub const LOCK: &str = "lock";

const BUSY_TIMEOUT: Duration = Duration::from_secs(30);
/// The most reader connections [`Store::read`] keeps and lends at once. Each holds its own page cache, so a caller
/// beyond them waits for one to be free rather than opening another (#546). A read nested in a read or in a write, and
/// one read at a client's pace, opens one of its own beside them ([`Store::read_apart`]).
const READERS: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("store: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("store: {0}")]
    Io(String),
    /// The request cannot be carried out as asked.
    #[error("{0}")]
    Refused(String),
    /// What the request names does not exist.
    #[error("{0}")]
    NotFound(String),
    /// The request was made against a state that has since changed, such as an edit of an older Profile version.
    #[error("{0}")]
    Conflict(String),
    /// A Source Set already has a Job of this kind Queued or Running.
    #[error("source set {source_set} already has an active {}: job {job}", .kind.as_str())]
    JobActive {
        source_set: String,
        job: i64,
        kind: stage_select_api::JobKind,
    },
    /// A DAT Revision can't be deleted while something still depends on it: `message` says what, for you to read.
    #[error("{message}")]
    RevisionInUse {
        message: String,
        blockers: Vec<stage_select_api::DeletionBlocker>,
    },
    #[error(transparent)]
    Audit(#[from] stage_select_engine::Error),
    /// Games' regions can't be read: no reader was set by [`Store::set_regions`], as when the Selection engine's
    /// clone lists aren't available. What needs a Coverage, or regions, can't be worked out until they are.
    #[error("{0}")]
    RegionsUnavailable(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn io_error(path: &Path, err: std::io::Error) -> Error {
    Error::Io(format!("{}: {err}", path.display()))
}

pub(crate) fn now() -> String {
    jiff::Timestamp::now().to_string()
}

/// An open store: one writer connection that serialises writes, and a pool of readers. Only one process at a
/// time may open a store, so the writer is the only one.
pub struct Store {
    dir: PathBuf,
    writer: Mutex<Connection>,
    readers: Readers,
    /// Holds the exclusive lock on `lock` until the store is dropped.
    _lock: Lock,
    fault: Mutex<Option<FaultHook>>,
    /// Held while Additions are published, so that only one caller settles them at a time.
    publishing: Mutex<()>,
    /// Held while an Additions Set's folder is created.
    set_dirs: Mutex<()>,
    /// Held while a plan retries the cleanup of a Library Folder's stopped Builds, so that no two retry at once.
    recovering: Mutex<()>,
    /// Held while a registration is made or Unregistered, its marker written or removed, or a Library Folder's move
    /// reserves its destination, so that none of them interleave. Taken before the writer, never inside a write.
    lifecycle: Mutex<()>,
    /// What receives each occurrence as its write commits.
    observer: std::sync::OnceLock<observe::Observer>,
    /// The Ceilings in force, and the pools and gates every Job shares to keep to them: worked out from the
    /// Roots and settings on first use, and again as they or a Calibration change them.
    ceilings: ceilings::Live,
    /// The pace in the settings, which running Jobs read at each file.
    pace: std::sync::RwLock<stage_select_api::settings::Pace>,
    /// The largest 7z dictionary in the settings, in MiB, which each Job reads as it starts.
    max_dictionary_mib: std::sync::atomic::AtomicU32,
    /// Every registered Root, replaced whole as one changes.
    roots: std::sync::RwLock<std::sync::Arc<roots::Roots>>,
    /// Held across each settings update's commit and publication, so they happen in the same order.
    settings_update: std::sync::Mutex<()>,
    /// Reads a Game's regions from its name, for Coverage; set by [`Store::set_regions`].
    regions: std::sync::OnceLock<coverage::RegionReader>,
    /// Counts the bytes and files every Job reads and writes, for each Job, each Root and in total.
    meter: stage_select_engine::meter::Meter,
    /// Whether a repair carries a Placed Game's file between folders by a copy, as across filesystems, though one
    /// rename would do: set by [`Store::copy_across_filesystems`].
    copy_across: std::sync::atomic::AtomicBool,
    /// The bytes free a test says every Root has, in place of what its filesystem says: set by
    /// [`Store::pretend_free_space`]. `u64::MAX` says none.
    free_space: std::sync::atomic::AtomicU64,
    /// The hunks above which a CHD is a large one, waiting its turn among the large CHDs in the making: the API's
    /// threshold, unless a test sets a smaller one.
    large_chd_hunks: std::sync::atomic::AtomicU64,
    /// The largest DVD image a plan lays out, or a build makes, a CHD of: the maker's limit, unless a test sets a
    /// smaller one.
    dvd_image_limit: std::sync::atomic::AtomicU64,
    /// A refusal tests record for each cue sheet a plan judges whose name holds the first part, in place of the
    /// maker's verdict: standing in for a disc chdman made a CHD of whose cue sheet the maker refuses.
    #[cfg(feature = "test-seams")]
    cue_refusal_override: std::sync::Mutex<Option<(String, String)>>,
    /// How many of this store's syncs of the RomM Additions collection wait their turn, for tests.
    romm_syncs_waiting: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// What the latest check of each folder found of its permissions, since the service started.
    permissions: permissions::Checked,
    /// Where what is read for no Job is counted: nowhere, unless a test says ([`Store::meter_outside_jobs`]).
    outside_jobs: Mutex<stage_select_engine::meter::Tally>,
    /// The 7z unpacked once for the moves of the one original several Fill steps of a repair read, if any.
    unpacked: Mutex<ingest::moves::UnpackSlot>,
}

// The seams let a caller make an entry read as another user's, so no optimized build, which every shipped binary is,
// may have them: `cargo build --release --all-features`, or a dependent that turns the feature on, fails here. The
// store's tests build with debug assertions, as `cargo test` and `cargo nextest run` do by default.
#[cfg(all(feature = "test-seams", not(debug_assertions)))]
compile_error!(
    "the store's test-seams feature is for its own tests only, and never builds with --release; build without it"
);

/// Makes the entry at `path` read, wherever Stage Select checks who owns one of its own entries, as owned by the user
/// and group `owner`, or, with `None`, by whoever its filesystem says: an owner other than the test's own user, or a
/// group it isn't in, which an unprivileged test can't otherwise arrange. It holds for every store in the process, by
/// the entry's identity. Only with the `test-seams` feature, which only the store's own tests enable.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn pretend_owner(path: &Path, owner: Option<(u32, u32)>) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let st = std::fs::symlink_metadata(path)?;
    folder_dir::pretend_owner(
        folder_dir::Identity {
            dev: st.dev(),
            ino: st.ino(),
        },
        owner,
    );
    Ok(())
}

/// Makes the folder at `path` a mount of its own while `on`: a rename into it from outside it, or out of it, fails
/// with `EXDEV`, as one between two bind mounts of a filesystem does though both report its device. Only with the
/// `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn pretend_mount(path: &Path, on: bool) {
    folder_dir::pretend_mount(path, on);
}

/// Makes the folder at `path`, and each below it, read as on device `dev` while it is given, as a filesystem mounted
/// there again with a new device number reads: only where a Recreate looks for a mount point. Only with the
/// `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn pretend_device(path: &Path, dev: Option<u64>) {
    folder_dir::pretend_device(path, dev);
}

#[cfg(feature = "test-seams")]
thread_local! {
    static STATEMENTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many SQL statements every store in the process has started on this thread: each store runs its statements on
/// the thread that calls it. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn statements_run() -> u64 {
    STATEMENTS.with(std::cell::Cell::get)
}

#[cfg(feature = "test-seams")]
thread_local! {
    static PAGES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many database pages the reads of every store in the process have touched on this thread, from their reader
/// connections' page caches or from the file: what a read costs once a write has left those caches stale, as an
/// Audit's writes do. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn pages_read() -> u64 {
    PAGES.with(std::cell::Cell::get)
}

/// Runs `f` on the reader `conn`, counting the pages it touches to [`pages_read`] with the `test-seams` feature.
fn counting_pages<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    #[cfg(feature = "test-seams")]
    {
        use rusqlite::ffi;
        let touched = |reset: bool| {
            [
                ffi::SQLITE_DBSTATUS_CACHE_HIT,
                ffi::SQLITE_DBSTATUS_CACHE_MISS,
            ]
            .into_iter()
            .map(|op| {
                let (mut now, mut highest) = (0, 0);
                // SAFETY: the handle is `conn`'s, open for this call, and SQLite only writes the two counters.
                let rc = unsafe {
                    ffi::sqlite3_db_status(
                        conn.handle(),
                        op,
                        &mut now,
                        &mut highest,
                        i32::from(reset),
                    )
                };
                debug_assert_eq!(rc, ffi::SQLITE_OK);
                u64::try_from(now).unwrap_or(0)
            })
            .sum::<u64>()
        };
        touched(true);
        let out = f(conn);
        let pages = touched(true);
        PAGES.with(|p| p.set(p.get() + pages));
        out
    }
    #[cfg(not(feature = "test-seams"))]
    f(conn)
}

/// How many bytes of files this thread has read: every byte any store read on it, through whatever meter, if any,
/// counted it. So that a read counted to no meter still shows. Only with the
/// `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn payload_read() -> u64 {
    stage_select_engine::meter::read_on_this_thread()
}

/// Makes every copy on this thread that the kernel would make itself copy as `how` says, on any platform, or, with
/// `None`, as the kernel does. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn pretend_kernel_copy(how: Option<stage_select_engine::meter::PretendKernel>) {
    stage_select_engine::meter::pretend_kernel_copy(how);
}

#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub use stage_select_engine::meter::PretendKernel;

/// What a test does to each Audit report this thread makes before the store records it.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub type ReportHook = Box<dyn Fn(&mut stage_select_api::report::Report)>;

#[cfg(feature = "test-seams")]
thread_local! {
    static AMEND_REPORTS: std::cell::RefCell<Option<ReportHook>> = const { std::cell::RefCell::new(None) };
}

/// Runs `hook` on each Audit report this thread makes, before the store records it, or, with `None`, nothing: so that
/// a test can record an Audit of a Source Set far larger than it writes files for. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn amend_audit_reports(hook: Option<ReportHook>) {
    AMEND_REPORTS.with(|h| *h.borrow_mut() = hook);
}

/// Applies the hook [`amend_audit_reports`] set, if any, to `report`.
#[cfg(feature = "test-seams")]
fn amend_report(report: &mut stage_select_api::report::Report) {
    AMEND_REPORTS.with(|h| {
        if let Some(hook) = h.borrow().as_ref() {
            hook(report);
        }
    });
}

/// Runs `hook` on this thread, or, with `None`, nothing, each time a ZIP being verified and stamped in one read has
/// had a member checked and is about to read the next, passing it the ZIP. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn hook_between_members(hook: Option<stage_select_engine::build::MembersHook>) {
    stage_select_engine::build::hook_between_members(hook);
}

/// What a test runs at each [`Fault`] point.
#[doc(hidden)]
pub type FaultHook = std::sync::Arc<dyn Fn(Fault) + Send + Sync>;

/// A point at which a Build stops as if the service were killed there, for tests of its recovery.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// After the file of the item with this sequence number is written and verified in the staging folder, or, for a
    /// placed file it renames, held open as it was read, before the next file of its unit is.
    Staged(i64),
    /// After the publish intent of the item with this sequence number is committed, before its file is renamed.
    BeforePublish(i64),
    /// After the file of the item with this sequence number is renamed into place, before either folder is synced.
    PublishedUnsynced(i64),
    /// After the file of the item with this sequence number is renamed into place and the folder it went in is
    /// synced, a disc layout folder included: by the Build, or by its recovery.
    ParentSynced(i64),
    /// After the file of the item with this sequence number is renamed into place and both folders are synced, before
    /// the store records it.
    AfterPublish(i64),
    /// After the placed file the item with this sequence number renames is moved into the staging folder, once its
    /// unit committed, before the next file of its unit is.
    RenamedAside(i64),
    /// After the intent to keep aside the file of the item with this sequence number is committed, before it is
    /// moved.
    BeforeKeep(i64),
    /// Before the file the item with this sequence number keeps aside is read whole, to be hashed: not reached when
    /// the hash its Build read while repacking it is trusted.
    KeepRead(i64),
    /// After the file of the item with this sequence number is moved into the retention area, before the store
    /// records it kept.
    AfterKeep(i64),
    /// After the file of the item with this sequence number is moved into the retention area, before either folder is
    /// synced.
    KeptUnsynced(i64),
    /// After the file of the removal with this sequence number is kept aside to clear the way for a file of its
    /// release's other disc layout, before the disc layout folder it emptied, if any, is removed.
    Cleared(i64),
    /// After the intent to move the entry of a cleanup's item with this sequence number is committed, before it is
    /// renamed.
    BeforeMove(i64),
    /// After the entry of a cleanup's item with this sequence number is renamed, before either folder is synced.
    AfterMove(i64),
    /// After the entry of a cleanup's item with this sequence number is renamed and both folders are synced, before
    /// the store records it moved.
    MoveSynced(i64),
    /// After a folder Stage Select is creating in a Library Folder is made under its temporary name, before it is
    /// opened and checked.
    MadeDir,
    /// After a folder Stage Select is creating in a Library Folder is made and recorded under its temporary name,
    /// before it is renamed into place.
    BeforePublishDir,
    /// As [`Fault::MadeDir`], for a Build's staging directory.
    MadeStaging,
    /// After a folder Stage Select is creating in a Library Folder is renamed into place, before its parent is
    /// synced and its identity recorded under its name.
    PublishedDir,
    /// As [`Fault::BeforePublishDir`], for a Build's staging directory.
    BeforePublishStaging,
    /// After the intent to delete the kept file with this id is committed and it is found to be the kept file, before
    /// it is moved into the private folder it is deleted from.
    BeforeDeleteMove(i64),
    /// After the kept file with this id is renamed into the private folder it is deleted from, before the ctime read
    /// through the descriptor held across that rename is recorded.
    DeleteMoveUnrecorded(i64),
    /// After the kept file with this id is moved into the private folder it is deleted from, before it is checked.
    AfterDeleteMove(i64),
    /// When recovery finds something where the kept file with this id was moved to be deleted, before it checks it.
    DeletingFound(i64),
    /// After what was moved aside to delete the kept file with this id, not being that file, is recorded, before it is
    /// moved back.
    Quarantined(i64),
    /// After what was held aside for the kept file with this id is moved back, before either folder is synced.
    MovedBack(i64),
    /// After what was held aside for the kept file with this id is moved back and both folders are synced, before the
    /// store records it kept again.
    MoveBackSynced(i64),
    /// After the kept file with this id is deleted, before the store records it deleted.
    AfterUnlink(i64),
    /// After a cleanup is planned from what its folder holds, before the plan and the folder's check are stored.
    Scanned,
    /// After a placing item with this sequence number commits its intent to rename its Source Set file into the
    /// Library Folder, before the rename.
    PlaceRenaming(i64),
    /// After the Source Set file of a placing item with this sequence number is renamed into the Library Folder,
    /// before either folder is synced or anything is recorded.
    PlaceMoved(i64),
    /// After the Source Set file of a placing item with this sequence number is copied into the Library Folder and
    /// read back, before its Game is recorded placed.
    PlaceCopied(i64),
    /// After the Game of a placing item with this sequence number is recorded placed, before its Source Set files are
    /// deleted.
    PlaceRecorded(i64),
    /// After the cue sheet of a placing item with this sequence number that places a CD as CHD is kept in the store,
    /// written and synced, before the item records it.
    PlaceCueKept(i64),
    /// After a Source Set file of a placing item with this sequence number is set aside to delete and read back,
    /// before the placed file is checked a last time and it is deleted.
    PlaceChecking(i64),
    /// After a Source Set file of a placing item with this sequence number is deleted, or kept, before the store
    /// records which.
    PlaceDisposed(i64),
    /// After a Source Set file of a placing item with this sequence number is moved into the Source Set's kept
    /// files, before either folder is synced or anything is recorded.
    PlaceKeptAside(i64),
    /// After a returning item with this sequence number commits its intent to rename its placed files home, before
    /// each rename.
    ReturnRenaming(i64),
    /// After a placed file of a returning item with this sequence number is renamed home and its change time read
    /// and recorded, before either folder is synced.
    ReturnMoved(i64),
    /// After a placed file of a returning item with this sequence number, renamed home, is put back where it was
    /// placed, before it is verified and its new stamp recorded.
    ReturnPutBack(i64),
    /// After a placed CHD of a returning item with this sequence number is read whole and found to hold still since,
    /// just before its tracks are read and extracted into the store's scratch directory.
    ReturnChdExtracting(i64),
    /// After a file a returning item with this sequence number writes home is staged and verified, before it is put in
    /// place.
    ReturnStaged(i64),
    /// After a file a returning item with this sequence number writes home is put in place, before its folder is
    /// synced.
    ReturnPublished(i64),
    /// After a placed file of a returning item with this sequence number is set aside to delete, before the next is.
    ReturnSetAside(i64),
    /// After every placed file of a returning item with this sequence number that goes is set aside to delete, before
    /// the last check of the files put home and of those set aside.
    ReturnChecking(i64),
    /// After the release of a returning item with this sequence number is recorded home, before its placed files are
    /// deleted.
    ReturnRecorded(i64),
    /// After a placed file of a returning item with this sequence number is deleted, or put back, before the store
    /// records which.
    ReturnDisposed(i64),
    /// After the store commits the folder's next generation, before the marker advances to it.
    AfterFinalize,
    /// After the marker advances, before the store records the Build finished.
    AfterMarker,
    /// After a Build that failed is recorded failed, with its Job's error, before the recovery of its folder it runs as
    /// it fails.
    BuildFailed,
    /// Before a scan reads an item of an Ingest Folder to hash it: not reached when the hashes it read before are
    /// reused.
    IngestRead,
    /// After an entry of an Ingest Folder is checked to be the file a plan moves, just before it is renamed there.
    IngestRenaming,
    /// After an entry of an Ingest Folder is renamed to where a plan moves it, before either folder is synced.
    IngestMoved,
    /// After the verified copy or repack of an entry of an Ingest Folder is written, before it is renamed into place.
    IngestStaged,
    /// After the staged copy or repack of an entry of an Ingest Folder is renamed into place and its folder synced,
    /// before the published file's identity is checked.
    IngestRenamed,
    /// After the copy or repack of an entry of an Ingest Folder is renamed into place, before its original is
    /// disposed of.
    IngestPublished,
    /// After the original of a published copy is moved into the private `.deleting` area, before either folder is
    /// synced.
    IngestIsolated,
    /// After a rename puts back what was moved in place of an Ingest Folder's entry, before either folder is synced.
    IngestRestored,
    /// After an entry is renamed aside into an Ingest Folder's kept files, before either folder is synced.
    IngestSetAside,
    /// After a move records that what it set aside to delete is kept instead, before it is moved into the kept files.
    IngestKeeping,
    /// Before a move reads the entry it copies or repacks whole, hashing it as it goes.
    IngestReadWhole,
    /// After the incremental Audits a DAT import from an Ingest Folder owes are recorded, before the DAT is imported.
    IngestDatOwed,
    /// After an approval of an ingest plan has moved an item, or left it, before it goes on to the next or records
    /// the plan finished.
    IngestItemMoved,
    /// After a repair plan is made, before it is recorded.
    RepairPlanned,
    /// After a repair's step with this sequence number writes and checks its staged file, before the store records it.
    RepairStaged(u32),
    /// After a repair's step with this sequence number moves its file, before either folder is synced.
    RepairMoved(u32),
    /// After a repair's step with this sequence number is done on disk and synced, before the store records it done.
    RepairStepDone(u32),
    /// After the original a repair's step with this sequence number carried across filesystems is checked unchanged
    /// since it was copied and its slot recorded, just before it is moved into its folder's private `.deleting` area.
    RepairCarrySettingAside(u32),
    /// After the original a repair's step with this sequence number carried across filesystems is moved into its
    /// folder's private `.deleting` area to be deleted, before its change time there is recorded.
    RepairCarryMoved(u32),
    /// After the original a repair's step with this sequence number carried across filesystems is set aside to delete
    /// and read back, before its published copy is checked a last time and the original deleted.
    RepairCarryChecking(u32),
    /// After a repair's outcome, the Audit it owes and its Job's end are recorded, before that Audit is queued.
    RepairFinished,
    /// After a Source Set's first marker is written and synced under its recorded temporary name, before it is
    /// renamed into place.
    /// After a Source Set's first marker's temporary file is opened and checked, before it is written.
    RepairMarkerChecked,
    RepairMarkerWritten,
    /// After a Source Set's first marker is renamed into place, before its folder is synced and the marker recorded.
    RepairMarkerPublished,
    /// After a repair's cancellation and every step it skips are recorded, before the files its skipped Builds
    /// staged are deleted.
    RepairCancelled,
    /// After a file the repair step with this sequence number staged is moved into the private folder it is deleted
    /// from, before either folder is synced.
    RepairDiscarding(u32),
    /// After a repair plan's approval is checked against the Source Set, before the transaction that reserves it.
    RepairApproving,
    /// After an approved repair is found unable to start, before the transaction that fails its steps, finishes it
    /// and ends its Job Failed.
    RepairAbandoning,
    /// After an Ingest Folder's registration is read or recorded, before its marker is written.
    IngestMarking,
    /// After a Library Folder being registered is created or found empty, before the transaction that records it.
    FolderRegistering,
    /// Before a change to what is registered waits for another under way to finish.
    LifecycleWaiting,
    /// After a Build that removed games to delete succeeds, before the files it kept aside of them are deleted.
    RemovedKept,
    /// After a Build that deletes its Library Folder succeeds, before the folder's kept files are deleted.
    FolderDeleting,
    /// After deleting a Library Folder records it is removing the folder, before anything of it is removed.
    FolderRemoving,
    /// After an edit of a Root takes the lifecycle lock, before it checks and records the edit.
    RootEditing,
    /// Before a Root or Source Set folder registered on request is created, once its path is checked.
    CreatingFolder,
    /// After a Root or Source Set folder registered on request is created, before the registration is checked
    /// further and recorded.
    FolderCreated,
    /// After the kept file of a Source Set with this id is moved into the private folder it is deleted from, before
    /// either folder is synced.
    SourceKeptMoved(i64),
    /// After both folders a deletion of the kept file of a Source Set with this id touches are synced, before it is
    /// checked, deleted or recorded.
    SourceKeptSynced(i64),
    /// After the kept file of a Source Set with this id is moved back to where it was by a restore, before either
    /// folder is synced or the move recorded.
    SourceKeptRestoreMoved(i64),
    /// After the kept file of an Ingest Folder with this id is moved back into the folder by a restore, before either
    /// folder is synced or the move recorded.
    IngestKeptRestoreMoved(i64),
    /// After both folders are synced when a stopped publish step with this sequence number, whose file was to be
    /// kept aside, finds it in neither place, before anything found there is recorded or the step ends.
    RepairFoundSynced(u32),
    /// After a repair's publish step with this sequence number fails to put its new file in place, before the file
    /// kept aside to clear that place is put back.
    RepairPublishFailed(u32),
    /// After the file a repair's publish step with this sequence number cleared its place of is renamed back, before
    /// either folder is synced or anything is recorded.
    RepairPutBack(u32),
    /// After recovery syncs both folders a stopped deletion of the kept file with this id touches, before it is
    /// checked, deleted or recorded.
    KeptDeletionSynced(i64),
    /// After the converted file of a repair's Delete step with this sequence number is verified, before the deletion
    /// of its original is recorded.
    ConversionVerified(u32),
    /// After a Build keeps aside the original of the conversion of the item with this sequence number, before it
    /// verifies the converted file to delete the original.
    ConversionKept(i64),
    /// Before a Build reads a file of its Source Set to write the ROMs it holds for the disc of the item with this
    /// sequence number, which it makes a CHD of.
    ChdSourceRead(i64),
    /// After a Build writes and checks the ROMs of the disc of the item with this sequence number, before it makes its
    /// CHD of them on this many threads.
    ChdMaking(i64, usize),
    /// A CHD that was checked has been copied into staging, before the copy is hashed again.
    ChdCopied(i64),
    /// After an Additions Set's folder is made and recorded under its temporary name, before its marker is written.
    AdditionSetMade,
    /// After an Additions Set's folder is renamed into place, before the Root is synced and the folder recorded.
    AdditionSetPublished,
    /// After an Addition's file is written and checked under its staged name, before it is renamed into place.
    AdditionStaged,
    /// After an Addition's file is renamed into place, before its folder is synced and it is recorded active.
    AdditionRenamed,
    /// After a retiring Addition's file is renamed into its Additions Set's kept files, before either folder
    /// is synced or anything is recorded.
    AdditionRetireMoved,
    /// After a restoring Addition's file is renamed back from its Additions Set's kept files, before either
    /// folder is synced or anything is recorded.
    AdditionRestoreMoved,
    /// After approving an ingest plan records the intent to add one of its items as an Addition, before the
    /// rest of its items, what became of them and its Additions Job are recorded.
    IngestAdditionRecorded,
    /// After a restoring Addition's file, found replaced once renamed back into its Additions Set, has what
    /// replaced it renamed back into the kept files, before either folder is synced or anything is recorded.
    AdditionRestoreReturned,
}

/// The store directory's exclusive lock, released when dropped. A process forked meanwhile shares the open lock file
/// until it runs its program, and closing the store's copy alone would leave the lock held by the child's.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Takes the store directory's exclusive lock, failing at once if another process holds it.
fn lock(dir: &Path) -> Result<Lock> {
    let path = dir.join(LOCK);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io_error(&path, e))?;
    match file.try_lock() {
        Ok(()) => Ok(Lock(file)),
        Err(TryLockError::WouldBlock) => Err(Error::Refused(format!(
            "{}: the store is in use by another Stage Select process",
            dir.display()
        ))),
        Err(TryLockError::Error(e)) => Err(io_error(&path, e)),
    }
}

/// Turns off SQLite's count of the memory it allocates, before it starts. Counted, every allocation and free in every
/// connection takes one process-wide mutex around the C allocator, so readers on many threads queue on it (#546).
/// Nothing reads the count. Too late once SQLite has started in this process, as when a test opened a connection
/// before any store, and then left as it is.
fn stop_counting_sqlite_memory() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: sqlite3_config with SQLITE_CONFIG_MEMSTATUS takes one int. Called before sqlite3_initialize, and
        // refused with SQLITE_MISUSE, changing nothing, after it.
        unsafe {
            rusqlite::ffi::sqlite3_config(
                rusqlite::ffi::SQLITE_CONFIG_MEMSTATUS,
                0 as std::ffi::c_int,
            );
        }
    });
}

/// Settings every connection gets (ADR 0003).
fn configure(conn: &mut Connection) -> Result<()> {
    #[cfg(feature = "test-seams")]
    conn.trace_v2(
        rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|_: rusqlite::trace::TraceEvent<'_>| {
            STATEMENTS.with(|run| run.set(run.get() + 1));
        }),
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    // SQLite's temporary files stay in memory, so a read-only root filesystem without a writable /tmp still
    // starts: recovering an interrupted Job's Audit needs them (#66).
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    Ok(())
}

impl Store {
    /// The bounds a 7z decodes within: the store's one gate, sized by the pace's share of the archive workers Ceiling,
    /// and the dictionary limit in the settings; its bytes read are counted to `read`.
    pub(crate) fn decoding<'a>(
        &'a self,
        read: &'a stage_select_engine::meter::Tally,
    ) -> stage_select_engine::sevenz::Decoding<'a> {
        stage_select_engine::sevenz::Decoding {
            gate: self.archive_gate(),
            max_dictionary_mib: self
                .max_dictionary_mib
                .load(std::sync::atomic::Ordering::Relaxed),
            read,
        }
    }

    /// The meter that counts what every Job reads and writes.
    pub fn meter(&self) -> &stage_select_engine::meter::Meter {
        &self.meter
    }

    /// Opens the store in `dir`, creating it if needed, migrating it, and collecting blobs that have no row.
    pub fn open(dir: &Path) -> Result<Store> {
        Store::open_with(dir, migrations::MIGRATIONS)
    }

    fn open_with(dir: &Path, migrations: &[&str]) -> Result<Store> {
        stop_counting_sqlite_memory();
        let dats = dir.join(DATS);
        std::fs::create_dir_all(&dats).map_err(|e| io_error(&dats, e))?;
        let lock = lock(dir)?;
        let mut writer = Connection::open(dir.join(DATABASE))?;
        // A database with a schema that this release didn't stamp is refused before any migration runs.
        let version: i64 = writer.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let id: i32 = writer.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if let Err(refused) = migrations::check_stamp(version, id) {
            writer.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
            return Err(refused);
        }
        configure(&mut writer)?;
        let mode: String = writer.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Error::Io(format!(
                "{}: cannot use WAL mode (got {mode})",
                dir.display()
            )));
        }
        migrations::migrate(&mut writer, dir, migrations)?;
        // Only at the current schema: a test may open a store at an earlier one.
        if migrations.len() == migrations::MIGRATIONS.len() {
            let tx = writer.transaction()?;
            dats::recognise_unknown(&tx)?;
            tx.commit()?;
        }
        let store = Store {
            dir: dir.to_path_buf(),
            writer: Mutex::new(writer),
            readers: Readers::default(),
            _lock: lock,
            fault: Mutex::new(None),
            publishing: Mutex::new(()),
            set_dirs: Mutex::new(()),
            recovering: Mutex::new(()),
            lifecycle: Mutex::new(()),
            observer: std::sync::OnceLock::new(),
            ceilings: ceilings::Live::default(),
            pace: std::sync::RwLock::default(),
            max_dictionary_mib: std::sync::atomic::AtomicU32::new(
                stage_select_api::settings::DEFAULT_MAX_DICTIONARY_MIB,
            ),
            roots: std::sync::RwLock::default(),
            settings_update: std::sync::Mutex::default(),
            permissions: permissions::Checked::default(),
            regions: std::sync::OnceLock::new(),
            meter: stage_select_engine::meter::Meter::default(),
            copy_across: std::sync::atomic::AtomicBool::new(false),
            free_space: std::sync::atomic::AtomicU64::new(u64::MAX),
            #[cfg(feature = "test-seams")]
            cue_refusal_override: std::sync::Mutex::new(None),
            large_chd_hunks: std::sync::atomic::AtomicU64::new(
                stage_select_api::settings::LARGE_CHD_HUNKS,
            ),
            dvd_image_limit: std::sync::atomic::AtomicU64::new(
                stage_select_engine::chd::DVD_IMAGE_LIMIT,
            ),
            romm_syncs_waiting: std::sync::Arc::default(),
            outside_jobs: Mutex::default(),
            unpacked: Mutex::default(),
        };
        store.meter.share_limits(store.ceilings.readers.clone());
        let settings = store.settings()?;
        *store.pace.write().unwrap_or_else(|e| e.into_inner()) = settings.pace;
        store.max_dictionary_mib.store(
            settings.archive.max_dictionary_mib,
            std::sync::atomic::Ordering::Relaxed,
        );
        store.reload_roots()?;
        // Retention is not run here: it runs after an import or an Audit, so a blob restored by one command is
        // still there for the Audit the next command runs.
        store.discard_unfinished_audits()?;
        // What a Build that stopped after rewriting an Audit's Entries, or migration 11, left unrecorded.
        store.write(audits::record_content_sha256)?;
        // What a revision imported before migration 12 lists of cue sheets, and every revision's uncovered ones.
        dats::count_cue_sheets(&store)?;
        // The Ingest index of a revision imported before migration 19.
        ingest::index::index_unindexed(&store)?;
        store.collect_garbage()?;
        Ok(store)
    }

    /// Makes a repair carry a Placed Game's file between its Library Folder and its Source Set's folder by a copy,
    /// as it does across filesystems, though they share one: what a test can't otherwise arrange.
    #[doc(hidden)]
    pub fn copy_across_filesystems(&self, on: bool) {
        self.copy_across
            .store(on, std::sync::atomic::Ordering::SeqCst);
    }

    /// Makes the store read every Root as having `bytes` free, or, with `None`, what its filesystem says: what a
    /// test can't otherwise arrange.
    #[doc(hidden)]
    pub fn pretend_free_space(&self, bytes: Option<u64>) {
        self.free_space.store(
            bytes.unwrap_or(u64::MAX),
            std::sync::atomic::Ordering::SeqCst,
        );
    }

    /// The bytes free to Stage Select in the filesystem holding the folder `path` of Root `root`.
    fn free_space(&self, root: &str, path: &str) -> Result<u64> {
        if let Some(pretended) = self.pretended_free() {
            return Ok(pretended);
        }
        let resolved = sets::resolve(&self.roots(), root, path)?;
        let st = rustix::fs::statvfs(&resolved.path)
            .map_err(|e| Error::Io(format!("{}: {e}", resolved.path.display())))?;
        Ok(st.f_bavail.saturating_mul(st.f_frsize))
    }

    /// The bytes free to Stage Select in the filesystem holding the open folder `dir`, or what a test says.
    fn free_in(&self, dir: impl std::os::fd::AsFd) -> Result<u64> {
        if let Some(pretended) = self.pretended_free() {
            return Ok(pretended);
        }
        let st = rustix::fs::fstatvfs(dir).map_err(|e| Error::Io(e.to_string()))?;
        Ok(st.f_bavail.saturating_mul(st.f_frsize))
    }

    /// How the filesystem holding the open folder `dir` falls short of `needs` bytes free, if it does, or why its free
    /// space can't be read: what a copy no plan counted, in place of a rename that failed across mounts, checks
    /// before it begins.
    fn short_in(&self, dir: impl std::os::fd::AsFd, needs: u64) -> Option<String> {
        repairs::short_of(self.free_in(dir), needs)
    }

    /// The free space a test says every filesystem has, if it has said.
    fn pretended_free(&self) -> Option<u64> {
        let pretended = self.free_space.load(std::sync::atomic::Ordering::SeqCst);
        (pretended != u64::MAX).then_some(pretended)
    }

    /// Whether `e`, from a rename between folders, says they are on different filesystems; or a test has said to
    /// treat them as if they were.
    fn across_filesystems(&self, e: Option<&std::io::Error>) -> bool {
        self.copy_across.load(std::sync::atomic::Ordering::SeqCst)
            // By its kind: a rename's error names the path, which keeps the kind and drops the code.
            || e.is_some_and(|e| e.kind() == std::io::ErrorKind::CrossesDevices)
    }

    /// Counts what the store reads for no Job, such as kept files it deletes once you approve it, to Job `job` of
    /// [`Store::meter`] from now on; with `None`, nowhere, as by default. Only with the `test-seams` feature.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn meter_outside_jobs(&self, job: Option<i64>) {
        *self.outside_jobs.lock().unwrap_or_else(|e| e.into_inner()) =
            job.map_or_else(Default::default, |job| self.meter.job(job).tally(None));
    }

    /// The archive gate every 7z decodes through, to hold its permits as a decode would. Only
    /// with the `test-seams` feature.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn archive_gate_seam(&self) -> &stage_select_engine::sevenz::Gate {
        self.archive_gate()
    }

    /// The hash workers every Job shares, to hold their permits as another Job's hashing would. Only with the
    /// `test-seams` feature.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn hash_workers_seam(&self) -> std::sync::Arc<stage_select_engine::pool::Pool> {
        self.hash_workers().expect("the ceilings are worked out")
    }

    /// The turns of large CHDs in the making, for tests.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn large_chds_seam(&self) -> std::sync::Arc<stage_select_engine::pool::Pool> {
        self.large_chds().expect("the ceilings are worked out")
    }

    /// Makes a CHD of more than `hunks` hunks a large one, for tests, whose discs are small.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn large_chd_hunks_seam(&self, hunks: u64) {
        self.large_chd_hunks
            .store(hunks, std::sync::atomic::Ordering::SeqCst);
    }

    /// Makes a DVD image of more than `bytes` too large for a CHD, for tests, whose images are small. Never above the
    /// maker's own limit, which it keeps whatever a test sets.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn dvd_image_limit_seam(&self, bytes: u64) {
        self.dvd_image_limit
            .store(bytes, std::sync::atomic::Ordering::SeqCst);
    }

    /// Makes every plan from now on record, for each cue sheet it judges whose name holds `name`, the refusal `why`
    /// in place of the maker's verdict; none, the maker's again. For tests, whose discs the maker makes.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn cue_refusal_override_seam(&self, refuse: Option<(&str, &str)>) {
        *self.cue_refusal_override.lock().expect("never poisoned") =
            refuse.map(|(name, why)| (name.to_owned(), why.to_owned()));
    }

    /// Forgets every verdict on a cue sheet recorded, as a store from before they were recorded has none. For tests.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn forget_cue_verdicts_seam(&self) {
        self.write(|tx| Ok(tx.execute("DELETE FROM cue_verdicts", [])?))
            .expect("the verdicts are forgotten");
    }

    /// Each verdict on a cue sheet recorded: why it is refused, or none. For tests.
    #[cfg(feature = "test-seams")]
    #[doc(hidden)]
    pub fn cue_verdicts_seam(&self) -> Vec<Option<String>> {
        let mut found: Vec<Option<String>> = self
            .read(|c| Ok(crate::cue_verdicts::verdicts(c)?.into_values().collect()))
            .expect("the verdicts are read");
        found.sort();
        found
    }

    /// The refusal tests set for a cue sheet named `name`, if any ([`Self::cue_refusal_override_seam`]).
    #[cfg(not(feature = "test-seams"))]
    pub(crate) fn cue_refusal_override(&self, _name: &str) -> Option<String> {
        None
    }

    /// The refusal tests set for a cue sheet named `name`, if any ([`Self::cue_refusal_override_seam`]).
    #[cfg(feature = "test-seams")]
    pub(crate) fn cue_refusal_override(&self, name: &str) -> Option<String> {
        let refuse = self.cue_refusal_override.lock().expect("never poisoned");
        refuse
            .as_ref()
            .filter(|(part, _)| name.contains(part.as_str()))
            .map(|(_, why)| why.clone())
    }

    /// The largest DVD image a CHD is made of.
    pub(crate) fn dvd_image_limit(&self) -> u64 {
        self.dvd_image_limit
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The hunks above which a CHD is a large one.
    pub(crate) fn large_chd_hunks(&self) -> u64 {
        self.large_chd_hunks
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Where what the store reads for no Job is counted: see [`Store::meter_outside_jobs`].
    pub(crate) fn outside_jobs(&self) -> stage_select_engine::meter::Tally {
        self.outside_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[doc(hidden)]
    pub fn inject_fault(&self, fault: Option<Fault>) {
        self.hook_faults(fault.map(|fault| {
            std::sync::Arc::new(move |at: Fault| {
                if at == fault {
                    panic!("injected fault: {fault:?}");
                }
            }) as FaultHook
        }));
    }

    /// Runs `hook` at every [`Fault`] point.
    #[doc(hidden)]
    pub fn hook_faults(&self, hook: Option<FaultHook>) {
        *self.fault.lock().unwrap() = hook;
    }

    /// Serializes changes to what is registered: see [`Store::lifecycle`].
    pub(crate) fn lifecycle_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        match self.lifecycle.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                self.fault_point(Fault::LifecycleWaiting);
                self.lifecycle.lock().unwrap_or_else(|e| e.into_inner())
            }
        }
    }

    /// Runs the hook a test set, which may stop the thread here as a kill would.
    fn fault_point(&self, fault: Fault) {
        let hook = self.fault.lock().unwrap().clone();
        if let Some(hook) = hook {
            hook(fault);
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where the blob of the DAT Revision with this SHA-256 is kept.
    pub fn blob_path(&self, sha256: &str) -> PathBuf {
        self.dir.join(DATS).join(sha256)
    }

    /// Where the cue sheet blob whose SHA-256 is `sha256` is kept.
    pub fn cue_path(&self, sha256: &str) -> PathBuf {
        self.dir.join(CUES).join(sha256)
    }

    /// Runs `f` on a reader connection: one of at most [`READERS`], waiting for one to be free when all are in use. A
    /// thread already holding a reader or the writer opens one of its own instead, so a read nested in either never
    /// waits on the readers it holds. `f` mustn't wait on another thread's read: that could wait on the reader `f`
    /// holds.
    fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        if Holding::any() {
            return self.read_apart(f);
        }
        let lent = self.readers.lend(|| Store::open_reader(&self.dir))?;
        let _holding = Holding::new();
        counting_pages(&lent, f)
    }

    /// Runs `f` on a reader connection of its own, opened for it beside those [`Store::read`] lends: for a read that
    /// may last as long as someone else takes, as a download read at its client's pace, which mustn't keep a lent
    /// reader from every other read meanwhile (#546).
    fn read_apart<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = Store::open_reader(&self.dir)?;
        let _holding = Holding::new();
        counting_pages(&conn, f)
    }

    /// A new read-only connection to the store in `dir`.
    fn open_reader(dir: &Path) -> Result<Connection> {
        let mut conn = Connection::open_with_flags(
            dir.join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        configure(&mut conn)?;
        Ok(conn)
    }

    /// Runs `f` in one write transaction on the writer connection.
    fn write<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        self.with_writer(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
    }

    /// Runs `f` while holding the writer, so that blob files and the rows that hold them change together.
    /// What `f` notes is handed to the observer once it returns successfully and the writer is released.
    fn with_writer<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        // A Job holding a reader permit may wait for the writer, so nothing holding it waits for one.
        let _no_waits = stage_select_engine::meter::NoReaderWaits::new();
        let mut conn = self.writer.lock().unwrap();
        let _holding = Holding::new();
        observe::begin(self.observer.get().is_some());
        let out = f(&mut conn);
        let noted = observe::end();
        drop(conn);
        if out.is_ok()
            && let Some(observer) = self.observer.get()
        {
            for o in noted {
                observer(o);
            }
        }
        out
    }
}

/// The store's reader connections: at most [`READERS`] open, each lent to one caller at a time and kept for the next.
#[derive(Default)]
struct Readers {
    pool: Mutex<ReaderPool>,
    returned: std::sync::Condvar,
}

#[derive(Default)]
struct ReaderPool {
    idle: Vec<Connection>,
    /// Open, idle or lent.
    open: usize,
    /// Callers waiting for one to be free. Kept for the tests, which wait until every caller reads or waits.
    waiting: usize,
}

impl Readers {
    /// An idle connection, else a new one from `open` while fewer than [`READERS`] are open, else the next returned.
    fn lend(&self, open: impl FnOnce() -> Result<Connection>) -> Result<Lent<'_>> {
        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(conn) = pool.idle.pop() {
                return Ok(Lent {
                    readers: self,
                    conn: Some(conn),
                });
            }
            if pool.open < READERS {
                pool.open += 1;
                drop(pool);
                // Lent with no connection until it opens, so an open that fails, or panics, gives its place back.
                let mut lent = Lent {
                    readers: self,
                    conn: None,
                };
                lent.conn = Some(open()?);
                return Ok(lent);
            }
            pool.waiting += 1;
            pool = self.returned.wait(pool).unwrap_or_else(|e| e.into_inner());
            pool.waiting -= 1;
        }
    }
}

/// A reader connection lent by [`Readers::lend`], returned when dropped, even by a panic; or, while it has none, the
/// place of one being opened, given back when dropped.
struct Lent<'a> {
    readers: &'a Readers,
    conn: Option<Connection>,
}

impl std::ops::Deref for Lent<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("lent until dropped")
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let mut pool = self.readers.pool.lock().unwrap_or_else(|e| e.into_inner());
        match self.conn.take() {
            Some(conn) => pool.idle.push(conn),
            None => pool.open -= 1,
        }
        self.readers.returned.notify_one();
    }
}

thread_local! {
    /// How many reader connections, and the writer, this thread holds.
    static HOLDING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a reader connection or the writer as held by this thread while it lives.
struct Holding;

impl Holding {
    fn new() -> Holding {
        HOLDING.with(|n| n.set(n.get() + 1));
        Holding
    }

    /// Whether this thread holds a reader connection or the writer.
    fn any() -> bool {
        HOLDING.with(|n| n.get() > 0)
    }
}

impl Drop for Holding {
    fn drop(&mut self) {
        HOLDING.with(|n| n.set(n.get() - 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pragma(conn: &Connection, name: &str) -> String {
        conn.query_row(&format!("PRAGMA {name}"), [], |r| {
            r.get::<_, rusqlite::types::Value>(0)
        })
        .map(|v| format!("{v:?}"))
        .unwrap()
    }

    #[test]
    fn every_connection_uses_wal_full_sync_foreign_keys_a_busy_timeout_and_memory_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let writer = store.writer.lock().unwrap();
        assert_eq!(pragma(&writer, "journal_mode"), r#"Text("wal")"#);
        let reader = store.read(|c| Ok(pragma(c, "journal_mode"))).unwrap();
        assert_eq!(reader, r#"Text("wal")"#);
        let settings = |c: &Connection| {
            (
                pragma(c, "synchronous"),
                pragma(c, "foreign_keys"),
                pragma(c, "busy_timeout"),
                pragma(c, "temp_store"),
            )
        };
        let expected = (
            "Integer(2)".to_string(),
            "Integer(1)".to_string(),
            "Integer(30000)".to_string(),
            "Integer(2)".to_string(),
        );
        assert_eq!(settings(&writer), expected);
        assert_eq!(store.read(|c| Ok(settings(c))).unwrap(), expected);
    }

    impl Store {
        fn readers_waiting(&self) -> usize {
            self.readers.pool.lock().unwrap().waiting
        }

        fn readers_open(&self) -> usize {
            self.readers.pool.lock().unwrap().open
        }
    }

    /// How many callers are in a read now and were at most at once, and whether those in one may finish.
    #[derive(Default)]
    struct Callers {
        inside: usize,
        most: usize,
        released: bool,
    }

    #[test]
    fn however_many_read_at_once_the_store_opens_no_more_than_its_reader_connections() {
        // As requests do while an Audit runs (#546): each on a blocking thread of its own, all reading at once.
        const CALLERS: usize = 64;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let callers = (Mutex::new(Callers::default()), std::sync::Condvar::new());
        std::thread::scope(|s| {
            for _ in 0..CALLERS {
                s.spawn(|| {
                    store
                        .read(|c| {
                            c.query_row("SELECT count(*) FROM jobs", [], |r| r.get::<_, i64>(0))?;
                            let (lock, changed) = &callers;
                            let mut now = lock.lock().unwrap();
                            now.inside += 1;
                            now.most = now.most.max(now.inside);
                            changed.notify_all();
                            while !now.released {
                                now = changed.wait(now).unwrap();
                            }
                            now.inside -= 1;
                            Ok(())
                        })
                        .unwrap()
                });
            }
            // Every caller is in a read or waiting for a connection. The deadline only guards against a hang.
            let (lock, changed) = &callers;
            let deadline = std::time::Instant::now() + Duration::from_secs(60);
            let mut now = lock.lock().unwrap();
            while now.inside + store.readers_waiting() < CALLERS {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the callers never all read or waited"
                );
                now = changed
                    .wait_timeout(now, Duration::from_millis(10))
                    .unwrap()
                    .0;
            }
            now.released = true;
            changed.notify_all();
        });
        assert_eq!(callers.0.lock().unwrap().most, READERS);
        assert_eq!(store.readers_open(), READERS);
    }

    /// Runs `f` on a thread of its own, failing if it hasn't finished within a minute, as when it deadlocks.
    fn finishes(f: impl FnOnce() + Send + 'static) {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            f();
            done.send(()).unwrap();
        });
        finished
            .recv_timeout(Duration::from_secs(60))
            .expect("it never finished");
    }

    #[test]
    fn a_read_nested_deeper_than_the_reader_connections_still_reads() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::open(dir.path()).unwrap());
        fn nested(store: &Store, depth: usize) -> Result<usize> {
            store.read(|c| {
                let one: i64 = c.query_row("SELECT 1", [], |r| r.get(0))?;
                Ok(one as usize
                    + if depth > 1 {
                        nested(store, depth - 1)?
                    } else {
                        0
                    })
            })
        }
        finishes(move || assert_eq!(nested(&store, READERS + 1).unwrap(), READERS + 1));
    }

    #[test]
    fn a_read_while_holding_the_writer_reads_though_every_reader_connection_is_lent() {
        let dir = tempfile::tempdir().unwrap();
        let store = std::sync::Arc::new(Store::open(dir.path()).unwrap());
        finishes(move || {
            let opened = || Store::open_reader(store.dir());
            let lent: Vec<_> = (0..READERS)
                .map(|_| store.readers.lend(opened).unwrap())
                .collect();
            let read = store.with_writer(|_| {
                store.read(|c| Ok(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?))
            });
            assert_eq!(read.unwrap(), 1);
            drop(lent);
        });
    }

    #[test]
    fn a_reader_connection_that_fails_to_open_gives_its_place_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let dir = store.dir().to_path_buf();
        finishes(move || {
            let readers = Readers::default();
            for _ in 0..=READERS {
                assert!(
                    readers
                        .lend(|| Err(Error::Io("no connection".into())))
                        .is_err()
                );
                let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let _ = readers.lend(|| panic!("no connection"));
                }));
                assert!(panicked.is_err());
            }
            assert_eq!(readers.pool.lock().unwrap().open, 0);
            let lent = readers.lend(|| Store::open_reader(&dir)).unwrap();
            assert_eq!(pragma(&lent, "journal_mode"), r#"Text("wal")"#);
        });
    }

    #[test]
    fn a_migration_runs_after_backing_up_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let current = migrations::MIGRATIONS;
        let store = Store::open_with(dir.path(), current).unwrap();
        let blob = store.dir().join("dat.dat");
        std::fs::write(&blob, DAT).unwrap();
        store.import_dat(&blob, None).unwrap();
        drop(store);
        assert!(!dir.path().join(BACKUPS).exists());

        let second = "CREATE TABLE later (x INTEGER);";
        let store = Store::open_with(dir.path(), &[current, &[second]].concat()).unwrap();

        let backups: Vec<_> = std::fs::read_dir(dir.path().join(BACKUPS))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(backups.len(), 1);
        let backup = Connection::open(&backups[0]).unwrap();
        let before = format!("Integer({})", current.len());
        assert_eq!(pragma(&backup, "user_version"), before);
        let revisions: i64 = backup
            .query_row("SELECT count(*) FROM dat_revisions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(revisions, 1);
        let version = store.read(|c| Ok(pragma(c, "user_version"))).unwrap();
        assert_eq!(version, format!("Integer({})", current.len() + 1));
    }

    #[test]
    fn migration_7_makes_a_general_root_sources_if_read_only_and_library_if_writable() {
        let dir = tempfile::tempdir().unwrap();
        let before = &migrations::MIGRATIONS[..6];
        let store = Store::open_with(dir.path(), before).unwrap();
        store
            .write(|tx| {
                for (name, kind, writable, paths) in [
                    ("sets", "general", false, r#"["Alpha"]"#),
                    ("play", "general", true, "[]"),
                    ("in", "ingest", true, "[]"),
                ] {
                    tx.execute(
                        "INSERT INTO roots (name, path, kind, writable, writable_paths, updated_by, updated_at)
                         VALUES (?1, '/' || ?1, ?2, ?3, ?4, 'Operator', 'then')",
                        rusqlite::params![name, kind, writable, paths],
                    )?;
                    let after = format!(
                        r#"{{"name":"{name}","path":"/{name}","kind":"{kind}","writable":{writable},"updated_by":"Operator","updated_at":"then"}}"#
                    );
                    tx.execute(
                        "INSERT INTO root_changes (root, action, root_after, changed_by, changed_at)
                         VALUES (?1, 'registered', ?2, 'Operator', 'then')",
                        rusqlite::params![name, after],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        drop(store);

        let store = Store::open(dir.path()).unwrap();

        let roots = store.roots();
        let kind = |name: &str| {
            let root = roots.root(name).unwrap();
            (root.kind, root.writable, root.writable_paths.clone())
        };
        assert_eq!(
            kind("sets"),
            (roots::RootKind::Sources, false, vec!["Alpha".to_owned()])
        );
        assert_eq!(kind("play"), (roots::RootKind::Library, true, Vec::new()));
        assert_eq!(kind("in"), (roots::RootKind::Ingest, true, Vec::new()));
        for (name, kind) in [
            ("sets", roots::RootKind::Sources),
            ("play", roots::RootKind::Library),
            ("in", roots::RootKind::Ingest),
        ] {
            let changes = store.root_changes(name).unwrap();
            assert_eq!(changes[0].after.as_ref().unwrap().kind, kind, "{name}");
        }
    }

    /// A process forked while the store is open shares its lock's open file until it runs its program; dropping the
    /// store releases the lock even so, as a store reopened in the same process needs.
    #[test]
    fn a_dropped_store_is_unlocked_though_a_copy_of_its_lock_file_is_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let copy = store._lock.0.try_clone().unwrap();

        drop(store);

        Store::open(dir.path()).unwrap();
        drop(copy);
    }

    #[test]
    fn a_second_open_of_the_same_store_fails_until_the_first_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let first = Store::open(dir.path()).unwrap();

        let second = Store::open(dir.path());

        let Err(Error::Refused(message)) = second else {
            panic!(
                "expected a refusal, got {second:?}",
                second = second.map(|_| ())
            );
        };
        assert!(message.contains("in use by another Stage Select process"));
        drop(first);
        Store::open(dir.path()).unwrap();
    }

    const DAT: &str = "<datafile><header><name>Test</name><version>1</version></header></datafile>";

    fn stamp(dir: &Path) -> (String, String) {
        let conn = Connection::open(dir.join(DATABASE)).unwrap();
        (
            pragma(&conn, "user_version"),
            pragma(&conn, "application_id"),
        )
    }

    fn baseline() -> (String, String) {
        (
            format!("Integer({})", migrations::MIGRATIONS.len()),
            format!("Integer({})", migrations::APPLICATION_ID),
        )
    }

    #[test]
    fn a_missing_store_starts_fresh_at_the_baseline_and_stamped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("store");

        drop(Store::open(&path).unwrap());

        assert_eq!(stamp(&path), baseline());
    }

    #[test]
    fn an_empty_database_file_starts_fresh() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DATABASE), b"").unwrap();

        drop(Store::open(dir.path()).unwrap());

        assert_eq!(stamp(dir.path()), baseline());
    }

    /// The `application_id` 0.12.0 and every release before the rename stamped a store with: "TSel" in ASCII.
    const BEFORE_THE_RENAME: i32 = 0x5453_656C;

    #[test]
    fn a_store_with_a_schema_and_another_stamp_is_refused() {
        // Unstamped, as before the baseline, or stamped before the rename.
        for id in [None, Some(BEFORE_THE_RENAME)] {
            let dir = tempfile::tempdir().unwrap();
            let conn = Connection::open(dir.path().join(DATABASE)).unwrap();
            let stamp = format!("PRAGMA application_id = {};", migrations::APPLICATION_ID);
            let other = id.map_or(String::new(), |id| format!("PRAGMA application_id = {id};"));
            let baseline = migrations::MIGRATIONS[0];
            assert_eq!(baseline.matches(&stamp).count(), 1);
            conn.execute_batch(&baseline.replace(&stamp, &other))
                .unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            drop(conn);

            let opened = Store::open(dir.path());

            let Err(Error::Refused(message)) = opened else {
                panic!("expected a refusal, got {:?}", opened.map(|_| ()));
            };
            assert_eq!(
                message,
                "This store was made by an earlier release and can't be opened. Start a new store."
            );
        }
    }

    #[test]
    fn a_store_from_a_newer_schema_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let first = migrations::MIGRATIONS[0];
        drop(Store::open_with(dir.path(), &[first, "SELECT 1;"]).unwrap());

        assert!(matches!(
            Store::open_with(dir.path(), &[first]),
            Err(Error::Refused(_))
        ));
    }
}
