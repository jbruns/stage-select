//! Throwaway prototype for #514: verify a MAME CHD (raw-data and overall SHA-1, as
//! `chdman verify` does) without holding its hunk map in memory.
//!
//! - v5 compressed map: the map stays on disk. Two windowed bit cursors walk it in step:
//!   one over the Huffman+RLE compression-type section, one over the per-hunk section.
//!   Every `CHD_CP` hunks (default 4096) the cursor state is checkpointed (~64 bytes).
//!   A self reference is served from a small LRU of decompressed hunks (`CHD_CACHE`,
//!   default 16), else resolved by decoding forward from the nearest checkpoint.
//! - v5 uncompressed map: 4-byte entries read through a window.
//! - v3/v4 map: 16-byte entries read through a window; self references read the
//!   target's entry directly (the v3/v4 map is fixed-size, so it is random access).
//! - Codecs come from chd-rs (`codec_api`); the map decoding does not.
//! - Each stored hunk's CRC (CRC16 v5, CRC32 v3/v4) is checked, as chdman does,
//!   and the v5 map's own CRC16 is checked as the walk ends.
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use chd::codecs::*;
use chd::header::Header;
use crc::{Crc, Table, CRC_16_IBM_3740, CRC_32_ISO_HDLC};
use sha1::{Digest, Sha1};

static CRC16: Crc<u16, Table<16>> = Crc::<u16, Table<16>>::new(&CRC_16_IBM_3740);
static CRC32: Crc<u32, Table<16>> = Crc::<u32, Table<16>>::new(&CRC_32_ISO_HDLC);

#[derive(Debug)]
struct E(String);
type R<T> = Result<T, E>;
impl From<std::io::Error> for E {
    fn from(e: std::io::Error) -> Self {
        E(format!("io: {e}"))
    }
}
impl From<chd::Error> for E {
    fn from(e: chd::Error) -> Self {
        E(format!("chd: {e}"))
    }
}
macro_rules! bail { ($($t:tt)*) => { return Err(E(format!($($t)*))) } }

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

// ---------------------------------------------------------------------------------------------
// Windowed bit reader over a byte range of the file (big-endian, MSB first, zeros past the end).

const WIN: usize = 64 * 1024;

struct Bits<'f> {
    file: &'f File,
    base: u64,
    len: u64,
    buf: Vec<u8>,
    buf_at: u64,
    buf_n: usize,
    pos: u64,
}

impl<'f> Bits<'f> {
    fn new(file: &'f File, base: u64, len: u64) -> Self {
        Bits { file, base, len, buf: vec![0; WIN + 8], buf_at: u64::MAX, buf_n: 0, pos: 0 }
    }

    #[inline]
    fn word(&mut self) -> R<u64> {
        let b = self.pos >> 3;
        if b >= self.len {
            bail!("map overrun");
        }
        let end = (b + 8).min(self.len);
        if b < self.buf_at || end > self.buf_at + self.buf_n as u64 {
            let n = (WIN as u64).min(self.len - b) as usize;
            self.file.read_exact_at(&mut self.buf[..n], self.base + b)?;
            self.buf[n..].fill(0);
            self.buf_at = b;
            self.buf_n = n;
        }
        let i = (b - self.buf_at) as usize;
        Ok(u64::from_be_bytes(self.buf[i..i + 8].try_into().unwrap()))
    }

    #[inline]
    fn read(&mut self, n: u8) -> R<u64> {
        if n == 0 {
            return Ok(0);
        }
        let w = self.word()?;
        let v = (w << (self.pos & 7)) >> (64 - n as u32);
        self.pos += n as u64;
        Ok(v)
    }

    #[inline]
    fn huff(&mut self, lut: &[(u8, u8); 256]) -> R<u8> {
        let w = self.word()?;
        let v = ((w << (self.pos & 7)) >> 56) as usize;
        let (code, bits) = lut[v];
        if bits == 0 {
            bail!("bad huffman code");
        }
        self.pos += bits as u64;
        Ok(code)
    }
}

// ---------------------------------------------------------------------------------------------
// Map entries, common to all versions.

#[derive(Clone, Copy, Debug)]
enum Kind {
    Codec(u8),
    None,
    Mini,
    Zero,
    SelfRef(u64),
    Parent,
}

#[derive(Clone, Copy, Debug)]
struct Ent {
    kind: Kind,
    off: u64,
    len: u32,
    crc: Option<u32>,
    /// The v5 map code before pseudo codes are expanded (for stats).
    code: u8,
}

// ---------------------------------------------------------------------------------------------
// v5 compressed map, decoded in step.

#[derive(Clone, Copy)]
struct State {
    tpos: u64,
    epos: u64,
    rep: u32,
    last_cmp: u8,
    curr_off: u64,
    last_self: u64,
    last_parent: u64,
    hunk: u64,
}

struct V5Map<'f> {
    t: Bits<'f>,
    e: Bits<'f>,
    s: State,
    lut: [(u8, u8); 256],
    length_bits: u8,
    self_bits: u8,
    parent_bits: u8,
    hunk_bytes: u32,
    unit_bytes: u32,
    crc: Option<crc::Digest<'static, u16, Table<16>>>,
}

struct V5Params {
    base: u64,
    len: u64,
    lut: [(u8, u8); 256],
    tree_end: u64,
    types_end: u64,
    first_offset: u64,
    map_crc: u16,
    length_bits: u8,
    self_bits: u8,
    parent_bits: u8,
}

