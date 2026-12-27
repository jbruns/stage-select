//! 7z archives, read only where they arrive in an Ingest Folder (ADR 0018), and never written.
//!
//! An archive's header is read first, within a bound, and judged without decoding: one that is encrypted, uses a
//! method other than LZMA, LZMA2 or zstd (and their filters), or declares a dictionary larger than the Operator's
//! limit is refused before any dictionary is allocated. Only then is it decoded, one block at a time, inside a
//! [`Gate`] that bounds how many archives decode at once across every job; each member
//! streams through the hasher or the writer and nothing decoded is kept.

mod header;
mod zstd;

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use lzma_rust2::{Lzma2Reader, LzmaReader};
use sevenz_rust2::{Archive, ArchiveEntry, BlockDecoder, EncoderMethod, Error, Password};
use stage_select_api::build::ExpectedRom;

use crate::build::{
    Hashing, NESTED_ENDINGS, Payload, Probe, Probed, ZipLimits, archive_magic, copy_sized,
    hash_all, sized, wrong_size,
};
use crate::meter::{Cancelled, JobMeter, Metered, Reading, Tally};
use crate::payload::Checksums;
use crate::pool::Pool;
use crate::torrentzip::{Writer, compare_names};
use header::Fault;
use zstd::{Guarded, Span, Stop};

const SIGNATURE: [u8; 6] = *b"7z\xbc\xaf\x27\x1c";
/// Bytes from the start of the file to where a 7z's packed streams are counted from.
const SIGNATURE_HEADER: u64 = 32;
const MIB: u64 = 1 << 20;
/// The largest header read, encoded or decoded: far more than the 4096 entries a game's archive is read with need.
const HEADER_MAX: u64 = 8 * MIB;
/// Room above the dictionary limit for a decoder's own tables, and for the header the archive is described by.
const SLACK_MIB: u64 = 16;
/// The largest zstd window the decoder accepts: libzstd's default limit, which `sevenz-rust2` leaves in place.
const ZSTD_WINDOW_MAX: u64 = 1 << 27;

/// Whether `file` starts as a 7z archive. Reads without moving the file's offset.
pub fn is_7z(file: &File) -> io::Result<bool> {
    let mut head = [0; 6];
    let mut read = 0;
    while read < head.len() {
        match file.read_at(&mut head[read..], read as u64)? {
            0 => return Ok(false),
            n => read += n,
        }
    }
    Ok(head == SIGNATURE)
}

/// How many 7z archives may decode at once: one per permit, whichever job decodes them (ADR 0018). Its size can change
/// while they work, from the next one.
///
/// A thread holds at most one permit of a gate: one asked for while the thread holds another of it shares it, so a thread
/// never waits on the gate for a second permit, which a gate of one would never give. A permit is waited for only by
/// a thread that holds no reader permit; one that holds a reader permit may only take a free one, with
/// [`Gate::try_enter`]. So the waits go one way, gate then reader then hash worker ([`crate::meter`]).
///
/// A wait for a permit ends once its Job is cancelled, holding nothing, as [`Decoding`] says: every read of a 7z waits
/// so, and nothing but a 7z read takes a permit.
#[derive(Debug)]
pub struct Gate {
    permits: Pool,
    headers: AtomicUsize,
    blocks: AtomicUsize,
}

thread_local! {
    /// The gate, by address, whose permit this thread holds, and how many [`Permit`]s share it.
    static TURNS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// One archive's turn to decode, given back when the last [`Permit`] of the thread sharing it drops.
#[derive(Debug)]
#[must_use = "a permit is given back as soon as it drops"]
pub struct Permit<'a> {
    _permit: Option<crate::pool::Permit<'a>>,
    /// Whether it is counted in [`TURNS`]: not one of a second gate, taken while the thread holds another's.
    counted: bool,
    /// [`TURNS`] is this thread's: the permit stays on it.
    _here: std::marker::PhantomData<*const ()>,
}

impl<'a> Permit<'a> {
    /// A share of the permit of `gate` this thread holds, if it holds one.
    fn share(gate: &Gate) -> Option<Permit<'a>> {
        let (held, n) = TURNS.get();
        (n > 0 && held == gate.address()).then(|| Permit::hold(gate, None))
    }

    /// Counts `permit`, of `gate`, or a share of it, in [`TURNS`], unless the thread holds another gate's permit.
    fn hold(gate: &Gate, permit: Option<crate::pool::Permit<'a>>) -> Permit<'a> {
        let (held, n) = TURNS.get();
        let counted = n == 0 || held == gate.address();
        if counted {
            TURNS.set((gate.address(), n + 1));
        }
        Permit {
            _permit: permit,
            counted,
            _here: std::marker::PhantomData,
        }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if !self.counted {
            return;
        }
        let (held, n) = TURNS.get();
        debug_assert!(
            self._permit.is_none() || n == 1,
            "a gate permit's shares drop before it, as their scopes nest"
        );
        TURNS.set((held, n - 1));
    }
}

impl Gate {
    /// A gate letting `permits` archives decode at once; at least one.
    pub fn new(permits: usize) -> Gate {
        Gate {
            permits: Pool::new(permits),
            headers: AtomicUsize::new(0),
            blocks: AtomicUsize::new(0),
        }
    }

    fn address(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }

    /// Lets `permits` archives decode at once, at least one, from the next to start.
    pub fn set_permits(&self, permits: usize) {
        self.permits.set_limit(permits);
    }

    /// How many archives may decode at once now.
    pub fn permits(&self) -> usize {
        self.permits.limit()
    }

    /// Waits for a free permit and takes it, or shares the one this thread holds.
    pub fn enter(&self) -> Permit<'_> {
        self.enter_unless(|| false)
            .expect("a wait that is never stopped ends with a permit")
    }

    /// As [`Gate::enter`], unless `stop` says to give up the wait first: then none.
    pub fn enter_unless(&self, stop: impl Fn() -> bool) -> Option<Permit<'_>> {
        if let Some(share) = Permit::share(self) {
            return Some(share);
        }
        debug_assert!(
            !crate::meter::ReaderPermit::on_this_thread(),
            "the archive gate is waited for before a reader permit is taken, never after"
        );
        self.permits
            .enter_unless(stop)
            .map(|p| Permit::hold(self, Some(p)))
    }

    /// Takes a free permit, or shares the one this thread holds, without waiting: none when every permit is taken or
    /// another waits for one. A thread holding a reader permit takes one only so.
    pub fn try_enter(&self) -> Option<Permit<'_>> {
        if let Some(share) = Permit::share(self) {
            return Some(share);
        }
        self.permits
            .try_enter()
            .map(|p| Permit::hold(self, Some(p)))
    }

    /// The most permits ever taken at once.
    pub fn most_at_once(&self) -> usize {
        self.permits.most_at_once()
    }

    /// How many archives wait for a permit now.
    pub fn waiting(&self) -> usize {
        self.permits.waiting()
    }

    /// How many encoded headers have been decoded inside the gate.
    pub fn headers_decoded(&self) -> usize {
        self.headers.load(Ordering::SeqCst)
    }

    /// How many blocks have been decoded inside the gate, each from its start.
    pub fn blocks_decoded(&self) -> usize {
        self.blocks.load(Ordering::SeqCst)
    }
}

