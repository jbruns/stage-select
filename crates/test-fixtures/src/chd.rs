//! CHD writers for the tests of Stage Select's own CHD reader, which chdman, the oracle, checks: a version 4 CHD, which
//! chdman no longer makes, and a version 5 CHD whose compressed map holds millions of hunks that refer back, which it
//! would take chdman minutes to make. Each holds only what these tests need; chdman makes every other kind.

use sha1::{Digest, Sha1};

/// The tag of a hard disk's geometry metadata, which the overall SHA-1 covers.
const GDDD: &[u8; 4] = b"GDDD";
/// A metadata entry's flag for one the overall SHA-1 covers.
const CHECKSUMMED: u32 = 1 << 24;

/// The overall SHA-1 of a CHD whose raw data hashes to `raw` and whose one checksummed metadata entry is `meta`.
fn overall(raw: &[u8; 20], meta: &[u8]) -> [u8; 20] {
    let mut sha = Sha1::new();
    sha.update(raw);
    sha.update(GDDD);
    sha.update(Sha1::digest(meta));
    sha.finalize().into()
}

/// Hard disk metadata for `logical` bytes.
fn geometry(logical: u64) -> Vec<u8> {
    format!(
        "CYLS:{},HEADS:16,SECS:63,BPS:512\0",
        logical / (16 * 63 * 512)
    )
    .into_bytes()
}

/// A version 4 CHD of `raw`, a hard disk, in hunks of `hunk_bytes`, zlib-compressed, as MAME 0.145 and earlier made
/// one: each hunk compressed, stored as it is when that is no smaller, an 8-byte pattern repeated ("mini"), or the same
/// as an earlier hunk; each with its CRC32; and its geometry as metadata. Returns the file's bytes.
pub fn v4(raw: &[u8], hunk_bytes: u32) -> Vec<u8> {
    use std::io::Write;
    let hb = hunk_bytes as usize;
    let logical = raw.len() as u64;
    let hunks = raw.len().div_ceil(hb);
    let mut data = raw.to_vec();
    data.resize(hunks * hb, 0);
    let meta = geometry(logical);
    let (header_len, map_len) = (108usize, hunks * 16 + 16);
    let meta_at = (header_len + map_len) as u64;
    let data_at = meta_at + 16 + meta.len() as u64;
    let mut seen: std::collections::HashMap<&[u8], u64> = std::collections::HashMap::new();
    let (mut map, mut blob) = (Vec::new(), Vec::new());
    let mut entry = |offset: u64, crc: u32, length: usize, kind: u8| {
        map.extend_from_slice(&offset.to_be_bytes());
        map.extend_from_slice(&crc.to_be_bytes());
        map.extend_from_slice(&(length as u16).to_be_bytes());
        map.push((length >> 16) as u8);
        map.push(kind);
    };
    for h in 0..hunks {
        let d = &data[h * hb..(h + 1) * hb];
        let crc = crc32fast::hash(d);
        if let Some(&earlier) = seen.get(d) {
            entry(earlier, crc, 0, 4);
            continue;
        }
        seen.insert(d, h as u64);
        if d.chunks(8).all(|c| c == &d[..8]) {
            let pattern = u64::from_be_bytes(d[..8].try_into().unwrap());
            entry(pattern, crc, 0, 3);
            continue;
        }
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(d).unwrap();
        let z = z.finish().unwrap();
        let offset = data_at + blob.len() as u64;
        if z.len() < hb {
            entry(offset, crc, z.len(), 1);
            blob.extend_from_slice(&z);
        } else {
            entry(offset, crc, hb, 2);
            blob.extend_from_slice(d);
        }
    }
    let raw_sha1: [u8; 20] = Sha1::digest(raw).into();
    let mut out = Vec::new();
    out.extend_from_slice(b"MComprHD");
    for v in [header_len as u32, 4, 0, 1, hunks as u32] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&logical.to_be_bytes());
    out.extend_from_slice(&meta_at.to_be_bytes());
    out.extend_from_slice(&hunk_bytes.to_be_bytes());
    out.extend_from_slice(&overall(&raw_sha1, &meta));
    out.extend_from_slice(&[0; 20]);
    out.extend_from_slice(&raw_sha1);
    assert_eq!(out.len(), header_len);
    out.extend_from_slice(&map);
    out.extend_from_slice(b"EndOfListCookie\0");
    out.extend_from_slice(GDDD);
    out.extend_from_slice(&(CHECKSUMMED | meta.len() as u32).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&meta);
    out.extend_from_slice(&blob);
    out
}

/// One hunk of a version 5 CHD [`v5_references`] writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V5Hunk {
    /// Stored as it is.
    Stored(Vec<u8>),
    /// The same as this earlier hunk.
    SameAs(u64),
}

/// The CRC-16 a version 5 CHD records, CCITT's polynomial from 0xffff: `crc` carried on over `bytes`.
fn crc16_on(mut crc: u16, bytes: &[u8]) -> u16 {
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(bytes: &[u8]) -> u16 {
    crc16_on(0xffff, bytes)
}

/// Writes bits, most significant first.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    bits: u32,
}