impl V5Params {
    fn open(file: &File, map_offset: u64, hunk_count: u64) -> R<V5Params> {
        let mut mh = [0u8; 16];
        file.read_exact_at(&mut mh, map_offset)?;
        let len = u32::from_be_bytes(mh[0..4].try_into().unwrap()) as u64;
        let first_offset = u64::from_be_bytes([0, 0, mh[4], mh[5], mh[6], mh[7], mh[8], mh[9]]);
        let map_crc = u16::from_be_bytes([mh[10], mh[11]]);
        let base = map_offset + 16;

        // Read the Huffman tree with chd-rs, then tabulate its decoder as an 8-bit lookup.
        let mut head = vec![0u8; len.min(512) as usize];
        file.read_exact_at(&mut head, base)?;
        let mut br = bitreader::BitReader::new(&head);
        let dec = chd::huffman::HuffmanDecoder::<16, 8, { chd::huffman::lookup_len::<8>() }>::from_tree_rle(&mut br)
            .map_err(|e| E(format!("map huffman tree: {e}")))?;
        let tree_end = br.position();
        let bytes: [u8; 256] = core::array::from_fn(|i| i as u8);
        let mut lut = [(0u8, 0u8); 256];
        for v in 0..256 {
            let mut r = bitreader::BitReader::new(&bytes[v..v + 1]);
            if let Ok(code) = dec.decode_one(&mut r) {
                lut[v] = (code as u8, r.position() as u8);
            }
        }

        let mut p = V5Params {
            base, len, lut, tree_end, types_end: 0, first_offset, map_crc,
            length_bits: mh[12], self_bits: mh[13], parent_bits: mh[14],
        };
        // First pass: walk the type section to learn where the entry section starts.
        let mut m = V5Map::new(file, &p, 4096, 512, false);
        for _ in 0..hunk_count {
            m.next_type()?;
        }
        p.types_end = m.t.pos;
        Ok(p)
    }
}

impl<'f> V5Map<'f> {
    fn new(file: &'f File, p: &V5Params, hunk_bytes: u32, unit_bytes: u32, crc: bool) -> Self {
        let mut t = Bits::new(file, p.base, p.len);
        t.pos = p.tree_end;
        let mut e = Bits::new(file, p.base, p.len);
        e.pos = p.types_end;
        V5Map {
            t, e,
            s: State { tpos: 0, epos: 0, rep: 0, last_cmp: 0, curr_off: p.first_offset, last_self: 0, last_parent: 0, hunk: 0 },
            lut: p.lut,
            length_bits: p.length_bits, self_bits: p.self_bits, parent_bits: p.parent_bits,
            hunk_bytes, unit_bytes,
            crc: if crc { Some(CRC16.digest()) } else { None },
        }
    }

    fn snapshot(&self) -> State {
        State { tpos: self.t.pos, epos: self.e.pos, ..self.s }
    }

    fn restore(&mut self, s: State) {
        self.s = s;
        self.t.pos = s.tpos;
        self.e.pos = s.epos;
    }

    fn next_type(&mut self) -> R<u8> {
        if self.s.rep > 0 {
            self.s.rep -= 1;
            return Ok(self.s.last_cmp);
        }
        let v = self.t.huff(&self.lut)?;
        match v {
            7 => {
                self.s.rep = 2 + self.t.huff(&self.lut)? as u32;
                Ok(self.s.last_cmp)
            }
            8 => {
                let a = self.t.huff(&self.lut)? as u32;
                let b = self.t.huff(&self.lut)? as u32;
                self.s.rep = 2 + 16 + (a << 4) + b;
                Ok(self.s.last_cmp)
            }
            0..=6 | 9..=13 => {
                self.s.last_cmp = v;
                Ok(v)
            }
            _ => bail!("bad map compression type {v}"),
        }
    }

    fn next_entry(&mut self) -> R<Ent> {
        let code = self.next_type()?;
        let hunk = self.s.hunk;
        self.s.hunk += 1;
        let (mut kind, mut off, mut len, mut crc) = (Kind::None, self.s.curr_off, 0u32, None);
        let mut raw_type = code;
        match code {
            0..=3 => {
                len = self.e.read(self.length_bits)? as u32;
                self.s.curr_off += len as u64;
                crc = Some(self.e.read(16)? as u32);
                kind = Kind::Codec(code);
            }
            4 => {
                len = self.hunk_bytes;
                self.s.curr_off += len as u64;
                crc = Some(self.e.read(16)? as u32);
            }
            5 => {
                off = self.e.read(self.self_bits)?;
                self.s.last_self = off;
            }
            6 => {
                off = self.e.read(self.parent_bits)?;
                self.s.last_parent = off;
            }
            10 => {
                self.s.last_self += 1;
                off = self.s.last_self;
                raw_type = 5;
            }
            9 => {
                off = self.s.last_self;
                raw_type = 5;
            }
            11 => {
                off = hunk * self.hunk_bytes as u64 / self.unit_bytes as u64;
                self.s.last_parent = off;
                raw_type = 6;
            }
            13 => {
                self.s.last_parent += (self.hunk_bytes / self.unit_bytes) as u64;
                off = self.s.last_parent;
                raw_type = 6;
            }
            12 => {
                off = self.s.last_parent;
                raw_type = 6;
            }
            _ => bail!("bad map entry type {code}"),
        }
        match raw_type {
            5 => kind = Kind::SelfRef(off),
            6 => kind = Kind::Parent,
            _ => {}
        }
        if let Some(d) = self.crc.as_mut() {
            let mut raw = [0u8; 12];
            raw[0] = raw_type;
            raw[1..4].copy_from_slice(&len.to_be_bytes()[1..4]);
            raw[4..10].copy_from_slice(&off.to_be_bytes()[2..8]);
            raw[10..12].copy_from_slice(&(crc.unwrap_or(0) as u16).to_be_bytes());
            d.update(&raw);
        }
        Ok(Ent { kind, off, len, crc, code })
    }
}

