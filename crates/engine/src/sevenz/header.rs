//! A 7z's next header, walked before `sevenz-rust2` parses it.
//!
//! `sevenz-rust2` bounds the counts a header declares only by the header's length, and allocates for them before
//! anything else checks them: a few MiB of header listing millions of entries would allocate hundreds of MiB. This
//! walk reads the header in the same grammar, byte for byte, as far as the files' count, allocating nothing per
//! entry, and stops at the first count past the limit, so that the crate only ever parses a header whose counts are
//! within it. It also reads the streams of an encoded header, so that the header is decoded here, within the
//! dictionary limit, rather than by the crate. And it reads the files' properties as the crate does, refusing a name
//! longer than a path: the crate holds the longest name twice while it parses it, as UTF-16 and as UTF-8.

pub(super) const K_HEADER: u8 = 0x01;
const K_END: u8 = 0x00;
const K_ARCHIVE_PROPERTIES: u8 = 0x02;
const K_ADDITIONAL_STREAMS_INFO: u8 = 0x03;
const K_MAIN_STREAMS_INFO: u8 = 0x04;
const K_FILES_INFO: u8 = 0x05;
const K_PACK_INFO: u8 = 0x06;
const K_UNPACK_INFO: u8 = 0x07;
const K_SUB_STREAMS_INFO: u8 = 0x08;
const K_SIZE: u8 = 0x09;
const K_CRC: u8 = 0x0A;
const K_FOLDER: u8 = 0x0B;
const K_CODERS_UNPACK_SIZE: u8 = 0x0C;
const K_NUM_UNPACK_STREAM: u8 = 0x0D;
pub(super) const K_ENCODED_HEADER: u8 = 0x17;
const K_EMPTY_STREAM: u8 = 0x0E;
const K_EMPTY_FILE: u8 = 0x0F;
const K_ANTI: u8 = 0x10;
const K_NAME: u8 = 0x11;
const K_C_TIME: u8 = 0x12;
const K_A_TIME: u8 = 0x13;
const K_M_TIME: u8 = 0x14;
const K_WIN_ATTRIBUTES: u8 = 0x15;
const K_START_POS: u8 = 0x18;

/// The longest name an entry may have, in UTF-8 bytes: 4096, Linux's `PATH_MAX`, which counts a path's terminating
/// NUL, so that no path is so long. A longer name could be written nowhere, even before it is joined under a folder,
/// and match no ROM. Not the 255 bytes of one component: a member's name holds its folders too.
pub(super) const NAME_MAX: u64 = 4096;

/// The most coders one block may chain: four, as BCJ2's, the largest a 7z writer chains.
const CODERS_MAX: u64 = 4;
/// The most input streams one block's coders may take together: BCJ2's four, and one each for the others.
const IN_STREAMS_MAX: u64 = 8;

/// Why a header is not handed to the crate.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    /// It does not parse.
    Damaged(String),
    /// It lists more entries of some kind than an archive is read with.
    TooMany(u64),
    /// It names an entry this many UTF-8 bytes long, more than [`NAME_MAX`].
    NameTooLong(u64),
}

fn damaged<T>(what: &str) -> Result<T, Fault> {
    Err(Fault::Damaged(what.to_string()))
}

/// One coder of a block.
#[derive(Debug)]
pub(super) struct Coder<'h> {
    pub id: &'h [u8],
    pub props: &'h [u8],
    pub simple: bool,
}

/// One block (a folder, in 7z's own terms) of coders.
#[derive(Debug)]
pub(super) struct Folder<'h> {
    pub coders: Vec<Coder<'h>>,
    /// One size per coder's output.
    pub unpack: Vec<u64>,
    pub crc: Option<u32>,
}

/// A streams info: where its packed streams are, and the blocks they decode in.
#[derive(Debug, Default)]
pub(super) struct Streams<'h> {
    pub pack_pos: u64,
    pub pack_sizes: Vec<u64>,
    pub folders: Vec<Folder<'h>>,
}

