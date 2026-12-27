//! CHD writers for the tests of Stage Select's own CHD reader, which chdman, the oracle, checks: a version 4 CHD, which
//! chdman no longer makes, and a version 5 CHD whose compressed map holds millions of hunks that refer back, which it
//! would take chdman minutes to make. Each holds only what these tests need; in the reader's oracle tests chdman makes
//! every other kind, from the synthetic hard disk, CD and laserdisc images here. Beside them, [`raw_chd`] writes a raw
//! CHD with chd-rs's writer for the tests of Disks, which need no chdman, and [`chdman`] finds the oracle.

use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

/// chdman, the oracle the CHD tests check Stage Select's own CHDs and reader against (ADR 0013): `CHDMAN`, else
/// `chdman` on the `PATH`. Stage Select itself never runs it. `None` where it is missing, outside CI; in CI, where
/// `CI` is set, a missing chdman is a failure.
pub fn chdman() -> Option<PathBuf> {
    let found = std::env::var_os("CHDMAN")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|dir| dir.join("chdman"))
                .find(|p| p.is_file())
        });
    match found {
        Some(path) if path.is_file() => Some(path),
        found if std::env::var_os("CI").is_some() => {
            panic!("CI runs these tests with chdman: {found:?}")
        }
        _ => {
            eprintln!("skipped: chdman isn't here; set CHDMAN to run this test");
            None
        }
    }
}

/// How [`raw_chd`] stores its hunks.
pub enum Stored<'a> {
    /// Compressed with chdman's default codecs for a raw image: LZMA, Deflate, Huffman and FLAC.
    Compressed,
    /// Uncompressed.
    Uncompressed,
    /// Compressed, against the CHD at this path as its parent: a delta CHD.
    Delta(&'a Path),
}

/// Writes at `path` a raw CHD of `raw`, in hunks of 4096 bytes and units of 512, as `chdman createraw -hs 4096 -us 512`
/// does, with chd-rs's writer; returns its header's SHA-1, of its data and metadata, as hex.
pub fn raw_chd(path: &Path, raw: &[u8], stored: Stored<'_>) -> String {
    use chd::write::{ChdWriteOptions, ChdWriter};
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    let out = std::io::BufWriter::new(std::fs::File::create_new(path).unwrap());
    let mut writer = match stored {
        Stored::Compressed => ChdWriter::new(out, ChdWriteOptions::raw(512)),
        Stored::Uncompressed => ChdWriter::new(out, ChdWriteOptions::new(4096, 512)),
        Stored::Delta(parent) => {
            let file = std::io::BufReader::new(std::fs::File::open(parent).unwrap());
            let mut parent = chd::Chd::open(file, None).unwrap();
            ChdWriter::with_parent(out, ChdWriteOptions::raw(512), &mut parent)
        }
    }
    .unwrap();
    std::io::Write::write_all(&mut writer, raw).unwrap();
    let mut out = writer.finish().unwrap();
    std::io::Write::flush(&mut out).unwrap();
    out.get_ref().sync_all().unwrap();
    stage_select_engine::chd::header(&std::fs::File::open(path).unwrap())
        .unwrap()
        .sha1
}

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
    /// Stored compressed with the header's zlib codec, as chdman's Deflate: these bytes, which must compress smaller
    /// than a hunk.
    Deflated(Vec<u8>),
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
/// the zlib codec, which only [`V5Hunk::Deflated`] hunks use, so that its map is a compressed one. Returns the file's
/// bytes; what it holds is never more than the stored hunks and the map, however many hunks it has.
pub fn v5_references(hunks: u64, hunk_bytes: u32, hunk: impl Fn(u64) -> V5Hunk) -> Vec<u8> {
    const CODEC_0: u64 = 0;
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
    // Each stored hunk's bytes in the file, and as it expands.
    let mut stored: Vec<Vec<u8>> = Vec::new();
    let mut expanded: Vec<Vec<u8>> = Vec::new();
    let mut where_stored: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    // A deflated hunk's length takes as many bits as a hunk's; with none, the map has no lengths.
    let length_bits = match (0..hunks).any(|h| matches!(hunk(h), V5Hunk::Deflated(_))) {
        true => 32 - hunk_bytes.leading_zeros(),
        false => 0,
    };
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
                stored.push(bytes.clone());
                expanded.push(bytes);
            }
            V5Hunk::Deflated(bytes) => {
                assert_eq!(bytes.len(), hunk_bytes as usize);
                let crc = crc16(&bytes);
                raw_sha.update(&bytes);
                let mut deflate =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut deflate, &bytes).unwrap();
                let deflated = deflate.finish().unwrap();
                assert!(deflated.len() < hunk_bytes as usize, "it compresses");
                types.push(CODEC_0);
                entries.write(deflated.len() as u64, length_bits);
                entries.write(u64::from(crc), 16);
                raw[0] = CODEC_0 as u8;
                raw[1..4].copy_from_slice(&(deflated.len() as u32).to_be_bytes()[1..4]);
                raw[4..10].copy_from_slice(&offset.to_be_bytes()[2..8]);
                raw[10..12].copy_from_slice(&crc.to_be_bytes());
                offset += deflated.len() as u64;
                where_stored.insert(h, stored.len());
                stored.push(deflated);
                expanded.push(bytes);
            }
            V5Hunk::SameAs(target) => {
                let i = *where_stored
                    .get(&target)
                    .expect("a reference is to a stored hunk before it");
                raw_sha.update(&expanded[i]);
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
    let map_at = data_at + stored.iter().map(|s| s.len() as u64).sum::<u64>();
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
    out.extend_from_slice(&[length_bits as u8, self_bits as u8, 0, 0]);
    out.extend_from_slice(&map_bits);
    out
}