// ---------------------------------------------------------------------------------------------
// Fixed-size maps (v5 uncompressed: 4 bytes; v3/v4: 16 bytes), read through a window.

struct FixedMap<'f> {
    file: &'f File,
    base: u64,
    entry_bytes: usize,
    count: u64,
    buf: Vec<u8>,
    buf_first: u64,
    buf_n: u64,
    hunk_bytes: u32,
}

impl<'f> FixedMap<'f> {
    fn new(file: &'f File, base: u64, entry_bytes: usize, count: u64, hunk_bytes: u32) -> Self {
        FixedMap { file, base, entry_bytes, count, buf: vec![0; 4096 * entry_bytes], buf_first: 0, buf_n: 0, hunk_bytes }
    }

    fn raw(&mut self, h: u64) -> R<&[u8]> {
        if h >= self.count {
            bail!("hunk {h} out of range");
        }
        if h < self.buf_first || h >= self.buf_first + self.buf_n {
            let n = 4096.min(self.count - h);
            let bytes = n as usize * self.entry_bytes;
            self.file.read_exact_at(&mut self.buf[..bytes], self.base + h * self.entry_bytes as u64)?;
            self.buf_first = h;
            self.buf_n = n;
        }
        let i = (h - self.buf_first) as usize * self.entry_bytes;
        Ok(&self.buf[i..i + self.entry_bytes])
    }

    /// Read one entry without disturbing the window (for random access to a self target).
    fn raw_direct(&self, h: u64, out: &mut [u8; 16]) -> R<()> {
        if h >= self.count {
            bail!("self reference to hunk {h} out of range");
        }
        self.file.read_exact_at(&mut out[..self.entry_bytes], self.base + h * self.entry_bytes as u64)?;
        Ok(())
    }

    fn decode(&self, r: &[u8]) -> R<Ent> {
        if self.entry_bytes == 4 {
            let o = u32::from_be_bytes(r.try_into().unwrap()) as u64;
            let kind = if o == 0 { Kind::Zero } else { Kind::None };
            return Ok(Ent { kind, off: o * self.hunk_bytes as u64, len: self.hunk_bytes, crc: None, code: 0 });
        }
        let off = u64::from_be_bytes(r[0..8].try_into().unwrap());
        let crc = u32::from_be_bytes(r[8..12].try_into().unwrap());
        let len = u16::from_be_bytes([r[12], r[13]]) as u32 | (r[14] as u32) << 16;
        let flags = r[15];
        let crc = if flags & 0x10 != 0 { None } else { Some(crc) };
        let kind = match flags & 0x0f {
            1 => Kind::Codec(0),
            2 => Kind::None,
            3 => Kind::Mini,
            4 => Kind::SelfRef(off),
            5 => Kind::Parent,
            t => bail!("unsupported v3/v4 map entry type {t}"),
        };
        Ok(Ent { kind, off, len, crc, code: flags & 0x0f })
    }

    fn next(&mut self, h: u64) -> R<Ent> {
        let mut tmp = [0u8; 16];
        let n = self.entry_bytes;
        tmp[..n].copy_from_slice(self.raw(h)?);
        self.decode(&tmp[..n])
    }
}

// ---------------------------------------------------------------------------------------------
// Opening a CHD.

enum MapKind<'f> {
    V5C(V5Map<'f>, V5Params),
    Fixed(FixedMap<'f>),
}

struct Info {
    version: u32,
    hunks: u64,
    hunk_bytes: u32,
    unit_bytes: u32,
    logical: u64,
    codecs: Vec<u32>,
    header: Header,
}

fn tag_name(t: u32, legacy: bool) -> String {
    if legacy {
        return match t { 0 => "none", 1 => "zlib", 2 => "zlib+", 3 => "avhuff", _ => "?" }.into();
    }
    if t == 0 {
        return "none".into();
    }
    String::from_utf8_lossy(&t.to_be_bytes()).into_owned()
}

fn make_codec(t: u32, legacy: bool, hunk: u32) -> R<Box<dyn CompressionCodec>> {
    fn b<C: CompressionCodec + 'static>(c: chd::Result<C>) -> R<Box<dyn CompressionCodec>> {
        Ok(Box::new(c?))
    }
    if legacy {
        return match t {
            0 => b(NoneCodec::new(hunk)),
            1 | 2 => b(ZlibCodec::new(hunk)),
            3 => b(AVHuffCodec::new(hunk)),
            _ => bail!("unknown v3/v4 codec {t}"),
        };
    }
    match &t.to_be_bytes() {
        b"zlib" => b(ZlibCodec::new(hunk)),
        b"lzma" => b(<LzmaCodec>::new(hunk)),
        b"huff" => b(HuffmanCodec::new(hunk)),
        b"flac" => b(RawFlacCodec::new(hunk)),
        b"cdzl" => b(CdZlibCodec::new(hunk)),
        b"cdlz" => b(CdLzmaCodec::new(hunk)),
        b"cdfl" => b(CdFlacCodec::new(hunk)),
        b"avhu" => b(AVHuffCodec::new(hunk)),
        b"zstd" => b(ZstdCodec::new(hunk)),
        b"cdzs" => b(CdZstdCodec::new(hunk)),
        _ => bail!("unknown codec {}", tag_name(t, false)),
    }
}