/// What decoding a 7z is bounded by: the gate it decodes inside, and the largest dictionary it may declare; and where
/// the bytes read from the archive, and the archive as a file read, are counted, with its Job's readers and hash
/// workers at work.
#[derive(Debug, Clone, Copy)]
pub struct Decoding<'a> {
    pub gate: &'a Gate,
    pub max_dictionary_mib: u32,
    pub read: &'a Tally,
}

impl Decoding<'_> {
    fn limit_kb(&self) -> usize {
        ((u64::from(self.max_dictionary_mib) + SLACK_MIB) * 1024) as usize
    }

    /// Waits for a permit of the gate, as [`Gate::enter`] does, until the Job the archive is read for is cancelled:
    /// then the wait ends with [`Cancelled`], holding nothing. A permit free at once is taken even then, as a wait's
    /// first look is. An archive read for no Job waits until it has one.
    fn enter(&self) -> Result<Permit<'_>, Cancelled> {
        let job = self.read.job();
        self.gate
            .enter_unless(|| job.is_some_and(JobMeter::cancelled))
            .ok_or(Cancelled)
    }
}

/// Why an archive is not decoded.
enum Judged {
    /// Its dictionary passes the limit; refused, as raising the limit would let it be read.
    TooLarge(String),
    /// It cannot be read at all: encrypted, damaged, or compressed with a method that is not read.
    Unreadable(String),
    /// It is larger, in its header, than a game's archive is read with.
    Refused(String),
}

impl Judged {
    fn why(self) -> String {
        let (Judged::TooLarge(why) | Judged::Unreadable(why) | Judged::Refused(why)) = self;
        why
    }
}

fn too_large(bytes: u64, decoding: &Decoding) -> Judged {
    Judged::TooLarge(format!(
        "this 7z needs a {} MiB dictionary, more than max_dictionary_mib ({}); unpack it yourself or raise the limit",
        bytes.div_ceil(MIB),
        decoding.max_dictionary_mib
    ))
}

/// The literal tables one decode may hold beside the dictionaries the limit counts: one LZMA coder's widest, at lc 8
/// and lp 4, which the archive term counts (docs/memory.md).
const LITERAL_TABLES_MAX: u64 = 6 * MIB;

/// The literal tables the coder `id` with `props` holds beside its dictionary: 1.5 KiB for each of LZMA's 2^(lc + lp)
/// literal coders, and as much for LZMA2's, whose lc + lp is at most 4. Nothing for any other coder.
fn literal_tables(id: &[u8], props: &[u8]) -> u64 {
    let lc_lp = match id {
        EncoderMethod::ID_LZMA => props.first().map_or(0, |&p| u32::from(p % 9 + p / 9 % 5)),
        EncoderMethod::ID_LZMA2 => 4,
        _ => return 0,
    };
    (0x300 * 2) << lc_lp.min(12)
}

/// What a block holds that the dictionary limit counts: its dictionaries, and its literal tables past
/// [`LITERAL_TABLES_MAX`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Counted {
    dictionaries: u64,
    extra_tables: u64,
}

impl Counted {
    fn total(self) -> u64 {
        self.dictionaries.saturating_add(self.extra_tables)
    }
}

/// Refuses a block for what [`Counted`] finds: its dictionaries and its extra tables each to a tenth of a MiB, rounded
/// up, and as the total their sum, so that the figures shown add up, and the total shown is never under the limit.
fn tables_too_large(counted: Counted, decoding: &Decoding) -> Judged {
    let tenths = |bytes: u64| bytes.saturating_mul(10).div_ceil(MIB);
    let (dictionaries, tables) = (tenths(counted.dictionaries), tenths(counted.extra_tables));
    let mib = |tenths: u64| match tenths % 10 {
        0 => format!("{}", tenths / 10),
        tenth => format!("{}.{tenth}", tenths / 10),
    };
    Judged::TooLarge(format!(
        "this 7z needs {} MiB of dictionary and {} MiB more of decoder tables, {} MiB in all, more than \
         max_dictionary_mib ({}); unpack it yourself or raise the limit",
        mib(dictionaries),
        mib(tables),
        mib(dictionaries.saturating_add(tables)),
        decoding.max_dictionary_mib
    ))
}

fn encrypted() -> Judged {
    Judged::Unreadable("it is encrypted, and an encrypted 7z is not read".into())
}

fn damaged(what: impl std::fmt::Display) -> Judged {
    Judged::Unreadable(format!("it is damaged: {what}"))
}

fn unsupported(id: &[u8]) -> Judged {
    let method = EncoderMethod::by_id(id)
        .map(|m| m.name().to_string())
        .unwrap_or_else(|| crate::hex(id));
    Judged::Unreadable(format!(
        "it is compressed with {method}, which is not read; only LZMA, LZMA2 and zstd are"
    ))
}

fn header_too_large(bytes: u64) -> Judged {
    Judged::Refused(format!(
        "its header is {} MiB, more than the {} MiB a 7z's header is read to",
        bytes.div_ceil(MIB),
        HEADER_MAX / MIB
    ))
}

fn zstd_too_large(window: u64) -> Judged {
    Judged::Unreadable(format!(
        "it needs a {} MiB zstd window, more than the {} MiB a zstd 7z is read with, whatever \
         max_dictionary_mib says; unpack it yourself",
        window.div_ceil(MIB),
        ZSTD_WINDOW_MAX / MIB
    ))
}

/// The dictionary bytes a block may hold at once within `decoding`'s limit.
fn budget(decoding: &Decoding) -> u64 {
    u64::from(decoding.max_dictionary_mib) * MIB
}

/// The largest zstd window decoded within `decoding`'s limit.
fn zstd_limit(decoding: &Decoding) -> u64 {
    budget(decoding).min(ZSTD_WINDOW_MAX)
}

/// Why the zstd frames a [`Guarded`] reader followed stopped it, if they did.
fn stopped<R>(source: &Guarded<R>, decoding: &Decoding) -> Option<Judged> {
    Some(match source.stopped.as_ref()? {
        Stop::Window { window, .. } if *window > ZSTD_WINDOW_MAX => zstd_too_large(*window),
        Stop::Window { window, others } => too_large(window.saturating_add(*others), decoding),
        Stop::Bad(why) => damaged(format!("its zstd stream cannot be read: {why}")),
    })
}

/// A 7z whose header is judged: parsed within its bounds, and declaring no dictionary past the limit.
struct Judgement {
    archive: Archive,
    /// Where each zstd packed stream lies in the file, to follow its frames as it is decoded, and the dictionaries of
    /// its block's other coders, which each frame's window shares the limit with.
    zstd: Vec<Span>,
}

