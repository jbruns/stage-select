//! Reading payloads with bounded workers: `readers` threads open files and read (and decompress) their payloads,
//! handing each payload's bytes in chunks to one of `hashers` threads that checksums it. A file whose earlier read
//! passes the change test is not read again, but for a Placed file's SHA-256 (below), and a quick Audit claims a ZIP archive's members from its directory.
//!
//! [`Pools`] say how many work at each moment: each reader takes a permit of its Root's readers pool before each file,
//! and each hash worker one of the Host's hash workers pool before each payload (ADR 0022). Other Jobs share the
//! pools, whose size is the pace's share of each Ceiling at that moment. A Job starts its threads as the pools let
//! them work, so it grows when they do and its threads wait when they shrink (see [`Crew`]).
//!
//! A reader holds its permit while it waits for a hash worker; a hash worker takes its permit only once it has a
//! payload, and then waits only for that payload's reader, which already holds its own. So no worker holding a hash
//! worker permit ever waits for a reader permit, and Jobs sharing both pools can't deadlock. A large Disk's helpers
//! hold only permits lent to them, which nobody was using and nobody waited for, and wait for nothing while they hold
//! one; their hash worker waits only for them and its reader. Jobs that read a Root without this pipeline take the
//! same Root's permits through their [`Tally`] (see [`crate::meter`]), one at a time.
//!
//! A Disk's CHD is read like any payload (ADR 0035): its reader walks the CHD's map and reads each hunk's stored bytes,
//! and hands them to a hash worker, which expands each hunk, checks its CRC and hashes it. No other program runs. A
//! large Disk whose hunks are mostly compressed has them expanded ahead on hash worker permits nobody is using, and its
//! hash worker hashes them in turn (see [`in_order`]).
//!
//! A file to be hashed whole as well as by its payloads, a Placed file whose SHA-256 is not on record, is read once
//! ([`Teed`]) and handed to one hash worker for the whole of it, stored bytes and payloads alike: a reader that held
//! one hash worker while it waited for another could wait for ever.
//!
//! A placed CHD's tracks are read the same way (ADR 0035): its reader walks the map, and its hash worker expands each
//! hunk and hashes each track's bytes as they come, as chdman would give them back, each its own payload. Nothing is
//! written, and no other program runs.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvError, SyncSender, sync_channel};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use sha2::Digest;

use crate::meter::{JobMeter, ReaderPermit, Reading, Switched, Tally};
use crate::payload::{Checksums, Hasher};
use crate::pool::{Lent, Pool};
use crate::{
    AuditEvidence, FileStamp, HeaderRule, PayloadRead, PayloadReads, Progress, WholeFile, Workers,
};

const CHUNK: usize = 1 << 16;
/// Chunks a reader may get ahead of its hash worker.
const CHUNKS_IN_FLIGHT: usize = 4;

/// What an Audit knows of one payload's checksums.
pub enum Known {
    /// Every checksum, computed from its bytes.
    Payload(Checksums),
    /// Its size and CRC32 as an archive's directory gives them.
    Claim { size: u64, crc: String },
    /// A CHD's combined SHA-1, as its header records it: what a Disk is listed by. Its Evidence is the file's
    /// [`Origin`]: claimed from the header, or proven by reading every hunk of it.
    Disk(String),
    /// A delta CHD, which can't be read without the parent CHD whose combined SHA-1 this is.
    Delta(String),
    /// A file read as a Disk that can match none, and why: a CHD older than version 4 or newer than 5, or no CHD.
    NoDisk(String),
}

/// Where a file's checksums came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Its payloads were read, starting at this time.
    Read(jiff::Timestamp),
    /// An earlier read, made at this time, was reused under the change test.
    Reused(jiff::Timestamp),
    /// Its members were claimed from its directory.
    Claimed,
}

/// The Entries of one file, in archive order, and an error about the file as a whole. A member that fails to read
/// has its own error, and the rest of the archive is still read; an error about the archive ends it.
pub struct FileRead {
    pub members: Vec<(Option<String>, Result<Known, String>)>,
    pub error: Option<String>,
    pub origin: Origin,
}

/// A file to read: where it is, whether it is a ZIP archive, and its path relative to the Source Set.
pub struct ToRead {
    pub path: PathBuf,
    pub is_zip: bool,
    pub rel: String,
    /// The folder below which no symbolic link is followed to reach `path`, when there is one: a Library Folder
    /// holding Placed Games, whose files are read only where they were placed.
    pub beneath: Option<PathBuf>,
    /// For a Placed Game's CHD, what it holds.
    pub chd: Option<Box<ChdRead>>,
    /// Whether it is a CHD read as a Disk (ADR 0026): a `.chd` file of a Source Set whose DAT lists Disks.
    pub disk: bool,
    /// Whether it is a Placed file whose SHA-256 is not on record: any read of it hashes it whole in the same pass
    /// ([`WholeFile`]), and an earlier read that would be Matched is not reused, but in a Quick Inventory.
    pub whole: bool,
}

/// A placed CHD to read.
pub struct ChdRead {
    pub placed: crate::PlacedChd,
}

impl ToRead {
    /// Opens the file to read it, following no symbolic link below [`ToRead::beneath`].
    pub fn open(&self) -> std::io::Result<File> {
        match &self.beneath {
            None => File::open(&self.path),
            Some(base) => open_beneath(base, &self.path),
        }
    }

    /// The file's stamp as it is now; none where it can't be opened or the platform has none.
    fn stamp(&self) -> Option<FileStamp> {
        match &self.beneath {
            None => FileStamp::of(&self.path),
            Some(_) => FileStamp::from_metadata(&self.open().ok()?.metadata().ok()?),
        }
    }
}

/// Opens the regular file at `path`, in the folder `base`, following no symbolic link below `base`: one found on the
/// way, or at `path` itself, is an error, never followed.
#[cfg(unix)]
pub fn open_beneath(base: &Path, path: &Path) -> std::io::Result<File> {
    use rustix::fs::{CWD, Mode, OFlags, openat};
    use std::path::Component;
    let other = |why: &str| std::io::Error::other(why.to_owned());
    let link = |e: rustix::io::Errno| match e {
        rustix::io::Errno::LOOP => {
            other("it is a symbolic link, which is never followed to a placed game's file")
        }
        e => e.into(),
    };
    let rel = path
        .strip_prefix(base)
        .map_err(|_| other("it is not in its folder"))?;
    let dir = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let mut at = openat(CWD, base, dir, Mode::empty())?;
    let mut names = rel.components().peekable();
    while let Some(component) = names.next() {
        let Component::Normal(name) = component else {
            return Err(other("its path is not a plain one"));
        };
        if names.peek().is_some() {
            at = match openat(&at, name, dir | OFlags::NOFOLLOW, Mode::empty()) {
                Ok(next) => next,
                // A folder that is a symbolic link is refused as one, whatever the platform calls the refusal.
                Err(e) => {
                    let found =
                        rustix::fs::statat(&at, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW);
                    return Err(match found {
                        Ok(st) if rustix::fs::FileType::from_raw_mode(st.st_mode).is_symlink() => {
                            other(
                                "a folder of its path is a symbolic link, which is never followed to a placed \
                                 game's file",
                            )
                        }
                        _ => link(e),
                    });
                }
            };
            continue;
        }
        // Not blocking, so a FIFO put in its place is refused below rather than waited on.
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = File::from(openat(&at, name, flags, Mode::empty()).map_err(link)?);
        if !file.metadata()?.is_file() {
            return Err(other("it is no longer a regular file"));
        }
        return Ok(file);
    }
    Err(other("its path names no file"))
}

#[cfg(not(unix))]
pub fn open_beneath(_: &Path, _: &Path) -> std::io::Result<File> {
    Err(std::io::Error::other(
        "a placed game's file can't be read safely on this platform",
    ))
}

/// How each file is read.
#[derive(Clone, Copy)]
pub struct How<'a> {
    pub evidence: AuditEvidence,
    pub reads: Option<&'a dyn PayloadReads>,
    /// The DAT Revision's Header Rule: each payload is hashed without the Header it finds.
    pub header: Option<HeaderRule>,
    /// Whether a ZIP member of this claimed size might hold a Header the DAT leaves out. Its claim covers any
    /// Header, so it cannot say which ROM the member is; an archive holding one is read rather than claimed.
    pub might_be_headered: &'a (dyn Fn(u64) -> bool + Sync),
    /// Whether an Entry would be Matched, by the path of its file, its member's name and its payload's checksums.
    pub matches: &'a (dyn Fn(&str, Option<&str>, &Checksums) -> bool + Sync),
    /// Where each payload byte read is counted, and its Job's readers and hash workers at work.
    pub tally: &'a Tally,
}

/// One payload for a hash worker.
enum HashJob {
    /// A file's or member's bytes: its chunks, the Header Rule to hash them under, and where to send its checksums.
    Payload {
        chunks: Receiver<Vec<u8>>,
        header: Option<HeaderRule>,
        done: SyncSender<Checksums>,
    },
    /// A file hashed whole as well as by its payloads: its pieces, the Header Rule to hash its payloads under, and
    /// where to send the SHA-256 of all of it.
    Whole {
        pieces: Receiver<Piece>,
        header: Option<HeaderRule>,
        done: SyncSender<String>,
    },
    /// A Disk's CHD: each hunk's work, in order, in batches, to expand, check and hash with `digester`, counting the
    /// bytes hashed in `tally`; and where to send its raw SHA-1, or why there is none. `started` is dropped once the
    /// hash worker holds its permit, and its reader reads no hunk until then. `split` says whether it is large enough
    /// to expand its batches ahead on permits nobody is using ([`in_order`]).
    Disk {
        work: Receiver<Vec<stage_select_chd::Work>>,
        digester: Box<stage_select_chd::Digester>,
        split: bool,
        tally: Tally,
        started: SyncSender<()>,
        done: SyncSender<Result<[u8; 20], stage_select_chd::Failure>>,
    },
    /// A placed CHD's tracks: each hunk's work, as for a Disk, its bytes taken as `tracks` says and each track hashed
    /// under the Header Rule `header`; and where to send each track's checksums, in order, or why there are none.
    /// `started` and `split` are as for a Disk.
    Tracks {
        work: Receiver<Vec<stage_select_chd::Work>>,
        digester: Box<stage_select_chd::Digester>,
        split: bool,
        tracks: stage_select_chd::cd::Tracks,
        header: Option<HeaderRule>,
        tally: Tally,
        started: SyncSender<()>,
        done: SyncSender<Result<Vec<Checksums>, stage_select_chd::Failure>>,
    },
}

/// A piece of a file hashed whole.
enum Piece {
    /// Bytes of the file, in order.
    File(Vec<u8>),
    /// Bytes of its payload being read, in order.
    Payload(Vec<u8>),
    /// The end of that payload, and where to send its checksums.
    End(SyncSender<Checksums>),
}

/// The batches of hunks a Disk's reader may hand over before its hash worker takes one: none, so that it holds the one
/// it is filling and its hash worker the one it is hashing, and no more (#524).
const BATCHES_IN_FLIGHT: usize = 0;

/// The most hunks in a batch a Disk's reader hands its hash worker: a hunk that refers back to another is a few bytes of
/// work, and handing each over alone would cost more than hashing it.
const BATCH_HUNKS: usize = 256;

/// The most stored bytes in a batch, past which it is handed over whatever its count: a batch holds less than this and
/// one hunk's stored bytes, however large a hunk.
const BATCH_BYTES: usize = 256 << 10;

/// The most bytes a batch's compressed hunks expand to, past which it is handed over whatever its count: so a batch
/// expanded ahead ([`in_order`]) holds less than this and one hunk, however well its hunks compress (#517).
const BATCH_EXPANDS_TO: usize = 1 << 20;