fn read_info(file: &File) -> R<Info> {
    let mut f = file;
    let header = Header::try_read_header(&mut f)?;
    let version = header.version() as u32;
    let codecs = match &header {
        Header::V5Header(h) => h.compression.to_vec(),
        Header::V4Header(h) => vec![h.compression],
        Header::V3Header(h) => vec![h.compression],
        Header::V1Header(h) | Header::V2Header(h) => vec![h.compression],
    };
    Ok(Info {
        version,
        hunks: header.hunk_count() as u64,
        hunk_bytes: header.hunk_size(),
        unit_bytes: header.unit_bytes(),
        logical: header.logical_bytes(),
        codecs,
        header,
    })
}

fn open_map<'f>(file: &'f File, info: &Info, crc: bool) -> R<MapKind<'f>> {
    match &info.header {
        Header::V5Header(h) => {
            if info.header.is_compressed() {
                let p = V5Params::open(file, h.map_offset, info.hunks)?;
                let m = V5Map::new(file, &p, info.hunk_bytes, info.unit_bytes, crc);
                Ok(MapKind::V5C(m, p))
            } else {
                Ok(MapKind::Fixed(FixedMap::new(file, h.map_offset, 4, info.hunks, info.hunk_bytes)))
            }
        }
        Header::V3Header(_) | Header::V4Header(_) => {
            Ok(MapKind::Fixed(FixedMap::new(file, info.header.len() as u64, 16, info.hunks, info.hunk_bytes)))
        }
        _ => bail!("skip:CHD version {} is not supported by the prototype", info.version),
    }
}

// ---------------------------------------------------------------------------------------------
// LRU simulation for `stats`.

/// Simulated LRU over hunk numbers only (for `stats`).
struct LruSim {
    keys: Vec<(u64, u64)>,
    clock: u64,
    misses: u64,
}
impl LruSim {
    fn new(k: usize) -> Self {
        LruSim { keys: vec![(u64::MAX, 0); k], clock: 0, misses: 0 }
    }
    fn touch(&mut self, h: u64, count_miss: bool) {
        self.clock += 1;
        if let Some(i) = self.keys.iter().position(|k| k.0 == h) {
            self.keys[i].1 = self.clock;
            return;
        }
        if count_miss {
            self.misses += 1;
        }
        let i = (0..self.keys.len()).min_by_key(|&i| self.keys[i].1).unwrap();
        self.keys[i] = (h, self.clock);
    }
}

// ---------------------------------------------------------------------------------------------
// Verify.

struct Outcome {
    path: PathBuf,
    version: u32,
    hunks: u64,
    hunk_bytes: u32,
    codecs: String,
    result: String,
    stored: String,
    computed: String,
    secs: f64,
    logical: u64,
    misses: u64,
    checkpoints: u64,
    threads: usize,
    times: Times,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Reader<'f> {
    file: &'f File,
    codecs: Vec<Option<Box<dyn CompressionCodec>>>,
    cbuf: Vec<u8>,
    v5: bool,
    hunk_bytes: u32,
}

impl<'f> Reader<'f> {
    /// Read a stored (non-reference) hunk into `out` and check its CRC.
    fn load(&mut self, h: u64, e: &Ent, out: &mut [u8], mut tm: Option<&mut Times>) -> R<()> {
        let t0 = Instant::now();
        let mut t1 = t0;
        match e.kind {
            Kind::Codec(i) => {
                self.cbuf.resize(e.len as usize, 0);
                self.file.read_exact_at(&mut self.cbuf, e.off)?;
                t1 = Instant::now();
                let c = self.codecs.get_mut(i as usize).and_then(|c| c.as_mut());
                let Some(c) = c else { bail!("hunk {h}: codec slot {i} is empty") };
                c.decompress(&self.cbuf, out).map_err(|err| E(format!("hunk {h}: {err}")))?;
            }
            Kind::None => {
                if !self.v5 && e.len != self.hunk_bytes {
                    bail!("hunk {h}: uncompressed length {} is not the hunk size", e.len);
                }
                self.file.read_exact_at(out, e.off)?;
                t1 = Instant::now();
            }
            Kind::Zero => out.fill(0),
            Kind::Mini => {
                let p = e.off.to_be_bytes();
                for (i, b) in out.iter_mut().enumerate() {
                    *b = p[i % 8];
                }
            }
            Kind::SelfRef(_) | Kind::Parent => unreachable!(),
        }
        let t2 = Instant::now();
        if let Some(crc) = e.crc {
            let ok = if self.v5 { CRC16.checksum(out) as u32 == crc } else { CRC32.checksum(out) == crc };
            if !ok {
                bail!("hunk {h}: CRC mismatch");
            }
        }
        if let Some(t) = tm.as_deref_mut() {
            t.read += (t1 - t0).as_secs_f64();
            t.decomp += (t2 - t1).as_secs_f64();
            t.crc += t2.elapsed().as_secs_f64();
        }
        Ok(())
    }
}

fn verify_one(path: &Path, threads: usize) -> Outcome {
    let start = Instant::now();
    let mut o = Outcome {
        path: path.to_owned(), version: 0, hunks: 0, hunk_bytes: 0, codecs: String::new(),
        result: String::new(), stored: "-".into(), computed: "-".into(), secs: 0.0, logical: 0,
        misses: 0, checkpoints: 0, threads, times: Times::default(),
    };
    if let Err(E(msg)) = verify_inner(path, &mut o) {
        o.result = match msg.strip_prefix("skip:") {
            Some(m) => format!("skipped: {m}"),
            None => format!("error: {msg}"),
        };
    }
    o.secs = start.elapsed().as_secs_f64();
    o
}