impl Judgement {
    /// Reads `source` from the file, following the frames of every zstd stream in it.
    fn guard<R: Read + Seek>(&self, source: R, decoding: &Decoding) -> io::Result<Guarded<R>> {
        Guarded::new(source, &self.zstd, budget(decoding), ZSTD_WINDOW_MAX)
    }

    /// Where member `i` is decoded: its block, if it has one.
    fn block_of(&self, i: usize) -> Option<usize> {
        self.archive.stream_map.file_block_index[i]
    }
}

/// Reads `file`'s 7z header and judges it before any block is decoded.
///
/// The header is read here rather than by `sevenz-rust2`, in three bounds. Its size is checked before it is read: at
/// most [`HEADER_MAX`], encoded or decoded. An encoded header is decoded here, within the dictionary limit, under the
/// permit its caller already holds. Then the plain header is walked as far as its count of files, and refused if any
/// count in it passes `members`. Only then does the crate parse it, from the plain bytes, never decoding anything
/// itself. So what the header phase holds at once is at most the raw header, the decoded one and the crate's copy of
/// it, three times [`HEADER_MAX`], beside one dictionary within the limit; and the entries the crate parses are at
/// most `members` files, blocks, packed streams and substreams, each block of at most four coders.
fn judge(file: &File, members: usize, decoding: &Decoding) -> Result<Judgement, Judged> {
    let len = file.metadata().map_err(damaged)?.len();
    let mut start = [0; SIGNATURE_HEADER as usize];
    file.read_exact_at(&mut start, 0).map_err(|_| {
        Judged::Unreadable("it is not a readable 7z archive: it is too short".into())
    })?;
    if start[..6] != SIGNATURE || start[6] != 0 {
        return Err(Judged::Unreadable(
            "it is not a readable 7z archive: its signature or version is not read".into(),
        ));
    }
    if crc32fast::hash(&start[12..]) != u32::from_le_bytes(start[8..12].try_into().unwrap()) {
        return Err(damaged("its start header's checksum does not match"));
    }
    let offset = u64::from_le_bytes(start[12..20].try_into().unwrap());
    let size = u64::from_le_bytes(start[20..28].try_into().unwrap());
    let crc = u32::from_le_bytes(start[28..32].try_into().unwrap());
    if size > HEADER_MAX {
        return Err(header_too_large(size));
    }
    let at = SIGNATURE_HEADER
        .checked_add(offset)
        .filter(|at| at.checked_add(size).is_some_and(|end| end <= len))
        .ok_or_else(|| damaged("its header lies past its end"))?;
    let mut raw = vec![0; size as usize];
    file.read_exact_at(&mut raw, at).map_err(damaged)?;
    if crc32fast::hash(&raw) != crc {
        return Err(damaged("its header's checksum does not match"));
    }
    // The raw header goes as soon as it is decoded, before the crate makes its copy of the plain one.
    let plain = if raw.first() == Some(&header::K_ENCODED_HEADER) {
        let plain = decode_header(file, &raw, len, decoding)?;
        drop(raw);
        plain
    } else {
        raw
    };
    let counts = header::counts(&plain, members).map_err(|fault| match fault {
        Fault::TooMany(n) => Judged::Refused(format!(
            "it lists {n} entries, more than the {members} a game's archive is read with"
        )),
        Fault::NameTooLong(n) => Judged::Unreadable(format!(
            "it names a member {n} bytes long, longer than the {} a path can hold",
            header::NAME_MAX
        )),
        Fault::Damaged(what) => damaged(what),
    })?;
    let mut plain = Plain::new(offset, plain);
    let archive = match Archive::read_with_memory_limit(
        &mut plain,
        &Password::empty(),
        decoding.limit_kb(),
    ) {
        Ok(archive) => archive,
        Err(Error::PasswordRequired | Error::MaybeBadPassword(_)) => return Err(encrypted()),
        Err(e) => {
            return Err(Judged::Unreadable(format!(
                "it is not a readable 7z archive: {e}"
            )));
        }
    };
    if archive.files.len() != counts.files || archive.blocks.len() != counts.folders {
        return Err(damaged("its header lists its entries two ways"));
    }

    let mut largest = 0u64;
    // The most a block whose literal tables take it past the limit holds, if any.
    let mut over: Option<Counted> = None;
    let mut window = 0u64;
    let mut zstd = Vec::new();
    for (b, block) in archive.blocks.iter().enumerate() {
        let mut needs = 0u64;
        let mut others = 0u64;
        let mut block_tables = 0u64;
        for coder in &block.coders {
            let id = coder.encoder_method_id();
            let size = dictionary(&archive, file, b, id, coder.properties())?;
            block_tables = block_tables.saturating_add(literal_tables(id, coder.properties()));
            if id == EncoderMethod::ID_ZSTD {
                window = window.max(size);
            } else {
                others = others.saturating_add(size);
            }
            needs = needs.saturating_add(size);
        }
        largest = largest.max(needs);
        let counted = Counted {
            dictionaries: needs,
            extra_tables: block_tables.saturating_sub(LITERAL_TABLES_MAX),
        };
        if counted.total() > budget(decoding) {
            over = over.max(Some(counted));
        }
        // Every later frame of the block's zstd stream shares the limit with the same other dictionaries the first
        // frame was judged beside.
        if let Some((start, end)) = zstd_stream(&archive, b)? {
            zstd.push(Span { start, end, others });
        }
    }
    if largest > u64::from(decoding.max_dictionary_mib) * MIB {
        return Err(too_large(largest, decoding));
    }
    if let Some(counted) = over {
        return Err(tables_too_large(counted, decoding));
    }
    if window > ZSTD_WINDOW_MAX {
        return Err(zstd_too_large(window));
    }
    Ok(Judgement { archive, zstd })
}

/// Where block `b`'s packed stream lies in the file, if the block is zstd. A zstd coder is read only as the one coder
/// reading the block's one packed stream, so that its frames are followed as they are read.
fn zstd_stream(archive: &Archive, b: usize) -> Result<Option<(u64, u64)>, Judged> {
    let block = &archive.blocks[b];
    let is_zstd = |c: &sevenz_rust2::Coder| c.encoder_method_id() == EncoderMethod::ID_ZSTD;
    let zstd = block.coders.iter().filter(|c| is_zstd(c)).count();
    if zstd == 0 {
        return Ok(None);
    }
    let map = &archive.stream_map;
    let first = map.block_first_pack_stream_index()[b];
    let next = map
        .block_first_pack_stream_index()
        .get(b + 1)
        .copied()
        .unwrap_or(archive.pack_sizes().len());
    let reads_packed = block
        .ordered_coder_iter()
        .next()
        .is_some_and(|(_, c)| is_zstd(c));
    if zstd != 1 || next != first + 1 || !reads_packed {
        return Err(Judged::Unreadable(
            "it chains zstd after another coder, which is not read".into(),
        ));
    }
    let start =
        pack_start(archive, first).ok_or_else(|| damaged("its packed streams lie past its end"))?;
    let end = start
        .checked_add(archive.pack_sizes()[first])
        .ok_or_else(|| damaged("its packed streams lie past its end"))?;
    Ok(Some((start, end)))
}