/// The smallest Disk, by its logical size, whose batches are expanded ahead on hash worker permits nobody is using
/// (#517): the order of 1 GiB the Operator chose, lowered so that a CD's 650 to 870 MB, read as a Disk or as a placed
/// CHD's tracks, is split too, as a GD-ROM's 1.2 GB is. At the 40 to 45 MB a second one hash worker expands a
/// laserdisc or a dense hard disk on the Host, a Disk of this size takes at least 12 seconds and the largest 17
/// minutes; a smaller one is done in seconds whatever helps it, while the next Disk keeps its hash worker busy.
const SPLIT_FROM: u64 = 512 << 20;

/// The most batches of a Disk held at once ahead of the one its hash worker hashes, each on a permit lent to it
/// ([`in_order`]): one hash worker hashes several hundred MB a second, as many as these expand.
const AHEAD_MOST: usize = 8;

/// Hands a payload to a free hash worker, waiting for one: false if none is running.
type Hand<'h> = &'h dyn Fn(HashJob) -> bool;

/// The pools a Job's workers share with every other Job: the payload readers of the Root it reads, and the Host's
/// hash workers.
#[derive(Clone, Copy)]
pub struct Pools<'a> {
    pub readers: &'a Pool,
    pub hashers: &'a Pool,
}

/// Reads every file in `files`, returning one [`FileRead`] per file in the same order. `pools` say how many readers
/// and hash workers may work at each moment; without them, `workers` does. Fails, having stopped every worker it
/// started, only if the system couldn't start a reader or a hash worker when the Job had none.
pub fn read_files(
    files: &[ToRead],
    how: How,
    workers: Workers,
    pools: Option<Pools>,
    progress: Option<&(dyn Fn(Progress) + Sync)>,
) -> Result<Vec<FileRead>, String> {
    read_counting_threads(files, how, workers, pools, progress, &|_| false).map(|(read, _)| read)
}

/// A kind of worker a Job starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Worker {
    Reader,
    Hasher,
}

/// Whether to refuse to start a worker of this kind, as the system would if it couldn't create the thread: for tests.
type Refuse<'a> = &'a (dyn Fn(Worker) -> bool + Sync);

/// The threads a Job's read started: readers and hash workers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Started {
    readers: usize,
    hashers: usize,
}

/// A Job's readers and hash workers, and the work they share. Threads start as their pools let more of them work,
/// rather than all at once: a reader that takes a permit and finds a file left, the pool with room, and none of the
/// Job's readers waiting, starts another, and a reader that hands over a payload with none of the Job's hash workers
/// free and their pool with room starts one. So a Ceiling or the pace raised while the Job runs reaches it as its
/// workers start their next file, and the threads it started stay, waiting for a permit, when the pools shrink.
///
/// A pool's occupancy counts only the workers holding a permit, so each start is first reserved in the Job's count of
/// threads of its kind, by compare-and-swap against the pool's size at that moment and the Job's files. Threads
/// starting, or waiting for a permit, are counted, and racing starts can't take the Job past either bound: it never
/// has more readers, or more hash workers, than its pool allowed when each started or than it has files. Each start
/// costs a few atomic operations; a file costs nothing more.
///
/// A thread the system can't create gives its reservation back, and the Job carries on with the workers it has. Only
/// its first hash worker can leave it with none of a kind, a reader always having started it: then the Job stops,
/// with the reason. Its hash channel is closed, so a reader waiting to hand over a payload is let go, and readers
/// waiting for a permit give up their wait.
struct Crew<'a> {
    files: &'a [ToRead],
    how: How<'a>,
    pools: Pools<'a>,
    progress: Option<&'a (dyn Fn(Progress) + Sync)>,
    next: AtomicUsize,
    done: AtomicUsize,
    results: Mutex<Vec<Option<FileRead>>>,
    /// Taken, and so closed, when the Job stops.
    queue: Mutex<Option<Receiver<HashJob>>>,
    /// Readers started, or reserved to start.
    readers: AtomicUsize,
    /// Readers started that hold no permit: waiting for one, or about to.
    readers_waiting: AtomicUsize,
    /// Hash workers started, or reserved to start.
    hashers: AtomicUsize,
    /// Hash workers started that hold no payload.
    hashers_free: AtomicUsize,
    /// Why the Job stopped before every file was read.
    stopped: Mutex<Option<String>>,
    stopping: AtomicBool,
    refuse: Refuse<'a>,
}

impl<'a> Crew<'a> {
    /// Starts a thread running `f`, unless the system can't create it.
    fn spawn<'s, 'e>(
        &'s self,
        s: &'s std::thread::Scope<'s, 'e>,
        kind: Worker,
        f: impl FnOnce() + Send + 's,
    ) -> Result<(), String> {
        if (self.refuse)(kind) {
            return Err("its thread was refused".into());
        }
        std::thread::Builder::new()
            .spawn_scoped(s, f)
            .map(drop)
            .map_err(|e| e.to_string())
    }