fn verify_inner(path: &Path, o: &mut Outcome) -> R<()> {
    let file = File::open(path)?;
    let info = read_info(&file)?;
    let legacy = info.version < 5;
    o.version = info.version;
    o.hunks = info.hunks;
    o.hunk_bytes = info.hunk_bytes;
    o.logical = info.logical;
    o.codecs = info.codecs.iter().filter(|&&c| c != 0).map(|&c| tag_name(c, legacy)).collect::<Vec<_>>().join(",");
    if o.codecs.is_empty() {
        o.codecs = "none".into();
    }
    let h = &info.header;
    let stored = h.raw_sha1().or(h.sha1()).filter(|s| *s != [0; 20]);
    o.stored = stored.map(|s| hex(&s)).unwrap_or("-".into());
    if h.has_parent() {
        bail!("skip:has a parent");
    }

    let map = open_map(&file, &info, true)?;
    let make_reader = || Reader {
        file: &file,
        codecs: info.codecs.iter().map(|&c| if c == 0 && !legacy { None } else { make_codec(c, legacy, info.hunk_bytes).ok() }).collect(),
        cbuf: Vec::new(),
        v5: !legacy,
        hunk_bytes: info.hunk_bytes,
    };
    // A second cursor over the v5 map, to resolve self references from a checkpoint.
    let resolver = match &map {
        MapKind::V5C(_, p) => Some(V5Map::new(&file, p, info.hunk_bytes, info.unit_bytes, false)),
        _ => None,
    };
    let k = env_usize("CHD_CACHE", 16).max(1);
    let mut dec = Decoder {
        map, resolver, checkpoints: Vec::new(), cp_every: env_usize("CHD_CP", 4096) as u64,
        keys: LruKeys::new(k), misses: 0,
    };
    let sha = if o.threads <= 1 {
        verify_single(&mut dec, make_reader(), &info, k, &mut o.times)?
    } else {
        verify_threaded(&mut dec, &make_reader, &info, k, o.threads, &mut o.times)?
    };
    o.misses = dec.misses;
    o.checkpoints = dec.checkpoints.len() as u64;
    if let MapKind::V5C(m, p) = &mut dec.map {
        let crc = m.crc.take().unwrap().finalize();
        if crc != p.map_crc {
            bail!("map CRC mismatch");
        }
    }
    let computed: [u8; 20] = sha;
    o.computed = hex(&computed);
    // chdman refuses these (uncompressed CHDs carry no SHA-1); we still read every hunk.
    let Some(stored) = stored else { bail!("skip:no SHA-1 in the header (data read; computed SHA-1 shown)") };
    if computed != stored {
        o.result = "mismatch raw".into();
        return Ok(());
    }
    // Overall SHA-1 (v4 and newer): raw SHA-1 then the sorted tag+SHA-1 of checksummed metadata.
    if h.raw_sha1().is_some() {
        let mut hashes: Vec<[u8; 24]> = Vec::new();
        let mut off = h.meta_offset().unwrap_or(0);
        let mut guard = 0;
        while off != 0 {
            guard += 1;
            if guard > 100_000 {
                bail!("metadata loop");
            }
            let mut mh = [0u8; 16];
            file.read_exact_at(&mut mh, off)?;
            let tag = u32::from_be_bytes(mh[0..4].try_into().unwrap());
            let flags = mh[4];
            let len = u32::from_be_bytes([0, mh[5], mh[6], mh[7]]) as usize;
            let next = u64::from_be_bytes(mh[8..16].try_into().unwrap());
            if flags & 1 != 0 {
                let mut data = vec![0u8; len];
                file.read_exact_at(&mut data, off + 16)?;
                let mut x = [0u8; 24];
                x[..4].copy_from_slice(&tag.to_be_bytes());
                x[4..].copy_from_slice(&Sha1::digest(&data));
                hashes.push(x);
            }
            off = next;
        }
        hashes.sort_unstable();
        let mut s = Sha1::new();
        s.update(computed);
        for x in &hashes {
            s.update(x);
        }
        let overall: [u8; 20] = s.finalize().into();
        if Some(overall) != h.sha1() {
            o.result = "mismatch overall".into();
            return Ok(());
        }
    }
    o.result = "ok".into();
    Ok(())
}

#[derive(Default, Clone, Copy)]
struct Times {
    map: f64,
    read: f64,
    decomp: f64,
    crc: f64,
    sha: f64,
    copy: f64,
}

/// LRU bookkeeping over hunk numbers; the hunk data lives in slots owned by whoever hashes.
/// The decoder decides hits, misses and slots, so a pipelined hasher needs no lookups.
struct LruKeys {
    keys: Vec<(u64, u64)>,
    clock: u64,
}

impl LruKeys {
    fn new(k: usize) -> Self {
        LruKeys { keys: vec![(u64::MAX, 0); k], clock: 0 }
    }
    fn get(&mut self, h: u64) -> Option<usize> {
        self.clock += 1;
        let i = self.keys.iter().position(|k| k.0 == h)?;
        self.keys[i].1 = self.clock;
        Some(i)
    }
    fn put(&mut self, h: u64) -> usize {
        self.clock += 1;
        let i = match self.keys.iter().position(|k| k.0 == h) {
            Some(i) => i,
            None => (0..self.keys.len()).min_by_key(|&i| self.keys[i].1).unwrap(),
        };
        self.keys[i] = (h, self.clock);
        i
    }
}