/// Where packed stream `stream` starts in the file.
fn pack_start(archive: &Archive, stream: usize) -> Option<u64> {
    SIGNATURE_HEADER
        .checked_add(archive.pack_pos())?
        .checked_add(*archive.stream_map.pack_stream_offsets().get(stream)?)
}

/// Decodes `raw`, an encoded header of `file`, `len` bytes long: one block of one coder, decoded within the dictionary
/// limit to at most [`HEADER_MAX`] bytes.
fn decode_header(
    file: &File,
    raw: &[u8],
    len: u64,
    decoding: &Decoding,
) -> Result<Vec<u8>, Judged> {
    let mut c = header::Cursor::new(raw);
    c.byte().map_err(|_| damaged("its header ends early"))?;
    let streams = header::streams(&mut c, 1).map_err(|fault| match fault {
        Fault::TooMany(_) => damaged("its encoded header lists more than one stream"),
        Fault::Damaged(what) => damaged(what),
        Fault::NameTooLong(_) => damaged("its encoded header lists names"),
    })?;
    let ([folder], [packed]) = (streams.folders.as_slice(), streams.pack_sizes.as_slice()) else {
        return Err(damaged("its encoded header lists other than one stream"));
    };
    let ([coder], [unpack]) = (folder.coders.as_slice(), folder.unpack.as_slice()) else {
        return Err(Judged::Unreadable(
            "its header is encoded with more than one coder, which is not read".into(),
        ));
    };
    if !coder.simple {
        return Err(unsupported(coder.id));
    }
    let unpack = *unpack;
    if unpack > HEADER_MAX {
        return Err(header_too_large(unpack));
    }
    let start = SIGNATURE_HEADER
        .checked_add(streams.pack_pos)
        .filter(|start| start.checked_add(*packed).is_some_and(|end| end <= len))
        .ok_or_else(|| damaged("its encoded header lies past its end"))?;
    let end = start + packed;
    let dict = match coder.id {
        EncoderMethod::ID_LZMA => lzma_dictionary(coder.props)?,
        EncoderMethod::ID_LZMA2 => lzma2_dictionary(coder.props)?,
        EncoderMethod::ID_COPY | EncoderMethod::ID_ZSTD => 0,
        EncoderMethod::ID_AES256_SHA256 => return Err(encrypted()),
        other => return Err(unsupported(other)),
    };
    if dict > u64::from(decoding.max_dictionary_mib) * MIB {
        return Err(too_large(dict, decoding));
    }

    decoding.gate.headers.fetch_add(1, Ordering::SeqCst);
    let mut reader = BufReader::new(file);
    reader.seek(SeekFrom::Start(start)).map_err(damaged)?;
    let zstd = if coder.id == EncoderMethod::ID_ZSTD {
        vec![Span {
            start,
            end,
            others: 0,
        }]
    } else {
        Vec::new()
    };
    let mut source =
        Guarded::new(reader, &zstd, budget(decoding), ZSTD_WINDOW_MAX).map_err(damaged)?;
    // The decoded header, allocated once at its declared size: a decode running past it is refused at the byte past,
    // never growing it.
    let mut plain = vec![0; unpack as usize];
    let read = {
        let packed = (&mut source).take(*packed);
        let decoder: io::Result<Box<dyn Read + '_>> = match coder.id {
            EncoderMethod::ID_LZMA => {
                LzmaReader::new_with_props(packed, unpack, coder.props[0], dict as u32, None)
                    .map(|r| Box::new(r) as Box<dyn Read>)
            }
            EncoderMethod::ID_LZMA2 => Ok(Box::new(Lzma2Reader::new(packed, dict as u32, None))),
            EncoderMethod::ID_ZSTD => {
                ::zstd::stream::read::Decoder::new(packed).and_then(|mut d| {
                    d.window_log_max(window_log_max(decoding))?;
                    Ok(Box::new(d) as Box<dyn Read>)
                })
            }
            _ => Ok(Box::new(packed)),
        };
        decoder.and_then(|mut d| Ok((fill(&mut d, &mut plain)?, fill(&mut d, &mut [0])?)))
    };
    if let Some(judged) = stopped(&source, decoding) {
        return Err(judged);
    }
    let (got, past) = read.map_err(|e| damaged(format!("its header cannot be decoded: {e}")))?;
    if got != plain.len() || past != 0 {
        return Err(damaged("its header decodes to other than its size"));
    }
    if folder.crc.is_some_and(|crc| crc != crc32fast::hash(&plain)) {
        return Err(damaged("its header's checksum does not match"));
    }
    if plain.first() != Some(&header::K_HEADER) {
        return Err(damaged("its encoded header decodes to no header"));
    }
    Ok(plain)
}