/// What a plain header lists, each count no more than the limit it was walked with.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Counts {
    pub files: usize,
    pub folders: usize,
}

/// Reads a header as `sevenz-rust2` does.
pub(super) struct Cursor<'h> {
    bytes: &'h [u8],
    at: usize,
}

impl<'h> Cursor<'h> {
    pub fn new(bytes: &'h [u8]) -> Cursor<'h> {
        Cursor { bytes, at: 0 }
    }

    pub fn byte(&mut self) -> Result<u8, Fault> {
        let b = *self
            .bytes
            .get(self.at)
            .ok_or_else(|| Fault::Damaged("its header ends early".into()))?;
        self.at += 1;
        Ok(b)
    }

    /// How many bytes are left to read.
    fn left(&self) -> u64 {
        (self.bytes.len() - self.at) as u64
    }

    fn take(&mut self, n: u64) -> Result<&'h [u8], Fault> {
        let left = (self.bytes.len() - self.at) as u64;
        if n > left {
            return damaged("its header ends early");
        }
        let taken = &self.bytes[self.at..self.at + n as usize];
        self.at += n as usize;
        Ok(taken)
    }

    /// A 7z number: the leading one bits of the first byte count the bytes after it.
    fn number(&mut self) -> Result<u64, Fault> {
        let first = u64::from(self.byte()?);
        let mut mask = 0x80;
        let mut value = 0;
        for i in 0..8 {
            if first & mask == 0 {
                return Ok(value | ((first & (mask - 1)) << (8 * i)));
            }
            value |= u64::from(self.byte()?) << (8 * i);
            mask >>= 1;
        }
        Ok(value)
    }

    fn u32(&mut self) -> Result<u32, Fault> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

fn counted(n: u64, limit: usize) -> Result<usize, Fault> {
    if n > limit as u64 {
        return Err(Fault::TooMany(n));
    }
    Ok(n as usize)
}

/// Reads `n` digests, `n` no more than the limit: whether each is defined, then each defined one.
fn digests(c: &mut Cursor, n: usize) -> Result<Vec<Option<u32>>, Fault> {
    let all = c.byte()? != 0;
    let mut defined = Vec::with_capacity(n);
    let mut bits = 0;
    for i in 0..n {
        if all {
            defined.push(true);
            continue;
        }
        if i % 8 == 0 {
            bits = c.byte()?;
        }
        defined.push(bits & (0x80 >> (i % 8)) != 0);
    }
    defined
        .into_iter()
        .map(|d| if d { c.u32().map(Some) } else { Ok(None) })
        .collect()
}

fn folder<'h>(c: &mut Cursor<'h>) -> Result<Folder<'h>, Fault> {
    let count = c.number()?;
    if count > CODERS_MAX {
        return damaged(&format!(
            "a block chains {count} coders, more than the {CODERS_MAX} read"
        ));
    }
    let mut coders = Vec::with_capacity(count as usize);
    let (mut ins, mut outs) = (0u64, 0u64);
    for _ in 0..count {
        let flags = c.byte()?;
        let id = c.take(u64::from(flags & 0x0F))?;
        let simple = flags & 0x10 == 0;
        if simple {
            ins += 1;
        } else {
            ins = ins.saturating_add(c.number()?);
            if c.number()? != 1 {
                return damaged("a coder has other than one output");
            }
        }
        outs += 1;
        if ins > IN_STREAMS_MAX {
            return damaged(&format!(
                "a block takes more than the {IN_STREAMS_MAX} input streams read"
            ));
        }
        let props = if flags & 0x20 != 0 {
            let size = c.number()?;
            c.take(size)?
        } else {
            &[]
        };
        if flags & 0x80 != 0 {
            return damaged("a coder lists alternative methods");
        }
        coders.push(Coder { id, props, simple });
    }
    if outs == 0 {
        return damaged("a block has no coders");
    }
    let bind_pairs = outs - 1;
    for _ in 0..bind_pairs {
        c.number()?;
        c.number()?;
    }
    let packed = ins
        .checked_sub(bind_pairs)
        .filter(|&p| p > 0)
        .ok_or_else(|| Fault::Damaged("a block has no packed streams".into()))?;
    if packed > 1 {
        for _ in 0..packed {
            c.number()?;
        }
    }
    Ok(Folder {
        coders,
        unpack: Vec::with_capacity(outs as usize),
        crc: None,
    })
}

