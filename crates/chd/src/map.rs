//! A CHD's hunk map, read as the pass reaches each hunk and never held whole.
//!
//! A version 5 compressed map is two bit streams after a Huffman tree: each hunk's type, Huffman-coded with runs, and
//! then each hunk's length, CRC and reference, in as many bits as its type needs. Two cursors walk them in step, each
//! through a window of the file. A version 5 uncompressed map, 4 bytes a hunk, and a version 4 map, 16 bytes a hunk,
//! are read through a window.

use crate::crc16::Crc16;
use crate::{Failure, Source, damaged, read_exact};

/// The bytes of the file a map cursor reads at once.
const WINDOW: usize = 64 * 1024;

/// What a map entry says of its hunk's data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Compressed with the header's codec at this index.
    Codec(u8),
    /// Stored as it is, a hunk's bytes.
    Raw,
    /// All zeros: a version 5 uncompressed map's hunk that was never written.
    Zero,
    /// An 8-byte pattern, repeated: a version 4 map's "mini" hunk, the pattern in [`Entry::offset`].
    Mini,
    /// The same as this earlier hunk of the same CHD.
    SelfRef(u64),
    /// A hunk of the parent CHD.
    Parent,
}

/// One hunk's map entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub kind: Kind,
    /// Where its stored bytes are in the file; a mini hunk's pattern; a reference's hunk.
    pub offset: u64,
    /// The bytes it takes in the file.
    pub length: u32,
    /// The CRC of its expanded bytes, when the map records one: 16 bits in version 5, 32 in version 4.
    pub crc: Option<u32>,
}

// ---------------------------------------------------------------------------------------------------------------------
// A bit cursor over a byte range of the file, most significant bit first, through a window.

struct Bits<'s, S> {
    src: &'s S,
    base: u64,
    len: u64,
    buf: Vec<u8>,
    at: u64,
    held: usize,
    /// In bits, from `base`.
    pos: u64,
}

impl<'s, S: Source> Bits<'s, S> {
    fn new(src: &'s S, base: u64, len: u64, pos: u64) -> Self {
        Bits {
            src,
            base,
            len,
            buf: vec![0; WINDOW + 8],
            at: u64::MAX,
            held: 0,
            pos,
        }
    }

    /// The 8 bytes from the one `pos` is in, zeros past the map's end; none once `pos` is past it.
    #[inline]
    fn word(&mut self) -> Result<u64, Failure> {
        let b = self.pos >> 3;
        if b >= self.len {
            return damaged("its hunk map ends before its last hunk's entry");
        }
        let end = (b + 8).min(self.len);
        if self.at == u64::MAX || b < self.at || end > self.at + self.held as u64 {
            let n = (WINDOW as u64).min(self.len - b) as usize;
            read_exact(
                self.src,
                &mut self.buf[..n],
                self.base.saturating_add(b),
                false,
            )?;
            self.buf[n..].fill(0);
            self.at = b;
            self.held = n;
        }
        let i = (b - self.at) as usize;
        Ok(u64::from_be_bytes(
            self.buf[i..i + 8].try_into().expect("8 bytes"),
        ))
    }

    /// The next `n` bits, at most 56.
    #[inline]
    fn read(&mut self, n: u8) -> Result<u64, Failure> {
        if n == 0 {
            return Ok(0);
        }
        let w = self.word()?;
        let v = (w << (self.pos & 7)) >> (64 - u32::from(n));
        self.pos += u64::from(n);
        Ok(v)
    }