    /// Stops the Job's reads, with the reason: closes its hash channel, letting go every reader waiting to hand over
    /// a payload, and makes each reader stop at its next file or wait.
    fn stop(&self, why: String) {
        self.stopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(why);
        self.stopping.store(true, Ordering::SeqCst);
        drop(
            self.queue
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }

    fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Counts one more thread in `started` if that keeps it within `bound`.
    fn reserve(started: &AtomicUsize, bound: usize) -> bool {
        started
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < bound).then_some(n + 1)
            })
            .is_ok()
    }

    /// Starts another reader, counted as waiting until it takes a permit, if none of the Job's readers is waiting
    /// and the pool and the Job's files leave room for it.
    fn start_reader_if_room<'s, 'e>(
        &'s self,
        s: &'s std::thread::Scope<'s, 'e>,
        jobs: &SyncSender<HashJob>,
    ) {
        let pool = self.pools.readers;
        if !pool.has_room()
            || self
                .readers_waiting
                .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        if !Crew::reserve(&self.readers, pool.limit().min(self.files.len())) {
            self.readers_waiting.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        let jobs = jobs.clone();
        if self
            .spawn(s, Worker::Reader, move || self.read(s, jobs))
            .is_err()
        {
            // The reader starting it reads on.
            self.readers.fetch_sub(1, Ordering::SeqCst);
            self.readers_waiting.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Reads files in turn until none is left.
    fn read<'s, 'e>(&'s self, s: &'s std::thread::Scope<'s, 'e>, jobs: SyncSender<HashJob>) {
        let files = self.files;
        let all_read = || self.next.load(Ordering::SeqCst) >= files.len() || self.is_stopping();
        loop {
            // A reader with no file left to read doesn't queue for a permit another Job could use.
            let permit = if all_read() {
                None
            } else {
                self.pools.readers.enter_unless(all_read)
            };
            self.readers_waiting.fetch_sub(1, Ordering::SeqCst);
            let Some(_permit) = permit else { break };
            // So that the file's reads don't ask the Root's pool for a second permit.
            let _held = ReaderPermit::held();
            let i = self.next.fetch_add(1, Ordering::SeqCst);
            let Some(file) = files.get(i) else { break };
            if i + 1 < files.len() {
                self.start_reader_if_room(s, &jobs);
            }
            self.read_one(s, &jobs, i, file);
            self.readers_waiting.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Reads `file`, the `i`th, holding a reader permit, and records its read and the Job's progress.
    fn read_one<'s, 'e>(
        &'s self,
        s: &'s std::thread::Scope<'s, 'e>,
        jobs: &SyncSender<HashJob>,
        i: usize,
        file: &ToRead,
    ) {
        let hand = |job: HashJob| {
            // The first starts however full the pool is: a payload handed over with none running would wait for
            // ever.
            if self.hashers.load(Ordering::SeqCst) == 0 || self.pools.hashers.has_room() {
                self.start_hasher_unless_one_is_free(s);
            }
            jobs.send(job).is_ok()
        };
        let _active = self.how.tally.job().map(JobMeter::reading);
        let read = read_or_reuse(file, self.how, &hand);
        self.results.lock().unwrap_or_else(PoisonError::into_inner)[i] = Some(read);
        let files_done = self.done.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(progress) = self.progress {
            progress(Progress {
                files_done,
                files_total: self.files.len(),
            });
        }
    }

    /// Starts a hash worker, counted as free until it takes a payload, unless one is free already or the pool and
    /// the Job's files leave no room for it. The Job's first always starts.
    fn start_hasher_unless_one_is_free<'s, 'e>(&'s self, s: &'s std::thread::Scope<'s, 'e>) {
        if self
            .hashers_free
            .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let bound = self.pools.hashers.limit().min(self.files.len()).max(1);
        if !Crew::reserve(&self.hashers, bound) {
            self.hashers_free.fetch_sub(1, Ordering::SeqCst);
            return;
        }
        if let Err(why) = self.spawn(s, Worker::Hasher, move || self.hash()) {
            // The free one claimed is still counted, so no other reader starts one meanwhile: with none started, no
            // hash worker holds the channel, and closing it lets go every reader waiting to hand over a payload.
            if self.hashers.fetch_sub(1, Ordering::SeqCst) == 1 {
                self.stop(format!("the system couldn't start a hash worker: {why}"));
            }
            self.hashers_free.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn hash(&self) {
        loop {
            let job = match &*self.queue.lock().unwrap_or_else(PoisonError::into_inner) {
                Some(queue) => queue.recv(),
                None => Err(RecvError),
            };
            self.hashers_free.fetch_sub(1, Ordering::SeqCst);
            // The hash workers stop once every reader has dropped its sender.
            let Ok(job) = job else { break };
            // Taken only with a payload in hand: see the module's note on deadlock.
            let permit = self.pools.hashers.enter();
            // At work only while it holds the permit, so that no more are ever counted at work than the pool lets
            // in: the count, first in the pair, drops first.
            let held = (self.how.tally.job().map(JobMeter::hashing), permit);
            // Free before its reader hears, so that its next payload doesn't start another hash worker.
            let free = || {
                drop(held);
                self.hashers_free.fetch_add(1, Ordering::SeqCst);
            };
            match job {
                HashJob::Payload {
                    chunks,
                    header,
                    done,
                } => {
                    let mut hasher = Hasher::with_header(header);
                    for chunk in chunks {
                        hasher.update(&chunk);
                    }
                    let sums = hasher.finish();
                    free();
                    let _ = done.send(sums);
                }
                HashJob::Whole {
                    pieces,
                    header,
                    done,
                } => {
                    let sha256 = digest_whole(pieces, header);
                    free();
                    let _ = done.send(sha256);
                }
                HashJob::Disk {
                    work,
                    digester,
                    split,
                    tally,
                    started,
                    done,
                } => {
                    drop(started);
                    let hashers = split.then_some(self.pools.hashers);
                    let digested = digest(work, *digester, hashers, &tally);
                    free();
                    let _ = done.send(digested);
                }
                HashJob::Tracks {
                    work,
                    digester,
                    split,
                    tracks,
                    header,
                    tally,
                    started,
                    done,
                } => {
                    drop(started);
                    let hashers = split.then_some(self.pools.hashers);
                    let hashed = hash_tracks(work, *digester, tracks, header, hashers, &tally);
                    free();
                    let _ = done.send(hashed);
                }
            }
        }
    }
}

fn read_counting_threads(
    files: &[ToRead],
    how: How,
    workers: Workers,
    pools: Option<Pools>,
    progress: Option<&(dyn Fn(Progress) + Sync)>,
    refuse: Refuse,
) -> Result<(Vec<FileRead>, Started), String> {
    if files.is_empty() {
        let none = Started {
            readers: 0,
            hashers: 0,
        };
        return Ok((Vec::new(), none));
    }
    let (own_readers, own_hashers) = (Pool::new(workers.readers), Pool::new(workers.hashers));
    let pools = pools.unwrap_or(Pools {
        readers: &own_readers,
        hashers: &own_hashers,
    });
    let (jobs, queue) = sync_channel::<HashJob>(0);
    let crew = Crew {
        files,
        how,
        pools,
        progress,
        next: AtomicUsize::new(0),
        done: AtomicUsize::new(0),
        results: Mutex::new(files.iter().map(|_| None).collect()),
        queue: Mutex::new(Some(queue)),
        readers: AtomicUsize::new(1),
        readers_waiting: AtomicUsize::new(1),
        hashers: AtomicUsize::new(0),
        hashers_free: AtomicUsize::new(0),
        stopped: Mutex::new(None),
        stopping: AtomicBool::new(false),
        refuse,
    };
    std::thread::scope(|s| {
        let crew = &crew;
        if let Err(why) = crew.spawn(s, Worker::Reader, move || crew.read(s, jobs)) {
            crew.stop(format!("the system couldn't start a reader: {why}"));
        }
    });
    if let Some(why) = crew
        .stopped
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
    {
        return Err(why);
    }
    let started = Started {
        readers: crew.readers.into_inner(),
        hashers: crew.hashers.into_inner(),
    };
    let results = crew
        .results
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_iter()
        .map(|r| r.expect("every file is read"))
        .collect();
    Ok((results, started))
}

/// Reuses the file's earlier read if it passes the change test; else claims a ZIP archive's members in a quick
/// Audit; else reads its payloads, recording the read when every one of them was read.
fn read_or_reuse(file: &ToRead, how: How, jobs: Hand) -> FileRead {
    if let Some(chd) = &file.chd {
        return read_chd(file, chd, how, jobs);
    }
    if file.disk {
        return read_disk(file, how, jobs);
    }
    read_plain(file, how, jobs)
}

/// [`read_or_reuse`] for a file that isn't a CHD.
fn read_plain(file: &ToRead, how: How, jobs: Hand) -> FileRead {
    // Read again for its SHA-256 only where that could be recorded: what isn't Matched never refreshes its Placement.
    let wanted_whole = |prior: &PayloadRead| {
        file.whole
            && how.evidence != AuditEvidence::Quick
            && (prior.members.iter())
                .all(|(member, sums)| (how.matches)(&file.rel, member.as_deref(), sums))
    };
    if let Some(reads) = how.reads {
        let now = file.stamp();
        if let (Some(now), Some(prior)) = (now, reads.prior(&file.rel))
            && prior.stamp == now
            && prior.header_rule == how.header
            && prior.disk.is_none()
            && !wanted_whole(&prior)
        {
            reads.reused(&file.rel, &now);
            return FileRead {
                members: prior
                    .members
                    .into_iter()
                    .map(|(m, sums)| (m, Ok(Known::Payload(sums))))
                    .collect(),
                error: None,
                origin: Origin::Reused(prior.read_at),
            };
        }
    }
    if how.evidence == AuditEvidence::Quick && file.is_zip {
        let stamp = file.stamp();
        let claimed = claim_file(file);
        let headered = how.header.is_some()
            && claimed.members.iter().any(|(_, known)| {
                matches!(known, Ok(Known::Claim { size, .. }) if (how.might_be_headered)(*size))
            });
        if !headered {
            if let (Some(reads), Some(stamp)) = (how.reads, stamp) {
                reads.claimed(&file.rel, &stamp);
            }
            return claimed;
        }
    }
    let read_at = jiff::Timestamp::now();
    let (read, found) = read_file(file, jobs, read_at, how);
    how.tally.file_read();
    if let (Some(reads), Some(stamp)) = (how.reads, found.stamp) {
        let members: Option<Vec<_>> = read
            .members
            .iter()
            .map(|(m, sums)| match sums {
                Ok(Known::Payload(sums)) => Some((m.clone(), sums.clone())),
                _ => None,
            })
            .collect();
        match members {
            Some(members) if read.error.is_none() => reads.record(
                &file.rel,
                &PayloadRead {
                    stamp,
                    read_at,
                    members,
                    header_rule: how.header,
                    disk: None,
                    torrentzip: found.torrentzip,
                    whole: found.whole,
                },
            ),
            _ => reads.record_unreadable(&file.rel, &stamp),
        }
    }
    read
}

/// Reads the placed CHD `file`, as `chd` says: in a quick inventory, claims each track by its header's SHA-1; else
/// reads each track it gives back, and records the read, as any file's. A CD's cue sheet is read from the store.
fn read_chd(file: &ToRead, chd: &ChdRead, how: How, jobs: Hand) -> FileRead {
    // A quick inventory only ever claims a placed CHD's tracks, by its header: never Payload Evidence, not even an
    // earlier read's, so that it never makes its Game Verified.
    if how.evidence == AuditEvidence::Quick {
        let (claimed, stamp) = claim_chd(file, chd, jobs, how.header);
        if let (Some(reads), Some(stamp), None) = (how.reads, stamp, &claimed.error) {
            reads.claimed(&file.rel, &stamp);
        }
        return claimed;
    }
    // Its tracks' earlier read is reused while the CHD's stamp holds; its cue sheet, which the CHD doesn't hold, is
    // checked against what the store keeps on every audit, never reused.
    if let Some(reads) = how.reads {
        let now = file.stamp();
        if let (Some(now), Some(prior)) = (now, reads.prior(&file.rel))
            && prior.stamp == now
            && prior.header_rule == how.header
            && prior.disk.is_none()
        {
            reads.reused(&file.rel, &now);
            let mut members: Vec<_> = prior
                .members
                .into_iter()
                .filter(|(m, _)| !is_cue(m.as_deref()))
                .map(|(m, sums)| (m, Ok(Known::Payload(sums))))
                .collect();
            members.extend(cue_member(&chd.placed, jobs, how.header));
            return FileRead {
                members,
                error: None,
                origin: Origin::Reused(prior.read_at),
            };
        }
    }
    let read_at = jiff::Timestamp::now();
    let (read, stamp) = read_tracks(file, chd, jobs, read_at, how);
    how.tally.file_read();
    if let (Some(reads), Some(stamp)) = (how.reads, stamp) {
        // What is recorded to reuse is its tracks' read alone.
        let members: Option<Vec<_>> = read
            .members
            .iter()
            .filter(|(m, _)| !is_cue(m.as_deref()))
            .map(|(m, sums)| match sums {
                Ok(Known::Payload(sums)) => Some((m.clone(), sums.clone())),
                _ => None,
            })
            .collect();
        match members {
            Some(members) if read.error.is_none() => reads.record(
                &file.rel,
                &PayloadRead {
                    stamp,
                    read_at,
                    members,
                    header_rule: how.header,
                    disk: None,
                    torrentzip: None,
                    whole: None,
                },
            ),
            _ => reads.record_unreadable(&file.rel, &stamp),
        }
    }
    read
}

/// Reads the CHD `file` as a Disk (ADR 0026): its header's combined SHA-1, claimed from the header in a quick
/// inventory, and otherwise proven by reading every hunk of it (ADR 0035), or by an earlier read while the file's stamp
/// holds. A delta CHD, or a file that is no CHD of version 4 or 5, is read no further.
fn read_disk(file: &ToRead, how: How, jobs: Hand) -> FileRead {
    let mut read = FileRead {
        members: Vec::new(),
        error: None,
        origin: Origin::Claimed,
    };
    let opened = match file.open() {
        Ok(opened) => opened,
        Err(e) => {
            read.error = Some(e.to_string());
            return read;
        }
    };
    let stamp = opened
        .metadata()
        .ok()
        .and_then(|m| FileStamp::from_metadata(&m));
    // Recorded as a file it couldn't read, so that a repair can tell whether it changed since.
    let record_unreadable = || {
        if let (Some(reads), Some(stamp)) = (how.reads, stamp) {
            reads.record_unreadable(&file.rel, &stamp);
        }
    };
    let header = match crate::chd::read_header(&opened) {
        Ok(header) => header,
        Err(crate::chd::HeaderRefusal::Unread(why)) => {
            record_unreadable();
            read.error = Some(why);
            return read;
        }
        Err(refusal) => {
            record_unreadable();
            read.members
                .push((None, Ok(Known::NoDisk(refusal.as_disk()))));
            return read;
        }
    };
    if let Some(parent) = header.parent_sha1 {
        record_unreadable();
        read.members.push((None, Ok(Known::Delta(parent))));
        return read;
    }
    // A quick inventory only ever claims a Disk, by its header: never Payload Evidence, not even an earlier read's.
    if how.evidence == AuditEvidence::Quick {
        if let (Some(reads), Some(stamp)) = (how.reads, stamp) {
            reads.claimed(&file.rel, &stamp);
        }
        read.members.push((None, Ok(Known::Disk(header.sha1))));
        return read;
    }
    if let (Some(reads), Some(now)) = (how.reads, stamp)
        && let Some(prior) = reads.prior(&file.rel)
        && prior.stamp == now
        && let Some(sha1) = prior.disk
    {
        reads.reused(&file.rel, &now);
        read.origin = Origin::Reused(prior.read_at);
        read.members.push((None, Ok(Known::Disk(sha1))));
        return read;
    }
    let read_at = jiff::Timestamp::now();
    read.origin = Origin::Read(read_at);
    let verified = read_hunks(&opened, how, jobs);
    how.tally.file_read();
    // What was read through the descriptor is the file as it was opened, while it held still throughout.
    let still = stamp.is_some() && {
        let now = opened.metadata().ok();
        now.and_then(|m| FileStamp::from_metadata(&m)) == stamp
    };
    match verified {
        Ok(sha1) if still => {
            if let (Some(reads), Some(stamp)) = (how.reads, stamp) {
                reads.record(
                    &file.rel,
                    &PayloadRead {
                        stamp,
                        read_at,
                        members: Vec::new(),
                        header_rule: how.header,
                        disk: Some(sha1.clone()),
                        torrentzip: None,
                        whole: None,
                    },
                );
            }
            read.members.push((None, Ok(Known::Disk(sha1))));
        }
        Ok(_) => {
            record_unreadable();
            read.error = Some("it changed while it was read".into());
        }
        Err(why) => {
            record_unreadable();
            read.error = Some(why.why());
        }
    }
    read
}

/// Proves the Disk's CHD `file` holds what its header says, by reading it (ADR 0035): this reader walks its map and
/// reads each hunk's stored bytes, paid for under the Root's read cap, and hands them to a hash worker, which expands
/// each, checks its CRC and hashes it, counting what it hashed. Returns its overall SHA-1, as hex.
fn read_hunks(file: &File, how: How, jobs: Hand) -> Result<String, crate::chd::Unverified> {
    use crate::chd::{DiskFile, Unverified, unverified};
    let source = DiskFile {
        file,
        tally: how.tally,
    };
    let header = stage_select_chd::read_header(file)
        .map_err(|_| Unverified::Unchecked("its CHD header can't be read again".into()))?;
    // It holds nothing for the CHD's hunks, nor the walker for its map, until a hash worker holds its permit (#524).
    let digester = Box::new(stage_select_chd::Digester::new(&header).map_err(unverified)?);
    let (work, work_rx) = sync_channel(BATCHES_IN_FLIGHT);
    let (started_tx, started) = sync_channel(0);
    let (done_tx, done) = sync_channel(1);
    let handed = jobs(HashJob::Disk {
        work: work_rx,
        digester,
        split: header.logical_bytes >= SPLIT_FROM,
        tally: how.tally.clone(),
        started: started_tx,
        done: done_tx,
    });
    if !handed {
        return Err(Unverified::Unchecked("no hash worker is running".into()));
    }
    // Disconnected once the hash worker has its permit, or has stopped, which the walk then hears.
    let _ = started.recv();
    let mut walker = stage_select_chd::Walker::new(&source, &header).map_err(unverified)?;
    let walked = hand_hunks(&mut walker, &work, header.hunk_bytes as usize, how);
    drop(work);
    let digested = done
        .recv()
        .map_err(|_| Unverified::Unchecked("the hash worker stopped".into()))?;
    // The hash worker's failure is of an earlier hunk than any the reader went on to find.
    let raw_sha1 = digested.map_err(unverified)?;
    walked.map_err(unverified)?;
    let verified = walker.finish(raw_sha1).map_err(unverified)?;
    Ok(crate::hex(&verified.sha1))
}

/// Expands, checks and hashes each hunk's `work` with `digester`, as a hash worker does for a Disk's reader, counting
/// the bytes hashed in `tally`, with batches expanded ahead on the permits `hashers` lends ([`in_order`]). Returns its
/// raw SHA-1, or why there is none: once a hunk fails, the rest are dropped, which stops its reader.
fn digest(
    work: Receiver<Vec<stage_select_chd::Work>>,
    mut digester: stage_select_chd::Digester,
    hashers: Option<&Pool>,
    tally: &Tally,
) -> Result<[u8; 20], stage_select_chd::Failure> {
    in_order(
        work,
        &mut digester,
        hashers,
        tally,
        &mut |digester, batch| {
            let mut hashed = 0;
            for hunk in batch {
                hashed += digester.digest(hunk)?;
            }
            tally.hashed(hashed);
            Ok(())
        },
    )?;
    Ok(digester.finish())
}

/// What a Disk's hash worker does with one batch, in turn: digests it with the Disk's digester.
type Each<'e> = &'e mut dyn FnMut(
    &mut stage_select_chd::Digester,
    Vec<stage_select_chd::Work>,
) -> Result<(), stage_select_chd::Failure>;

/// Gives `each` every batch of a Disk's hunks from `work`, in turn, to digest with `digester`, until one fails, the
/// reader stops or the Job is cancelled, as `tally` says.
///
/// With `hashers`, the pool of the hash worker running this, a Disk large enough ([`SPLIT_FROM`]) has its hunks
/// expanded on several threads (#517). A batch most of whose hunks are compressed is expanded ahead by a helper, on a
/// permit `hashers` lends ([`Pool::try_lend`]): only one nobody is using and nobody waits for, never waited for, and
/// given back once its batch is hashed, so a lower Pace, or a worker that wants one, has it back within the
/// [`AHEAD_MOST`] batches held, and no more are lent meanwhile. A batch no permit is free for is the
/// hash worker's own, and no more are taken until it is digested; so with none free, the read is the hash worker's
/// alone, as a smaller Disk's is. The hash worker hashes every batch in turn, whoever expanded it, and expands one
/// ahead itself rather than wait for a helper. At most [`AHEAD_MOST`] batches are held.
///
/// Each batch holds at most [`BATCH_EXPANDS_TO`] and one hunk expanded, so each lent permit holds about that, a batch's
/// stored bytes and a helper's codecs: see `docs/memory.md`. A helper waits for nothing but a batch, and holds nothing
/// once none is waiting, so no permit it holds waits on a reader or another permit.
fn in_order(
    work: Receiver<Vec<stage_select_chd::Work>>,
    digester: &mut stage_select_chd::Digester,
    hashers: Option<&Pool>,
    tally: &Tally,
    each: Each,
) -> Result<(), stage_select_chd::Failure> {
    use stage_select_chd::Failure;
    let Some(hashers) = hashers else {
        for batch in work {
            each(digester, batch)?;
        }
        return Ok(());
    };
    let job = tally.job();
    let cancelled = || job.is_some_and(JobMeter::cancelled);
    let window = Mutex::new(Window {
        batches: VecDeque::new(),
        first: 0,
        helpers: 0,
        stop: false,
    });
    let expanded = Condvar::new();
    std::thread::scope(|s| {
        let helper = |mut expander: stage_select_chd::Expander| {
            let (window, expanded) = (&window, &expanded);
            move || help(window, expanded, &mut expander)
        };
        let ran = (|| -> Result<(), Failure> {
            let mut open = true;
            loop {
                if cancelled() {
                    return Err(Failure::Cancelled);
                }
                let mut w = lock(&window);
                // The next batch in turn, when it is ready, or the hash worker's own.
                let ready = match w.batches.front() {
                    Some(Ahead {
                        state: State::Expanded(_),
                        ..
                    })
                    | Some(Ahead {
                        state: State::Waiting(_),
                        lent: None,
                    }) => true,
                    // A helper panicked: the scope says so as it ends.
                    Some(Ahead {
                        state: State::Lost, ..
                    }) => return Err(Failure::Cancelled),
                    _ => false,
                };
                if ready {
                    let ahead = w.batches.pop_front().expect("a batch is first");
                    w.first += 1;
                    drop(w);
                    let (State::Expanded(batch) | State::Waiting(batch)) = ahead.state else {
                        unreachable!("only a ready batch is taken")
                    };
                    each(digester, batch)?;
                    // Its permit, if lent, is given back now that its batch is hashed.
                    drop(ahead.lent);
                    continue;
                }
                let own = w.batches.iter().any(|a| a.lent.is_none());
                if open && w.batches.len() < AHEAD_MOST && !own {
                    drop(w);
                    let Ok(batch) = work.recv() else {
                        open = false;
                        continue;
                    };
                    let compressed = batch.iter().filter(|h| h.is_compressed()).count();
                    let lent = (2 * compressed > batch.len())
                        .then(|| hashers.try_lend())
                        .flatten()
                        .map(|permit| Helping {
                            _at_work: job.map(JobMeter::hashing),
                            _permit: permit,
                        });
                    let mut w = lock(&window);
                    let help = lent.is_some();
                    w.batches.push_back(Ahead {
                        state: State::Waiting(batch),
                        lent,
                    });
                    // A helper for each lent batch not yet expanded.
                    let undone = (w.batches.iter())
                        .filter(|a| a.lent.is_some() && !matches!(a.state, State::Expanded(_)))
                        .count();
                    if help && w.helpers < undone {
                        w.helpers += 1;
                        drop(w);
                        let started = std::thread::Builder::new()
                            .spawn_scoped(s, helper(digester.expander()));
                        // Without it, the hash worker expands the batch itself.
                        if started.is_err() {
                            lock(&window).helpers -= 1;
                        }
                    }
                    continue;
                }
                // Rather than wait, it expands the first batch nobody has taken.
                if let Some((at, mut batch)) = w.take(|_| true) {
                    drop(w);
                    for hunk in &mut batch {
                        digester.expand_ahead(hunk);
                    }
                    lock(&window).put(at, State::Expanded(batch));
                    continue;
                }
                if w.batches.is_empty() && !open {
                    return Ok(());
                }
                // Waits for a helper to finish a batch.
                drop(expanded.wait(w).unwrap_or_else(PoisonError::into_inner));
            }
        })();
        // Helpers stop at their next batch; once they have, the permits of batches not hashed are given back, so none
        // expands a batch without one.
        let mut w = lock(&window);
        w.stop = true;
        while w.helpers > 0 {
            w = expanded.wait(w).unwrap_or_else(PoisonError::into_inner);
        }
        w.batches.clear();
        ran
    })
}

/// The batches of a Disk held ahead of its hash worker ([`in_order`]), shared with its helpers.
struct Window<'p> {
    /// In turn, the next to hash first.
    batches: VecDeque<Ahead<'p>>,
    /// The place in turn of the first of `batches`.
    first: u64,
    /// Helpers running.
    helpers: usize,
    /// Set when the hash worker is done: no helper takes another batch.
    stop: bool,
}

/// One batch held ahead of its hash worker.
struct Ahead<'p> {
    state: State,
    /// The permit lent for it, given back once it is hashed; none for the hash worker's own.
    lent: Option<Helping<'p>>,
}

/// A hash worker permit lent to a Disk's helper, and its count at work in the Job's meter, if it has one.
struct Helping<'p> {
    _at_work: Option<crate::meter::Active<'p>>,
    _permit: Lent<'p>,
}

enum State {
    /// Nobody has taken it yet.
    Waiting(Vec<stage_select_chd::Work>),
    /// Being expanded.
    Expanding,
    /// Expanded, ready to hash.
    Expanded(Vec<stage_select_chd::Work>),
    /// Its helper panicked.
    Lost,
}

impl Window<'_> {
    /// Takes the first waiting batch `pick` allows, marking it as being expanded: its place in turn, and its hunks.
    fn take(
        &mut self,
        pick: impl Fn(&Ahead) -> bool,
    ) -> Option<(u64, Vec<stage_select_chd::Work>)> {
        let i =
            (self.batches.iter()).position(|a| matches!(a.state, State::Waiting(_)) && pick(a))?;
        let State::Waiting(batch) = std::mem::replace(&mut self.batches[i].state, State::Expanding)
        else {
            unreachable!("it was waiting")
        };
        Some((self.first + i as u64, batch))
    }

    /// Sets the batch at `at` in turn to `state`, unless it is gone: hashed, or dropped as the hash worker stopped.
    fn put(&mut self, at: u64, state: State) {
        if let Some(ahead) =
            (at.checked_sub(self.first)).and_then(|i| self.batches.get_mut(i as usize))
        {
            ahead.state = state;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A helper of a Disk's hash worker ([`in_order`]): expands each lent batch of `window` nobody has taken, with
/// `expander`, the first first, telling `expanded` as each is done, until none is waiting or the hash worker is done.
fn help(window: &Mutex<Window>, expanded: &Condvar, expander: &mut stage_select_chd::Expander) {
    /// Counts its helper out as it ends, and marks the batch at `at` lost if it panics while expanding it, so its hash
    /// worker waits for neither.
    struct Helper<'w, 'p> {
        window: &'w Mutex<Window<'p>>,
        expanded: &'w Condvar,
        at: Option<u64>,
    }
    impl Drop for Helper<'_, '_> {
        fn drop(&mut self) {
            let mut w = lock(self.window);
            if let Some(at) = self.at {
                w.put(at, State::Lost);
            }
            w.helpers -= 1;
            self.expanded.notify_all();
        }
    }
    let mut helper = Helper {
        window,
        expanded,
        at: None,
    };
    loop {
        let mut w = lock(window);
        if w.stop {
            return;
        }
        let Some((at, mut batch)) = w.take(|a| a.lent.is_some()) else {
            return;
        };
        drop(w);
        helper.at = Some(at);
        for hunk in &mut batch {
            expander.expand(hunk);
        }
        helper.at = None;
        lock(window).put(at, State::Expanded(batch));
        expanded.notify_all();
    }
}

/// Reads each hunk's stored bytes with `walker`, in order, and hands them to its hash worker through `work` in batches,
/// until every hunk is handed over, the hash worker stops, which it does once a hunk fails, or the Job is cancelled.
/// Its hunks are of `hunk_bytes`.
fn hand_hunks<S: stage_select_chd::Source>(
    walker: &mut stage_select_chd::Walker<'_, S>,
    work: &SyncSender<Vec<stage_select_chd::Work>>,
    hunk_bytes: usize,
    how: How,
) -> Result<(), stage_select_chd::Failure> {
    let cancelled = || how.tally.job().is_some_and(JobMeter::cancelled);
    let (mut batch, mut bytes, mut expands_to) = (Vec::with_capacity(BATCH_HUNKS), 0, 0);
    loop {
        if cancelled() {
            return Err(stage_select_chd::Failure::Cancelled);
        }
        let next = walker.next()?;
        let last = next.is_none();
        if let Some(hunk) = next {
            bytes += hunk.stored_bytes();
            if hunk.is_compressed() {
                expands_to += hunk_bytes;
            }
            batch.push(hunk);
        }
        if (last && !batch.is_empty()) || is_full(batch.len(), bytes, expands_to) {
            (bytes, expands_to) = (0, 0);
            let full = std::mem::replace(&mut batch, Vec::with_capacity(BATCH_HUNKS));
            // A hash worker that stopped sends why.
            if work.send(full).is_err() {
                return Ok(());
            }
        }
        if last {
            return Ok(());
        }
    }
}

/// Whether a batch of `hunks` hunks, of `bytes` stored bytes and whose compressed hunks expand to `expands_to`, is
/// handed over now.
fn is_full(hunks: usize, bytes: usize, expands_to: usize) -> bool {
    hunks == BATCH_HUNKS || bytes >= BATCH_BYTES || expands_to >= BATCH_EXPANDS_TO
}

/// Expands and checks each hunk's `work` with `digester`, as [`digest`] does, with batches expanded ahead on the permits
/// `hashers` lends, and hashes each track `tracks` takes from them under the Header Rule `header`, counting the bytes
/// expanded in `tally`. Returns each track's checksums, in order, or why there are none: once a hunk fails, the rest
/// are dropped, which stops its reader.
fn hash_tracks(
    work: Receiver<Vec<stage_select_chd::Work>>,
    mut digester: stage_select_chd::Digester,
    mut tracks: stage_select_chd::cd::Tracks,
    header: Option<HeaderRule>,
    hashers: Option<&Pool>,
    tally: &Tally,
) -> Result<Vec<Checksums>, stage_select_chd::Failure> {
    let mut each_track: Vec<Hasher> = Vec::new();
    in_order(
        work,
        &mut digester,
        hashers,
        tally,
        &mut |digester, batch| {
            let mut expanded = 0;
            for hunk in batch {
                let bytes = digester.expand(hunk)?;
                expanded += bytes.len() as u64;
                tracks.feed(bytes, &mut |i, track| {
                    while each_track.len() <= i {
                        each_track.push(Hasher::with_header(header));
                    }
                    each_track[i].update(track);
                    Ok::<(), stage_select_chd::Failure>(())
                })?;
            }
            tally.hashed(expanded);
            Ok(())
        },
    )?;
    let count = tracks.count();
    tracks.finish()?;
    each_track.resize_with(count, || Hasher::with_header(header));
    Ok(each_track.into_iter().map(Hasher::finish).collect())
}

/// A placed CHD's disc: whether it is a CD or a DVD, and the ROMs its tracks are, in order. Its cue sheet's read, or
/// why it can't be.
type Disc<'r> = (
    stage_select_api::storage::ChdKind,
    Vec<&'r stage_select_api::build::ExpectedRom>,
);

fn disc<'r>(chd: &'r crate::PlacedChd) -> Result<Disc<'r>, String> {
    if let Some(Ok(cue)) = &chd.cue {
        return crate::chd::disc_of(&chd.game, &chd.roms, Some(cue));
    }
    // Without its cue sheet, which its own member then says can't be read, its tracks are taken in the DAT's order:
    // each is still matched by its payload, or claimed by its size and CRC32.
    let sized: Vec<(&str, u64)> = chd.roms.iter().map(|r| (r.name.as_str(), r.size)).collect();
    let kind = stage_select_api::storage::chd_of(&chd.game, &sized).map_err(str::to_owned)?;
    Ok((
        kind,
        chd.roms.iter().filter(|r| !is_cue(Some(&r.name))).collect(),
    ))
}

/// Whether `member` of a placed CHD's read is its cue sheet, which the store keeps rather than the CHD.
fn is_cue(member: Option<&str>) -> bool {
    member.is_some_and(|m| m.to_ascii_lowercase().ends_with(".cue"))
}

/// The cue sheet member of a placed CHD's read, read from where the store keeps it, if it has one.
fn cue_member(
    chd: &crate::PlacedChd,
    jobs: Hand,
    header: Option<HeaderRule>,
) -> Option<(Option<String>, Result<Known, String>)> {
    let rom = chd.roms.iter().find(|r| is_cue(Some(&r.name)))?;
    let known = match &chd.cue {
        Some(Ok(cue)) => checksum(cue.as_slice(), jobs, header).map(Known::Payload),
        Some(Err(why)) => Err(format!(
            "its cue sheet, kept in the store, can't be read: {why}"
        )),
        None => Err("no cue sheet is kept for it in the store".into()),
    };
    Some((Some(rom.name.clone()), known))
}

/// Claims each track of the placed CHD `file` from its header, while the header's SHA-1 is the one it held when it was
/// placed: a track by the size and CRC32 the DAT gave it then.
fn claim_chd(
    file: &ToRead,
    chd: &ChdRead,
    jobs: Hand,
    header: Option<HeaderRule>,
) -> (FileRead, Option<FileStamp>) {
    let mut read = FileRead {
        members: Vec::new(),
        error: None,
        origin: Origin::Claimed,
    };
    let placed = &chd.placed;
    // Its cue sheet is claimed with its tracks, by the size and CRC32 of the bytes the store keeps: an inventory makes
    // no Game Verified.
    read.members
        .extend(cue_member(placed, jobs, header).map(|(name, known)| {
            let claim = known.map(|known| match known {
                Known::Payload(sums) => Known::Claim {
                    size: sums.size,
                    crc: sums.crc,
                },
                claim => claim,
            });
            (name, claim)
        }));
    let opened = match file.open() {
        Ok(opened) => opened,
        Err(e) => {
            read.error = Some(e.to_string());
            return (read, None);
        }
    };
    let stamp = opened
        .metadata()
        .ok()
        .and_then(|m| FileStamp::from_metadata(&m));
    let claimed = crate::chd::header(&opened).and_then(|h| match h.sha1 == placed.sha1 {
        true => disc(placed),
        false => Err(
            "its CHD header no longer holds the SHA-1 it was placed with, so it claims nothing; a full audit reads \
             what it holds"
                .into(),
        ),
    });
    match claimed {
        Ok((_, bins)) => {
            for rom in bins {
                let known = rom
                    .crc
                    .clone()
                    .map(|crc| Known::Claim {
                        size: rom.size,
                        crc,
                    })
                    .ok_or_else(|| "the DAT gave no CRC32 to claim it by".to_owned());
                read.members.push((Some(rom.name.clone()), known));
            }
        }
        Err(why) => read.error = Some(why),
    }
    (read, stamp)
}

/// Reads each track the placed CHD `file` gives back, as `chd` says, as the ROM it is to be, without writing it (ADR
/// 0035): this reader checks its header and track metadata say it holds no more than its disc, walks its map and reads
/// each hunk's stored bytes, paid for under the Root's read cap, and hands them to a hash worker, which expands each,
/// checks its CRC and hashes each track's bytes as they come, counting the bytes expanded as read; and a CD's cue sheet
/// from the store. Returns what was read, and the file as it was when opened, which it must be until it is read.
fn read_tracks(
    file: &ToRead,
    chd: &ChdRead,
    jobs: Hand,
    read_at: jiff::Timestamp,
    how: How,
) -> (FileRead, Option<FileStamp>) {
    let mut read = FileRead {
        members: Vec::new(),
        error: None,
        origin: Origin::Read(read_at),
    };
    let placed = &chd.placed;
    read.members.extend(cue_member(placed, jobs, how.header));
    let opened = match file.open() {
        Ok(opened) => opened,
        Err(e) => {
            read.error = Some(e.to_string());
            return (read, None);
        }
    };
    let stamp = opened
        .metadata()
        .ok()
        .and_then(|m| FileStamp::from_metadata(&m));
    let tracks = (|| -> Result<Vec<(String, Checksums)>, String> {
        let (kind, bins) = disc(placed)?;
        let (header, layout) =
            crate::chd::layout_of(&opened, kind, &bins).map_err(|stop| stop.why())?;
        let source = crate::chd::DiskFile {
            file: &opened,
            tally: how.tally,
        };
        let failed = |f: stage_select_chd::Failure| crate::chd::unverified(f).why();
        // As for a Disk, it holds nothing for the CHD's hunks until a hash worker holds its permit (#524).
        let digester = Box::new(stage_select_chd::Digester::new(&header).map_err(failed)?);
        let tracks = stage_select_chd::cd::Tracks::new(layout, &header).map_err(failed)?;
        let (work, work_rx) = sync_channel(BATCHES_IN_FLIGHT);
        let (started_tx, started) = sync_channel(0);
        let (done_tx, done) = sync_channel(1);
        let handed = jobs(HashJob::Tracks {
            work: work_rx,
            digester,
            split: header.logical_bytes >= SPLIT_FROM,
            tracks,
            header: how.header,
            tally: how.tally.clone(),
            started: started_tx,
            done: done_tx,
        });
        if !handed {
            return Err("no hash worker is running".into());
        }
        let _ = started.recv();
        let mut walker = stage_select_chd::Walker::new(&source, &header).map_err(failed)?;
        let walked = hand_hunks(&mut walker, &work, header.hunk_bytes as usize, how);
        drop(work);
        let hashed = done.recv().map_err(|_| WORKER_STOPPED.to_owned())?;
        let sums = first_failure(walked, hashed).map_err(failed)?;
        let still = stamp.is_some()
            && opened
                .metadata()
                .ok()
                .and_then(|m| FileStamp::from_metadata(&m))
                == stamp;
        if !still {
            return Err("it changed while it was read".into());
        }
        Ok(bins.iter().map(|r| r.name.clone()).zip(sums).collect())
    })();
    match tracks {
        Ok(tracks) => read.members.extend(
            tracks
                .into_iter()
                .map(|(name, sums)| (Some(name), Ok(Known::Payload(sums)))),
        ),
        Err(why) => read.error = Some(why),
    }
    (read, stamp)
}

/// Why a CHD's tracks weren't all hashed, given how its reader's walk (`walked`) and its hash worker (`hashed`) ended.
/// A walk that stopped on a failed read or a cancel left the hash worker short of the frames the tracks list, so that
/// is why; otherwise, the hash worker's failure is of an earlier hunk than any the reader went on to find.
fn first_failure<T>(
    walked: Result<(), stage_select_chd::Failure>,
    hashed: Result<T, stage_select_chd::Failure>,
) -> Result<T, stage_select_chd::Failure> {
    use stage_select_chd::Failure;
    match walked {
        Err(stop @ (Failure::Io(_) | Failure::Cancelled)) => Err(stop),
        walked => {
            let sums = hashed?;
            walked?;
            Ok(sums)
        }
    }
}

/// Opens `file` as a ZIP archive once its central directory is known to be within bounds.
fn bounded_archive<R: Read + Seek>(
    file: &File,
    reader: impl FnOnce() -> std::io::Result<R>,
) -> Result<zip::ZipArchive<R>, String> {
    use crate::zipdir::{DirectoryLimits, Gated, open};
    match open(file, &DirectoryLimits::default(), reader).map_err(|e| e.to_string())? {
        Gated::Archive(archive) => archive.map_err(|e| e.to_string()),
        Gated::Refused(why) => Err(format!("not read: {why}")),
        Gated::NotZip => Err("not read: it is not a ZIP archive".into()),
    }
}

/// Claims each member of the ZIP archive `file` from its directory: its name, size and CRC32.
fn claim_file(file: &ToRead) -> FileRead {
    let mut read = FileRead {
        members: Vec::new(),
        error: None,
        origin: Origin::Claimed,
    };
    let mut zip = match file
        .open()
        .map_err(|e| e.to_string())
        .and_then(|f| bounded_archive(&f, || f.try_clone()))
    {
        Ok(zip) => zip,
        Err(e) => {
            read.error = Some(e);
            return read;
        }
    };
    for i in 0..zip.len() {
        let member = match zip.by_index_raw(i) {
            Ok(member) => member,
            Err(e) => {
                read.error = Some(e.to_string());
                return read;
            }
        };
        if member.is_dir() {
            continue;
        }
        let name = match member.name() {
            Ok(name) => name.into_owned(),
            Err(e) => {
                read.error = Some(e.to_string());
                return read;
            }
        };
        let claim = Known::Claim {
            size: member.size(),
            crc: format!("{:08x}", member.crc32()),
        };
        read.members.push((Some(name), Ok(claim)));
    }
    read
}

/// What [`read_file`] found of a file beside its payloads.
#[derive(Default)]
struct Found {
    /// The file as it was when opened.
    stamp: Option<FileStamp>,
    /// For a ZIP archive every payload of which was read, whether it is TorrentZip: read through the same
    /// descriptor, so that a Build plan made from the Audit needn't open it again while its stamp holds (#525).
    torrentzip: Option<bool>,
    /// Where [`ToRead::whole`] asks for it, and every payload was read.
    whole: Option<WholeFile>,
}

/// Reads every payload of `to_read`, returning what was read and what was found of the file.
fn read_file(
    to_read: &ToRead,
    jobs: Hand,
    read_at: jiff::Timestamp,
    how: How,
) -> (FileRead, Found) {
    let mut read = FileRead {
        members: Vec::new(),
        error: None,
        origin: Origin::Read(read_at),
    };
    let mut found = Found::default();
    if let Err(e) = read_payloads(to_read, jobs, how, &mut read, &mut found) {
        read.error = Some(e);
    }
    (read, found)
}

/// Reads every payload of `to_read` into `read`, and what is found of the file into `found`. An error about the file as
/// a whole is returned, with what was read before it kept.
fn read_payloads(
    to_read: &ToRead,
    jobs: Hand,
    how: How,
    read: &mut FileRead,
    found: &mut Found,
) -> Result<(), String> {
    let file = to_read.open().map_err(|e| e.to_string())?;
    found.stamp = file
        .metadata()
        .ok()
        .and_then(|m| FileStamp::from_metadata(&m));
    if !to_read.is_zip {
        let reading = Reading::new(file, how.tally);
        let (sums, sha256) = match (to_read.whole, how.header) {
            (true, Some(_)) => {
                let hashing = Hashing::start(jobs, how.header)?;
                let sums = hashing.payload(reading, true)?;
                (sums, Some(hashing.finish()?))
            }
            // Under no Header Rule, its payload is all of it.
            (whole, _) => {
                let sums = checksum(reading, jobs, how.header)?;
                let sha256 = whole.then(|| sums.sha256.clone());
                (sums, sha256)
            }
        };
        read.members.push((None, Ok(Known::Payload(sums))));
        found.whole = sha256.map(|sha256| WholeFile {
            sha256,
            torrentzip: false,
        });
        return Ok(());
    }
    let hashing = match to_read.whole {
        true => Some(Hashing::start(jobs, how.header)?),
        false => None,
    };
    // Only a member's stored bytes are counted, as they are read: not the directory, nor the headers read to find it.
    // A file hashed whole is counted from its first byte to its last.
    let payload = Cell::new(false);
    let opened = || {
        file.try_clone().map(|f| Teed {
            inner: Switched::new(f, how.tally, &payload),
            on: &payload,
            at: 0,
            hashed: 0,
            held: Vec::new(),
            to: hashing.as_ref().map(|h| h.pieces.clone()),
        })
    };
    let mut zip = bounded_archive(&file, opened)?;
    for i in 0..zip.len() {
        let member = zip.by_index(i).map_err(|e| e.to_string())?;
        if member.is_dir() {
            continue;
        }
        let name = member.name().map_err(|e| e.to_string())?.into_owned();
        payload.set(true);
        let sums = match &hashing {
            Some(hashing) => hashing.payload(member, false),
            None => checksum(member, jobs, how.header),
        };
        payload.set(false);
        read.members.push((Some(name), sums.map(Known::Payload)));
    }
    let teed = zip.into_inner();
    let sha256 = match hashing {
        // A member that couldn't be read is why none is recorded.
        Some(hashing) if read.members.iter().all(|(_, known)| known.is_ok()) => {
            payload.set(true);
            // Its members were all read: what can't be read of the rest is no Finding.
            (teed.finish().ok()).and_then(|()| hashing.finish().ok())
        }
        _ => {
            drop(teed);
            None
        }
    };
    let buffered = || std::io::BufReader::new(&file);
    found.torrentzip = Some(crate::torrentzip::central(&mut buffered()).is_ok());
    found.whole = sha256.map(|sha256| WholeFile {
        sha256,
        torrentzip: crate::torrentzip::validate(&mut buffered()).is_ok(),
    });
    Ok(())
}

/// A file being hashed whole, with its payloads, by the one hash worker it was handed to.
struct Hashing {
    pieces: SyncSender<Piece>,
    sha256: Receiver<String>,
}

/// Why a payload couldn't be hashed.
const WORKER_STOPPED: &str = "the hash worker stopped";

impl Hashing {
    /// Waits for a free hash worker.
    fn start(jobs: Hand, header: Option<HeaderRule>) -> Result<Hashing, String> {
        let (pieces, pieces_rx) = sync_channel(CHUNKS_IN_FLIGHT);
        let (done, sha256) = sync_channel(1);
        let handed = jobs(HashJob::Whole {
            pieces: pieces_rx,
            header,
            done,
        });
        match handed {
            true => Ok(Hashing { pieces, sha256 }),
            false => Err("no hash worker is running".to_owned()),
        }
    }

    fn send(&self, piece: Piece) -> Result<(), String> {
        (self.pieces.send(piece)).map_err(|_| WORKER_STOPPED.to_owned())
    }

    /// The checksums of the payload `r` reads to, once. Where it `is_file`, the payload is the file itself, whose
    /// bytes are hashed as it too; a ZIP archive's are sent as they are read ([`Teed`]).
    fn payload(&self, r: impl Read, is_file: bool) -> Result<Checksums, String> {
        let read = in_chunks(r, |chunk| {
            if is_file {
                self.send(Piece::File(chunk.clone()))?;
            }
            self.send(Piece::Payload(chunk))
        });
        // Ended whether it was read or not, so that the next payload starts afresh.
        let (done, sums) = sync_channel(1);
        self.send(Piece::End(done))?;
        let sums = sums.recv().map_err(|_| WORKER_STOPPED.to_owned())?;
        read.map(|()| sums)
    }

    /// The SHA-256 of all of the file, every piece of which was sent.
    fn finish(self) -> Result<String, String> {
        drop(self.pieces);
        self.sha256.recv().map_err(|_| WORKER_STOPPED.to_owned())
    }
}

/// Hashes a file's `pieces`, as a hash worker does: the payloads' checksums, under `header`, sent as each ends, and
/// the SHA-256 of all of the file, returned once its reader sends no more.
fn digest_whole(pieces: Receiver<Piece>, header: Option<HeaderRule>) -> String {
    let mut file = sha2::Sha256::new();
    let mut payload = Hasher::with_header(header);
    for piece in pieces {
        match piece {
            Piece::File(bytes) => file.update(&bytes),
            Piece::Payload(bytes) => payload.update(&bytes),
            Piece::End(done) => {
                let ended = std::mem::replace(&mut payload, Hasher::with_header(header));
                let _ = done.send(ended.finish());
            }
        }
    }
    crate::hex(&file.finalize())
}

/// A ZIP archive's reader that sends what is read through it, while `on` is set, to be hashed as the file's bytes,
/// in order and once each: the archive's members are read as they lie in it, so what is read of them is sent as it
/// is read, and what lies between them, or is passed over, is read to be sent. Sends nothing without `to`. An archive
/// whose members lie in another order than its directory's has some of its bytes read twice.
struct Teed<'t, R> {
    inner: Switched<'t, R>,
    on: &'t Cell<bool>,
    /// Where in the file `inner` is.
    at: u64,
    /// How much of the file, from its start, is sent or `held`.
    hashed: u64,
    /// What is yet to be sent: less than a chunk.
    held: Vec<u8>,
    to: Option<SyncSender<Piece>>,
}

impl<R: Read + Seek> Teed<'_, R> {
    /// Takes `bytes`, the next of the file, to be hashed, sending a chunk once there is one.
    fn hash(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.hashed += bytes.len() as u64;
        self.held.extend_from_slice(bytes);
        match self.held.len() >= CHUNK {
            true => self.send(),
            false => Ok(()),
        }
    }

    fn send(&mut self) -> std::io::Result<()> {
        let chunk = Piece::File(std::mem::take(&mut self.held));
        match &self.to {
            Some(to) => (to.send(chunk)).map_err(|_| std::io::Error::other(WORKER_STOPPED)),
            None => Ok(()),
        }
    }

    /// Reads, to be hashed, the file's bytes not yet hashed up to `until`, or to its end.
    fn catch_up(&mut self, until: u64) -> std::io::Result<()> {
        self.inner.seek(SeekFrom::Start(self.hashed))?;
        let mut buf = vec![0; CHUNK];
        while self.hashed < until {
            let most = (until - self.hashed).min(CHUNK as u64) as usize;
            match self.inner.read(&mut buf[..most])? {
                0 => break,
                n => self.hash(&buf[..n])?,
            }
        }
        self.inner.seek(SeekFrom::Start(self.at))?;
        Ok(())
    }

    /// Sends the rest of the file.
    fn finish(mut self) -> std::io::Result<()> {
        self.catch_up(u64::MAX)?;
        self.send()
    }
}