/// Reads a streams info, after its own marker, to its end, refusing any count past `limit`.
pub(super) fn streams<'h>(c: &mut Cursor<'h>, limit: usize) -> Result<Streams<'h>, Fault> {
    let mut s = Streams::default();
    let mut nid = c.byte()?;
    if nid == K_PACK_INFO {
        s.pack_pos = c.number()?;
        let n = counted(c.number()?, limit)?;
        nid = c.byte()?;
        if nid == K_SIZE {
            for _ in 0..n {
                s.pack_sizes.push(c.number()?);
            }
            nid = c.byte()?;
        }
        if nid == K_CRC {
            digests(c, n)?;
            nid = c.byte()?;
        }
        if nid != K_END {
            return damaged("its pack info is not terminated");
        }
        nid = c.byte()?;
    }
    if nid == K_UNPACK_INFO {
        if c.byte()? != K_FOLDER {
            return damaged("its unpack info lists no blocks");
        }
        let n = counted(c.number()?, limit)?;
        if c.byte()? != 0 {
            return damaged("its blocks are stored elsewhere");
        }
        for _ in 0..n {
            s.folders.push(folder(c)?);
        }
        if c.byte()? != K_CODERS_UNPACK_SIZE {
            return damaged("its blocks' sizes are missing");
        }
        for f in &mut s.folders {
            for _ in 0..f.coders.len() {
                f.unpack.push(c.number()?);
            }
        }
        nid = c.byte()?;
        if nid == K_CRC {
            for (f, crc) in s.folders.iter_mut().zip(digests(c, n)?) {
                f.crc = crc;
            }
            nid = c.byte()?;
        }
        if nid != K_END {
            return damaged("its unpack info is not terminated");
        }
        nid = c.byte()?;
    }
    if nid == K_SUB_STREAMS_INFO {
        let mut streams = vec![1u64; s.folders.len()];
        nid = c.byte()?;
        if nid == K_NUM_UNPACK_STREAM {
            let mut total = 0u64;
            for k in &mut streams {
                *k = c.number()?;
                total = total.saturating_add(*k);
                counted(total, limit)?;
            }
            nid = c.byte()?;
        }
        if nid == K_SIZE {
            for &k in &streams {
                for _ in 1..k {
                    c.number()?;
                }
            }
            nid = c.byte()?;
        }
        let num_digests: u64 = s
            .folders
            .iter()
            .zip(&streams)
            .filter(|(f, k)| **k != 1 || f.crc.is_none())
            .map(|(_, k)| k)
            .sum();
        if nid == K_CRC {
            digests(c, num_digests as usize)?;
            nid = c.byte()?;
        }
        if nid != K_END {
            return damaged("its substreams info is not terminated");
        }
        nid = c.byte()?;
    }
    if nid != K_END {
        return damaged("its streams info is not terminated");
    }
    Ok(s)
}

