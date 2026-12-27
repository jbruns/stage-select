//! Stage Select's CHD reader (ADR 0035): proves a CHD of version 4 or 5 holds the data its header's SHA-1s say, as
//! `chdman verify` does, in a few MiB whatever its size.
//!
//! The header, the hunk map, the CRCs and the SHA-1s are this crate's; the codecs that expand a hunk are chd-rs's.
//! Every hunk is expanded and its CRC checked, a version 5 map's own CRC is checked, and the raw SHA-1 (of the expanded
//! hunks) and the overall SHA-1 (the raw one with the checksummed metadata) are computed and compared with the
//! header's.
//!
//! A version 5 compressed map is never expanded: it stays in the file and is decoded as the pass reaches each hunk,
//! with a checkpoint of the decoder's state every [`CHECKPOINT_EVERY`] hunks and a few expanded hunks kept for the
//! hunks that refer back to them. A version 5 uncompressed map, and a version 4 map, are read through a window. So
//! what a read holds doesn't grow with the hunk count, but for a checkpoint every few thousand hunks.
//!
//! A read is two halves, so that a caller can run them on two threads: a [`Walker`] reads the map and each hunk's
//! stored bytes, and a [`Digester`] expands each hunk, checks its CRC and hashes it. [`verify`] runs both on one. An
//! [`Expander`] may expand compressed hunks ahead of the digester, on more threads, which then only hashes them.
//!
//! A CD's, a GD-ROM's or a DVD's tracks are taken from the expanded hunks as they come, as [`cd`] says: what chdman's
//! `extractcd` or `extractdvd` would write, without a file written.

pub mod cd;
mod codecs;
mod crc16;
mod header;
pub mod make;
mod map;
mod walk;

pub use header::{Header, Refusal, read_header};
pub use walk::{Digester, Expander, Verified, Walker, Work};

use std::io;

/// How often the decoder of a version 5 compressed map keeps a checkpoint of its state, in hunks.
pub const CHECKPOINT_EVERY: u64 = 4096;

/// The largest hunk read, in bytes: the largest chdman makes, 1 MiB (a laserdisc's is under that). What a read holds
/// grows with its hunks, so a CHD of larger ones is refused, never read (#524).
pub const MAX_HUNK_BYTES: u32 = 1 << 20;

/// What a CHD is read from: a file, or whatever stands in for one. Reads are positional, so a read never moves a
/// cursor another one shares.
pub trait Source {
    /// Reads into `buf` from `offset`, as `pread` does: its header, its map and its metadata.
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize>;

    /// Reads a hunk's stored bytes into `buf` from `offset`: what its reader may meter as the payload it reads.
    fn read_hunk_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        self.read_at(buf, offset)
    }
}

#[cfg(unix)]
impl Source for std::fs::File {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(self, buf, offset)
    }
}

impl<S: Source + ?Sized> Source for &S {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        (**self).read_at(buf, offset)
    }

    fn read_hunk_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        (**self).read_hunk_at(buf, offset)
    }
}

/// Why a CHD isn't verified.
#[derive(Debug)]
pub enum Failure {
    /// Reading it failed, for a reason that says nothing of what it holds: reading it again may succeed.
    Io(io::Error),
    /// What it holds is damaged: a hunk or its map fails its CRC, a codec can't expand a hunk, or its structure is
    /// broken or cut short.
    Damaged(String),
    /// It is a CHD this reader doesn't read: one that needs a parent CHD, or one compressed with a codec it doesn't
    /// know. Never guessed at.
    Unsupported(String),
    /// Its header records no SHA-1, as an uncompressed CHD's doesn't: there is nothing to verify it against.
    NoSha1,
    /// Every hunk was read, and what it holds doesn't hash to a SHA-1 its header records.
    Mismatch(String),
    /// The read was stopped before it was done.
    Cancelled,
}

impl Failure {
    /// Why it isn't verified, as a clause about the file: "its CHD ...", or for a mismatch "its data ...".
    pub fn why(&self) -> String {
        match self {
            Failure::Io(e) => format!("its CHD can't be read: {e}"),
            Failure::Damaged(why) => format!("its CHD is damaged: {why}"),
            Failure::Unsupported(why) => format!("its CHD can't be read: {why}"),
            Failure::NoSha1 => {
                "its CHD header records no SHA-1, as an uncompressed CHD's doesn't, so there is \
                                nothing to verify its data against"
                    .into()
            }
            Failure::Mismatch(why) => why.clone(),
            Failure::Cancelled => "its CHD's read was stopped before it was done".into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why())
    }
}

impl std::error::Error for Failure {}

/// A damaged CHD, and why.
pub(crate) fn damaged<T>(why: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Damaged(why.into()))
}

/// Reads exactly `buf.len()` bytes of `src` from `offset`, a hunk's stored bytes when `hunk` says so: a file that ends
/// first is damaged, and so is a place past the end any file can have, which the system would refuse to read.
pub(crate) fn read_exact(
    src: &impl Source,
    buf: &mut [u8],
    mut offset: u64,
    hunk: bool,
) -> Result<(), Failure> {
    if offset
        .checked_add(buf.len() as u64)
        .is_none_or(|end| end > i64::MAX as u64)
    {
        return damaged("it records data past the end any file can have");
    }
    let mut done = 0;
    while done < buf.len() {
        let read = match hunk {
            true => src.read_hunk_at(&mut buf[done..], offset),
            false => src.read_at(&mut buf[done..], offset),
        };
        match read {
            Ok(0) => return damaged("it ends before the data its header and map say it holds"),
            Ok(n) => {
                done += n;
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(Failure::Io(e)),
        }
    }
    Ok(())
}

/// Verifies the CHD `src`, whose header is `header`, on this thread: every hunk read, expanded, checked against its CRC
/// and hashed, as [`Walker`] and [`Digester`] say. `cancelled` is asked before each hunk, and `hashed` told the bytes
/// each hunk added to the raw SHA-1.
pub fn verify<S: Source>(
    src: &S,
    header: &Header,
    cancelled: &dyn Fn() -> bool,
    hashed: &mut dyn FnMut(u64),
) -> Result<Verified, Failure> {
    let mut walker = Walker::new(src, header)?;
    let mut digester = Digester::new(header)?;
    loop {
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        let Some(work) = walker.next()? else { break };
        hashed(digester.digest(work)?);
    }
    walker.finish(digester.finish())
}
