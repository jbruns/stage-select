//! A CHD's read in two halves: the [`Walker`] reads the map and each hunk's stored bytes, and the [`Digester`] expands
//! and hashes each hunk. A hunk that refers to an earlier one is hashed from a few expanded hunks the digester keeps;
//! the walker decides which, so that the two need not talk but through the [`Work`] it hands over, in order.
//!
//! An [`Expander`] may expand a hunk's work first, on another thread, so that its digester only hashes it: one CHD's
//! hunks are then expanded on several threads at once and hashed in order by one (#517).

use sha1::{Digest, Sha1};

use crate::codecs::{self, Codec};
use crate::header::Header;
use crate::map::{Entry, FixedMap, Kind, State, V5Map, V5Params};
use crate::{CHECKPOINT_EVERY, Failure, MAX_HUNK_BYTES, Source, damaged, read_exact};

/// The most bytes of expanded hunks kept for the hunks that refer back to them: one hunk of [`MAX_HUNK_BYTES`], the
/// one being expanded, for a Disk of the largest hunks (#524).
const CACHE_BYTES: usize = 1 << 20;
/// The most expanded hunks kept.
const CACHE_MOST: usize = 16;
/// The longest chain of hunks, each referring to the next, followed to one that holds data.
const CHAIN_MOST: usize = 16;
/// The most metadata entries read: a CD has one a track, at most 99.
const METADATA_MOST: usize = 65_536;
/// The flag of a metadata entry the overall SHA-1 covers.
const METADATA_CHECKSUMMED: u8 = 1;

/// Both of a CHD's SHA-1s, proven: every hunk read and checked, and each SHA-1 its header's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verified {
    pub raw_sha1: [u8; 20],
    pub sha1: [u8; 20],
}

/// One hunk's work for the [`Digester`], in the order the hunks are hashed.
#[derive(Debug)]
pub struct Work(Step);

#[derive(Debug)]
enum Step {
    /// Expand hunk `hunk`'s data into the kept hunk `slot`, check its CRC, and hash it.
    Load {
        hunk: u64,
        data: Data,
        crc: Option<u32>,
        slot: usize,
    },
    /// Hash the kept hunk `slot` again.
    Again { slot: usize },
}

#[derive(Debug)]
enum Data {
    /// Compressed with the codec at this index: its stored bytes.
    Codec(u8, Vec<u8>),
    /// Its bytes as they are.
    Raw(Vec<u8>),
    Zero,
    /// An 8-byte pattern, repeated.
    Mini(u64),
    /// Expanded ahead by an [`Expander`], its CRC checked: a hunk's bytes.
    Expanded(Vec<u8>),
    /// Why an [`Expander`] couldn't expand it, for its digester to say when it reaches it.
    Failed(Failure),
}

impl Work {
    /// The bytes of the file this work holds: a hunk's stored bytes.
    pub fn stored_bytes(&self) -> usize {
        match &self.0 {
            Step::Load {
                data: Data::Codec(_, b) | Data::Raw(b),
                ..
            } => b.len(),
            _ => 0,
        }
    }

    /// Whether this work expands a hunk with a codec: the work worth giving an [`Expander`].
    pub fn is_compressed(&self) -> bool {
        matches!(
            self.0,
            Step::Load {
                data: Data::Codec(..),
                ..
            }
        )
    }
}

/// Which hunk each kept slot holds, least recently used first to go.
struct Kept {
    hunks: Vec<(u64, u64)>,
    clock: u64,
}

impl Kept {
    fn new(slots: usize) -> Kept {
        Kept {
            hunks: vec![(u64::MAX, 0); slots],
            clock: 0,
        }
    }

    /// The slot that holds `hunk`, if one does.
    fn get(&mut self, hunk: u64) -> Option<usize> {
        self.clock += 1;
        let slot = self.hunks.iter().position(|k| k.0 == hunk)?;
        self.hunks[slot].1 = self.clock;
        Some(slot)
    }

    /// A slot for `hunk`: the one that holds it, else the least recently used.
    fn put(&mut self, hunk: u64) -> usize {
        self.clock += 1;
        let slot = match self.hunks.iter().position(|k| k.0 == hunk) {
            Some(slot) => slot,
            None => (0..self.hunks.len())
                .min_by_key(|&i| self.hunks[i].1)
                .expect("at least one slot"),
        };
        self.hunks[slot] = (hunk, self.clock);
        slot
    }
}