/// `len` bytes of deterministic noise from `seed`.
pub fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The hunk size of the hard disk images, a sector's: small, so that an image of a few MiB has more hunks than one
/// checkpoint of the map covers.
pub const SECTOR: usize = 512;

/// A hard disk image of `sectors` sectors: zeros, 20 distinct sectors each first seen past the map's first checkpoint
/// and then repeated in turn, more than the reader keeps, so that each repeat is found from a checkpoint; noise; text;
/// and 16-bit audio, which FLAC compresses.
pub fn hard_disk(sectors: usize) -> Vec<u8> {
    let mut image = vec![0u8; sectors * SECTOR];
    let mut put = |sector: usize, bytes: &[u8]| {
        image[sector * SECTOR..(sector + 1) * SECTOR].copy_from_slice(bytes);
    };
    let distinct: Vec<Vec<u8>> = (0..20).map(|i| noise(100 + i, SECTOR)).collect();
    for (i, d) in distinct.iter().enumerate() {
        put(4100 + i, d);
    }
    for k in 0..400 {
        put(4200 + k, &distinct[k % distinct.len()]);
    }
    for k in 0..300 {
        put(10 + k * 7, &noise(k as u64, SECTOR));
    }
    let text: Vec<u8> = b"stage select reads its own hunks "
        .iter()
        .copied()
        .cycle()
        .take(SECTOR)
        .collect();
    for k in 0..200 {
        let mut t = text.clone();
        t[k % SECTOR] = k as u8;
        put(2500 + k, &t);
    }
    for k in 0..256 {
        let samples: Vec<u8> = (0..SECTOR / 4)
            .flat_map(|n| {
                let x = ((k * SECTOR / 4 + n) as f64 / 17.0).sin();
                let l = (x * 9000.0) as i16;
                let r = (x * 5000.0) as i16;
                [l.to_le_bytes(), r.to_le_bytes()].concat()
            })
            .collect();
        put(3000 + k, &samples);
    }
    image
}

/// A CD of a data track of `data` frames and an audio track of `audio`, as a cue sheet and one `.bin` per track.
pub fn cd(dir: &Path, data: usize, audio: usize) {
    let mut bin = Vec::new();
    for i in 0..data {
        let frame = match i % 5 {
            0 => noise(i as u64, 2352),
            1 | 2 => vec![0; 2352],
            3 => b"stage select "
                .iter()
                .copied()
                .cycle()
                .take(2352)
                .collect(),
            _ => vec![(i % 5) as u8; 2352],
        };
        bin.extend_from_slice(&frame);
    }
    std::fs::write(dir.join("t1.bin"), &bin).unwrap();
    let mut wav = Vec::new();
    for n in 0..audio * 588 {
        let l = (9000.0 * (n as f64 / 23.0).sin()) as i16;
        let r = (7000.0 * (n as f64 / 31.0).sin()) as i16;
        wav.extend_from_slice(&l.to_le_bytes());
        wav.extend_from_slice(&r.to_le_bytes());
    }
    std::fs::write(dir.join("t2.bin"), &wav).unwrap();
    std::fs::write(
        dir.join("cd.cue"),
        "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"t2.bin\" BINARY\n  TRACK 02 \
         AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
    )
    .unwrap();
}