/// What the hasher does for one hunk, in order: hash a stored hunk once it is loaded (and keep
/// it in `slot`), or hash the hunk already in `slot`.
enum Item {
    Load { hunk: u64, ent: Ent, slot: usize },
    Hit { slot: usize },
}

struct Decoder<'f> {
    map: MapKind<'f>,
    resolver: Option<V5Map<'f>>,
    checkpoints: Vec<State>,
    cp_every: u64,
    keys: LruKeys,
    misses: u64,
}

impl<'f> Decoder<'f> {
    fn next(&mut self, hunk: u64) -> R<Item> {
        let e = match &mut self.map {
            MapKind::V5C(m, _) => {
                if hunk % self.cp_every == 0 {
                    self.checkpoints.push(m.snapshot());
                }
                m.next_entry()?
            }
            MapKind::Fixed(m) => m.next(hunk)?,
        };
        let target = match e.kind {
            Kind::Parent => bail!("skip:has a parent reference"),
            Kind::SelfRef(t) => t,
            _ => return Ok(Item::Load { hunk, ent: e, slot: self.keys.put(hunk) }),
        };
        if let Some(slot) = self.keys.get(target) {
            return Ok(Item::Hit { slot });
        }
        self.misses += 1;
        // Follow the reference (and any chain) to a stored hunk.
        let (mut t, mut depth) = (target, 0);
        loop {
            if t >= hunk {
                bail!("hunk {hunk}: self reference forward to {t}");
            }
            let te = match (&self.map, self.resolver.as_mut()) {
                (MapKind::V5C(..), Some(r)) => {
                    r.restore(self.checkpoints[(t / self.cp_every) as usize]);
                    while r.s.hunk < t {
                        r.next_entry()?;
                    }
                    r.next_entry()?
                }
                (MapKind::Fixed(m), _) => {
                    let mut raw = [0u8; 16];
                    m.raw_direct(t, &mut raw)?;
                    m.decode(&raw[..m.entry_bytes])?
                }
                _ => unreachable!(),
            };
            match te.kind {
                Kind::SelfRef(n) if depth < 16 => {
                    t = n;
                    depth += 1;
                }
                Kind::SelfRef(_) => bail!("hunk {hunk}: self reference chain too long"),
                Kind::Parent => bail!("skip:has a parent reference"),
                _ => return Ok(Item::Load { hunk: t, ent: te, slot: self.keys.put(target) }),
            }
        }
    }
}

fn hash_part(sha: &mut Sha1, remaining: &mut u64, data: &[u8]) {
    let n = (*remaining).min(data.len() as u64) as usize;
    sha.update(&data[..n]);
    *remaining -= n as u64;
}

fn verify_single(dec: &mut Decoder, mut rd: Reader, info: &Info, k: usize, tm: &mut Times) -> R<[u8; 20]> {
    let hb = info.hunk_bytes as usize;
    let mut cache = vec![0u8; k * hb];
    let mut buf = vec![0u8; hb];
    let mut sha = Sha1::new();
    let mut remaining = info.logical;
    for hunk in 0..info.hunks {
        let t0 = Instant::now();
        let item = dec.next(hunk)?;
        tm.map += t0.elapsed().as_secs_f64();
        match item {
            Item::Load { hunk: h, ent, slot } => {
                rd.load(h, &ent, &mut buf, Some(tm))?;
                let t0 = Instant::now();
                cache[slot * hb..(slot + 1) * hb].copy_from_slice(&buf);
                let t1 = Instant::now();
                hash_part(&mut sha, &mut remaining, &buf);
                tm.copy += (t1 - t0).as_secs_f64();
                tm.sha += t1.elapsed().as_secs_f64();
            }
            Item::Hit { slot } => {
                let t0 = Instant::now();
                hash_part(&mut sha, &mut remaining, &cache[slot * hb..(slot + 1) * hb]);
                tm.sha += t0.elapsed().as_secs_f64();
            }
        }
    }
    Ok(sha.finalize().into())
}