    /// The next Huffman-coded symbol, as `lut` decodes the next 8 bits.
    #[inline]
    fn symbol(&mut self, lut: &Lut) -> Result<u8, Failure> {
        let w = self.word()?;
        let v = ((w << (self.pos & 7)) >> 56) as usize;
        let (symbol, bits) = lut[v];
        if bits == 0 {
            return damaged("its hunk map holds a code its Huffman tree doesn't");
        }
        self.pos += u64::from(bits);
        Ok(symbol)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The map's Huffman tree: 16 symbols, codes of at most 8 bits, as MAME's `huffman_decoder<16, 8>` reads it.

/// For each 8 bits that start a code: its symbol and the bits its code takes, 0 for none.
type Lut = [(u8, u8); 256];

const SYMBOLS: usize = 16;
const MAX_BITS: u8 = 8;

/// Reads the tree, each symbol's code length run-length coded in 4-bit fields (MAME's `import_tree_rle`), and gives
/// each symbol its canonical code (`assign_canonical_codes`).
fn read_tree<S: Source>(bits: &mut Bits<'_, S>) -> Result<Lut, Failure> {
    let bad = || damaged("its hunk map's Huffman tree is not a valid one");
    let mut lengths = [0u8; SYMBOLS];
    let mut node = 0;
    while node < SYMBOLS {
        let length = bits.read(4)? as u8;
        if length != 1 {
            lengths[node] = length;
            node += 1;
            continue;
        }
        let length = bits.read(4)? as u8;
        if length == 1 {
            lengths[node] = 1;
            node += 1;
            continue;
        }
        let repeat = bits.read(4)? as usize + 3;
        if node + repeat > SYMBOLS {
            return bad();
        }
        lengths[node..node + repeat].fill(length);
        node += repeat;
    }
    if lengths.iter().any(|l| *l > MAX_BITS) {
        return bad();
    }
    // Canonical codes, the longest first, as MAME assigns them.
    let mut start = [0u32; 33];
    let mut histogram = [0u32; 33];
    for &l in &lengths {
        histogram[usize::from(l)] += 1;
    }
    let mut current = 0u32;
    for length in (1..=32).rev() {
        let next = (current + histogram[length]) >> 1;
        if length != 1 && next * 2 != current + histogram[length] {
            return bad();
        }
        start[length] = current;
        current = next;
    }
    let mut lut: Lut = [(0, 0); 256];
    for (symbol, &length) in lengths.iter().enumerate() {
        if length == 0 {
            continue;
        }
        let code = start[usize::from(length)];
        start[usize::from(length)] += 1;
        let shift = MAX_BITS - length;
        let first = (code as usize) << shift;
        if first + (1 << shift) > lut.len() {
            return bad();
        }
        lut[first..first + (1 << shift)].fill((symbol as u8, length));
    }
    Ok(lut)
}

// ---------------------------------------------------------------------------------------------------------------------
// A version 5 compressed map.

/// Version 5's hunk types, as its compressed map codes them; 7 to 13 are runs and shorthands for the base ones.
mod v5 {
    pub const CODEC_3: u8 = 3;
    pub const NONE: u8 = 4;
    pub const SELF: u8 = 5;
    pub const PARENT: u8 = 6;
    pub const RLE_SMALL: u8 = 7;
    pub const RLE_LARGE: u8 = 8;
    pub const SELF_0: u8 = 9;
    pub const SELF_1: u8 = 10;
    pub const PARENT_SELF: u8 = 11;
    pub const PARENT_0: u8 = 12;
    pub const PARENT_1: u8 = 13;
}

/// Where a compressed map's decoder is: enough to carry on from here, a checkpoint's worth.
#[derive(Debug, Clone, Copy)]
pub struct State {
    types: u64,
    entries: u64,
    repeat: u32,
    last_type: u8,
    offset: u64,
    last_self: u64,
    last_parent: u64,
    hunk: u64,
}

/// What a version 5 compressed map's own header says, and where its two streams start.
#[derive(Clone)]
pub struct V5Params {
    base: u64,
    len: u64,
    lut: Lut,
    types_at: u64,
    entries_at: u64,
    first_offset: u64,
    crc: u16,
    length_bits: u8,
    self_bits: u8,
    parent_bits: u8,
    hunk_bytes: u32,
    unit_bytes: u32,
}

/// A cursor over a version 5 compressed map, one entry at a time.
pub struct V5Map<'s, S> {
    types: Bits<'s, S>,
    entries: Bits<'s, S>,
    state: State,
    params: V5Params,
    /// The map's CRC as it is decoded, for the cursor the pass walks with.
    crc: Option<Crc16>,
}

impl V5Params {
    /// Reads the map's header and tree at `offset` in `src`, and walks its types once to find where its entries
    /// start.
    pub fn read<S: Source>(
        src: &S,
        offset: u64,
        hunks: u64,
        hunk_bytes: u32,
        unit_bytes: u32,
    ) -> Result<V5Params, Failure> {
        let mut head = [0u8; 16];
        read_exact(src, &mut head, offset, false)?;
        let len = u64::from(u32::from_be_bytes(head[0..4].try_into().expect("4 bytes")));
        let first_offset =
            u64::from_be_bytes([0, 0, head[4], head[5], head[6], head[7], head[8], head[9]]);
        let crc = u16::from_be_bytes([head[10], head[11]]);
        let (length_bits, self_bits, parent_bits) = (head[12], head[13], head[14]);
        if length_bits > 32 || self_bits > 48 || parent_bits > 48 {
            return damaged("its hunk map's header gives its fields more bits than they can take");
        }
        let base = offset.saturating_add(16);
        let mut bits = Bits::new(src, base, len, 0);
        let lut = read_tree(&mut bits)?;
        let mut params = V5Params {
            base,
            len,
            lut,
            types_at: bits.pos,
            entries_at: 0,
            first_offset,
            crc,
            length_bits,
            self_bits,
            parent_bits,
            hunk_bytes,
            unit_bytes,
        };
        let mut walk = V5Map::new(src, &params, false);
        for _ in 0..hunks {
            walk.next_type()?;
        }
        params.entries_at = walk.types.pos;
        Ok(params)
    }