/// An uncompressed AVI of `frames` frames of `width` by `height` YUY2 video, with 16-bit stereo audio at 48 kHz, 30
/// frames a second: what chdman's `createld` takes for a laserdisc.
pub fn avi(width: u32, height: u32, frames: u32) -> Vec<u8> {
    const RATE: u32 = 48_000;
    const FPS: u32 = 30;
    let per_frame = RATE / FPS;
    let chunk = |tag: &[u8], data: &[u8]| {
        let mut c = tag.to_vec();
        c.extend_from_slice(&(data.len() as u32).to_le_bytes());
        c.extend_from_slice(data);
        if data.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let list = |tag: &[u8], data: &[u8]| {
        let mut c = b"LIST".to_vec();
        c.extend_from_slice(&(data.len() as u32 + 4).to_le_bytes());
        c.extend_from_slice(tag);
        c.extend_from_slice(data);
        c
    };
    let le32 = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    let frame_bytes = width * height * 2;
    let avih = le32(&[
        1_000_000 / FPS,
        0,
        0,
        0x10,
        frames,
        0,
        2,
        0,
        width,
        height,
        0,
        0,
        0,
        0,
    ]);
    let strh = |kind: &[u8], handler: &[u8], rate: u32, length: u32, size: u32, align: u16| {
        let mut h = kind.to_vec();
        h.extend_from_slice(handler);
        h.extend(le32(&[0]));
        h.extend([0u8; 4]);
        h.extend(le32(&[0, 1, rate, 0, length, size, u32::MAX]));
        h.extend((align as u32).to_le_bytes());
        h.extend([0u8; 8]);
        h
    };
    let mut vstrf = le32(&[40, width, height]);
    vstrf.extend(1u16.to_le_bytes());
    vstrf.extend(16u16.to_le_bytes());
    vstrf.extend(b"YUY2");
    vstrf.extend(le32(&[frame_bytes, 0, 0, 0, 0]));
    let mut astrf = Vec::new();
    astrf.extend(1u16.to_le_bytes());
    astrf.extend(2u16.to_le_bytes());
    astrf.extend(le32(&[RATE, RATE * 4]));
    astrf.extend(4u16.to_le_bytes());
    astrf.extend(16u16.to_le_bytes());
    let vstrl = [
        chunk(
            b"strh",
            &strh(b"vids", b"YUY2", FPS, frames, frame_bytes, 0),
        ),
        chunk(b"strf", &vstrf),
    ]
    .concat();
    let astrl = [
        chunk(
            b"strh",
            &strh(b"auds", &[0; 4], RATE, frames * per_frame, per_frame * 4, 4),
        ),
        chunk(b"strf", &astrf),
    ]
    .concat();
    let hdrl = list(
        b"hdrl",
        &[
            chunk(b"avih", &avih),
            list(b"strl", &vstrl),
            list(b"strl", &astrl),
        ]
        .concat(),
    );
    let (mut movi, mut idx, mut at) = (Vec::new(), Vec::new(), 4u32);
    for f in 0..frames {
        let video: Vec<u8> = (0..height)
            .flat_map(|y| (0..width * 2).map(move |x| ((x / 16 + y / 8 + f) & 3) as u8 | 0x80))
            .collect();
        let audio: Vec<u8> = (0..per_frame)
            .flat_map(|i| {
                let n = (f * per_frame + i) as f64;
                let l = (8000.0 * (n / 9.0).sin()) as i16;
                let r = (6000.0 * (n / 13.0).sin()) as i16;
                [l.to_le_bytes(), r.to_le_bytes()].concat()
            })
            .collect();
        for (tag, data) in [(b"00dc", video), (b"01wb", audio)] {
            idx.extend_from_slice(tag);
            idx.extend(le32(&[0x10, at, data.len() as u32]));
            let c = chunk(tag, &data);
            at += c.len() as u32;
            movi.extend(c);
        }
    }
    let body = [
        b"AVI ".to_vec(),
        hdrl,
        list(b"movi", &movi),
        chunk(b"idx1", &idx),
    ]
    .concat();
    [
        b"RIFF".to_vec(),
        (body.len() as u32).to_le_bytes().to_vec(),
        body,
    ]
    .concat()
}