/// Walks a plain header, from its marker, as far as its count of files, refusing any count past `limit`.
pub(super) fn counts(header: &[u8], limit: usize) -> Result<Counts, Fault> {
    let mut c = Cursor::new(header);
    if c.byte()? != K_HEADER {
        return damaged("it has no header");
    }
    let mut nid = c.byte()?;
    if nid == K_ARCHIVE_PROPERTIES {
        nid = c.byte()?;
        while nid != K_END {
            let size = c.number()?;
            c.take(size)?;
            nid = c.byte()?;
        }
        nid = c.byte()?;
    }
    if nid == K_ADDITIONAL_STREAMS_INFO {
        return damaged("it has additional streams");
    }
    let mut folders = 0;
    if nid == K_MAIN_STREAMS_INFO {
        folders = streams(&mut c, limit)?.folders.len();
        nid = c.byte()?;
    }
    let files = if nid == K_FILES_INFO {
        let files = counted(c.number()?, limit)?;
        // Whatever else the walk can't read, the crate refuses as it parses it.
        if let Err(Fault::NameTooLong(n)) = names_within_a_path(&mut c, files) {
            return Err(Fault::NameTooLong(n));
        }
        files
    } else {
        0
    };
    Ok(Counts { files, folders })
}

/// Walks the properties of `files` files as the crate reads them, byte for byte, refusing a name longer than
/// [`NAME_MAX`] once decoded. Stops at the first property the crate refuses.
fn names_within_a_path(c: &mut Cursor, files: usize) -> Result<(), Fault> {
    let bits = |c: &mut Cursor, n: usize| -> Result<usize, Fault> {
        let bytes = c.take(n.div_ceil(8) as u64)?;
        let set: u32 = bytes.iter().map(|b| b.count_ones()).sum();
        // The bits past the n'th of the last byte are read but not set.
        let past = (8 - n % 8) % 8;
        let unset = bytes
            .last()
            .map_or(0, |b| (b & ((1u16 << past) - 1) as u8).count_ones());
        Ok((set - unset) as usize)
    };
    let all_or_bits = |c: &mut Cursor, n: usize| -> Result<usize, Fault> {
        if c.byte()? != 0 { Ok(n) } else { bits(c, n) }
    };
    let mut streamless = None;
    loop {
        let property = c.byte()?;
        if property == K_END {
            return Ok(());
        }
        let size = c.number()?;
        match property {
            K_EMPTY_STREAM => streamless = Some(bits(c, files)?),
            K_EMPTY_FILE | K_ANTI => {
                let n = streamless.ok_or_else(|| Fault::Damaged("no empty streams".into()))?;
                bits(c, n)?;
            }
            K_NAME => {
                if c.byte()? != 0 || size == 0 || (size - 1) % 2 != 0 {
                    return damaged("its names are not read");
                }
                // Names declared past the header's end the crate still reads, until the header ends.
                let read = (size - 1).min(c.left()) & !1;
                longest_name(c.take(read)?)?;
                if read < size - 1 {
                    return damaged("its names run past its end");
                }
            }
            K_C_TIME | K_A_TIME | K_M_TIME | K_WIN_ATTRIBUTES => {
                let defined = all_or_bits(c, files)? as u64;
                if c.byte()? != 0 {
                    return damaged("its times are external");
                }
                let each = if property == K_WIN_ATTRIBUTES { 4 } else { 8 };
                c.take(defined * each)?;
            }
            K_START_POS => return damaged("it has start positions"),
            _ => {
                c.take(size)?;
            }
        }
    }
}