enum Map<'s, S> {
    /// Each cursor holds its window of the map, and its parameters their decoding tables, so they are boxed.
    Compressed {
        pass: Box<V5Map<'s, S>>,
        /// A second cursor, to find an earlier hunk's entry from the checkpoint before it.
        aside: Box<V5Map<'s, S>>,
        checkpoints: Vec<State>,
        params: Box<V5Params>,
    },
    Fixed(FixedMap<'s, S>),
}

/// Reads a CHD's map and each hunk's stored bytes, in hunk order, as [`Work`] for a [`Digester`].
pub struct Walker<'s, S> {
    src: &'s S,
    header: Header,
    map: Map<'s, S>,
    kept: Kept,
    hunk: u64,
}

impl<'s, S: Source> Walker<'s, S> {
    /// Ready to read the CHD `src`, whose header is `header`, from its first hunk. Refuses one that needs a parent,
    /// records no SHA-1, or whose header doesn't hold together.
    pub fn new(src: &'s S, header: &Header) -> Result<Walker<'s, S>, Failure> {
        if header.parent_sha1.is_some() {
            return Err(Failure::Unsupported(
                "it is a delta CHD, which can be read only with its parent CHD".into(),
            ));
        }
        if !matches!(header.version, 4 | 5) {
            return Err(Failure::Unsupported(format!(
                "it is a version {} CHD, and only versions 4 and 5 are read",
                header.version
            )));
        }
        if header.sha1 == [0; 20] && header.raw_sha1 == [0; 20] {
            return Err(Failure::NoSha1);
        }
        let hunk_bytes = header.hunk_bytes;
        if hunk_bytes == 0 {
            return damaged("its header gives its hunks no size");
        }
        if hunk_bytes > MAX_HUNK_BYTES {
            return Err(Failure::Unsupported(format!(
                "its hunks of {hunk_bytes} bytes are larger than chdman makes, at most {MAX_HUNK_BYTES} bytes"
            )));
        }
        let hunks = header.hunk_count;
        if hunks > u64::from(u32::MAX)
            || hunks.saturating_mul(u64::from(hunk_bytes)) < header.logical_bytes
        {
            return damaged(format!(
                "its header's {hunks} hunks of {hunk_bytes} bytes don't hold its {} bytes",
                header.logical_bytes
            ));
        }
        let map = match (header.version, header.compressed()) {
            (5, true) => {
                let params =
                    V5Params::read(src, header.map_offset, hunks, hunk_bytes, header.unit_bytes)?;
                Map::Compressed {
                    pass: Box::new(V5Map::new(src, &params, true)),
                    aside: Box::new(V5Map::new(src, &params, false)),
                    checkpoints: Vec::new(),
                    params: Box::new(params),
                }
            }
            (5, false) => Map::Fixed(FixedMap::v5(src, header.map_offset, hunks, hunk_bytes)),
            _ => Map::Fixed(FixedMap::v4(src, header.map_offset, hunks, hunk_bytes)),
        };
        Ok(Walker {
            src,
            header: header.clone(),
            map,
            kept: Kept::new(slots(hunk_bytes as usize)),
            hunk: 0,
        })
    }

    /// The next hunk's work, its stored bytes read; none once every hunk's is given.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Work>, Failure> {
        if self.hunk >= self.header.hunk_count {
            return Ok(None);
        }
        let hunk = self.hunk;
        self.hunk += 1;
        let entry = match &mut self.map {
            Map::Compressed {
                pass, checkpoints, ..
            } => {
                if hunk.is_multiple_of(CHECKPOINT_EVERY) {
                    checkpoints.push(pass.checkpoint());
                }
                pass.next()?
            }
            Map::Fixed(map) => map.entry(hunk)?,
        };
        let target = match entry.kind {
            Kind::SelfRef(target) => target,
            Kind::Parent => return Err(parent(hunk)),
            _ => {
                let slot = self.kept.put(hunk);
                return self.load(hunk, entry, slot).map(Some);
            }
        };
        if let Some(slot) = self.kept.get(target) {
            return Ok(Some(Work(Step::Again { slot })));
        }
        // Not kept: its entry, and any it refers to in turn, is found again, and its data read.
        let mut at = target;
        for _ in 0..CHAIN_MOST {
            if at >= hunk {
                return damaged(format!(
                    "hunk {hunk} refers to hunk {at}, which isn't before it"
                ));
            }
            let found = self.entry_of(at)?;
            match found.kind {
                Kind::SelfRef(next) => at = next,
                Kind::Parent => return Err(parent(at)),
                _ => {
                    let slot = self.kept.put(target);
                    return self.load(at, found, slot).map(Some);
                }
            }
        }
        damaged(format!(
            "hunk {hunk} refers to a chain of more than {CHAIN_MOST} hunks"
        ))
    }