    /// The CRC the map records of its entries.
    pub fn crc(&self) -> u16 {
        self.crc
    }
}

impl<'s, S: Source> V5Map<'s, S> {
    /// A cursor at the map's first hunk, computing its CRC when `crc` says so.
    pub fn new(src: &'s S, params: &V5Params, crc: bool) -> Self {
        V5Map {
            types: Bits::new(src, params.base, params.len, params.types_at),
            entries: Bits::new(src, params.base, params.len, params.entries_at),
            state: State {
                types: params.types_at,
                entries: params.entries_at,
                repeat: 0,
                last_type: 0,
                offset: params.first_offset,
                last_self: 0,
                last_parent: 0,
                hunk: 0,
            },
            params: params.clone(),
            crc: crc.then(Crc16::new),
        }
    }

    /// Where the cursor is.
    pub fn checkpoint(&self) -> State {
        State {
            types: self.types.pos,
            entries: self.entries.pos,
            ..self.state
        }
    }

    /// Puts the cursor back where `state` says.
    pub fn restore(&mut self, state: State) {
        self.state = state;
        self.types.pos = state.types;
        self.entries.pos = state.entries;
    }

    /// The hunk the next entry is for.
    pub fn hunk(&self) -> u64 {
        self.state.hunk
    }

    /// The map's CRC of the entries decoded, when computed.
    pub fn crc(&self) -> Option<u16> {
        self.crc.map(Crc16::finish)
    }

    /// The next hunk's type, runs expanded, as MAME's `decompress_v5_map` reads them.
    fn next_type(&mut self) -> Result<u8, Failure> {
        if self.state.repeat > 0 {
            self.state.repeat -= 1;
            return Ok(self.state.last_type);
        }
        let lut = &self.params.lut;
        match self.types.symbol(lut)? {
            v5::RLE_SMALL => {
                self.state.repeat = 2 + u32::from(self.types.symbol(lut)?);
                Ok(self.state.last_type)
            }
            v5::RLE_LARGE => {
                let high = u32::from(self.types.symbol(lut)?);
                let low = u32::from(self.types.symbol(lut)?);
                self.state.repeat = 2 + 16 + (high << 4) + low;
                Ok(self.state.last_type)
            }
            t @ (0..=v5::PARENT | v5::SELF_0..=v5::PARENT_1) => {
                self.state.last_type = t;
                Ok(t)
            }
            t => damaged(format!(
                "its hunk map holds a hunk type it can't have ({t})"
            )),
        }
    }