/// Refuses `names`, NUL-terminated UTF-16LE names as the crate reads them, if one is longer than [`NAME_MAX`] in UTF-8.
/// Allocates nothing.
fn longest_name(names: &[u8]) -> Result<(), Fault> {
    let units = names
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&u| u16::from_le_bytes(u));
    let mut len = 0u64;
    // A lone surrogate, which the crate refuses, counts as three bytes, as its replacement would.
    for c in char::decode_utf16(units).chain([Ok('\0')]) {
        match c {
            Ok('\0') if len > NAME_MAX => return Err(Fault::NameTooLong(len)),
            Ok('\0') => len = 0,
            c => len += c.map_or(3, |c| c.len_utf8() as u64),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_past_the_limit_is_refused_wherever_the_header_lists_it() {
        let pack_streams = [K_HEADER, K_MAIN_STREAMS_INFO, K_PACK_INFO, 0x00, 0x83, 0xE8];
        assert_eq!(counts(&pack_streams, 999), Err(Fault::TooMany(1000)));
        let folders = [K_HEADER, K_MAIN_STREAMS_INFO, K_UNPACK_INFO, K_FOLDER, 0x02];
        assert_eq!(counts(&folders, 1), Err(Fault::TooMany(2)));
        // One block of one COPY coder, unpacking to 5 bytes, split into 5000 substreams.
        let substreams = [
            K_HEADER,
            K_MAIN_STREAMS_INFO,
            K_UNPACK_INFO,
            K_FOLDER,
            0x01,
            0x00,
            0x01,
            0x01,
            0x00,
            K_CODERS_UNPACK_SIZE,
            0x05,
            K_END,
            K_SUB_STREAMS_INFO,
            K_NUM_UNPACK_STREAM,
            0x93,
            0x88,
        ];
        assert_eq!(counts(&substreams, 4096), Err(Fault::TooMany(5000)));
        let files = [K_HEADER, K_FILES_INFO, 0x05, 0x00, 0x00];
        assert_eq!(counts(&files, 4), Err(Fault::TooMany(5)));
        assert_eq!(
            counts(&files, 5),
            Ok(Counts {
                files: 5,
                folders: 0
            })
        );
    }

    /// A files info of two files: the properties `before`, then their names, the first `long` bytes of `a`.
    fn files_naming(before: &[u8], long: usize) -> Vec<u8> {
        let mut names: Vec<u8> = "a"
            .repeat(long)
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        names.extend([0, 0, b'b', 0, 0, 0]);
        let mut header = vec![K_HEADER, K_FILES_INFO, 0x02];
        header.extend(before);
        header.push(K_NAME);
        // A number of two bytes: 0x80 and the high bits in the first, the low byte next.
        let size = names.len() + 1;
        header.extend([0x80 | (size >> 8) as u8, size as u8, 0x00]);
        header.extend(names);
        header.extend([K_END, K_END]);
        header
    }

    /// The names are read where the crate reads them, past the properties before them read as the crate reads them,
    /// by their contents and not the size they declare: a name longer than a path is found behind times, attributes
    /// and bit vectors, and behind a property whose declared size is wrong.
    #[test]
    fn a_name_longer_than_a_path_is_refused_wherever_the_crate_reads_it() {
        let properties: [&[u8]; 4] = [
            &[],
            // Both files' modification times, then the first one's attributes alone.
            &[
                K_M_TIME,
                0x12,
                0x01,
                0x00,
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                8,
                1,
                2,
                3,
                4,
                5,
                6,
                7,
                8,
                K_WIN_ATTRIBUTES,
                0x07,
                0x00,
                0x80,
                0x00,
                1,
                2,
                3,
                4,
            ],
            // Neither file has a stream; both are files. The sizes are as written, then wrong.
            &[K_EMPTY_STREAM, 0x01, 0xC0, K_EMPTY_FILE, 0x01, 0xC0],
            &[K_EMPTY_STREAM, 0x40, 0xC0, K_EMPTY_FILE, 0x00, 0xC0],
        ];
        // Names whose declared size runs past the header's end: the crate reads them until the header ends.
        let mut overstated = files_naming(&[], NAME_MAX as usize + 1);
        let size_at = 4;
        assert_eq!(overstated[size_at] & 0xC0, 0x80, "a two-byte number");
        overstated[size_at] += 0x10;
        overstated.truncate(overstated.len() - 2);
        assert_eq!(
            counts(&overstated, 2),
            Err(Fault::NameTooLong(NAME_MAX + 1))
        );
        for before in properties {
            let fits = files_naming(before, NAME_MAX as usize);
            assert_eq!(
                counts(&fits, 2),
                Ok(Counts {
                    files: 2,
                    folders: 0
                }),
                "{before:?}"
            );
            let long = files_naming(before, NAME_MAX as usize + 1);
            assert_eq!(
                counts(&long, 2),
                Err(Fault::NameTooLong(NAME_MAX + 1)),
                "{before:?}"
            );
        }
    }
}