    /// Hunk `hunk`'s entry, read again: from the checkpoint before it, for a compressed map.
    fn entry_of(&mut self, hunk: u64) -> Result<Entry, Failure> {
        match &mut self.map {
            Map::Compressed {
                aside, checkpoints, ..
            } => {
                let from = aside.hunk();
                if !(from <= hunk && hunk - from < CHECKPOINT_EVERY) {
                    let checkpoint = checkpoints[(hunk / CHECKPOINT_EVERY) as usize];
                    aside.restore(checkpoint);
                }
                while aside.hunk() < hunk {
                    aside.next()?;
                }
                aside.next()
            }
            Map::Fixed(map) => map.entry_aside(hunk),
        }
    }

    /// The work of loading `entry`, hunk `hunk`'s, into slot `slot`: its stored bytes read.
    fn load(&mut self, hunk: u64, entry: Entry, slot: usize) -> Result<Work, Failure> {
        let hunk_bytes = self.header.hunk_bytes;
        let read = |length: u32| -> Result<Vec<u8>, Failure> {
            if length > hunk_bytes {
                return damaged(format!(
                    "hunk {hunk} records {length} stored bytes, more than a hunk's {hunk_bytes}"
                ));
            }
            let mut bytes = vec![0; length as usize];
            read_exact(self.src, &mut bytes, entry.offset, true)?;
            Ok(bytes)
        };
        let data = match entry.kind {
            Kind::Codec(i) => Data::Codec(i, read(entry.length)?),
            Kind::Raw => Data::Raw(read(hunk_bytes)?),
            Kind::Zero => Data::Zero,
            Kind::Mini => Data::Mini(entry.offset),
            Kind::SelfRef(_) | Kind::Parent => unreachable!("a reference is followed first"),
        };
        Ok(Work(Step::Load {
            hunk,
            data,
            crc: entry.crc,
            slot,
        }))
    }

    /// Once every hunk's work is given and its digester returned `raw_sha1`: checks the map's CRC, reads the
    /// checksummed metadata, and proves both SHA-1s are the header's.
    pub fn finish(self, raw_sha1: [u8; 20]) -> Result<Verified, Failure> {
        debug_assert_eq!(self.hunk, self.header.hunk_count, "every hunk is walked");
        if let Map::Compressed { pass, params, .. } = &self.map
            && pass.crc() != Some(params.crc())
        {
            return damaged("its hunk map doesn't match the CRC it records");
        }
        let h = &self.header;
        if raw_sha1 != h.raw_sha1 {
            return Err(Failure::Mismatch(format!(
                "its data hashes to SHA-1 {}, not the {} its CHD header records",
                hex(&raw_sha1),
                hex(&h.raw_sha1)
            )));
        }
        let sha1 = self.overall(raw_sha1)?;
        if sha1 != h.sha1 {
            return Err(Failure::Mismatch(format!(
                "its data and metadata hash to SHA-1 {}, not the {} its CHD header records",
                hex(&sha1),
                hex(&h.sha1)
            )));
        }
        Ok(Verified { raw_sha1, sha1 })
    }