/// Reads from `from` until `into` is full or `from` ends. Returns how many bytes were read.
fn fill(from: &mut dyn Read, into: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < into.len() {
        match from.read(&mut into[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

/// The window log a zstd decoder of a header is held to, as a backstop to following its frames: the least power of
/// two at or past the limit. The frames themselves are held to the limit exactly.
fn window_log_max(decoding: &Decoding) -> u32 {
    let limit = zstd_limit(decoding).max(1 << 10);
    64 - (limit - 1).leading_zeros()
}

/// A 7z with its header replaced by `plain`, decoded, as the crate is given it: a start header pointing to `plain`,
/// zeros where the packed streams are, and `plain`. Nothing but the header is ever read from it.
struct Plain {
    start: [u8; SIGNATURE_HEADER as usize],
    at: u64,
    plain: Vec<u8>,
    pos: u64,
}

impl Plain {
    fn new(offset: u64, plain: Vec<u8>) -> Plain {
        let mut start = [0; SIGNATURE_HEADER as usize];
        start[..6].copy_from_slice(&SIGNATURE);
        start[7] = 4;
        start[12..20].copy_from_slice(&offset.to_le_bytes());
        start[20..28].copy_from_slice(&(plain.len() as u64).to_le_bytes());
        start[28..32].copy_from_slice(&crc32fast::hash(&plain).to_le_bytes());
        let crc = crc32fast::hash(&start[12..]);
        start[8..12].copy_from_slice(&crc.to_le_bytes());
        Plain {
            start,
            at: SIGNATURE_HEADER + offset,
            plain,
            pos: 0,
        }
    }

    fn len(&self) -> u64 {
        self.at + self.plain.len() as u64
    }
}

impl Read for Plain {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let pos = self.pos;
        let n = if pos < SIGNATURE_HEADER {
            let from = &self.start[pos as usize..];
            let n = from.len().min(buf.len());
            buf[..n].copy_from_slice(&from[..n]);
            n
        } else if pos < self.at {
            let n = (self.at - pos).min(buf.len() as u64) as usize;
            buf[..n].fill(0);
            n
        } else if pos < self.len() {
            let from = &self.plain[(pos - self.at) as usize..];
            let n = from.len().min(buf.len());
            buf[..n].copy_from_slice(&from[..n]);
            n
        } else {
            0
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Plain {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(d) => self.len().checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos =
            to.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek out of range"))?;
        Ok(self.pos)
    }
}

fn lzma_dictionary(props: &[u8]) -> Result<u64, Judged> {
    let dict = props
        .get(1..5)
        .ok_or_else(|| damaged("its LZMA properties are too short"))?;
    Ok(u64::from(u32::from_le_bytes(dict.try_into().unwrap())))
}

fn lzma2_dictionary(props: &[u8]) -> Result<u64, Judged> {
    match props.first() {
        Some(40) => Ok(u64::from(u32::MAX)),
        Some(&p) if p < 40 => Ok((2 | u64::from(p & 1)) << (p / 2 + 11)),
        _ => Err(damaged("its LZMA2 dictionary size is not valid")),
    }
}

/// The dictionary, or window, the coder `id` with `props` of block `b` declares; zero for a filter. A zstd coder's is
/// its first frame's window, read from the file; every later frame's is followed as it is decoded.
fn dictionary(
    archive: &Archive,
    file: &File,
    b: usize,
    id: &[u8],
    props: &[u8],
) -> Result<u64, Judged> {
    match id {
        EncoderMethod::ID_LZMA => lzma_dictionary(props),
        EncoderMethod::ID_LZMA2 => lzma2_dictionary(props),
        EncoderMethod::ID_ZSTD => zstd_window(archive, file, b)
            .map_err(|e| damaged(format!("its zstd frame header cannot be read: {e}"))),
        EncoderMethod::ID_COPY
        | EncoderMethod::ID_DELTA
        | EncoderMethod::ID_BCJ_X86
        | EncoderMethod::ID_BCJ_ARM
        | EncoderMethod::ID_BCJ_ARM64
        | EncoderMethod::ID_BCJ_ARM_THUMB
        | EncoderMethod::ID_BCJ_PPC
        | EncoderMethod::ID_BCJ_IA64
        | EncoderMethod::ID_BCJ_SPARC
        | EncoderMethod::ID_BCJ_RISCV => Ok(0),
        EncoderMethod::ID_AES256_SHA256 => Err(encrypted()),
        other => Err(unsupported(other)),
    }
}

/// The window the first zstd frame of block `b`'s packed stream declares, read from its frame header.
fn zstd_window(archive: &Archive, file: &File, b: usize) -> io::Result<u64> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let stream = *archive
        .stream_map
        .block_first_pack_stream_index()
        .get(b)
        .ok_or_else(|| bad("no packed stream"))?;
    let mut at = pack_start(archive, stream).ok_or_else(|| bad("no packed stream"))?;
    // Skippable frames carry no data; a few are passed over to reach the first real frame.
    for _ in 0..16 {
        let mut head = [0; 18];
        file.read_exact_at(&mut head[..8], at)?;
        let magic = u32::from_le_bytes(head[..4].try_into().unwrap());
        if magic & 0xFFFF_FFF0 == 0x184D_2A50 {
            at += 8 + u64::from(u32::from_le_bytes(head[4..8].try_into().unwrap()));
            continue;
        }
        if magic != 0xFD2F_B528 {
            return Err(bad("it is not a zstd frame"));
        }
        let fhd = head[4];
        let single = fhd & 0x20 != 0;
        let dict_id = [0, 1, 2, 4][usize::from(fhd & 3)];
        let fcs = match fhd >> 6 {
            0 => usize::from(single),
            1 => 2,
            2 => 4,
            _ => 8,
        };
        let len = 5 + usize::from(!single) + dict_id + fcs;
        let _ = file.read_at(&mut head[8..len.max(8)], at + 8)?;
        if !single {
            let wd = head[5];
            let base = 1u64 << (10 + u32::from(wd >> 3));
            return Ok(base + base / 8 * u64::from(wd & 7));
        }
        let field = &head[5 + dict_id..len];
        let mut size = [0; 8];
        size[..field.len()].copy_from_slice(field);
        let size = u64::from_le_bytes(size);
        return Ok(if fcs == 2 { size + 256 } else { size });
    }
    Err(bad("too many skippable frames"))
}

/// Why decoding a block failed: its zstd frames, the crate's own dictionary check, or damage.
fn decode_failed<R>(e: Error, source: &Guarded<R>, decoding: &Decoding) -> Judged {
    if let Some(judged) = stopped(source, decoding) {
        return judged;
    }
    match e {
        Error::MaxMemLimited { actaul_kb, .. } => too_large(actaul_kb as u64 * 1024, decoding),
        Error::PasswordRequired | Error::MaybeBadPassword(_) => encrypted(),
        e => damaged(e),
    }
}

/// What a block's members are handed to, each with its index; it returns whether to go on.
type Each<'e> = dyn FnMut(usize, &ArchiveEntry, &mut dyn Read) -> Result<bool, Error> + 'e;

/// Decodes block `b` of `judged` once, from `source`, handing each of its members, by index, to `each`, until `each`
/// returns false.
fn decode_block<R: Read + Seek>(
    judged: &Judgement,
    b: usize,
    source: &mut Guarded<R>,
    decoding: &Decoding,
    each: &mut Each,
) -> Result<(), Judged> {
    decoding.gate.blocks.fetch_add(1, Ordering::SeqCst);
    let mut index = judged.archive.stream_map.block_first_file_index[b];
    let password = Password::empty();
    let decoder = BlockDecoder::new_with_memory_limit(
        1,
        decoding.limit_kb(),
        b,
        &judged.archive,
        &password,
        &mut *source,
    );
    let decoded = decoder.for_each_entries(&mut |entry, member| {
        let i = index;
        index += 1;
        each(i, entry, member)
    });
    decoded
        .map(|_| ())
        .map_err(|e| decode_failed(e, source, decoding))
}

/// Reads `file`, a 7z archive, from its start: judges its header, hashes it whole, then decodes each member within
/// `decoding`'s bounds and hashes it, holding none of it. One permit of the gate is held throughout, from before the
/// header is read; a cancel of its Job while it waits for one fails it with [`Cancelled`]
/// ([`crate::meter::is_cancelled`]), unread. As [`crate::build::probe_within`] does for a ZIP, an archive holding
/// another archive, by name or by its first bytes, or expanding past `limits`, is refused, and so is one whose header
/// lists more than `limits` allow or whose dictionary passes the limit, unread. One that is encrypted, damaged or uses
/// a method that is not read is read with the reason in its error.
pub fn probe(file: &File, limits: &ZipLimits, decoding: &Decoding) -> io::Result<Probed> {
    let _permit = decoding.enter().map_err(io::Error::other)?;
    let _active = at_work(decoding);
    let judged = match judge(file, limits.members, decoding) {
        Err(Judged::TooLarge(why) | Judged::Refused(why)) => return Ok(Probed::Refused(why)),
        judged => judged,
    };
    let mut reader = BufReader::new(Reading::new(file, decoding.read));
    reader.seek(SeekFrom::Start(0))?;
    let whole = hash_all(&mut reader)?;
    // Once for the archive, however many blocks are decoded from it.
    decoding.read.file_read();
    let mut probe = Probe {
        sha256: whole.sha256,
        size: whole.size,
        zip: false,
        torrentzip: false,
        sevenz: true,
        payloads: Vec::new(),
        error: None,
        header_rule: None,
    };
    let mut judged = match judged {
        Ok(judged) => judged,
        Err(judged) => {
            probe.error = Some(judged.why());
            return Ok(Probed::Read(probe));
        }
    };
    let archive = &judged.archive;
    let members: Vec<&ArchiveEntry> = archive.files.iter().filter(|f| !f.is_directory).collect();
    let mut declared = 0u64;
    for member in &members {
        let name = &member.name;
        if let Some((_, ext)) = name.rsplit_once('.')
            && NESTED_ENDINGS.contains(&ext.to_ascii_lowercase().as_str())
        {
            return Ok(Probed::Refused(format!(
                "it holds another archive, {name}; nested archives are not opened"
            )));
        }
        if member.size > limits.member_bytes {
            return Ok(Probed::Refused(format!(
                "{name} expands to {} bytes, more than the {} one member is read to",
                member.size, limits.member_bytes
            )));
        }
        declared = declared.saturating_add(member.size);
    }
    if declared > limits.total_bytes {
        return Ok(Probed::Refused(format!(
            "it expands to {declared} bytes, more than the {} a game's archive is read to",
            limits.total_bytes
        )));
    }

    // Each member's checksums while the blocks decode, named only once they are done, so that no name is held twice
    // beside the dictionary: a header's names may come to 12 MiB.
    let mut read: Vec<Option<Checksums>> = vec![None; archive.files.len()];
    let mut refused = None;
    let mut source = judged.guard(BufReader::new(Reading::new(file, decoding.read)), decoding)?;
    for b in 0..archive.blocks.len() {
        let decoded = decode_block(
            &judged,
            b,
            &mut source,
            decoding,
            &mut |i, entry, member| {
                if entry.is_directory {
                    return Ok(true);
                }
                let mut head = Vec::with_capacity(8);
                member.take(8).read_to_end(&mut head)?;
                if let Some(format) = archive_magic(&head) {
                    refused = Some(format!(
                        "it holds another archive, {}, which reads as {format}; nested archives are not opened",
                        entry.name
                    ));
                    return Ok(false);
                }
                let mut bounded = io::Cursor::new(head)
                    .chain(member)
                    .take(entry.size.saturating_add(1));
                let sums = hash_all(&mut bounded)?;
                if sums.size > entry.size {
                    refused = Some(format!(
                        "{} expands to more than its archive says; it was not read further",
                        entry.name
                    ));
                    return Ok(false);
                }
                read[i] = Some(sums);
                Ok(true)
            },
        );
        if let Some(why) = refused {
            return Ok(Probed::Refused(why));
        }
        match decoded {
            Ok(()) => {}
            Err(Judged::TooLarge(why) | Judged::Refused(why)) => return Ok(Probed::Refused(why)),
            Err(Judged::Unreadable(why)) => {
                probe.error = Some(why);
                return Ok(Probed::Read(probe));
            }
        }
    }
    for (i, sums) in read.into_iter().enumerate() {
        if judged.archive.files[i].is_directory {
            continue;
        }
        let sums = match sums {
            Some(sums) => sums,
            None if judged.block_of(i).is_none() => hash_all(&mut io::empty())?,
            None => {
                let name = &judged.archive.files[i].name;
                probe.error = Some(format!("it is damaged: {name} was not decoded"));
                return Ok(Probed::Read(probe));
            }
        };
        let name = std::mem::take(&mut judged.archive.files[i].name);
        probe.payloads.push(Payload::new(Some(name), sums));
    }
    Ok(Probed::Read(probe))
}

/// The payload reader and hash worker a 7z is read by, at work for its Job until dropped: one thread does both.
fn at_work<'a>(
    decoding: &Decoding<'a>,
) -> Option<(crate::meter::Active<'a>, crate::meter::Active<'a>)> {
    let job = decoding.read.job()?;
    Some((job.reading(), job.hashing()))
}

/// The source a 7z is written from: read through a hasher that counts each byte read and, once finished, the archive
/// as a file read; its zstd frames followed.
type Source<'a> = Guarded<BufReader<Hashing<'a>>>;

/// Judges `source`'s header and opens it to write from, under the permit its caller holds.
fn open<'a>(source: &'a File, decoding: &Decoding<'a>) -> Result<(Judgement, Source<'a>), String> {
    let judged = judge(source, ZipLimits::default().members, decoding).map_err(Judged::why)?;
    let mut hashing = Hashing::new(source, decoding.read).map_err(|e| e.to_string())?;
    // The decoder starts past the signature header, so it is read here first: the hash then follows the blocks as they
    // are read, and the archive is read about once rather than again to hash it.
    let mut signature = [0; SIGNATURE_HEADER as usize];
    hashing
        .read_exact(&mut signature)
        .map_err(|e| e.to_string())?;
    let source = judged
        .guard(BufReader::new(hashing), decoding)
        .map_err(|e| e.to_string())?;
    Ok((judged, source))
}

/// Hashes the rest of `source`, as it was not read, and returns its SHA-256 and size.
fn finish(source: Source) -> Result<(String, u64), String> {
    source
        .into_inner()
        .into_inner()
        .finish()
        .map_err(|e| e.to_string())
}

/// The index of member `name` of `archive`: its first entry in archive order, whatever its size. [`unpack`] keeps to
/// the same rule, so that a member is the same entry whichever writes it.
fn member_index(archive: &Archive, name: &str) -> Result<usize, String> {
    archive
        .files
        .iter()
        .position(|f| f.name == name && !f.is_directory)
        .ok_or_else(|| format!("{name}: it is not in the archive"))
}

/// Writes `roms` to `dest`, a new, empty file the caller created, as a TorrentZip, each ROM read from the named
/// member of `source`, a 7z archive, within `decoding`'s bounds. Returns the SHA-256 and size of `source`, hashed as
/// it was read. Checksums are checked by [`crate::build::verify`] afterwards.
///
/// One permit of the gate is held throughout, from before the header is read; a cancel of its Job while it waits for
/// one fails it, unread and with nothing written. Each block holding a requested member
/// is decoded once, in the archive's order, while TorrentZip writes members in its own: a member decoded before its
/// turn, or requested more than once, waits in `scratch`, an empty directory the caller made and removes, read no
/// further than its declared size, and is removed once written.
pub fn repack(
    dest: &File,
    roms: &[(&ExpectedRom, &str)],
    source: &File,
    decoding: &Decoding,
    scratch: &Path,
    to: &Tally,
) -> Result<(String, u64), String> {
    let _permit = decoding.enter().map_err(|e| e.to_string())?;
    let _active = at_work(decoding);
    let (judged, mut source) = open(source, decoding)?;
    let mut order: Vec<_> = roms.iter().collect();
    order.sort_by(|a, b| compare_names(&a.0.name, &b.0.name));
    let wanted = order
        .iter()
        .map(|(_, member)| member_index(&judged.archive, member))
        .collect::<Result<Vec<_>, _>>()?;
    let mut writer =
        Writer::new(BufWriter::new(Metered::new(dest, to))).map_err(|e| e.to_string())?;
    let mut turns = Turns {
        order: &order,
        wanted: &wanted,
        next: 0,
        staged: HashMap::new(),
        scratch,
        spill: spill_tally(decoding),
    };
    turns.drain(&judged, &mut writer)?;
    let blocks: BTreeSet<usize> = wanted.iter().filter_map(|&i| judged.block_of(i)).collect();
    for b in blocks {
        let last = wanted
            .iter()
            .copied()
            .filter(|&i| judged.block_of(i) == Some(b))
            .max()
            .unwrap_or(0);
        let mut failed = None;
        decode_block(
            &judged,
            b,
            &mut source,
            decoding,
            &mut |i, entry, member| {
                if wanted.contains(&i)
                    && let Err(why) = turns.take(i, entry, member, &judged, &mut writer)
                {
                    failed = Some(why);
                    return Ok(false);
                }
                Ok(i < last)
            },
        )
        .map_err(Judged::why)?;
        if let Some(why) = failed {
            return Err(stopped(&source, decoding).map_or(why, Judged::why));
        }
    }
    if let Some(&(rom, member)) = order.get(turns.next) {
        return Err(format!("{}: {member} was not decoded", rom.name));
    }
    let out = writer.finish().map_err(|e| e.to_string())?;
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();
    finish(source)
}

type ZipOut<'a> = Writer<BufWriter<Metered<'a, &'a File>>>;

/// The tally a 7z's members in scratch are counted to, as they are written there and read back: their Job's alone, in
/// no Root.
fn spill_tally(decoding: &Decoding) -> Tally {
    decoding
        .read
        .job()
        .map(|job| job.tally(None))
        .unwrap_or_default()
}

/// The path in `scratch` that member `i` is staged at, named for its index. Built when it is used, so that what a read
/// holds for its staged members doesn't grow with the length of the scratch directory's path.
fn staged(scratch: &Path, i: usize) -> PathBuf {
    scratch.join(i.to_string())
}

/// Writes member `i`, `entry`, decoded now from `member`, into a new file at its [`staged`] path in `scratch`, read no
/// further than its declared size, its bytes counted to `tally`.
fn spill(
    scratch: &Path,
    i: usize,
    entry: &ArchiveEntry,
    member: &mut dyn Read,
    tally: &Tally,
) -> Result<(), String> {
    let path = staged(scratch, i);
    let mut file = File::create_new(&path).map_err(|e| format!("{}: {e}", entry.name))?;
    let copied = io::copy(
        &mut member.take(entry.size.saturating_add(1)),
        &mut Metered::new(&mut file, tally),
    )
    .map_err(|e| format!("{}: {e}", entry.name))?;
    tally.file_written();
    if copied != entry.size {
        return Err(format!(
            "{}: it expands to other than its archive says; it was not read further",
            entry.name
        ));
    }
    Ok(())
}

/// Which of a repack's ROMs is written next, in TorrentZip's order, and the members waiting in scratch for theirs.
struct Turns<'r> {
    order: &'r [&'r (&'r ExpectedRom, &'r str)],
    /// The member index each ROM of `order` is read from.
    wanted: &'r [usize],
    next: usize,
    /// Members decoded before their turn, each in its file of `scratch`: how many ROMs are still to be read from each.
    staged: HashMap<usize, usize>,
    scratch: &'r Path,
    /// Where the bytes staged in `scratch`, and read back from it, are counted: for the Job alone, in no Root.
    spill: Tally,
}