/// One CHD on several threads: this thread decodes the map and hands stored hunks to
/// `threads` decompress workers; one hasher thread consumes the hunks in order. At most
/// 4 * threads + 4 hunk buffers are in flight.
fn verify_threaded<'f>(
    dec: &mut Decoder<'f>,
    make_reader: &(dyn Fn() -> Reader<'f> + Sync),
    info: &Info,
    k: usize,
    threads: usize,
    tm: &mut Times,
) -> R<[u8; 20]> {
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    let hb = info.hunk_bytes as usize;
    let failed = AtomicBool::new(false);
    let (job_tx, job_rx) = mpsc::channel::<(u64, u64, Ent, Vec<u8>)>();
    let job_rx = Mutex::new(job_rx);
    let (data_tx, data_rx) = mpsc::channel::<(u64, Option<String>, Vec<u8>)>();
    let (item_tx, item_rx) = mpsc::sync_channel::<Vec<(u64, Option<usize>, usize)>>(64);
    let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
    for _ in 0..4 * threads + 4 {
        free_tx.send(vec![0u8; hb]).unwrap();
    }
    let logical = info.logical;
    let mut dec_err: Option<E> = None;
    let (sha, hash_err, sha_secs, copy_secs) = std::thread::scope(|sc| {
        for _ in 0..threads {
            let data_tx = data_tx.clone();
            let job_rx = &job_rx;
            sc.spawn(move || {
                let mut rd = make_reader();
                loop {
                    let job = job_rx.lock().unwrap().recv();
                    let Ok((seq, h, ent, mut buf)) = job else { break };
                    let r = rd.load(h, &ent, &mut buf, None).err().map(|e| e.0);
                    if data_tx.send((seq, r, buf)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(data_tx);
        let failed = &failed;
        let hasher = sc.spawn(move || {
            let mut cache = vec![0u8; k * hb];
            let mut pending: HashMap<u64, (Option<String>, Vec<u8>)> = HashMap::new();
            let mut sha = Sha1::new();
            let mut remaining = logical;
            let mut err: Option<String> = None;
            let (mut sha_s, mut copy_s) = (0.0, 0.0);
            // (seq, Some(slot) = loaded hunk to keep in slot | None = hit, slot)
            for (seq, load, slot) in item_rx.into_iter().flatten() {
                if load.is_some() {
                    let (e, buf) = loop {
                        if let Some(x) = pending.remove(&seq) {
                            break x;
                        }
                        match data_rx.recv() {
                            Ok((s, e, b)) => {
                                pending.insert(s, (e, b));
                            }
                            Err(_) => break (Some("worker gone".into()), vec![0u8; hb]),
                        }
                    };
                    if err.is_none() {
                        if let Some(e) = e {
                            err = Some(e);
                            failed.store(true, Ordering::Relaxed);
                        } else {
                            let t0 = Instant::now();
                            cache[slot * hb..(slot + 1) * hb].copy_from_slice(&buf);
                            let t1 = Instant::now();
                            hash_part(&mut sha, &mut remaining, &buf);
                            copy_s += (t1 - t0).as_secs_f64();
                            sha_s += t1.elapsed().as_secs_f64();
                        }
                    }
                    let _ = free_tx.send(buf);
                } else if err.is_none() {
                    let t0 = Instant::now();
                    hash_part(&mut sha, &mut remaining, &cache[slot * hb..(slot + 1) * hb]);
                    sha_s += t0.elapsed().as_secs_f64();
                }
            }
            let out: [u8; 20] = sha.finalize().into();
            (out, err, sha_s, copy_s)
        });
        let mut batch = Vec::with_capacity(4096);
        for hunk in 0..info.hunks {
            if batch.len() >= 4096 {
                let _ = item_tx.send(std::mem::replace(&mut batch, Vec::with_capacity(4096)));
            }
            if failed.load(Ordering::Relaxed) {
                break;
            }
            let t0 = Instant::now();
            let item = dec.next(hunk);
            tm.map += t0.elapsed().as_secs_f64();
            match item {
                Ok(Item::Load { hunk: h, ent, slot }) => {
                    // Items go to the hasher in batches; flush before waiting for a buffer,
                    // since the hasher frees buffers only as it reaches their items.
                    let buf = match free_rx.try_recv() {
                        Ok(b) => b,
                        Err(_) => {
                            let _ = item_tx.send(std::mem::take(&mut batch));
                            let Ok(b) = free_rx.recv() else { break };
                            b
                        }
                    };
                    let _ = job_tx.send((hunk, h, ent, buf));
                    batch.push((hunk, Some(slot), slot));
                }
                Ok(Item::Hit { slot }) => batch.push((hunk, None, slot)),
                Err(e) => {
                    dec_err = Some(e);
                    break;
                }
            }
        }
        let _ = item_tx.send(batch);
        drop(job_tx);
        drop(item_tx);
        hasher.join().unwrap()
    });
    tm.sha = sha_secs;
    tm.copy = copy_secs;
    if let Some(e) = dec_err {
        return Err(e);
    }
    if let Some(e) = hash_err {
        return Err(E(e));
    }
    Ok(sha)
}

fn peak_rss_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse::<f64>().ok()))
        })
        .map(|kib| kib / 1024.0)
        .unwrap_or(0.0)
}

fn cmd_verify(paths: Vec<PathBuf>, jobs: usize, threads: usize) {
    let wall = Instant::now();
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    std::thread::scope(|sc| {
        for _ in 0..jobs.max(1) {
            sc.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(p) = paths.get(i) else { break };
                let o = verify_one(p, threads);
                let mbs = if o.secs > 0.0 { o.logical as f64 / 1e6 / o.secs } else { 0.0 };
                let line = format!(
                    "{}\tv{}\thunks={}\thunk_bytes={}\tcodecs={}\t{}\tstored={}\tcomputed={}\t{:.2}s\t{:.1}MB/s\tpeak_rss={:.1}MiB\tthreads={}\tmisses={}\tcheckpoints={}\ttimes(s): map={:.2} read={:.2} decomp={:.2} crc={:.2} sha1={:.2} copy={:.2}",
                    o.path.display(), o.version, o.hunks, o.hunk_bytes, o.codecs, o.result,
                    o.stored, o.computed, o.secs, mbs, peak_rss_mib(), o.threads, o.misses, o.checkpoints,
                    o.times.map, o.times.read, o.times.decomp, o.times.crc, o.times.sha, o.times.copy
                );
                {
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }
                results.lock().unwrap().push(o);
            });
        }
    });
    let r = results.into_inner().unwrap();
    let ok = r.iter().filter(|o| o.result == "ok").count();
    let mism = r.iter().filter(|o| o.result.starts_with("mismatch")).count();
    let skip = r.iter().filter(|o| o.result.starts_with("skipped")).count();
    let err = r.iter().filter(|o| o.result.starts_with("error")).count();
    let logical: u64 = r.iter().map(|o| o.logical).sum();
    let secs = wall.elapsed().as_secs_f64();
    println!(
        "TOTAL\tchds={}\tok={}\tmismatches={}\tskipped={}\terrors={}\twall={:.2}s\tlogical={:.1}GB\t{:.1}MB/s\tjobs={}\tthreads={}\tpeak_rss={:.1}MiB",
        r.len(), ok, mism, skip, err, secs, logical as f64 / 1e9, logical as f64 / 1e6 / secs, jobs, threads, peak_rss_mib()
    );
}