    /// The next hunk's entry.
    pub fn next(&mut self) -> Result<Entry, Failure> {
        let t = self.next_type()?;
        let hunk = self.state.hunk;
        self.state.hunk += 1;
        let p = &self.params;
        let (mut kind, mut offset, mut length, mut crc) =
            (Kind::Raw, self.state.offset, 0u32, None);
        // The base type the map's CRC records it as.
        let mut base = t;
        match t {
            0..=v5::CODEC_3 => {
                length = self.entries.read(p.length_bits)? as u32;
                self.state.offset += u64::from(length);
                crc = Some(self.entries.read(16)? as u32);
                kind = Kind::Codec(t);
            }
            v5::NONE => {
                length = p.hunk_bytes;
                self.state.offset += u64::from(length);
                crc = Some(self.entries.read(16)? as u32);
            }
            v5::SELF => {
                offset = self.entries.read(p.self_bits)?;
                self.state.last_self = offset;
            }
            v5::PARENT => {
                offset = self.entries.read(p.parent_bits)?;
                self.state.last_parent = offset;
            }
            v5::SELF_0 | v5::SELF_1 => {
                if t == v5::SELF_1 {
                    self.state.last_self += 1;
                }
                offset = self.state.last_self;
                base = v5::SELF;
            }
            v5::PARENT_SELF => {
                let units = u64::from(p.unit_bytes.max(1));
                offset = hunk * u64::from(p.hunk_bytes) / units;
                self.state.last_parent = offset;
                base = v5::PARENT;
            }
            v5::PARENT_0 | v5::PARENT_1 => {
                if t == v5::PARENT_1 {
                    self.state.last_parent += u64::from(p.hunk_bytes / p.unit_bytes.max(1));
                }
                offset = self.state.last_parent;
                base = v5::PARENT;
            }
            _ => unreachable!("next_type gives base types and shorthands alone"),
        }
        match base {
            v5::SELF => kind = Kind::SelfRef(offset),
            v5::PARENT => kind = Kind::Parent,
            _ => {}
        }
        if let Some(sum) = self.crc.as_mut() {
            let mut raw = [0u8; 12];
            raw[0] = base;
            raw[1..4].copy_from_slice(&length.to_be_bytes()[1..4]);
            raw[4..10].copy_from_slice(&offset.to_be_bytes()[2..8]);
            raw[10..12].copy_from_slice(&(crc.unwrap_or(0) as u16).to_be_bytes());
            sum.update(&raw);
        }
        Ok(Entry {
            kind,
            offset,
            length,
            crc,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Fixed-size maps: version 5 uncompressed, 4 bytes a hunk, and version 4, 16 bytes a hunk.

/// Version 4's hunk types.
mod v4 {
    pub const COMPRESSED: u8 = 1;
    pub const UNCOMPRESSED: u8 = 2;
    pub const MINI: u8 = 3;
    pub const SELF: u8 = 4;
    pub const PARENT: u8 = 5;
    /// The flag of an entry that records no CRC.
    pub const NO_CRC: u8 = 0x10;
}

/// The entries a fixed map's window holds.
const FIXED_WINDOW: u64 = 4096;

/// A fixed-size map, read through a window of [`FIXED_WINDOW`] entries.
pub struct FixedMap<'s, S> {
    src: &'s S,
    base: u64,
    entry_bytes: usize,
    count: u64,
    hunk_bytes: u32,
    buf: Vec<u8>,
    first: u64,
    held: u64,
}

impl<'s, S: Source> FixedMap<'s, S> {
    /// Version 5's uncompressed map at `base`.
    pub fn v5(src: &'s S, base: u64, count: u64, hunk_bytes: u32) -> Self {
        FixedMap::new(src, base, 4, count, hunk_bytes)
    }

    /// Version 4's map at `base`.
    pub fn v4(src: &'s S, base: u64, count: u64, hunk_bytes: u32) -> Self {
        FixedMap::new(src, base, 16, count, hunk_bytes)
    }

    fn new(src: &'s S, base: u64, entry_bytes: usize, count: u64, hunk_bytes: u32) -> Self {
        FixedMap {
            src,
            base,
            entry_bytes,
            count,
            hunk_bytes,
            buf: vec![0; FIXED_WINDOW as usize * entry_bytes],
            first: 0,
            held: 0,
        }
    }

    /// Hunk `hunk`'s entry, through the window.
    pub fn entry(&mut self, hunk: u64) -> Result<Entry, Failure> {
        if hunk >= self.count {
            return damaged(format!("it refers to hunk {hunk}, past its last"));
        }
        if hunk < self.first || hunk >= self.first + self.held {
            let n = FIXED_WINDOW.min(self.count - hunk);
            let bytes = n as usize * self.entry_bytes;
            let at = self.base.saturating_add(hunk * self.entry_bytes as u64);
            read_exact(self.src, &mut self.buf[..bytes], at, false)?;
            self.first = hunk;
            self.held = n;
        }
        let i = (hunk - self.first) as usize * self.entry_bytes;
        let mut raw = [0u8; 16];
        raw[..self.entry_bytes].copy_from_slice(&self.buf[i..i + self.entry_bytes]);
        self.decode(&raw)
    }

    /// Hunk `hunk`'s entry, read where it is without moving the window: a reference's target.
    pub fn entry_aside(&self, hunk: u64) -> Result<Entry, Failure> {
        if hunk >= self.count {
            return damaged(format!("it refers to hunk {hunk}, past its last"));
        }
        let mut raw = [0u8; 16];
        let at = self.base.saturating_add(hunk * self.entry_bytes as u64);
        read_exact(self.src, &mut raw[..self.entry_bytes], at, false)?;
        self.decode(&raw)
    }

    fn decode(&self, raw: &[u8; 16]) -> Result<Entry, Failure> {
        if self.entry_bytes == 4 {
            let units = u64::from(u32::from_be_bytes(raw[0..4].try_into().expect("4 bytes")));
            return Ok(Entry {
                kind: if units == 0 { Kind::Zero } else { Kind::Raw },
                offset: units * u64::from(self.hunk_bytes),
                length: self.hunk_bytes,
                crc: None,
            });
        }
        let offset = u64::from_be_bytes(raw[0..8].try_into().expect("8 bytes"));
        let crc = u32::from_be_bytes(raw[8..12].try_into().expect("4 bytes"));
        let length = u32::from(u16::from_be_bytes([raw[12], raw[13]])) | u32::from(raw[14]) << 16;
        let flags = raw[15];
        let kind = match flags & 0x0f {
            v4::COMPRESSED => Kind::Codec(0),
            v4::UNCOMPRESSED => Kind::Raw,
            v4::MINI => Kind::Mini,
            v4::SELF => Kind::SelfRef(offset),
            v4::PARENT => Kind::Parent,
            t => {
                return damaged(format!(
                    "its hunk map holds a hunk type it can't have ({t})"
                ));
            }
        };
        let checked = matches!(kind, Kind::Codec(_) | Kind::Raw | Kind::Mini);
        Ok(Entry {
            kind,
            offset,
            // An uncompressed hunk is a hunk's bytes, whatever length it records, as MAME reads it.
            length: match kind {
                Kind::Raw => self.hunk_bytes,
                _ => length,
            },
            crc: (checked && flags & v4::NO_CRC == 0).then_some(crc),
        })
    }
}