impl Turns<'_> {
    /// Takes member `i`, decoded now: writes it if it is next and read once, else stages it.
    fn take(
        &mut self,
        i: usize,
        entry: &ArchiveEntry,
        member: &mut dyn Read,
        judged: &Judgement,
        writer: &mut ZipOut,
    ) -> Result<(), String> {
        let uses = self.wanted.iter().filter(|&&w| w == i).count();
        if uses == 1 && self.wanted.get(self.next) == Some(&i) {
            self.write(entry.size, member, writer)?;
        } else {
            spill(self.scratch, i, entry, member, &self.spill)?;
            self.staged.insert(i, uses);
        }
        self.drain(judged, writer)
    }

    /// Writes the next ROM from `payload`, `len` bytes long.
    fn write(
        &mut self,
        len: u64,
        payload: &mut dyn Read,
        writer: &mut ZipOut,
    ) -> Result<(), String> {
        let rom = self.order[self.next].0;
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", rom.name);
        let (size, mut payload) = sized(rom, len, payload).map_err(|e| failed(&e))?;
        writer
            .add(&rom.name, size, &mut payload)
            .map_err(|e| failed(&e))?;
        self.next += 1;
        Ok(())
    }

    /// Writes every ROM whose turn has come and whose member is staged or empty, without a block.
    fn drain(&mut self, judged: &Judgement, writer: &mut ZipOut) -> Result<(), String> {
        while let Some(&i) = self.wanted.get(self.next) {
            if judged.block_of(i).is_none() {
                self.write(0, &mut io::empty(), writer)?;
                continue;
            }
            let Some(uses) = self.staged.get_mut(&i) else {
                return Ok(());
            };
            let name = &self.order[self.next].0.name;
            let path = staged(self.scratch, i);
            let file = File::open(&path).map_err(|e| format!("{name}: {e}"))?;
            let len = file.metadata().map_err(|e| format!("{name}: {e}"))?.len();
            let spill = self.spill.clone();
            let mut file = Reading::new(file, &spill);
            *uses -= 1;
            if *uses == 0 {
                self.staged.remove(&i);
                std::fs::remove_file(&path).map_err(|e| format!("{name}: {e}"))?;
            }
            self.write(len, &mut file, writer)?;
            spill.file_read();
        }
        Ok(())
    }
}

