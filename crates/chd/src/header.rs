//! A CHD's header, version 4 or 5.

use std::io;

use crate::Source;

/// The bytes of a version 4 header.
pub const V4_LENGTH: usize = 108;
/// The bytes of a version 5 header.
pub const V5_LENGTH: usize = 124;

/// A version 4 header's flag for a CHD that needs a parent.
const V4_HAS_PARENT: u32 = 1;

/// What a CHD's header says of it. Only its tag, length and version are checked as it is read; whether the rest holds
/// together is for [`crate::Walker::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// 4 or 5.
    pub version: u32,
    /// The bytes its hunks expand to.
    pub logical_bytes: u64,
    /// The bytes of each hunk once expanded.
    pub hunk_bytes: u32,
    /// The bytes of each unit, a hard disk's sector or a CD's frame, as version 5 records it; version 4's hunk size.
    pub unit_bytes: u32,
    /// Its hunks: version 4 records how many, version 5 has as many as its logical bytes fill.
    pub hunk_count: u64,
    /// Its codecs: version 5's four tags, `zlib` and the like, 0 for none; version 4's one legacy number first.
    pub codecs: [u32; 4],
    /// Where its hunk map starts: version 5 records it, and version 4's follows its header.
    pub map_offset: u64,
    /// Where its first metadata entry is; 0 for none.
    pub meta_offset: u64,
    /// The SHA-1 of its raw data, the expanded hunks alone.
    pub raw_sha1: [u8; 20],
    /// The SHA-1 of its raw data and its checksummed metadata together: what a DAT lists it by.
    pub sha1: [u8; 20],
    /// The combined SHA-1 of the parent CHD a delta CHD needs; none for a self-contained CHD.
    pub parent_sha1: Option<[u8; 20]>,
}

impl Header {
    /// Whether its hunks are compressed: its map is then version 5's compressed map, or version 4's map of compressed
    /// hunks. An uncompressed version 5 CHD records no SHA-1.
    pub fn compressed(&self) -> bool {
        self.codecs[0] != 0
    }
}

/// Why a CHD's header can't be taken.
#[derive(Debug)]
pub enum Refusal {
    /// Its first bytes can't be read.
    Unread(io::Error),
    /// It is no CHD.
    NotChd,
    /// It is a CHD of this version, neither 4 nor 5.
    Version(u32),
    /// Its header is cut short, or its length isn't its version's.
    CutShort,
}

/// Reads the header of `src` from its first bytes, as much of them as a version 5 header takes and the file holds, an
/// older CHD's header being shorter. Its tag, length and version are checked; nothing past it is read.
pub fn read_header(src: &impl Source) -> Result<Header, Refusal> {
    let mut raw = [0u8; V5_LENGTH];
    let mut n = 0;
    while n < V5_LENGTH {
        match src.read_at(&mut raw[n..], n as u64) {
            Ok(0) => break,
            Ok(read) => n += read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Refusal::Unread(e)),
        }
    }
    if n < 16 || &raw[0..8] != b"MComprHD" {
        return Err(Refusal::NotChd);
    }
    let be32 = |at: usize| u32::from_be_bytes(raw[at..at + 4].try_into().expect("4 bytes"));
    let be64 = |at: usize| u64::from_be_bytes(raw[at..at + 8].try_into().expect("8 bytes"));
    let sha = |at: usize| -> [u8; 20] { raw[at..at + 20].try_into().expect("20 bytes") };
    let (length, version) = (be32(8) as usize, be32(12));
    let expected = match version {
        4 => V4_LENGTH,
        5 => V5_LENGTH,
        other => return Err(Refusal::Version(other)),
    };
    if length != expected || n < expected {
        return Err(Refusal::CutShort);
    }
    let some = |s: [u8; 20]| s.iter().any(|b| *b != 0).then_some(s);
    Ok(match version {
        4 => {
            let flags = be32(16);
            let hunk_bytes = be32(44);
            let parent = sha(68);
            Header {
                version,
                logical_bytes: be64(28),
                hunk_bytes,
                unit_bytes: hunk_bytes,
                hunk_count: u64::from(be32(24)),
                codecs: [be32(20), 0, 0, 0],
                map_offset: V4_LENGTH as u64,
                meta_offset: be64(36),
                raw_sha1: sha(88),
                sha1: sha(48),
                parent_sha1: match flags & V4_HAS_PARENT {
                    0 => some(parent),
                    _ => Some(parent),
                },
            }
        }
        _ => {
            let logical_bytes = be64(32);
            let hunk_bytes = be32(56);
            Header {
                version,
                logical_bytes,
                hunk_bytes,
                unit_bytes: be32(60),
                hunk_count: match hunk_bytes {
                    0 => 0,
                    h => logical_bytes.div_ceil(u64::from(h)),
                },
                codecs: [be32(16), be32(20), be32(24), be32(28)],
                map_offset: be64(40),
                meta_offset: be64(48),
                raw_sha1: sha(64),
                sha1: sha(84),
                parent_sha1: some(sha(104)),
            }
        }
    })
}