    /// The overall SHA-1: of the raw SHA-1, then each checksummed metadata entry's tag and SHA-1, in order of the two,
    /// as MAME's `compute_overall_sha1` makes it.
    fn overall(&self, raw_sha1: [u8; 20]) -> Result<[u8; 20], Failure> {
        let mut entries: Vec<[u8; 24]> = Vec::new();
        let mut at = self.header.meta_offset;
        let mut read = 0;
        while at != 0 {
            read += 1;
            if read > METADATA_MOST {
                return damaged(format!(
                    "its metadata list runs past {METADATA_MOST} entries"
                ));
            }
            let mut head = [0u8; 16];
            read_exact(self.src, &mut head, at, false)?;
            let flags = head[4];
            let length = u32::from_be_bytes([0, head[5], head[6], head[7]]);
            let next = u64::from_be_bytes(head[8..16].try_into().expect("8 bytes"));
            if flags & METADATA_CHECKSUMMED != 0 {
                let mut sha = Sha1::new();
                let mut buf = vec![0u8; (length as usize).min(64 * 1024)];
                let mut done = 0u64;
                while done < u64::from(length) {
                    let n = (u64::from(length) - done).min(buf.len() as u64) as usize;
                    read_exact(self.src, &mut buf[..n], at.saturating_add(16 + done), false)?;
                    sha.update(&buf[..n]);
                    done += n as u64;
                }
                let mut entry = [0u8; 24];
                entry[..4].copy_from_slice(&head[..4]);
                entry[4..].copy_from_slice(&sha.finalize());
                entries.push(entry);
            }
            at = next;
        }
        entries.sort_unstable();
        let mut sha = Sha1::new();
        sha.update(raw_sha1);
        for entry in &entries {
            sha.update(entry);
        }
        Ok(sha.finalize().into())
    }
}

/// Why hunk `hunk`, which refers to a parent CHD, can't be read: the walker refuses a CHD with a parent before it reads
/// a hunk, so one that refers to a parent all the same is damaged.
fn parent(hunk: u64) -> Failure {
    Failure::Damaged(format!(
        "hunk {hunk} refers to a parent CHD its header doesn't name"
    ))
}

/// `bytes` as lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The expanded hunks kept for hunks of `hunk_bytes`, the one being expanded among them: as many as [`CACHE_BYTES`]
/// holds, at least one and at most [`CACHE_MOST`].
fn slots(hunk_bytes: usize) -> usize {
    (CACHE_BYTES / hunk_bytes).clamp(1, CACHE_MOST)
}

/// The codecs a CHD's header names, each made when it first expands a hunk, and what expands a hunk with them.
struct Codecs {
    version: u32,
    hunk_bytes: usize,
    tags: [u32; 4],
    /// None until the first hunk.
    made: Option<Vec<Option<Codec>>>,
}

impl Codecs {
    fn new(header: &Header) -> Result<Codecs, Failure> {
        for &tag in &header.codecs {
            codecs::refuse_unknown(tag, header.version)?;
        }
        Ok(Codecs {
            version: header.version,
            hunk_bytes: header.hunk_bytes as usize,
            tags: header.codecs,
            made: None,
        })
    }

    /// The same codecs, none made yet.
    fn unmade(&self) -> Codecs {
        Codecs {
            made: None,
            ..*self
        }
    }

    /// Makes each codec, unless they are made: a codec that can't take the CHD's hunks fails its first hunk.
    fn make(&mut self) -> Result<(), Failure> {
        if self.made.is_none() {
            let made = (self.tags.iter())
                .map(|&tag| Codec::new(tag, self.version, self.hunk_bytes as u32))
                .collect::<Result<_, _>>()?;
            self.made = Some(made);
        }
        Ok(())
    }

    /// Expands hunk `hunk`'s `data` into `out`, a hunk's bytes, and checks it against `crc`.
    fn load(
        &mut self,
        hunk: u64,
        data: Data,
        crc: Option<u32>,
        out: &mut [u8],
    ) -> Result<(), Failure> {
        match data {
            Data::Codec(i, stored) => {
                self.make()?;
                let codecs = self.made.as_mut().expect("made above");
                let Some(Some(codec)) = codecs.get_mut(usize::from(i)) else {
                    return damaged(format!(
                        "hunk {hunk} is compressed with a codec its header doesn't name"
                    ));
                };
                codec.expand(hunk, &stored, out)?;
            }
            Data::Raw(bytes) => out.copy_from_slice(&bytes),
            Data::Zero => out.fill(0),
            Data::Mini(pattern) => {
                let pattern = pattern.to_be_bytes();
                for (i, b) in out.iter_mut().enumerate() {
                    *b = pattern[i % 8];
                }
            }
            // Its CRC was checked as it was expanded.
            Data::Expanded(bytes) => {
                out.copy_from_slice(&bytes);
                return Ok(());
            }
            Data::Failed(failure) => return Err(failure),
        }
        if let Some(crc) = crc {
            let ok = match self.version {
                5 => u32::from(crate::crc16::checksum(out)) == crc,
                _ => crc32fast::hash(out) == crc,
            };
            if !ok {
                return damaged(format!("hunk {hunk} doesn't match the CRC its map records"));
            }
        }
        Ok(())
    }