impl BitWriter {
    fn write(&mut self, value: u64, n: u32) {
        for i in (0..n).rev() {
            if self.bits.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if value >> i & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }
}

/// A version 5 hard disk CHD of `hunks` hunks of `hunk_bytes`, its map compressed, as `hunk` gives each: stored hunks
/// uncompressed, and references written with the map's shorthands and runs as chdman writes them. Its header names
/// the zlib codec, which no hunk uses, so that its map is a compressed one. Returns the file's bytes; what it holds is
/// never more than the stored hunks and the map, however many hunks it has.
pub fn v5_references(hunks: u64, hunk_bytes: u32, hunk: impl Fn(u64) -> V5Hunk) -> Vec<u8> {
    const NONE: u64 = 4;
    const SELF: u64 = 5;
    const RLE_SMALL: u64 = 7;
    const RLE_LARGE: u64 = 8;
    const SELF_0: u64 = 9;
    const SELF_1: u64 = 10;
    let logical = hunks * u64::from(hunk_bytes);
    let self_bits = 64 - hunks.max(2).leading_zeros();
    // Stored hunks follow the header and the metadata; the map comes last.
    let meta = geometry(logical);
    let meta_at = 124u64;
    let data_at = meta_at + 16 + meta.len() as u64;
    let mut stored: Vec<Vec<u8>> = Vec::new();
    let mut where_stored: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    let mut raw_sha = Sha1::new();
    let mut map_crc = 0xffffu16;
    let mut types: Vec<u64> = Vec::new();
    let mut entries = BitWriter::default();
    let (mut last_self, mut offset) = (0u64, data_at);
    for h in 0..hunks {
        let mut raw = [0u8; 12];
        match hunk(h) {
            V5Hunk::Stored(bytes) => {
                assert_eq!(bytes.len(), hunk_bytes as usize);
                let crc = crc16(&bytes);
                raw_sha.update(&bytes);
                types.push(NONE);
                entries.write(u64::from(crc), 16);
                raw[0] = NONE as u8;
                raw[1..4].copy_from_slice(&hunk_bytes.to_be_bytes()[1..4]);
                raw[4..10].copy_from_slice(&offset.to_be_bytes()[2..8]);
                raw[10..12].copy_from_slice(&crc.to_be_bytes());
                offset += u64::from(hunk_bytes);
                where_stored.insert(h, stored.len());
                stored.push(bytes);
            }
            V5Hunk::SameAs(target) => {
                let i = *where_stored
                    .get(&target)
                    .expect("a reference is to a stored hunk before it");
                raw_sha.update(&stored[i]);
                if target == last_self {
                    types.push(SELF_0);
                } else if target == last_self + 1 {
                    types.push(SELF_1);
                } else {
                    types.push(SELF);
                    entries.write(target, self_bits);
                }
                last_self = target;
                raw[0] = SELF as u8;
                raw[4..10].copy_from_slice(&target.to_be_bytes()[2..8]);
            }
        }
        map_crc = crc16_on(map_crc, &raw);
    }
    // The types, Huffman-coded with every one of the 16 symbols 4 bits long, symbol i coded i, and run-length coded.
    let mut bits = BitWriter::default();
    // The tree: 4 bits for each node, written once and repeated 15 times.
    bits.write(1, 4);
    bits.write(4, 4);
    bits.write(13, 4);
    let mut i = 0;
    while i < types.len() {
        let t = types[i];
        let mut run = 1;
        while i + run < types.len() && types[i + run] == t {
            run += 1;
        }
        bits.write(t, 4);
        let mut more = run - 1;
        while more > 0 {
            if more >= 19 {
                let n = more.min(19 + 255);
                bits.write(RLE_LARGE, 4);
                bits.write(((n - 19) >> 4) as u64, 4);
                bits.write(((n - 19) & 15) as u64, 4);
                more -= n;
            } else if more >= 3 {
                bits.write(RLE_SMALL, 4);
                bits.write((more - 3) as u64, 4);
                more = 0;
            } else {
                bits.write(t, 4);
                more -= 1;
            }
        }
        i += run;
    }
    // The entries follow the types from the very next bit.
    for byte in entries.bytes.iter() {
        bits.write(u64::from(*byte), 8);
    }
    let map_bits = bits.bytes;
    let raw_sha1: [u8; 20] = raw_sha.finalize().into();
    let map_at = data_at + (stored.len() as u64) * u64::from(hunk_bytes);
    let mut out = Vec::new();
    out.extend_from_slice(b"MComprHD");
    out.extend_from_slice(&124u32.to_be_bytes());
    out.extend_from_slice(&5u32.to_be_bytes());
    out.extend_from_slice(b"zlib");
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(&logical.to_be_bytes());
    out.extend_from_slice(&map_at.to_be_bytes());
    out.extend_from_slice(&meta_at.to_be_bytes());
    out.extend_from_slice(&hunk_bytes.to_be_bytes());
    out.extend_from_slice(&hunk_bytes.to_be_bytes());
    out.extend_from_slice(&raw_sha1);
    out.extend_from_slice(&overall(&raw_sha1, &meta));
    out.extend_from_slice(&[0; 20]);
    assert_eq!(out.len(), 124);
    out.extend_from_slice(GDDD);
    out.extend_from_slice(&(CHECKSUMMED | meta.len() as u32).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&meta);
    for s in &stored {
        out.extend_from_slice(s);
    }
    assert_eq!(out.len() as u64, map_at);
    out.extend_from_slice(&(map_bits.len() as u32).to_be_bytes());
    out.extend_from_slice(&data_at.to_be_bytes()[2..8]);
    out.extend_from_slice(&map_crc.to_be_bytes());
    out.extend_from_slice(&[0, self_bits as u8, 0, 0]);
    out.extend_from_slice(&map_bits);
    out
}