/// Writes `rom` into `dest`, a new, empty file the caller created, as a loose file: its payload, read from member
/// `member` of `source`, a 7z archive, within `decoding`'s bounds. Returns the SHA-256 and size of `source`, hashed
/// as it was read. One permit of the gate is held throughout, from before the header is read, and the member's block
/// is decoded once; a cancel of its Job while it waits for the permit fails it, unread and with nothing written. A
/// payload of the wrong size is refused; checksums are checked by
/// [`crate::build::verify_loose`] afterwards.
pub fn write_loose(
    dest: &File,
    rom: &ExpectedRom,
    member: &str,
    source: &File,
    decoding: &Decoding,
    to: &Tally,
) -> Result<(String, u64), String> {
    let _permit = decoding.enter().map_err(|e| e.to_string())?;
    let _active = at_work(decoding);
    let (judged, mut source) = open(source, decoding)?;
    let wanted = member_index(&judged.archive, member)?;
    let mut out = BufWriter::new(Metered::new(dest, to));
    let mut copied = None;
    match judged.block_of(wanted) {
        None => copied = Some(copy_sized(rom, 0, io::empty(), &mut out)),
        Some(b) => decode_block(
            &judged,
            b,
            &mut source,
            decoding,
            &mut |i, entry, payload| {
                if i != wanted {
                    return Ok(true);
                }
                copied = Some(copy_sized(rom, entry.size, payload, &mut out));
                Ok(false)
            },
        )
        .map_err(Judged::why)?,
    }
    let copied = copied.ok_or_else(|| format!("{member}: it was not decoded"))?;
    let (copied, size) =
        copied.map_err(|why| stopped(&source, decoding).map_or(why, Judged::why))?;
    finish_loose(rom, (copied, size), out, to)?;
    finish(source)
}