    /// Expands `work` ahead, if it is compressed, as [`Expander::expand`] says.
    fn ahead(&mut self, work: &mut Work) {
        let Step::Load {
            hunk,
            data: data @ Data::Codec(..),
            crc,
            ..
        } = &mut work.0
        else {
            return;
        };
        let stored = std::mem::replace(data, Data::Zero);
        let mut out = vec![0; self.hunk_bytes];
        *data = match self.load(*hunk, stored, *crc, &mut out) {
            Ok(()) => Data::Expanded(out),
            Err(failure) => Data::Failed(failure),
        };
    }
}

/// Expands a CHD's compressed hunks, and checks their CRCs, ahead of its [`Digester`] and on a thread of its own, so
/// that the digester only hashes them: made by [`Digester::expander`], with codecs of its own.
pub struct Expander(Codecs);

impl Expander {
    /// Expands `work` if it is compressed ([`Work::is_compressed`]), and checks its CRC, leaving any other work as it
    /// is. A hunk it can't expand, or that fails its CRC, is left for the digester to fail as it reaches it, in turn,
    /// as it would have failed expanding the hunk itself. Holds nothing for the CHD until it expands a hunk.
    pub fn expand(&mut self, work: &mut Work) {
        self.0.ahead(work);
    }
}

/// Expands each hunk a [`Walker`] reads, checks its CRC, and hashes it into the raw SHA-1.
pub struct Digester {
    codecs: Codecs,
    /// The hunks kept, a hunk's bytes each: none until the first hunk is digested.
    kept: Vec<u8>,
    sha: Sha1,
    /// The logical bytes not yet hashed: the last hunk may hold fewer than a hunk's bytes of them.
    remaining: u64,
}

impl Digester {
    /// The digester for the work of the CHD whose header is `header`. It holds nothing for the CHD's hunks until it
    /// digests the first (#524), so a reader can make it before it has a hash worker. Refuses a CHD compressed with a
    /// codec this reader doesn't know.
    pub fn new(header: &Header) -> Result<Digester, Failure> {
        Ok(Digester {
            codecs: Codecs::new(header)?,
            kept: Vec::new(),
            sha: Sha1::new(),
            remaining: header.logical_bytes,
        })
    }

    /// An [`Expander`] for this digester's work, with codecs of its own, none made yet.
    pub fn expander(&self) -> Expander {
        Expander(self.codecs.unmade())
    }

    /// Expands `work` ahead, as an [`Expander`] would, with this digester's own codecs: for a hash worker that would
    /// otherwise wait for the work before it.
    pub fn expand_ahead(&mut self, work: &mut Work) {
        self.codecs.ahead(work);
    }

    /// Does `work`, returning the bytes it added to the raw SHA-1.
    pub fn digest(&mut self, work: Work) -> Result<u64, Failure> {
        self.expand(work).map(|bytes| bytes.len() as u64)
    }

    /// Does `work`, returning the bytes it added to the raw SHA-1: the hunk's logical bytes, which a CD's or DVD's
    /// tracks are taken from in order.
    pub fn expand(&mut self, work: Work) -> Result<&[u8], Failure> {
        let hb = self.codecs.hunk_bytes;
        if self.kept.is_empty() {
            self.codecs.make()?;
            self.kept = vec![0; slots(hb) * hb];
        }
        let slot = match work.0 {
            Step::Again { slot } => slot,
            Step::Load {
                hunk,
                data,
                crc,
                slot,
            } => {
                let out = &mut self.kept[slot * hb..(slot + 1) * hb];
                self.codecs.load(hunk, data, crc, out)?;
                slot
            }
        };
        let n = self.remaining.min(hb as u64) as usize;
        let bytes = &self.kept[slot * hb..slot * hb + n];
        self.sha.update(bytes);
        self.remaining -= n as u64;
        Ok(bytes)
    }

    /// The raw SHA-1 of every hunk digested.
    pub fn finish(self) -> [u8; 20] {
        self.sha.finalize().into()
    }
}