impl<R: Read + Seek> Read for Teed<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let hashing = self.to.is_some() && self.on.get();
        if hashing && self.at > self.hashed {
            self.catch_up(self.at)?;
        }
        let n = self.inner.read(buf)?;
        let from = self.at;
        self.at += n as u64;
        if hashing && self.at > self.hashed {
            let sent = (self.hashed - from) as usize;
            self.hash(&buf[sent..n])?;
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for Teed<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = self.inner.seek(to)?;
        Ok(self.at)
    }
}

/// Reads `r` to its end, once, giving its bytes to `give` in chunks.
fn in_chunks(
    mut r: impl Read,
    mut give: impl FnMut(Vec<u8>) -> Result<(), String>,
) -> Result<(), String> {
    loop {
        let mut buf = vec![0u8; CHUNK];
        let n = r.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        buf.truncate(n);
        give(buf)?;
    }
}

/// Reads `r` to its end, once, handing its bytes to a hash worker, and returns their checksums without the Header
/// `header` finds.
fn checksum(r: impl Read, jobs: Hand, header: Option<HeaderRule>) -> Result<Checksums, String> {
    let (chunks, chunks_rx) = sync_channel(CHUNKS_IN_FLIGHT);
    let (done_tx, done) = sync_channel(1);
    // Waits for a free hash worker.
    let handed = jobs(HashJob::Payload {
        chunks: chunks_rx,
        header,
        done: done_tx,
    });
    if !handed {
        return Err("no hash worker is running".to_owned());
    }
    in_chunks(r, |chunk| {
        (chunks.send(chunk)).map_err(|_| WORKER_STOPPED.to_owned())
    })?;
    drop(chunks);
    done.recv().map_err(|_| WORKER_STOPPED.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that counts the bytes it hands out.
    struct Counting<'a> {
        bytes: &'a [u8],
        read: &'a AtomicUsize,
    }

    impl Read for Counting<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.bytes.read(buf)?;
            self.read.fetch_add(n, Ordering::Relaxed);
            Ok(n)
        }
    }

    /// Notes how many files are being read at once as each starts: from `prior`, called as a reader starts a file,
    /// to `record`, called as it ends. The first four files to start wait for one another, and so do the 43rd to the
    /// 45th, so that as many as the pace allows are surely read at once then.
    struct Overlap {
        reading: AtomicUsize,
        starts: Mutex<Vec<usize>>,
        first: std::sync::Barrier,
        later: std::sync::Barrier,
    }

    impl PayloadReads for Overlap {
        fn prior(&self, _: &str) -> Option<PayloadRead> {
            let now = self.reading.fetch_add(1, Ordering::SeqCst) + 1;
            let index = {
                let mut starts = self.starts.lock().unwrap();
                starts.push(now);
                starts.len() - 1
            };
            match index {
                0..4 => drop(self.first.wait()),
                42..45 => drop(self.later.wait()),
                _ => {}
            }
            None
        }

        fn record(&self, _: &str, _: &PayloadRead) {
            self.reading.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn files(dir: &Path, n: usize) -> Vec<ToRead> {
        (0..n)
            .map(|i| {
                let path = dir.join(format!("{i}.bin"));
                std::fs::write(&path, [i as u8; 32]).unwrap();
                ToRead {
                    path,
                    is_zip: false,
                    rel: format!("{i}.bin"),
                    beneath: None,
                    chd: None,
                    disk: false,
                    whole: false,
                }
            })
            .collect()
    }

    #[test]
    fn a_chds_read_that_stops_on_a_failed_read_or_a_cancel_says_so_not_that_its_tracks_are_short() {
        use stage_select_chd::Failure;
        let short = || {
            Err::<(), _>(Failure::Damaged(
                "its tracks list more frames than its data holds".into(),
            ))
        };
        let io = Err(Failure::Io(std::io::Error::other("a failing disk")));
        assert!(matches!(first_failure(io, short()), Err(Failure::Io(_))));
        assert!(matches!(
            first_failure(Err(Failure::Cancelled), short()),
            Err(Failure::Cancelled)
        ));
        // Damage the reader found is of a later hunk than the hash worker's.
        let later = Err(Failure::Damaged("a later hunk".into()));
        let earlier = Err::<(), _>(Failure::Mismatch("an earlier hunk".into()));
        assert!(matches!(
            first_failure(later, earlier),
            Err(Failure::Mismatch(_))
        ));
        assert!(matches!(first_failure(Ok(()), Ok(7)), Ok(7)));
    }

    #[test]
    fn a_change_of_pace_changes_how_many_files_are_read_at_once_from_the_next_file() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files(dir.path(), 60);
            let overlap = Overlap {
                reading: AtomicUsize::new(0),
                starts: Mutex::default(),
                first: std::sync::Barrier::new(4),
                later: std::sync::Barrier::new(3),
            };
            let how = How {
                evidence: AuditEvidence::Full,
                reads: Some(&overlap),
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let (readers, hashers) = (Pool::new(4), Pool::new(4));
            // Four at once for the first 12 files, one at a time to the 36th, then three at once.
            let progress = |p: Progress| match p.files_done {
                12 => readers.set_limit(1),
                36 => readers.set_limit(3),
                _ => {}
            };
            let ceilings = Workers {
                readers: 4,
                hashers: 4,
            };
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };

            let read = read_files(&files, how, ceilings, Some(pools), Some(&progress)).unwrap();

            assert!(read.iter().all(|r| r.error.is_none()));
            let starts = overlap.starts.into_inner().unwrap();
            let most = |range: std::ops::Range<usize>| starts[range].iter().copied().max().unwrap();
            assert_eq!(most(0..12), 4, "{starts:?}");
            // The files under way when the pace dropped finish; every file started after them is read alone.
            assert_eq!(most(18..36), 1, "{starts:?}");
            assert_eq!(most(42..60), 3, "{starts:?}");
        });
    }

    /// Counts the files being read at once across every Job that shares it. The first `meeting` files to start once
    /// it is open wait for one another, so that that many are surely read at once.
    #[derive(Default)]
    struct Shared {
        reading: AtomicUsize,
        most: AtomicUsize,
        open: AtomicBool,
        meeting: usize,
        met: AtomicUsize,
        meet: Option<std::sync::Barrier>,
    }

    impl Shared {
        fn meeting(meeting: usize, open: bool) -> Shared {
            Shared {
                open: AtomicBool::new(open),
                meeting,
                meet: Some(std::sync::Barrier::new(meeting)),
                ..Shared::default()
            }
        }
    }

    impl PayloadReads for Shared {
        fn prior(&self, _: &str) -> Option<PayloadRead> {
            let now = self.reading.fetch_add(1, Ordering::SeqCst) + 1;
            self.most.fetch_max(now, Ordering::SeqCst);
            if let Some(meet) = &self.meet
                && self.open.load(Ordering::SeqCst)
                && self.met.fetch_add(1, Ordering::SeqCst) < self.meeting
            {
                meet.wait();
            }
            None
        }

        fn record(&self, _: &str, _: &PayloadRead) {
            self.reading.fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// Runs `f` on a thread of its own, failing if it takes longer than 30 s.
    fn bounded<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = sync_channel(1);
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(30))
            .expect("it finished in time: no deadlock, and no permit stuck")
    }

    #[test]
    fn jobs_reading_one_root_share_its_readers_and_the_hosts_hash_workers() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files(dir.path(), 24);
            let shared = Shared::meeting(2, true);
            let (readers, hashers) = (Pool::new(2), Pool::new(1));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            // Each Job may start more threads than the pools allow, as the ceilings it started with.
            let each = Workers {
                readers: 4,
                hashers: 4,
            };
            std::thread::scope(|s| {
                for _ in 0..3 {
                    s.spawn(|| {
                        let how = How {
                            evidence: AuditEvidence::Full,
                            reads: Some(&shared),
                            header: None,
                            might_be_headered: &|_| false,
                            matches: &|_, _, _| false,
                            tally: &Default::default(),
                        };
                        let read = read_files(&files, how, each, Some(pools), None).unwrap();
                        assert!(read.iter().all(|r| r.error.is_none()));
                    });
                }
            });
            assert_eq!(
                shared.most.load(Ordering::SeqCst),
                2,
                "across all three jobs"
            );
            assert_eq!(readers.most_at_once(), 2);
            assert_eq!(hashers.most_at_once(), 1);
            assert_eq!((readers.taken(), hashers.taken()), (0, 0));
        });
    }

    #[test]
    fn jobs_waiting_on_each_others_pools_never_deadlock() {
        // One reader permit and one hash worker permit for everyone, and many Jobs each holding a reader permit
        // while it waits for a hash worker: they finish, one payload at a time.
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files(dir.path(), 16);
            let (readers, hashers) = (Pool::new(1), Pool::new(1));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            let each = Workers {
                readers: 3,
                hashers: 3,
            };
            std::thread::scope(|s| {
                for _ in 0..4 {
                    s.spawn(|| {
                        let how = How {
                            evidence: AuditEvidence::Full,
                            reads: None,
                            header: None,
                            might_be_headered: &|_| false,
                            matches: &|_, _, _| false,
                            tally: &Default::default(),
                        };
                        let read = read_files(&files, how, each, Some(pools), None).unwrap();
                        assert!(read.iter().all(|r| r.error.is_none()));
                    });
                }
            });
            assert_eq!((readers.taken(), hashers.taken()), (0, 0));
        });
    }

    /// Files of `size` bytes each, numbered.
    fn files_of(dir: &Path, n: usize, size: usize) -> Vec<ToRead> {
        (0..n)
            .map(|i| {
                let path = dir.join(format!("{i}.bin"));
                let bytes: Vec<u8> = (0..size).map(|b| (b * 31 + i) as u8).collect();
                std::fs::write(&path, bytes).unwrap();
                ToRead {
                    path,
                    is_zip: false,
                    rel: format!("{i}.bin"),
                    beneath: None,
                    chd: None,
                    disk: false,
                    whole: false,
                }
            })
            .collect()
    }

    #[test]
    fn a_running_job_starts_more_workers_than_it_began_with_when_its_ceilings_rise() {
        bounded(|| {
            let cpus = std::thread::available_parallelism().unwrap().get();
            let dir = tempfile::tempdir().unwrap();
            let files = files_of(dir.path(), 400, 64 << 10);
            // 33 files at once, once the readers rise.
            let shared = Shared::meeting(33, false);
            let (readers, hashers) = (Pool::new(4), Pool::new(1));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            // You raise its readers from 4 to 64, and its hash workers past the CPU count, after its 10th file.
            let progress = |p: Progress| {
                if p.files_done == 10 {
                    readers.set_limit(64);
                    hashers.set_limit(cpus + 8);
                    shared.open.store(true, Ordering::SeqCst);
                }
            };
            let how = How {
                evidence: AuditEvidence::Full,
                reads: Some(&shared),
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let began = Workers {
                readers: 4,
                hashers: 1,
            };

            let (read, started) =
                read_counting_threads(&files, how, began, Some(pools), Some(&progress), &|_| false)
                    .unwrap();

            assert!(read.iter().all(|r| r.error.is_none()));
            let most = shared.most.load(Ordering::SeqCst);
            assert!(most > 32, "{most} files at once, {started:?}");
            assert!(readers.most_at_once() > 32);
            assert!(
                hashers.most_at_once() > cpus,
                "{} hash workers at once over {cpus} CPUs, {started:?}",
                hashers.most_at_once()
            );
            assert!(
                started.readers <= 64 && started.hashers <= cpus + 8,
                "{started:?}"
            );
        });
    }

    #[test]
    fn a_small_job_starts_no_more_workers_than_it_has_files() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files(dir.path(), 3);
            let (readers, hashers) = (Pool::new(64), Pool::new(64));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            let how = How {
                evidence: AuditEvidence::Full,
                reads: Some(&Shared::default()),
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let each = Workers {
                readers: 64,
                hashers: 64,
            };
            let (read, started) =
                read_counting_threads(&files, how, each, Some(pools), None, &|_| false).unwrap();
            assert!(read.iter().all(|r| r.error.is_none()));
            assert!(started.readers <= 3 && started.hashers <= 3, "{started:?}");
            assert!(started.readers >= 1 && started.hashers >= 1, "{started:?}");
        });
    }

    #[test]
    fn a_job_whose_first_hash_worker_cant_start_fails_rather_than_hanging_its_readers() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files_of(dir.path(), 40, 64 << 10);
            let (readers, hashers) = (Pool::new(8), Pool::new(8));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            let how = How {
                evidence: AuditEvidence::Full,
                reads: None,
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let each = Workers {
                readers: 8,
                hashers: 8,
            };
            let readers_started = AtomicUsize::new(0);
            // The system refuses the hash worker only once every reader the pool allows has started, each to hand over
            // a payload meanwhile.
            let refuse = |kind: Worker| match kind {
                Worker::Reader => {
                    readers_started.fetch_add(1, Ordering::SeqCst);
                    false
                }
                Worker::Hasher => {
                    while readers_started.load(Ordering::SeqCst) < 8 {
                        std::thread::yield_now();
                    }
                    true
                }
            };

            let failed = read_counting_threads(&files, how, each, Some(pools), None, &refuse);

            let why = failed.err().expect("the Job fails");
            assert!(why.contains("hash worker"), "{why}");
            assert_eq!(readers_started.load(Ordering::SeqCst), 8);
            assert_eq!((readers.taken(), hashers.taken()), (0, 0));
        });
    }

    #[test]
    fn a_job_carries_on_with_the_workers_it_has_when_more_cant_start() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files_of(dir.path(), 200, 64 << 10);
            let (readers, hashers) = (Pool::new(8), Pool::new(8));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            let how = How {
                evidence: AuditEvidence::Full,
                reads: None,
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let each = Workers {
                readers: 8,
                hashers: 8,
            };
            let (asked_readers, asked_hashers) = (AtomicUsize::new(0), AtomicUsize::new(0));
            // Two readers and one hash worker start; the system refuses every other.
            let refuse = |kind: Worker| match kind {
                Worker::Reader => asked_readers.fetch_add(1, Ordering::SeqCst) >= 2,
                Worker::Hasher => asked_hashers.fetch_add(1, Ordering::SeqCst) >= 1,
            };

            let (read, started) =
                read_counting_threads(&files, how, each, Some(pools), None, &refuse).unwrap();

            assert!(read.iter().all(|r| r.error.is_none()));
            assert_eq!(
                started,
                Started {
                    readers: 2,
                    hashers: 1
                }
            );
            assert!(asked_readers.load(Ordering::SeqCst) > 2);
            assert!(asked_hashers.load(Ordering::SeqCst) > 1);
            assert_eq!((readers.taken(), hashers.taken()), (0, 0));
        });
    }

    /// Panics as the third file starts.
    struct Panics(AtomicUsize);

    impl PayloadReads for Panics {
        fn prior(&self, _: &str) -> Option<PayloadRead> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 2 {
                panic!("a reader fails mid-job");
            }
            None
        }

        fn record(&self, _: &str, _: &PayloadRead) {}
    }

    #[test]
    fn a_job_that_panics_gives_back_every_permit_to_the_jobs_sharing_its_pools() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let files = files(dir.path(), 8);
            let (readers, hashers) = (Pool::new(2), Pool::new(2));
            let pools = Pools {
                readers: &readers,
                hashers: &hashers,
            };
            let each = Workers {
                readers: 2,
                hashers: 2,
            };
            let panics = Panics(AtomicUsize::new(0));
            let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let how = How {
                    evidence: AuditEvidence::Full,
                    reads: Some(&panics),
                    header: None,
                    might_be_headered: &|_| false,
                    matches: &|_, _, _| false,
                    tally: &Default::default(),
                };
                read_files(&files, how, each, Some(pools), None).unwrap()
            }));
            assert!(failed.is_err());
            assert_eq!((readers.taken(), hashers.taken()), (0, 0));
            // Another Job reads all it has with the same pools.
            let how = How {
                evidence: AuditEvidence::Full,
                reads: None,
                header: None,
                might_be_headered: &|_| false,
                matches: &|_, _, _| false,
                tally: &Default::default(),
            };
            let read = read_files(&files, how, each, Some(pools), None).unwrap();
            assert!(read.iter().all(|r| r.error.is_none()));
        });
    }

    #[test]
    fn a_headered_payload_is_read_and_hashed_once_without_its_header() {
        let mut header = b"NES\x1a".to_vec();
        header.resize(16, 0);
        let rom: Vec<u8> = (0..(3 * CHUNK as u32)).map(|i| (i * 7) as u8).collect();
        let dump = [header.as_slice(), &rom].concat();
        let read = AtomicUsize::new(0);
        let (jobs, queue) = sync_channel::<HashJob>(0);
        let fed = AtomicUsize::new(0);
        let fed_ref = &fed;
        let sums = std::thread::scope(|s| {
            s.spawn(move || {
                let HashJob::Payload {
                    chunks,
                    header,
                    done,
                } = queue.recv().unwrap()
                else {
                    panic!("a payload")
                };
                let mut hasher = Hasher::with_header(header);
                for chunk in chunks {
                    fed_ref.fetch_add(chunk.len(), Ordering::Relaxed);
                    hasher.update(&chunk);
                }
                done.send(hasher.finish()).unwrap();
            });
            let counting = Counting {
                bytes: &dump,
                read: &read,
            };
            checksum(counting, &|j| jobs.send(j).is_ok(), Some(HeaderRule::Nes)).unwrap()
        });

        assert_eq!(read.load(Ordering::Relaxed), dump.len(), "read once");
        assert_eq!(fed.load(Ordering::Relaxed), dump.len(), "hashed once");
        assert_eq!(sums.header, Some(16));
        assert_eq!(sums.size, rom.len() as u64);
        assert_eq!(sums.crc, format!("{:08x}", crc32fast::hash(&rom)));
    }

    /// The hunk size of [`deflated`]'s CHDs: 16 compressed hunks to a batch.
    const SPLIT_HUNK: u32 = 64 << 10;

    /// A CHD of `hunks` hunks of [`SPLIT_HUNK`], as `hunk` gives each: deflated, stored as it is, or the same as an
    /// earlier one. Returns its path.
    fn deflated(
        dir: &Path,
        hunks: u64,
        hunk: impl Fn(u64) -> stage_select_test_fixtures::chd::V5Hunk,
    ) -> PathBuf {
        let path = dir.join(format!("{hunks}.chd"));
        let chd = stage_select_test_fixtures::chd::v5_references(hunks, SPLIT_HUNK, hunk);
        std::fs::write(&path, chd).unwrap();
        path
    }

    /// Text that deflates, distinct for each hunk `h`.
    fn text(h: u64) -> stage_select_test_fixtures::chd::V5Hunk {
        let bytes = format!("hunk {h} of a disk read on several threads ")
            .into_bytes()
            .into_iter()
            .cycle()
            .take(SPLIT_HUNK as usize)
            .collect();
        stage_select_test_fixtures::chd::V5Hunk::Deflated(bytes)
    }

    /// Reads the CHD at `path` as a Disk's reader and hash worker do, the hash worker holding a permit of `hashers`
    /// and the Disk large enough to split. `sent` is told how many batches were handed over before each is, as the
    /// reader hands it. Returns its raw SHA-1, or why there is none.
    fn split_read(
        path: &Path,
        hashers: &Pool,
        tally: &Tally,
        sent: &mut dyn FnMut(usize),
    ) -> Result<[u8; 20], stage_select_chd::Failure> {
        let file = File::open(path).unwrap();
        let header = stage_select_chd::read_header(&file).unwrap();
        let digester = stage_select_chd::Digester::new(&header).unwrap();
        let (work, work_rx) = sync_channel(BATCHES_IN_FLIGHT);
        std::thread::scope(|s| {
            let hashing = s.spawn(|| {
                let _own = hashers.enter();
                digest(work_rx, digester, Some(hashers), tally)
            });
            let mut walker = stage_select_chd::Walker::new(&file, &header).unwrap();
            let (mut batch, mut bytes, mut expands_to, mut n) = (Vec::new(), 0, 0, 0);
            loop {
                let next = walker.next().unwrap();
                let last = next.is_none();
                if let Some(hunk) = next {
                    bytes += hunk.stored_bytes();
                    expands_to += usize::from(hunk.is_compressed()) * header.hunk_bytes as usize;
                    batch.push(hunk);
                }
                if (last && !batch.is_empty()) || is_full(batch.len(), bytes, expands_to) {
                    (bytes, expands_to) = (0, 0);
                    sent(n);
                    n += 1;
                    if work.send(std::mem::take(&mut batch)).is_err() {
                        break;
                    }
                }
                if last {
                    break;
                }
            }
            drop(work);
            hashing.join().unwrap()
        })
    }

    /// The raw SHA-1 the CHD at `path` records.
    fn raw_sha1(path: &Path) -> [u8; 20] {
        stage_select_chd::read_header(&File::open(path).unwrap())
            .unwrap()
            .raw_sha1
    }

    #[test]
    fn a_large_disks_compressed_batches_are_expanded_on_free_hash_worker_permits_and_hash_as_on_one()
     {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = deflated(dir.path(), 400, |h| match h % 50 {
                7 => stage_select_test_fixtures::chd::V5Hunk::Stored(
                    stage_select_test_fixtures::chd::noise(h, SPLIT_HUNK as usize),
                ),
                9 => stage_select_test_fixtures::chd::V5Hunk::SameAs(h - 2),
                _ => text(h),
            });
            let hashers = Pool::new(6);

            let raw = split_read(&path, &hashers, &Tally::default(), &mut |_| {});

            assert_eq!(raw.unwrap(), raw_sha1(&path));
            assert!(hashers.most_at_once() > 1, "permits were lent");
            assert_eq!((hashers.taken(), hashers.lent()), (0, 0), "each given back");
        });
    }

    #[test]
    fn with_no_hash_worker_permit_free_a_large_disk_is_its_hash_workers_alone() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = deflated(dir.path(), 200, text);
            let hashers = Pool::new(1);

            let raw = split_read(&path, &hashers, &Tally::default(), &mut |_| {});

            assert_eq!(raw.unwrap(), raw_sha1(&path));
            assert_eq!(hashers.most_at_once(), 1);
        });
    }

    #[test]
    fn a_batch_of_hunks_mostly_not_compressed_is_never_expanded_ahead() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            // Stored as they are, and references, as a sparse hard disk's are.
            let path = deflated(dir.path(), 400, |h| match h {
                h if h < 4 => stage_select_test_fixtures::chd::V5Hunk::Stored(
                    stage_select_test_fixtures::chd::noise(h, SPLIT_HUNK as usize),
                ),
                h if h % 8 == 0 => text(h),
                h => stage_select_test_fixtures::chd::V5Hunk::SameAs(h % 4),
            });
            let hashers = Pool::new(6);

            let raw = split_read(&path, &hashers, &Tally::default(), &mut |_| {});

            assert_eq!(raw.unwrap(), raw_sha1(&path));
            assert_eq!(hashers.most_at_once(), 1);
        });
    }

    #[test]
    fn a_change_of_pace_reaches_a_split_disk_at_its_next_batch() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = deflated(dir.path(), 640, text);
            let hashers = Pool::new(1);
            let (raised_at, lowered_at) = (4, 16);
            let mut most_before_raise = 0;
            let mut taken_once_lowered = Vec::new();

            let raw = split_read(&path, &hashers, &Tally::default(), &mut |n| {
                if n < raised_at {
                    most_before_raise = hashers.most_at_once();
                }
                if n == raised_at {
                    hashers.set_limit(4);
                }
                if n == lowered_at {
                    hashers.set_limit(1);
                }
                // A batch is taken only once fewer than AHEAD_MOST are held, so those lent before the Pace dropped
                // are hashed, and their permits given back, by then.
                if n > lowered_at + AHEAD_MOST {
                    taken_once_lowered.push(hashers.taken());
                }
            });

            assert_eq!(raw.unwrap(), raw_sha1(&path));
            assert_eq!(most_before_raise, 1, "none lent at a Pace of one");
            assert!(hashers.most_at_once() > 1, "lent once the Pace rose");
            assert!(!taken_once_lowered.is_empty());
            assert!(
                taken_once_lowered.iter().all(|&t| t == 1),
                "none lent once the Pace dropped: {taken_once_lowered:?}"
            );
        });
    }

    #[test]
    fn a_damaged_hunk_of_a_split_disk_fails_as_it_does_on_one_hash_worker() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = deflated(dir.path(), 400, text);
            // Damages a deflated hunk past the first batches, and a later one.
            let mut bytes = std::fs::read(&path).unwrap();
            let len = bytes.len();
            bytes[len / 3] ^= 0x5a;
            bytes[len * 2 / 3] ^= 0x5a;
            std::fs::write(&path, &bytes).unwrap();
            let alone = {
                let file = File::open(&path).unwrap();
                let header = stage_select_chd::read_header(&file).unwrap();
                stage_select_chd::verify(&file, &header, &|| false, &mut |_| {})
            };
            let hashers = Pool::new(6);

            let raw = split_read(&path, &hashers, &Tally::default(), &mut |_| {});

            let (Err(split), Err(alone)) = (raw, alone) else {
                panic!("damaged")
            };
            assert!(
                matches!(split, stage_select_chd::Failure::Damaged(_)),
                "{split}"
            );
            assert_eq!(split.why(), alone.why());
            assert!(hashers.most_at_once() > 1, "permits were lent");
            assert_eq!((hashers.taken(), hashers.lent()), (0, 0), "each given back");
        });
    }

    #[test]
    fn a_split_disks_read_stops_at_a_cancel_and_gives_back_every_permit() {
        bounded(|| {
            let dir = tempfile::tempdir().unwrap();
            let path = deflated(dir.path(), 400, text);
            let meter = crate::meter::Meter::default();
            let job = meter.job(1);
            let tally = job.tally(None);
            let hashers = Pool::new(6);
            let mut handed = 0;

            let raw = split_read(&path, &hashers, &tally, &mut |n| {
                if n == 8 {
                    meter.cancel(1);
                }
                handed = n;
            });

            assert!(
                matches!(raw, Err(stage_select_chd::Failure::Cancelled)),
                "{raw:?}"
            );
            assert!(
                handed < 25,
                "it stopped: {handed} of 25 batches handed over"
            );
            assert_eq!((hashers.taken(), hashers.lent()), (0, 0), "each given back");
        });
    }
}