/// Ends a loose file written through `out`: refused unless the `copied` bytes are its ROM's `size`, else flushed,
/// synced and counted to `to` as one file written.
fn finish_loose(
    rom: &ExpectedRom,
    (copied, size): (u64, u64),
    out: BufWriter<Metered<&File>>,
    to: &Tally,
) -> Result<(), String> {
    if copied != size {
        return Err(wrong_size(rom, copied, size));
    }
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();
    Ok(())
}

/// A 7z decoded whole, once: its members waiting in scratch to be written loose, one ROM each, and the archive's
/// SHA-256 and size, hashed in the same read that decoded them.
#[derive(Debug)]
pub struct Unpacked {
    sha256: String,
    size: u64,
    /// The directory the members wait in, each in its file [`staged`].
    scratch: PathBuf,
    /// Each member's index, by name: the first entry of the name in archive order, as [`member_index`] finds it,
    /// whatever its size.
    members: HashMap<String, usize>,
    /// Where the members' bytes are counted, written and read back: for the Job alone, in no Root.
    spill: Tally,
}

/// Decodes every block of `source`, a 7z archive, once within `decoding`'s bounds, in the same read that hashes it
/// whole, writing each member into `scratch`, an empty directory the caller made and removes, read no further than its
/// declared size: of a name held more than once, only the entry [`member_index`] finds. One permit of the gate is held
/// throughout, from before the header is read; a cancel of its Job while it waits for one fails it, unread and with
/// nothing written. Each member is then written loose by [`Unpacked::write_loose`] without reading the archive again.
pub fn unpack(source: &File, decoding: &Decoding, scratch: &Path) -> Result<Unpacked, String> {
    let _permit = decoding.enter().map_err(|e| e.to_string())?;
    let _active = at_work(decoding);
    let (mut judged, mut source) = open(source, decoding)?;
    let spill_to = spill_tally(decoding);
    let mut first: HashMap<&str, usize> = HashMap::new();
    for (i, entry) in judged.archive.files.iter().enumerate() {
        if !entry.is_directory {
            first.entry(entry.name.as_str()).or_insert(i);
        }
    }
    let taken = |i: usize, entry: &ArchiveEntry| first.get(entry.name.as_str()) == Some(&i);
    // Each member's index while the blocks decode, so that no name is held twice beside the dictionary, a header's
    // names may come to 12 MiB, and no path is held for each.
    let mut spilled = Vec::new();
    for (i, entry) in judged.archive.files.iter().enumerate() {
        if !entry.is_directory && taken(i, entry) && judged.block_of(i).is_none() {
            spill(scratch, i, entry, &mut io::empty(), &spill_to)?;
            spilled.push(i);
        }
    }
    for b in 0..judged.archive.blocks.len() {
        let mut failed = None;
        decode_block(
            &judged,
            b,
            &mut source,
            decoding,
            &mut |i, entry, member| {
                if entry.is_directory || !taken(i, entry) {
                    return Ok(true);
                }
                match spill(scratch, i, entry, member, &spill_to) {
                    Ok(()) => {
                        spilled.push(i);
                        Ok(true)
                    }
                    Err(why) => {
                        failed = Some(why);
                        Ok(false)
                    }
                }
            },
        )
        .map_err(Judged::why)?;
        if let Some(why) = failed {
            return Err(stopped(&source, decoding).map_or(why, Judged::why));
        }
    }
    let (sha256, size) = finish(source)?;
    drop(first);
    let files = &mut judged.archive.files;
    let members = spilled
        .into_iter()
        .map(|i| (std::mem::take(&mut files[i].name), i))
        .collect();
    Ok(Unpacked {
        sha256,
        size,
        scratch: scratch.to_path_buf(),
        members,
        spill: spill_to,
    })
}

impl Unpacked {
    /// Writes `rom` into `dest`, a new, empty file the caller created, as a loose file: its payload, member `member` of
    /// the archive as it was unpacked. Returns the SHA-256 and size of the archive, hashed as it was unpacked. A
    /// payload of the wrong size is refused; checksums are checked by [`crate::build::verify_loose`] afterwards.
    pub fn write_loose(
        &self,
        dest: &File,
        rom: &ExpectedRom,
        member: &str,
        to: &Tally,
    ) -> Result<(String, u64), String> {
        let &i = self
            .members
            .get(member)
            .ok_or_else(|| format!("{member}: it is not in the archive"))?;
        let failed = |e: io::Error| format!("{}: {e}", rom.name);
        let file = File::open(staged(&self.scratch, i)).map_err(failed)?;
        let len = file.metadata().map_err(failed)?.len();
        let mut out = BufWriter::new(Metered::new(dest, to));
        let (copied, size) = copy_sized(rom, len, Reading::new(file, &self.spill), &mut out)?;
        self.spill.file_read();
        finish_loose(rom, (copied, size), out, to)?;
        Ok((self.sha256.clone(), self.size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_7z_at_work_counts_one_reader_and_one_hasher_for_its_job() {
        let meter = crate::meter::Meter::default();
        let job = meter.start(1, crate::ONE_WORKER_EACH);
        let gate = Gate::new(1);
        let read = job.tally(Some("sets"));
        let decoding = Decoding {
            gate: &gate,
            max_dictionary_mib: 128,
            read: &read,
        };
        let at = |meter: &crate::meter::Meter| {
            let job = &meter.sample().jobs[0];
            (job.readers, job.hashers)
        };

        let active = at_work(&decoding);
        assert_eq!(at(&meter), (1, 1));
        drop(active);
        assert_eq!(at(&meter), (0, 0));
        let detached = Tally::default();
        let unmetered = Decoding {
            read: &detached,
            ..decoding
        };
        assert!(at_work(&unmetered).is_none());
    }
}