// ---------------------------------------------------------------------------------------------
// Stats.

fn stats_one(path: &Path) -> R<String> {
    let file = File::open(path)?;
    let info = read_info(&file)?;
    let legacy = info.version < 5;
    let mut map = open_map(&file, &info, false)?;
    let names_v5 = ["codec0", "codec1", "codec2", "codec3", "none", "self", "parent", "", "", "self0", "self1", "parentself", "parent0", "parent1"];
    let mut by_code = [0u64; 16];
    let (mut stored, mut zero, mut mini, mut selfs, mut parents) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut per_codec = [0u64; 4];
    let mut seen = vec![0u64; (info.hunks as usize).div_ceil(64)];
    let mut distinct = 0u64;
    let mut max_back = 0u64;
    let mut hist = [0u64; 40]; // log2 buckets of back distance
    let mut sims: Vec<(usize, LruSim)> = [1usize, 4, 16, 64, 256].iter().map(|&k| (k, LruSim::new(k))).collect();
    let cp_every = env_usize("CHD_CP", 4096) as u64;
    let mut decode_steps = 0u64; // entries decoded from a checkpoint on K=16 misses
    for h in 0..info.hunks {
        let e = match &mut map {
            MapKind::V5C(m, _) => m.next_entry()?,
            MapKind::Fixed(m) => m.next(h)?,
        };
        if !legacy {
            by_code[e.code as usize & 15] += 1;
        }
        match e.kind {
            Kind::Codec(i) => {
                stored += 1;
                per_codec[i as usize & 3] += 1;
            }
            Kind::None => stored += 1,
            Kind::Zero => zero += 1,
            Kind::Mini => mini += 1,
            Kind::Parent => parents += 1,
            Kind::SelfRef(t) => {
                selfs += 1;
                if (t as usize) < info.hunks as usize {
                    let (w, b) = (t as usize / 64, t % 64);
                    if seen[w] & (1 << b) == 0 {
                        seen[w] |= 1 << b;
                        distinct += 1;
                    }
                }
                let back = h.saturating_sub(t);
                max_back = max_back.max(back);
                hist[(64 - back.leading_zeros()) as usize] += 1;
                for (k, s) in sims.iter_mut() {
                    let before = s.misses;
                    s.touch(t, true);
                    if *k == 16 && s.misses > before {
                        decode_steps += t % cp_every + 1;
                    }
                }
            }
        }
        if !matches!(e.kind, Kind::SelfRef(_)) {
            for (_, s) in sims.iter_mut() {
                s.touch(h, false);
            }
        }
    }
    let mut out = format!(
        "{}\tv{}\thunks={}\thunk_bytes={}\tstored={}\tzero={}\tmini={}\tself={}\tparent={}\tdistinct_self_targets={}\tmax_back={}",
        path.display(), info.version, info.hunks, info.hunk_bytes, stored, zero, mini, selfs, parents, distinct, max_back
    );
    for (i, &n) in per_codec.iter().enumerate() {
        if let Some(&c) = info.codecs.get(i) {
            if n > 0 {
                out += &format!("\t{}={}", tag_name(c, legacy), n);
            }
        }
    }
    if let MapKind::V5C(_, p) = &map {
        out += &format!("\tmap_bytes={}", p.len + 16);
        out += "\tcodes:";
        for (i, &n) in by_code.iter().enumerate() {
            if n > 0 {
                out += &format!(" {}={}", names_v5[i], n);
            }
        }
    }
    out += "\tback_hist(<2^k):";
    for (k, &n) in hist.iter().enumerate() {
        if n > 0 {
            out += &format!(" {}={}", k, n);
        }
    }
    out += "\tlru_misses:";
    for (k, s) in &sims {
        out += &format!(" k{}={}", k, s.misses);
    }
    out += &format!("\tk16_checkpoint_decode_steps={}", decode_steps);
    Ok(out)
}

// ---------------------------------------------------------------------------------------------

fn usage() -> ! {
    eprintln!("usage: chd-compact verify [--jobs N] [--threads N] [--list FILE | PATH...]\n       chd-compact stats PATH...\nenv: CHD_CP (checkpoint interval, 4096), CHD_CACHE (hunk LRU size, 16)");
    std::process::exit(2);
}

fn main() {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| usage());
    let mut jobs = 1;
    let mut threads = 1;
    let mut paths: Vec<PathBuf> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--threads" => threads = args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| usage()),
            "--jobs" => jobs = args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| usage()),
            "--list" => {
                let f = args.next().unwrap_or_else(|| usage());
                let f = File::open(&f).unwrap_or_else(|e| {
                    eprintln!("{f}: {e}");
                    std::process::exit(2)
                });
                for l in BufReader::new(f).lines().map_while(Result::ok) {
                    if !l.trim().is_empty() {
                        paths.push(PathBuf::from(l.trim()));
                    }
                }
            }
            _ => paths.push(PathBuf::from(a)),
        }
    }
    match cmd.as_str() {
        "verify" => cmd_verify(paths, jobs, threads),
        "stats" => {
            for p in paths {
                match stats_one(&p) {
                    Ok(l) => println!("{l}"),
                    Err(E(e)) => println!("{}\terror: {e}", p.display()),
                }
                println!("\tpeak_rss={:.1}MiB", peak_rss_mib());
            }
        }
        _ => usage(),
    }
}
