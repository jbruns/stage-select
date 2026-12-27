//! Writing a Build's files: copying a source archive as-is or repacking verified payloads as TorrentZip, and checking
//! what was written before it is renamed into place.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use stage_select_api::HeaderRule;
use stage_select_api::build::ExpectedRom;

use crate::FileStamp;
use crate::dat::Dat;
use crate::meter::{Metered, Reading as Counting, Switched, Tally};
use crate::payload::{Checksums, Hasher};
use crate::torrentzip::{self, Writer, compare_names};
use crate::zipdir::{self, DirectoryLimits, Gated};
use std::cell::Cell;

pub(crate) const CHUNK: usize = 1 << 16;

/// Where one ROM's payload is read from.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    pub path: &'a Path,
    /// The member of the ZIP archive at `path`, or `None` for a plain file.
    pub member: Option<&'a str>,
}

/// Whether `checksums` are the payload `rom` expects: its size and every checksum it lists.
pub fn matches(checksums: &Checksums, rom: &ExpectedRom) -> bool {
    let same = |want: &Option<String>, got: &str| {
        want.as_deref()
            .is_none_or(|want| want.eq_ignore_ascii_case(got))
    };
    checksums.size == rom.size
        && same(&rom.crc, &checksums.crc)
        && same(&rom.md5, &checksums.md5)
        && same(&rom.sha1, &checksums.sha1)
        && same(&rom.sha256, &checksums.sha256)
}

/// A reader whose first bytes were looked at, then put back before the rest.
type Peeked<R> = io::Chain<io::Cursor<Vec<u8>>, R>;

/// How many bytes of `rom`'s payload a written file holds, read from `payload`, which is `len` bytes long: the DAT's
/// size, plus its Header's when the DAT names a Header Rule and the payload starts with that Header. A Header is
/// copied, never stripped. The bytes looked at are read again from the reader returned.
pub(crate) fn sized<R: Read>(
    rom: &ExpectedRom,
    len: u64,
    mut payload: R,
) -> io::Result<(u64, Peeked<R>)> {
    let mut head = Vec::new();
    let mut size = rom.size;
    if let Some(rule) = rom.header {
        (&mut payload)
            .take(HeaderRule::MAX_SIGNATURE_END as u64)
            .read_to_end(&mut head)?;
        if rule.starts(&head, len) {
            size += rule.size();
        }
    }
    Ok((size, io::Cursor::new(head).chain(payload)))
}

/// Why a payload `copied` bytes long is not `rom`'s, which is `size` bytes written.
pub(crate) fn wrong_size(rom: &ExpectedRom, copied: u64, size: u64) -> String {
    match size - rom.size {
        0 => format!(
            "{}: its payload is {copied} bytes, not the DAT's {}",
            rom.name, rom.size
        ),
        header => format!(
            "{}: its payload is {copied} bytes, not the {size} of its {header}-byte header and the DAT's {}",
            rom.name, rom.size
        ),
    }
}

/// Copies `rom`'s payload from `payload`, `len` bytes long, into `out`, reading no further than one byte past the
/// size to write. Returns how many bytes it copied, and the size it should have.
pub(crate) fn copy_sized(
    rom: &ExpectedRom,
    len: u64,
    payload: impl Read,
    out: &mut impl io::Write,
) -> Result<(u64, u64), String> {
    let failed = |e: io::Error| format!("{}: {e}", rom.name);
    let (size, payload) = sized(rom, len, payload).map_err(failed)?;
    let copied = io::copy(&mut payload.take(size + 1), out).map_err(failed)?;
    Ok((copied, size))
}

/// The checksums of what `payload` reads to, leaving out the Header of `rom`'s Header Rule, if it has one.
fn hash_as(rom: &ExpectedRom, payload: &mut impl Read) -> io::Result<Checksums> {
    hash_under(rom.header, payload)
}

/// Opens `file` as a ZIP archive through what `reader` makes, only once it is judged one within the default bounds.
fn archive<R: Read + Seek>(
    file: &File,
    reader: impl FnOnce() -> io::Result<R>,
) -> Result<zip::ZipArchive<R>, String> {
    match zipdir::open(file, &DirectoryLimits::default(), reader).map_err(|e| e.to_string())? {
        Gated::Archive(archive) => archive.map_err(|e| e.to_string()),
        Gated::Refused(why) => Err(why),
        Gated::NotZip => Err("it is not a ZIP archive".into()),
    }
}

/// The bounds a cue pack is read within: a cue pack is small, so a ZIP that expands past them is refused rather than
/// read.
#[derive(Debug, Clone, Copy)]
pub struct CueLimits {
    /// The most bytes one `.cue` sheet expands to.
    pub sheet: u64,
    /// The most bytes every member read expands to, together.
    pub total: u64,
    /// The most members the pack's central directory lists.
    pub entries: u64,
}

/// The `.cue` sheets in `file`, a cue pack: a ZIP archive of them, by member name, each read and hashed. Other
/// members are passed over unread. A pack listing more than `limits.entries` members, a sheet expanding past
/// `limits.sheet` bytes, sheets expanding past `limits.total` bytes together, or a pack holding no sheet, is refused.
pub fn cue_sheets(file: &File, limits: &CueLimits) -> Result<Vec<(String, Checksums)>, String> {
    let bounds = DirectoryLimits {
        entries: limits.entries,
        ..DirectoryLimits::default()
    };
    let mut archive = match zipdir::open(file, &bounds, || Ok(BufReader::new(file)))
        .map_err(|e| e.to_string())?
    {
        Gated::Archive(archive) => archive.map_err(|e| e.to_string())?,
        Gated::Refused(why) => return Err(why),
        Gated::NotZip => return Err("it is not a ZIP archive".into()),
    };
    let mut sheets = Vec::new();
    let mut total = 0u64;
    for index in 0..archive.len() {
        let mut member = archive.by_index(index).map_err(|e| e.to_string())?;
        let name = member.name().map_err(|e| e.to_string())?.into_owned();
        let cue = name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cue"));
        if !member.is_file() || !cue {
            continue;
        }
        let mut hasher = Hasher::new();
        let mut buf = vec![0; CHUNK];
        let mut read = 0u64;
        loop {
            let n = member.read(&mut buf).map_err(|e| format!("{name}: {e}"))?;
            if n == 0 {
                break;
            }
            read += n as u64;
            total += n as u64;
            if read > limits.sheet {
                return Err(format!(
                    "{name}: a cue sheet is at most {} bytes",
                    limits.sheet
                ));
            }
            if total > limits.total {
                return Err(format!(
                    "its cue sheets expand to more than {} bytes together",
                    limits.total
                ));
            }
            hasher.update(&buf[..n]);
        }
        sheets.push((name, hasher.finish()));
    }
    if sheets.is_empty() {
        return Err("it holds no .cue sheet".into());
    }
    Ok(sheets)
}

/// Whether the archive at `path` is structurally valid TorrentZip, read from its central directory alone.
pub fn is_torrentzip(path: &Path) -> bool {
    File::open(path)
        .map_err(torrentzip::Error::from)
        .and_then(|f| torrentzip::central(&mut BufReader::new(f)))
        .is_ok()
}

/// Copies `source` into `dest`, a new, empty file the caller created, counting what it reads to `from` and what it
/// writes to `to`. On Linux each chunk is a `copy_file_range`, so that the filesystem may share or offload the copy;
/// nowhere is a hardlink made.
pub fn copy(source: &Path, dest: &mut File, from: &Tally, to: &Tally) -> io::Result<u64> {
    let opened = File::open(source)?;
    let copied = crate::meter::copy_chunked(&opened, from, dest, to)?;
    dest.sync_all()?;
    from.file_read();
    to.file_written();
    Ok(copied)
}

/// Copies `source`, from its start, into `dest`, a new, empty file the caller created, hashing what it copies as it goes:
/// so the copy is never read back for its SHA-256. Returns that SHA-256 and the bytes copied. Counts what it reads to
/// `from` and what it writes to `to`. Unlike [`copy`], it copies through this process, never by `copy_file_range`.
pub fn copy_hashed(
    source: &File,
    from: &Tally,
    dest: &File,
    to: &Tally,
) -> io::Result<(String, u64)> {
    let mut at = source;
    at.seek(SeekFrom::Start(0))?;
    let mut reader = Counting::new(source, from);
    let mut writer = Metered::new(dest, to);
    let mut hasher = Sha256::new();
    let mut buf = vec![0; CHUNK];
    let mut size = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        std::io::Write::write_all(&mut writer, &buf[..n])?;
        size += n as u64;
    }
    from.file_read();
    to.file_written();
    Ok((crate::hex(&hasher.finalize()), size))
}

/// Writes the TorrentZip of `roms` into `dest`, a new, empty file the caller created, each ROM's payload read from
/// its source, whose bytes read are counted to `from`. A payload of the wrong size is refused; checksums are checked by
/// [`verify`] afterwards.
pub fn repack(
    dest: &File,
    roms: &[(&ExpectedRom, Source)],
    from: &Tally,
    to: &Tally,
) -> Result<(), String> {
    let mut order: Vec<_> = roms.iter().collect();
    order.sort_by(|a, b| compare_names(&a.0.name, &b.0.name));
    let mut writer =
        Writer::new(BufWriter::new(Metered::new(dest, to))).map_err(|e| e.to_string())?;
    for (rom, source) in order {
        let opened =
            File::open(source.path).map_err(|e| format!("{}: {e}", source.path.display()))?;
        from.file_read();
        let mut reader = BufReader::new(Counting::new(&opened, from));
        let failed = |e: io::Error| format!("{} ({}): {e}", source.path.display(), rom.name);
        let added = match source.member {
            None => {
                let len = opened.metadata().map_err(failed)?.len();
                let (size, mut payload) = sized(rom, len, &mut reader).map_err(failed)?;
                writer.add(&rom.name, size, &mut payload)
            }
            Some(member) => {
                let mut archive = archive(&opened, || Ok(reader))
                    .map_err(|e| format!("{}: {e}", source.path.display()))?;
                let payload = archive
                    .by_name(member)
                    .map_err(|e| format!("{} ({member}): {e}", source.path.display()))?;
                let len = payload.size();
                let (size, mut payload) = sized(rom, len, payload).map_err(failed)?;
                writer.add(&rom.name, size, &mut payload)
            }
        };
        added.map_err(|e| format!("{} ({}): {e}", source.path.display(), rom.name))?;
    }
    let out = writer.finish().map_err(|e| e.to_string())?;
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();
    Ok(())
}

/// A reader of a file that hashes it whole as it is read: each byte read in order from the start of the file is
/// hashed the first time it is read, and [`Hashing::finish`] reads only what was never read in order. A ZIP reader
/// that reads its central directory and then its members in order thus reads the file about once.
pub(crate) struct Hashing<'a> {
    file: &'a File,
    /// Where every byte read from the file is counted.
    tally: &'a Tally,
    /// The file's Root's reader permit, held while it is read.
    _reading: crate::meter::ReaderPermit,
    pos: u64,
    hashed: u64,
    sha256: Sha256,
    /// Whether a byte is counted only as it is hashed, so each is counted once: a header or directory read again, out
    /// of order, is not counted again, as [`verify`] counts none of them.
    once: bool,
}

impl<'a> Hashing<'a> {
    pub(crate) fn new(file: &'a File, tally: &'a Tally) -> io::Result<Self> {
        let mut file_ref = file;
        file_ref.seek(SeekFrom::Start(0))?;
        Ok(Hashing {
            file,
            tally,
            _reading: tally.reader(),
            pos: 0,
            hashed: 0,
            sha256: Sha256::new(),
            once: false,
        })
    }

    /// As [`Hashing::new`], counting each byte of the file once, as it is hashed, however often it is read.
    pub(crate) fn once(file: &'a File, tally: &'a Tally) -> io::Result<Self> {
        Ok(Hashing {
            once: true,
            ..Hashing::new(file, tally)?
        })
    }

    /// The file's SHA-256, reading what was not read in order, and its size.
    pub(crate) fn finish(mut self) -> io::Result<(String, u64)> {
        self.seek(SeekFrom::Start(self.hashed))?;
        let mut buf = vec![0; CHUNK];
        while self.read(&mut buf)? > 0 {}
        self.tally.file_read();
        Ok((crate::hex(&self.sha256.finalize()), self.hashed))
    }
}

impl Read for Hashing<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut file = self.file;
        let n = match self.once {
            true => file.read(buf)?,
            false => self.tally.read_from(&mut file, buf)?,
        };
        let end = self.pos + n as u64;
        if self.pos <= self.hashed && end > self.hashed {
            let new = &buf[(self.hashed - self.pos) as usize..n];
            self.sha256.update(new);
            if self.once {
                self.tally.read(new.len())?;
            }
            self.hashed = end;
        }
        self.pos = end;
        Ok(n)
    }
}

impl Seek for Hashing<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let mut file = self.file;
        self.pos = file.seek(to)?;
        Ok(self.pos)
    }
}

/// Writes `roms` to `dest` as a TorrentZip, each read from the member of the same name in the ZIP `source`, an open
/// file read from its start, whose bytes read are counted to `from`. Returns the SHA-256 and size of `source`, hashed
/// as it was read.
pub fn repack_from(
    dest: &File,
    roms: &[ExpectedRom],
    source: &File,
    from: &Tally,
    to: &Tally,
) -> Result<(String, u64), String> {
    let named: Vec<(&ExpectedRom, &str)> = roms.iter().map(|r| (r, r.name.as_str())).collect();
    repack_members(dest, &named, source, from, to)
}

/// As [`repack_from`], each ROM read from the named member of `source`, which may be named otherwise; members not
/// named are left out.
pub fn repack_members(
    dest: &File,
    roms: &[(&ExpectedRom, &str)],
    source: &File,
    from: &Tally,
    to: &Tally,
) -> Result<(String, u64), String> {
    let mut order: Vec<_> = roms.iter().collect();
    order.sort_by(|a, b| compare_names(&a.0.name, &b.0.name));
    let mut archive = archive(source, || Ok(BufReader::new(Hashing::new(source, from)?)))?;
    let mut writer =
        Writer::new(BufWriter::new(Metered::new(dest, to))).map_err(|e| e.to_string())?;
    for (rom, member) in order {
        let payload = archive
            .by_name(member)
            .map_err(|e| format!("{member}: {e}"))?;
        let len = payload.size();
        let (size, mut payload) =
            sized(rom, len, payload).map_err(|e| format!("{}: {e}", rom.name))?;
        writer
            .add(&rom.name, size, &mut payload)
            .map_err(|e| format!("{}: {e}", rom.name))?;
    }
    let out = writer.finish().map_err(|e| e.to_string())?;
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();

    archive
        .into_inner()
        .into_inner()
        .finish()
        .map_err(|e| e.to_string())
}

/// Writes `roms` to `dest` as a TorrentZip, each copied from the named member of `source`, an open TorrentZip read
/// from its start, its deflated data unchanged: renaming a TorrentZip's members rewrites only their headers, and no
/// payload is inflated or deflated again. Members not named are left out. Returns the SHA-256 and size of `source`,
/// hashed as it was read, which reads it about once when the members keep their order, and its directory and local
/// headers once more as they are checked; or `None`, with nothing written, when `source` is not TorrentZip, whose
/// deflate stream is not one to copy, and which is then repacked instead. The payloads are checked by
/// [`verify`] afterwards.
pub fn copy_members(
    dest: &File,
    roms: &[(&ExpectedRom, &str)],
    source: &File,
    from: &Tally,
    to: &Tally,
) -> Result<Option<(String, u64)>, String> {
    let mut hashing = Hashing::new(source, from).map_err(|e| e.to_string())?;
    let members = match torrentzip::validate(&mut hashing) {
        Ok(members) => members,
        Err(torrentzip::Error::Invalid(_)) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut order: Vec<_> = roms.iter().collect();
    order.sort_by(|a, b| compare_names(&a.0.name, &b.0.name));
    let mut writer =
        Writer::new(BufWriter::new(Metered::new(dest, to))).map_err(|e| e.to_string())?;
    for (rom, member) in order {
        let found = members
            .iter()
            .find(|m| m.name == *member)
            .ok_or_else(|| format!("{member}: no such member"))?;
        writer
            .copy(&rom.name, &mut hashing, found)
            .map_err(|e| format!("{}: {e}", rom.name))?;
    }
    let out = writer.finish().map_err(|e| e.to_string())?;
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();
    hashing.finish().map(Some).map_err(|e| e.to_string())
}

/// A point at which a [`repack_sources`] pauses for a test.
#[cfg(test)]
#[derive(Clone, Copy)]
enum Repacked<'a> {
    /// Once the ROM with this name is added.
    Added(&'a str),
    /// Once the next source, in order, is finished: read to its end and hashed, and its reader given up.
    Finished,
}

/// What a test runs at each [`Repacked`] point of a [`repack_sources`] on its thread: the repack waits, holding
/// whatever it holds, until it returns.
#[cfg(test)]
type RepackPause = Box<dyn Fn(Repacked)>;

#[cfg(test)]
thread_local! {
    static REPACK_PAUSE: std::cell::RefCell<Option<RepackPause>> = const { std::cell::RefCell::new(None) };
}

/// Runs the test's [`RepackPause`] on this thread, if any, at `at`.
#[cfg(test)]
fn repack_paused(at: Repacked) {
    REPACK_PAUSE.with_borrow(|pause| {
        if let Some(pause) = pause {
            pause(at)
        }
    });
}

/// One ROM of [`repack_sources`]: the ROM, the index of the source it is read from, and the member of that source,
/// a ZIP archive, it is read from; `None` reads the whole source, a loose file.
pub type FromSource<'a> = (&'a ExpectedRom, usize, Option<&'a str>);

/// Writes the TorrentZip of `roms` into `dest`, a new, empty file the caller created, each ROM read from its source
/// in `sources`, each an open file read from its start. Returns the SHA-256 and size of each source, in order, each
/// hashed as it was read; a source no ROM is read from is read only to hash it. A source is read either as a ZIP
/// archive or as a loose file, never both. Every byte read from a source is counted to the tally beside it, of the
/// Root it is in, or of its Job alone when it is in none.
pub fn repack_sources(
    dest: &File,
    roms: &[FromSource],
    sources: &[(&File, &Tally)],
    to: &Tally,
) -> Result<Vec<(String, u64)>, String> {
    enum Reading<'a> {
        Unread,
        Zip(Box<zip::ZipArchive<BufReader<Hashing<'a>>>>),
        Loose(Hashing<'a>),
    }
    let mut reading: Vec<Reading> = sources.iter().map(|_| Reading::Unread).collect();
    let mut order: Vec<_> = roms.iter().collect();
    order.sort_by(|a, b| compare_names(&a.0.name, &b.0.name));
    let mut writer =
        Writer::new(BufWriter::new(Metered::new(dest, to))).map_err(|e| e.to_string())?;
    for (rom, at, member) in order {
        let (source, from) = *sources
            .get(*at)
            .ok_or_else(|| format!("{}: no source {at}", rom.name))?;
        let slot = &mut reading[*at];
        let added = match (member, &mut *slot) {
            (Some(member), Reading::Unread | Reading::Zip(_)) => {
                if matches!(slot, Reading::Unread) {
                    let opened =
                        archive(source, || Ok(BufReader::new(Hashing::new(source, from)?)))?;
                    *slot = Reading::Zip(Box::new(opened));
                }
                let Reading::Zip(archive) = slot else {
                    unreachable!("just opened")
                };
                let payload = archive
                    .by_name(member)
                    .map_err(|e| format!("{member}: {e}"))?;
                let len = payload.size();
                let (size, payload) =
                    sized(rom, len, payload).map_err(|e| format!("{}: {e}", rom.name))?;
                // Read no further than one byte past the size to write, which the writer then refuses, however far
                // the member expands.
                writer.add(&rom.name, size, &mut payload.take(size + 1))
            }
            (None, Reading::Unread) => {
                let mut hashing = Hashing::new(source, from).map_err(|e| e.to_string())?;
                let len = source.metadata().map_err(|e| e.to_string())?.len();
                let added = sized(rom, len, &mut hashing)
                    .map_err(|e| format!("{}: {e}", rom.name))
                    .map(|(size, mut payload)| writer.add(&rom.name, size, &mut payload));
                *slot = Reading::Loose(hashing);
                added?
            }
            _ => {
                return Err(format!(
                    "{}: a source is read once, as a ZIP archive or as a loose file",
                    rom.name
                ));
            }
        };
        added.map_err(|e| format!("{}: {e}", rom.name))?;
        #[cfg(test)]
        repack_paused(Repacked::Added(&rom.name));
    }
    let out = writer.finish().map_err(|e| e.to_string())?;
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();

    reading
        .into_iter()
        .zip(sources)
        .map(|(reading, &(source, from))| {
            let finished = match reading {
                Reading::Zip(archive) => archive.into_inner().into_inner().finish(),
                Reading::Loose(hashing) => hashing.finish(),
                Reading::Unread => Hashing::new(source, from).and_then(Hashing::finish),
            };
            #[cfg(test)]
            repack_paused(Repacked::Finished);
            finished.map_err(|e| e.to_string())
        })
        .collect()
}

/// Checks that `file`, read from its start, is valid TorrentZip whose members are exactly `roms`, under their names,
/// and that each member's payload, decompressed and hashed again, is the one its ROM expects. The payload bytes read
/// again are counted to `tally`, of the Root `file` is in; the headers and directory checked around them are not.
pub fn verify(file: &File, roms: &[ExpectedRom], tally: &Tally) -> Result<(), String> {
    let opened = file;
    let payload = Cell::new(false);
    let mut file = Switched::new(BufReader::new(file), tally, &payload);
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    holds_exactly(&mut file, roms)?;
    let mut archive = archive(opened, || Ok(file))?;
    for rom in roms {
        let mut member = archive
            .by_name(&rom.name)
            .map_err(|e| format!("{}: {e}", rom.name))?;
        payload.set(true);
        let sums = hash_as(rom, &mut member).map_err(|e| format!("{}: {e}", rom.name));
        payload.set(false);
        member_matches(rom, sums)?;
    }
    Ok(())
}

/// As [`verify`], and the SHA-256 and size of `file` whole, hashed in the same pass: so that a file written as a ZIP
/// is verified and stamped by one read. Its members are read in the order they lie in it, and each byte of it is
/// counted to `tally` once, as it is hashed; the headers and directory read again around them are not counted again.
pub fn verify_stamped(
    file: &File,
    roms: &[ExpectedRom],
    tally: &Tally,
) -> Result<(String, u64), String> {
    let mut reader = BufReader::new(Hashing::once(file, tally).map_err(|e| e.to_string())?);
    holds_exactly(&mut reader, roms)?;
    let mut archive = archive(file, || Ok(reader))?;
    let mut order = roms
        .iter()
        .map(|rom| {
            archive
                .index_for_name(&rom.name)
                .map(|index| (index, rom))
                .ok_or_else(|| format!("{}: no such member", rom.name))
        })
        .collect::<Result<Vec<_>, String>>()?;
    order.sort_by_key(|(index, _)| *index);
    for (k, (index, rom)) in order.into_iter().enumerate() {
        if k > 0 {
            between_members(file);
        }
        let mut member = archive
            .by_index(index)
            .map_err(|e| format!("{}: {e}", rom.name))?;
        member_matches(
            rom,
            hash_as(rom, &mut member).map_err(|e| format!("{}: {e}", rom.name)),
        )?;
    }
    archive
        .into_inner()
        .into_inner()
        .finish()
        .map_err(|e| e.to_string())
}

/// What a test runs between two members of a ZIP verified and stamped in one read.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub type MembersHook = Box<dyn FnMut(&File)>;

#[cfg(feature = "test-seams")]
thread_local! {
    static BETWEEN_MEMBERS: std::cell::RefCell<Option<MembersHook>> = const { std::cell::RefCell::new(None) };
}

/// Runs `hook` on this thread, or, with `None`, nothing, each time [`verify_stamped`] has checked a member of a ZIP
/// and is about to read the next, passing it the ZIP. Only with the `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn hook_between_members(hook: Option<MembersHook>) {
    BETWEEN_MEMBERS.with(|h| *h.borrow_mut() = hook);
}

/// Runs the hook a test set between two members of `file`, if any.
#[inline]
fn between_members(file: &File) {
    #[cfg(feature = "test-seams")]
    BETWEEN_MEMBERS.with(|h| {
        if let Some(hook) = h.borrow_mut().as_mut() {
            hook(file);
        }
    });
    #[cfg(not(feature = "test-seams"))]
    let _ = file;
}

/// As [`verify_loose_stamped`] when `loose`, `file` then holding the one ROM of `roms`, and as [`verify_stamped`]
/// otherwise: a file written, as either, verified and stamped by one read, while it holds still across that read. Its
/// stamp, its identity, size, modification time and change time, is taken through its descriptor before the read and
/// again after it, and must not have changed: a write to a part already checked, before the rest is read, changes its
/// change time, and the file is then refused, not stamped with a hash of bytes it no longer holds.
pub fn verify_as_stamped(
    file: &File,
    roms: &[ExpectedRom],
    loose: bool,
    tally: &Tally,
) -> Result<(String, u64), String> {
    let stamp = || {
        file.metadata()
            .map_err(|e| e.to_string())
            .and_then(|m| FileStamp::from_metadata(&m).ok_or_else(|| "it has no stamp".into()))
    };
    let before = stamp()?;
    let stamped = match (loose, roms) {
        (false, _) => verify_stamped(file, roms, tally),
        (true, [rom]) => verify_loose_stamped(file, rom, tally),
        (true, _) => Err("a loose file holds one ROM".into()),
    }?;
    if stamp()? != before {
        return Err("it changed while it was read".into());
    }
    Ok(stamped)
}

/// Checks that `file`, read from where it is, is valid TorrentZip whose members are exactly `roms`, under their names.
fn holds_exactly(file: &mut (impl Read + Seek), roms: &[ExpectedRom]) -> Result<(), String> {
    let members = torrentzip::validate(file).map_err(|e| e.to_string())?;
    let mut names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
    let mut wanted: Vec<&str> = roms.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    wanted.sort_unstable();
    if names != wanted {
        return Err(format!(
            "it holds {} where the game's ROMs are {}",
            names.join(", "),
            wanted.join(", ")
        ));
    }
    Ok(())
}

/// Checks that `sums`, a member's payload hashed as `rom` is, are `rom`'s.
fn member_matches(rom: &ExpectedRom, sums: Result<Checksums, String>) -> Result<(), String> {
    if !matches(&sums?, rom) {
        return Err(format!(
            "{}: its payload does not hash to the DAT's",
            rom.name
        ));
    }
    Ok(())
}

/// Writes each ROM of `roms` into its own file of `dests`, each a new, empty file the caller created, as a loose file:
/// its payload read from the named member of the ZIP `source`, an open file read once from its start, members in the
/// order its directory lists them. Returns the SHA-256 and size of `source`, hashed as it was read, so a Game's ROMs
/// are extracted from one archive in one pass. A payload of the wrong size is refused; checksums are checked by
/// [`verify_loose`] afterwards.
pub fn write_loose_members(
    dests: &[&File],
    roms: &[(&ExpectedRom, &str)],
    source: &File,
    from: &Tally,
    to: &Tally,
) -> Result<(String, u64), String> {
    if dests.len() != roms.len() {
        return Err(format!(
            "{} files for {} ROMs; each ROM is written to a file of its own",
            dests.len(),
            roms.len()
        ));
    }
    let mut archive = archive(source, || Ok(BufReader::new(Hashing::new(source, from)?)))?;
    let mut order: Vec<(usize, &File, &ExpectedRom)> = Vec::with_capacity(roms.len());
    for (dest, (rom, member)) in dests.iter().zip(roms) {
        let index = archive
            .index_for_name(member)
            .ok_or_else(|| format!("{member}: no such member"))?;
        order.push((index, dest, rom));
    }
    order.sort_by_key(|(index, ..)| *index);
    for (index, dest, rom) in order {
        let mut out = BufWriter::new(Metered::new(dest, to));
        let (copied, size) = {
            let payload = archive
                .by_index(index)
                .map_err(|e| format!("{}: {e}", rom.name))?;
            copy_sized(rom, payload.size(), payload, &mut out)?
        };
        if copied != size {
            return Err(wrong_size(rom, copied, size));
        }
        let file = out
            .into_inner()
            .map_err(|e| e.error().to_string())?
            .into_inner();
        file.sync_all().map_err(|e| e.to_string())?;
        to.file_written();
    }
    archive
        .into_inner()
        .into_inner()
        .finish()
        .map_err(|e| e.to_string())
}

/// The bytes of `rom`, at most `most` of them, read from `source`: from its member `member`, a ZIP's, or the whole file.
/// Nothing is written. Bytes that don't hash to `rom` are refused.
pub fn read_rom(
    source: &File,
    member: Option<&str>,
    rom: &ExpectedRom,
    most: u64,
) -> Result<Vec<u8>, String> {
    if rom.size > most {
        return Err(format!("{} is more than {most} bytes", rom.name));
    }
    let mut out = Vec::new();
    match member {
        Some(member) => {
            let mut archive = archive(source, || Ok(BufReader::new(source)))?;
            let payload = archive
                .by_name(member)
                .map_err(|e| format!("{member}: {e}"))?;
            payload
                .take(most + 1)
                .read_to_end(&mut out)
                .map_err(|e| format!("{member}: {e}"))?;
        }
        None => {
            let mut reader = source;
            reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            reader
                .take(most + 1)
                .read_to_end(&mut out)
                .map_err(|e| e.to_string())?;
        }
    }
    checked_rom(out, rom)
}

/// `bytes`, once they hash to `rom`; else why not.
pub fn checked_rom(bytes: Vec<u8>, rom: &ExpectedRom) -> Result<Vec<u8>, String> {
    let mut hasher = Hasher::new();
    hasher.update(&bytes);
    if !matches(&hasher.finish(), rom) {
        return Err(format!("{} doesn't hash to the DAT's ROM", rom.name));
    }
    Ok(bytes)
}

/// Writes `rom` into `dest`, a new, empty file the caller created, as a loose file: its payload, read from member
/// `member` of the ZIP `source`, reading only the archive's directory and that member. The caller trusts what else
/// `source` holds by its stamp; a payload of the wrong size is refused, and checksums are checked by [`verify_loose`]
/// afterwards.
pub fn write_loose_member(
    dest: &File,
    rom: &ExpectedRom,
    member: &str,
    source: &File,
    from: &Tally,
    to: &Tally,
) -> Result<(), String> {
    from.file_read();
    let mut archive = archive(source, || Ok(BufReader::new(Counting::new(source, from))))?;
    let mut out = BufWriter::new(Metered::new(dest, to));
    let (copied, size) = {
        let payload = archive
            .by_name(member)
            .map_err(|e| format!("{member}: {e}"))?;
        copy_sized(rom, payload.size(), payload, &mut out)?
    };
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

/// Writes the one ROM of `roms` into `dest`, a new, empty file the caller created, as a loose file: its payload,
/// read from its source in `sources`, a member of a ZIP archive or a whole loose file. Returns the SHA-256 and size
/// of each source, as [`repack_sources`] does. A payload of the wrong size is refused; checksums are checked by
/// [`verify_loose`] afterwards. Every byte read from a source is counted to the tally beside it.
pub fn write_loose(
    dest: &File,
    roms: &[FromSource],
    sources: &[(&File, &Tally)],
    to: &Tally,
) -> Result<Vec<(String, u64)>, String> {
    let [(rom, at, member)] = roms else {
        return Err(format!(
            "a loose file holds one ROM, not {}; a game with more stays a ZIP",
            roms.len()
        ));
    };
    let (source, from) = *sources
        .get(*at)
        .ok_or_else(|| format!("{}: no source {at}", rom.name))?;
    let mut out = BufWriter::new(Metered::new(dest, to));
    let ((copied, size), whole) = match member {
        Some(member) => {
            let mut archive = archive(source, || Ok(BufReader::new(Hashing::new(source, from)?)))?;
            let copied = {
                let payload = archive
                    .by_name(member)
                    .map_err(|e| format!("{member}: {e}"))?;
                copy_sized(rom, payload.size(), payload, &mut out)?
            };
            let read = archive
                .into_inner()
                .into_inner()
                .finish()
                .map_err(|e| e.to_string())?;
            (copied, read)
        }
        None => {
            let mut hashing = Hashing::new(source, from).map_err(|e| e.to_string())?;
            let len = source.metadata().map_err(|e| e.to_string())?.len();
            let copied = copy_sized(rom, len, &mut hashing, &mut out)?;
            (copied, hashing.finish().map_err(|e| e.to_string())?)
        }
    };
    if copied != size {
        return Err(wrong_size(rom, copied, size));
    }
    let file = out
        .into_inner()
        .map_err(|e| e.error().to_string())?
        .into_inner();
    file.sync_all().map_err(|e| e.to_string())?;
    to.file_written();

    let mut read: Vec<(String, u64)> = Vec::with_capacity(sources.len());
    for (i, &(other, from)) in sources.iter().enumerate() {
        if i == *at {
            read.push(whole.clone());
        } else {
            read.push(
                Hashing::new(other, from)
                    .and_then(Hashing::finish)
                    .map_err(|e| e.to_string())?,
            );
        }
    }
    Ok(read)
}

/// Checks that `file`, read from its start, is exactly `rom` as a loose file: its size and every checksum the DAT
/// lists. The bytes read again are counted to `tally`, of the Root `file` is in.
pub fn verify_loose(file: &File, rom: &ExpectedRom, tally: &Tally) -> Result<(), String> {
    let sums = hash_loose(file, rom, tally).map_err(|e| e.to_string())?;
    if !matches(&sums, rom) {
        return Err(format!("{}: it does not hash to the DAT's ROM", rom.name));
    }
    Ok(())
}

/// As [`verify_loose`], and the SHA-256 and size of `file` whole, hashed in the same pass: so that a file written
/// loose is verified and stamped by one read. A Header the ROM's checksums leave out is in the file's SHA-256.
pub fn verify_loose_stamped(
    file: &File,
    rom: &ExpectedRom,
    tally: &Tally,
) -> Result<(String, u64), String> {
    let mut reader = Hashing::new(file, tally).map_err(|e| e.to_string())?;
    let sums = hash_as(rom, &mut reader).map_err(|e| e.to_string())?;
    if !matches(&sums, rom) {
        return Err(format!("{}: it does not hash to the DAT's ROM", rom.name));
    }
    reader.finish().map_err(|e| e.to_string())
}

/// The checksums of `file`, read whole from its start, as `rom` is hashed; what is read is counted to `tally`.
pub(crate) fn hash_loose(file: &File, rom: &ExpectedRom, tally: &Tally) -> io::Result<Checksums> {
    let mut seeking = file;
    seeking.seek(SeekFrom::Start(0))?;
    let mut reader = Counting::new(file, tally);
    hash_as(rom, &mut reader)
}

/// The name of the one member of the ZIP `file`, from its directory alone, opened within the default bounds: no payload
/// is read. Directory entries are not members, as a probe skips them. `None` when it is not a ZIP; why not, when it is
/// one that holds other than one file, or can't be opened.
pub fn sole_member(file: &File) -> Result<Option<String>, String> {
    let reader = || {
        let mut at = file;
        at.seek(SeekFrom::Start(0))?;
        Ok(BufReader::new(at))
    };
    let archive =
        match zipdir::open(file, &DirectoryLimits::default(), reader).map_err(|e| e.to_string())? {
            Gated::NotZip => return Ok(None),
            Gated::Refused(why) => return Err(why),
            Gated::Archive(archive) => archive.map_err(|e| e.to_string())?,
        };
    let names = archive
        .file_names()
        .map(|name| name.map(|name| name.into_owned()))
        .collect::<Result<Vec<String>, _>>()
        .map_err(|e| e.to_string())?;
    let files: Vec<&String> = names
        .iter()
        .filter(|name| !name.ends_with(['/', '\\']))
        .collect();
    match files.as_slice() {
        [only] => Ok(Some((*only).clone())),
        _ => Err(format!("it holds {} files, not one", files.len())),
    }
}

/// The name and payload checksums of the one member of `file`, read from its start, when it is valid TorrentZip,
/// opened within the default bounds, holding exactly one member. The payload is decompressed and hashed again, the
/// bytes read for it counted to `tally`, of the Root `file` is in.
pub fn sole_payload(file: &File, tally: &Tally) -> Result<(String, Checksums), String> {
    let payload = Cell::new(false);
    let mut reader = Switched::new(BufReader::new(file), tally, &payload);
    reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let members = torrentzip::validate(&mut reader).map_err(|e| e.to_string())?;
    let [only] = members.as_slice() else {
        return Err(format!("it holds {} members, not one", members.len()));
    };
    let mut archive = archive(file, || Ok(reader))?;
    if archive.len() != 1 {
        return Err(format!("it holds {} members, not one", archive.len()));
    }
    let mut member = archive
        .by_name(&only.name)
        .map_err(|e| format!("{}: {e}", only.name))?;
    let mut hasher = Hasher::new();
    let mut buf = vec![0; CHUNK];
    loop {
        payload.set(true);
        let n = member.read(&mut buf);
        payload.set(false);
        let n = n.map_err(|e| format!("{}: {e}", only.name))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok((only.name.clone(), hasher.finish()))
}

/// One payload a file holds: a ZIP member, or the whole file when it is not a ZIP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payload {
    /// The member's name; `None` for a file that is not a ZIP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub size: u64,
    pub crc: String,
    pub md5: String,
    pub sha1: String,
    pub sha256: String,
    /// The size of the Header left out of these checksums, if the payload was read under a Header Rule that found
    /// one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<u64>,
}

impl Payload {
    pub(crate) fn new(name: Option<String>, sums: Checksums) -> Payload {
        Payload {
            name,
            size: sums.size,
            crc: sums.crc,
            md5: sums.md5,
            sha1: sums.sha1,
            sha256: sums.sha256,
            header: sums.header,
        }
    }

    pub fn checksums(&self) -> Checksums {
        Checksums {
            size: self.size,
            crc: self.crc.clone(),
            md5: self.md5.clone(),
            sha1: self.sha1.clone(),
            sha256: self.sha256.clone(),
            header: self.header,
        }
    }
}

/// What reading a file in a Library Folder found: the SHA-256 of the whole file, and the payloads it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub sha256: String,
    pub size: u64,
    /// Whether it reads as a ZIP archive.
    pub zip: bool,
    /// Whether it is structurally valid TorrentZip.
    pub torrentzip: bool,
    /// Whether it reads as a 7z archive, which is read only in an Ingest Folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sevenz: bool,
    pub payloads: Vec<Payload>,
    /// Why a member could not be read; its payloads are then incomplete.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The Header Rule its payloads' checksums leave a Header out under, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_rule: Option<HeaderRule>,
}

impl Probe {
    /// What an Audit's `read`, which found the file to be `whole`, says of it as a probe of it would.
    pub fn of_read(read: &crate::PayloadRead, whole: &crate::WholeFile) -> Probe {
        let payload =
            |(name, sums): &(Option<String>, Checksums)| Payload::new(name.clone(), sums.clone());
        Probe {
            sha256: whole.sha256.clone(),
            size: read.stamp.size,
            // Only a ZIP archive's read says whether it is TorrentZip.
            zip: read.torrentzip.is_some(),
            torrentzip: whole.torrentzip,
            sevenz: false,
            payloads: read.members.iter().map(payload).collect(),
            error: None,
            header_rule: read.header_rule,
        }
    }
}

pub(crate) fn hash_all(file: &mut impl Read) -> io::Result<Checksums> {
    hash_under(None, file)
}

/// The checksums of what `file` reads to, leaving out the Header `rule` finds at its start, if any.
fn hash_under(rule: Option<HeaderRule>, file: &mut impl Read) -> io::Result<Checksums> {
    let mut hasher = Hasher::with_header(rule);
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish())
}

/// The SHA-256 and size of all of `file`, and its checksums as a loose payload under `rule`, read once.
fn hash_whole(
    file: &mut impl Read,
    rule: Option<HeaderRule>,
) -> io::Result<(WholeFile, Checksums)> {
    let Some(rule) = rule else {
        let sums = hash_all(file)?;
        let whole = WholeFile {
            sha256: sums.sha256.clone(),
            size: sums.size,
        };
        return Ok((whole, sums));
    };
    let mut sha256 = Sha256::new();
    let mut size = 0u64;
    let mut hasher = Hasher::with_header(Some(rule));
    let mut buf = vec![0; CHUNK];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha256.update(&buf[..n]);
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    let whole = WholeFile {
        sha256: crate::hex(&sha256.finalize()),
        size,
    };
    Ok((whole, hasher.finish()))
}

struct WholeFile {
    sha256: String,
    size: u64,
}

/// Reads `file` from its start: hashes it whole, and, when it is a ZIP archive, each member. An error reading the
/// file itself is returned; one reading a member is recorded in the probe.
/// A ZIP archive is opened only through [`zipdir::open`]: one that begins as a ZIP but is not in canonical layout is
/// refused unread, and any other file is a loose file, never opened as an archive. Every byte read from `file` is
/// counted to `tally`, of the Root it is in, and the file once.
pub fn probe(file: &File, tally: &Tally) -> io::Result<Probe> {
    probe_under(file, None, tally)
}

/// As [`probe`], but each payload's checksums leave out the Header `rule` finds at its start, as an Audit under a DAT
/// naming that rule does. The file's own SHA-256 and size are still of all of it.
pub fn probe_under(file: &File, rule: Option<HeaderRule>, tally: &Tally) -> io::Result<Probe> {
    let mut reader = BufReader::new(Counting::new(file, tally));
    reader.seek(SeekFrom::Start(0))?;
    tally.file_read();
    let (whole, loose) = hash_whole(&mut reader, rule)?;
    reader.seek(SeekFrom::Start(0))?;
    let torrentzip = torrentzip::validate(&mut reader).is_ok();
    reader.seek(SeekFrom::Start(0))?;
    let mut probe = Probe {
        sha256: whole.sha256.clone(),
        size: whole.size,
        zip: false,
        torrentzip,
        sevenz: false,
        payloads: Vec::new(),
        error: None,
        header_rule: rule,
    };
    let mut archive = match zipdir::open(file, &DirectoryLimits::default(), || {
        reader.seek(SeekFrom::Start(0)).map(|_| reader)
    })? {
        Gated::Archive(Ok(archive)) => archive,
        Gated::Refused(why) => {
            probe.torrentzip = false;
            probe.zip = true;
            probe.error = Some(format!("not read: {why}"));
            return Ok(probe);
        }
        Gated::NotZip | Gated::Archive(Err(_)) => {
            probe.torrentzip = false;
            probe.payloads.push(Payload::new(None, loose));
            return Ok(probe);
        }
    };
    probe.zip = true;
    for i in 0..archive.len() {
        let mut member = match archive.by_index(i) {
            Ok(member) => member,
            Err(e) => {
                probe.error = Some(e.to_string());
                break;
            }
        };
        if member.is_dir() {
            continue;
        }
        let name = match member.name() {
            Ok(name) => name.into_owned(),
            Err(e) => {
                probe.error = Some(e.to_string());
                break;
            }
        };
        match hash_under(rule, &mut member) {
            Ok(sums) => probe.payloads.push(Payload::new(Some(name), sums)),
            Err(e) => {
                probe.error = Some(format!("{name}: {e}"));
                break;
            }
        }
    }
    Ok(probe)
}

/// How much of a ZIP archive [`probe_within`] reads before it gives up on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZipLimits {
    pub members: usize,
    /// The most bytes one member may expand to.
    pub member_bytes: u64,
    /// The most bytes all members together may expand to.
    pub total_bytes: u64,
}

impl Default for ZipLimits {
    fn default() -> ZipLimits {
        ZipLimits {
            members: 4096,
            member_bytes: 16 << 30,
            total_bytes: 32 << 30,
        }
    }
}

/// What [`probe_within`] made of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Probed {
    Read(Probe),
    /// A ZIP archive it would not read further, and why: it holds another archive, or more than the limits allow.
    Refused(String),
}

/// Endings of member names that make a ZIP a nested archive.
pub const NESTED_ENDINGS: [&str; 12] = [
    "zip", "7z", "rar", "gz", "tgz", "tar", "bz2", "xz", "zst", "lzh", "lha", "arj",
];

/// The archive format the first bytes of a member start with, if any.
pub(crate) fn archive_magic(head: &[u8]) -> Option<&'static str> {
    const MAGIC: [(&[u8], &str); 6] = [
        (b"PK\x03\x04", "ZIP"),
        (b"7z\xbc\xaf\x27\x1c", "7z"),
        (b"Rar!\x1a\x07", "RAR"),
        (b"\x1f\x8b\x08", "gzip"),
        (b"\xfd7zXZ\x00", "xz"),
        (b"\x28\xb5\x2f\xfd", "zstd"),
    ];
    MAGIC
        .iter()
        .find(|(magic, _)| head.starts_with(magic))
        .map(|(_, format)| *format)
}

/// As [`probe`], but a ZIP archive is first judged from its central directory alone: refused, before any member
/// is decompressed, when it has more members than `limits` allow, declares more bytes than they allow, has members
/// that overlap, or holds another archive by name; then from each member's first bytes, refused when one starts as
/// another archive; and only then read, refused as soon as the bytes actually decompressed pass a limit, whatever
/// the archive declared. Every byte read from `file` is counted to `tally`, and the file once.
pub fn probe_within(file: &File, limits: &ZipLimits, tally: &Tally) -> io::Result<Probed> {
    let mut reader = BufReader::new(Counting::new(file, tally));
    reader.seek(SeekFrom::Start(0))?;
    tally.file_read();
    let whole = hash_all(&mut reader)?;
    reader.seek(SeekFrom::Start(0))?;
    let torrentzip = torrentzip::validate(&mut reader).is_ok();
    reader.seek(SeekFrom::Start(0))?;
    let mut probe = Probe {
        sha256: whole.sha256.clone(),
        size: whole.size,
        zip: false,
        torrentzip,
        sevenz: false,
        payloads: Vec::new(),
        error: None,
        header_rule: None,
    };
    let directory = DirectoryLimits {
        entries: limits.members as u64,
        ..DirectoryLimits::default()
    };
    let mut archive = match zipdir::open(file, &directory, || {
        reader.seek(SeekFrom::Start(0)).map(|_| reader)
    })? {
        Gated::Archive(Ok(archive)) => archive,
        Gated::Refused(why) => return Ok(Probed::Refused(why)),
        Gated::NotZip | Gated::Archive(Err(_)) => {
            probe.torrentzip = false;
            probe.payloads.push(Payload::new(None, whole));
            return Ok(Probed::Read(probe));
        }
    };
    probe.zip = true;
    if archive.len() > limits.members {
        return Ok(Probed::Refused(format!(
            "it has {} members, more than the {} a game's ZIP is read with",
            archive.len(),
            limits.members
        )));
    }
    let mut members = Vec::new();
    let mut declared = 0u64;
    let mut spans = Vec::new();
    for i in 0..archive.len() {
        let member = match archive.by_index_raw(i) {
            Ok(member) => member,
            Err(e) => {
                probe.error = Some(e.to_string());
                return Ok(Probed::Read(probe));
            }
        };
        spans.push((member.header_start(), member.compressed_size()));
        if member.is_dir() {
            continue;
        }
        let name = match member.name() {
            Ok(name) => name.into_owned(),
            Err(e) => {
                probe.error = Some(e.to_string());
                return Ok(Probed::Read(probe));
            }
        };
        if let Some((_, ext)) = name.rsplit_once('.')
            && NESTED_ENDINGS.contains(&ext.to_ascii_lowercase().as_str())
        {
            return Ok(Probed::Refused(format!(
                "it holds another archive, {name}; nested archives are not opened"
            )));
        }
        if member.size() > limits.member_bytes {
            return Ok(Probed::Refused(format!(
                "{name} expands to {} bytes, more than the {} one member is read to",
                member.size(),
                limits.member_bytes
            )));
        }
        declared = declared.saturating_add(member.size());
        members.push((i, name, member.size()));
    }
    if declared > limits.total_bytes {
        return Ok(Probed::Refused(format!(
            "it expands to {declared} bytes, more than the {} a game's ZIP is read to",
            limits.total_bytes
        )));
    }
    spans.sort_unstable();
    if spans
        .windows(2)
        .any(|pair| pair[0].0.saturating_add(pair[0].1) > pair[1].0)
    {
        return Ok(Probed::Refused(
            "its members overlap one another, as only a crafted archive's do".into(),
        ));
    }
    for (i, name, _) in &members {
        let mut head = Vec::with_capacity(8);
        let read = archive
            .by_index(*i)
            .and_then(|member| Ok(member.take(8).read_to_end(&mut head)?));
        if let Err(e) = read {
            probe.error = Some(format!("{name}: {e}"));
            return Ok(Probed::Read(probe));
        }
        if let Some(format) = archive_magic(&head) {
            return Ok(Probed::Refused(format!(
                "it holds another archive, {name}, which reads as {format}; nested archives are not opened"
            )));
        }
    }
    let mut left = limits.total_bytes;
    for (i, name, size) in members {
        let mut member = match archive.by_index(i) {
            Ok(member) => member,
            Err(e) => {
                probe.error = Some(e.to_string());
                break;
            }
        };
        let cap = size.min(left);
        let mut bounded = (&mut member).take(cap.saturating_add(1));
        match hash_all(&mut bounded) {
            Ok(sums) if sums.size > cap => {
                return Ok(Probed::Refused(format!(
                    "{name} expands to more than its archive says; it was not read further"
                )));
            }
            Ok(sums) => {
                left -= sums.size;
                probe.payloads.push(Payload::new(Some(name), sums));
            }
            Err(e) => {
                probe.error = Some(format!("{name}: {e}"));
                break;
            }
        }
    }
    Ok(Probed::Read(probe))
}

/// Whether `probe` is a ZIP holding exactly `roms`, under their names, each with the payload the DAT expects.
pub fn holds(probe: &Probe, roms: &[ExpectedRom]) -> bool {
    probe.zip
        && probe.error.is_none()
        && probe.payloads.len() == roms.len()
        && roms.iter().all(|rom| {
            probe
                .payloads
                .iter()
                .find(|p| p.name.as_deref() == Some(rom.name.as_str()))
                .is_some_and(|p| matches(&p.checksums(), rom))
        })
}

/// Whether `probe` holds exactly `roms` as stored: a ZIP as [`holds`] says, or, when `loose`, a loose file of the
/// one ROM of `roms` with the payload the DAT expects.
pub fn holds_as(probe: &Probe, roms: &[ExpectedRom], loose: bool) -> bool {
    if !loose {
        return holds(probe, roms);
    }
    let ([rom], [payload]) = (roms, probe.payloads.as_slice()) else {
        return false;
    };
    !probe.zip && probe.error.is_none() && matches(&payload.checksums(), rom)
}

/// The Games of `dat` whose ROMs are exactly the payloads `probe` holds, whatever they are named: each ROM it needs,
/// and any it doesn't (ADR 0025).
pub struct GameIndex<'a> {
    dat: &'a Dat,
    roms_of: Vec<Vec<usize>>,
}

impl<'a> GameIndex<'a> {
    pub fn new(dat: &'a Dat) -> GameIndex<'a> {
        let mut roms_of = vec![Vec::new(); dat.games.len()];
        for (i, rom) in dat.roms.iter().enumerate() {
            roms_of[rom.game].push(i);
        }
        // Each needed ROM first, so that a payload is matched to it before an optional ROM with the same checksums.
        for roms in &mut roms_of {
            roms.sort_by_key(|&rom| !dat.roms[rom].needed());
        }
        GameIndex { dat, roms_of }
    }

    /// The Game whose ROMs the payloads are, one payload to each ROM, with every ROM it needs among them: an optional
    /// ROM may be absent, and a nodump one always is, as no payload matches it. The first in DAT order with no ROM
    /// absent, or else the first in DAT order.
    pub fn game_of(&self, probe: &Probe) -> Option<&'a str> {
        if probe.error.is_some() {
            return None;
        }
        let first = probe.payloads.first()?;
        let mut games: Vec<usize> = self
            .dat
            .candidates(first.size, &first.crc)
            .map(|rom| self.dat.roms[rom].game)
            .collect();
        games.sort_unstable();
        games.dedup();
        let sums: Vec<Checksums> = probe.payloads.iter().map(Payload::checksums).collect();
        // How many of `game`'s ROMs are absent, if it fits the payloads.
        let absent = |game: usize| -> Option<usize> {
            let roms = &self.roms_of[game];
            let mut used = vec![false; roms.len()];
            for s in &sums {
                let (i, _) = roms
                    .iter()
                    .enumerate()
                    .find(|(i, rom)| !used[*i] && s.matches(&self.dat.roms[**rom]))?;
                used[i] = true;
            }
            let absent: Vec<usize> = roms
                .iter()
                .zip(&used)
                .filter(|(_, used)| !**used)
                .map(|(rom, _)| *rom)
                .collect();
            absent
                .iter()
                .all(|rom| !self.dat.roms[*rom].needed())
                .then_some(absent.len())
        };
        let fitting: Vec<(usize, usize)> = games
            .into_iter()
            .filter_map(|game| Some((game, absent(game)?)))
            .collect();
        fitting
            .iter()
            .find(|(_, absent)| *absent == 0)
            .or(fitting.first())
            .map(|(game, _)| self.dat.games[*game].as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_read_out_of_order_is_still_hashed_whole_and_once_in_order() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut file = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut file, &bytes).unwrap();
        let tally = Tally::default();
        let mut reader = Hashing::new(&file, &tally).unwrap();
        let mut buf = vec![0; 1000];
        // The end first, as a ZIP reader reads its central directory, then the start, then a skip ahead.
        reader.seek(SeekFrom::End(-1000)).unwrap();
        reader.read_exact(&mut buf).unwrap();
        reader.seek(SeekFrom::Start(0)).unwrap();
        reader.read_exact(&mut buf).unwrap();
        reader.seek(SeekFrom::Start(5000)).unwrap();
        reader.read_exact(&mut buf).unwrap();
        assert_eq!(reader.hashed, 1000);
        let (sha256, size) = reader.finish().unwrap();
        assert_eq!(size, bytes.len() as u64);
        assert_eq!(sha256, crate::hex(&Sha256::digest(&bytes)));
    }

    #[test]
    fn repacking_from_several_sources_hashes_each_whole_and_verifies() {
        let file_of = |bytes: &[u8]| {
            let mut file = tempfile::tempfile().unwrap();
            io::Write::write_all(&mut file, bytes).unwrap();
            file
        };
        let rom_of = |name: &str, bytes: &[u8]| ExpectedRom {
            name: name.into(),
            size: bytes.len() as u64,
            crc: Some(format!("{:08x}", crc32fast::hash(bytes))),
            md5: None,
            sha1: None,
            sha256: None,
            header: None,
        };
        let zipped = zip_of(&[("x.bin", b"aaaa"), ("extra.bin", b"zz")]);
        let zip = file_of(&zipped);
        let loose = file_of(b"bbbbbb");
        let unread = file_of(b"cc");
        let (a, b) = (rom_of("a.bin", b"aaaa"), rom_of("b.bin", b"bbbbbb"));
        let dest = tempfile::tempfile().unwrap();
        let meter = crate::meter::Meter::default();
        let job = meter.start(
            1,
            crate::Workers {
                readers: 1,
                hashers: 1,
            },
        );
        let (roms, library) = (job.tally(Some("roms")), job.tally(Some("library")));
        // A source in no Root, as a cue pack kept in the store is: counted for the Job alone.
        let store = job.tally(None);

        let hashed = repack_sources(
            &dest,
            &[(&b, 1, None), (&a, 0, Some("x.bin"))],
            &[(&zip, &roms), (&loose, &roms), (&unread, &store)],
            &library,
        )
        .unwrap();

        let written = dest.metadata().unwrap().len();
        // Every source is read whole and counted to its Root, the ZIP's directory too, as it is hashed; and what the
        // ZIP reader reads again after each seek is read again.
        let whole = zipped.len() as u64 + 6;
        assert!(written > 0);
        assert!(meter.root("roms").read >= whole);
        assert_eq!(meter.root("roms").files_read, 2);
        assert_eq!(
            job.counted().read - meter.root("roms").read,
            2,
            "the source in no Root is counted for the Job alone"
        );
        // The ZIP writer goes back to fill in each member's local header, and those bytes are written twice.
        assert!(meter.root("library").written >= written);
        verify(&dest, &[a, b.clone()], &library).unwrap();
        let stored: u64 = torrentzip::validate(&mut &dest)
            .unwrap()
            .iter()
            .map(|m| m.compressed)
            .sum();
        assert_eq!(
            meter.root("library").read,
            stored,
            "verifying reads each payload again, not the headers around it"
        );
        let sha = |bytes: &[u8]| crate::hex(&Sha256::digest(bytes));
        assert_eq!(
            hashed,
            [
                (sha(&zipped), zipped.len() as u64),
                (sha(b"bbbbbb"), 6),
                (sha(b"cc"), 2)
            ]
        );

        let dest = tempfile::tempfile().unwrap();
        let before = meter.root("roms");
        let (job_before, total_before) = (job.counted(), meter.total());
        let loose_hashed = write_loose(
            &dest,
            &[(&b, 0, None)],
            &[(&loose, &roms), (&unread, &store)],
            &library,
        )
        .unwrap();
        assert_eq!(loose_hashed[0], (sha(b"bbbbbb"), 6));
        let after = meter.root("roms");
        assert_eq!(
            after.read - before.read,
            6,
            "a source is read once, counted to its own Root"
        );
        assert_eq!(after.files_read - before.files_read, 1);
        assert_eq!(job.counted().read - job_before.read, 6 + 2);
        assert_eq!(meter.total().read - total_before.read, 6 + 2);
    }

    fn expected(name: &str, bytes: &[u8]) -> ExpectedRom {
        ExpectedRom {
            name: name.into(),
            size: bytes.len() as u64,
            crc: Some(format!("{:08x}", crc32fast::hash(bytes))),
            md5: None,
            sha1: None,
            sha256: Some(crate::hex(&Sha256::digest(bytes))),
            header: None,
        }
    }

    /// A TorrentZip of `members`, deflated at zlib's `level`.
    fn torrentzip_at(members: &[(&str, &[u8])], level: u32) -> File {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.zip");
        stage_select_test_fixtures::write_torrentzip_deflated_at(&path, members, level);
        File::open(path).unwrap()
    }

    fn bytes_of(mut file: &File) -> Vec<u8> {
        let mut out = Vec::new();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.read_to_end(&mut out).unwrap();
        out
    }

    /// Each member's deflated data, in order.
    fn deflated(file: &File) -> Vec<Vec<u8>> {
        let bytes = bytes_of(file);
        let members = torrentzip::validate(&mut io::Cursor::new(&bytes)).unwrap();
        members
            .iter()
            .map(|m| {
                let at = m.offset as usize + 30 + torrentzip::encode_name(&m.name).0.len();
                bytes[at..at + m.compressed as usize].to_vec()
            })
            .collect()
    }

    /// A payload zlib deflates otherwise at level 1 than at level 9.
    fn compressible() -> Vec<u8> {
        (0..64u32 << 10)
            .map(|i| b"abcdefgh"[((i.wrapping_mul(2_654_435_761) >> 29) % 8) as usize])
            .collect()
    }

    #[test]
    fn a_torrentzip_is_verified_and_stamped_whole_reading_each_byte_once() {
        let (track, cue) = (compressible(), b"FILE track".to_vec());
        let zip = torrentzip_at(&[("Quest (USA).bin", &track), ("Quest (USA).cue", &cue)], 9);
        let bytes = bytes_of(&zip);
        // Listed otherwise than the ZIP stores them: each member is still read in the order it lies in the file.
        let roms = [
            expected("Quest (USA).cue", &cue),
            expected("Quest (USA).bin", &track),
        ];
        let meter = crate::meter::Meter::default();
        let job = meter.start(
            1,
            crate::Workers {
                readers: 1,
                hashers: 1,
            },
        );
        let library = job.tally(Some("library"));

        let stamped = verify_stamped(&zip, &roms, &library);

        assert_eq!(
            stamped,
            Ok((crate::hex(&Sha256::digest(&bytes)), bytes.len() as u64))
        );
        assert_eq!(
            (meter.root("library").read, meter.root("library").files_read),
            (bytes.len() as u64, 1),
            "every byte counted once: the headers and directory read again to check them are not counted again"
        );

        let wrong = [expected("Quest (USA).cue", b"FILE other"), roms[1].clone()];
        assert!(verify_stamped(&zip, &wrong, &library).is_err());
        let fewer = [roms[1].clone()];
        assert!(verify_stamped(&zip, &fewer, &library).is_err());
    }

    #[test]
    fn a_cancelled_job_stops_verifying_a_zip_under_a_read_cap_at_its_first_read() {
        let track: Vec<u8> = (0..1u32 << 20)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect();
        let zip = torrentzip_at(&[("Quest (USA).bin", &track)], 9);
        let len = bytes_of(&zip).len() as u64;
        let (meter, caps) = crate::meter::tests::capped(Some(1 << 40), None);
        let job = meter.start(
            1,
            crate::Workers {
                readers: 1,
                hashers: 1,
            },
        );
        let library = job.tally(Some("library"));
        let _interruptible = crate::meter::Interruptible::new();
        meter.cancel(1);

        let stamped = verify_stamped(&zip, &[expected("Quest (USA).bin", &track)], &library);

        assert_eq!(stamped, Err("you cancelled the job".into()));
        let read = meter.root("library").read;
        assert!(
            read < len / 4,
            "it stops at its first read, not after {read} of {len} bytes"
        );
        assert!(
            caps.read.untouched(),
            "nothing more is reserved once cancelled"
        );
    }

    #[test]
    fn renaming_a_torrentzips_members_writes_the_torrentzip_a_repack_would_reading_the_source_once()
    {
        let (track, cue) = (compressible(), b"FILE track".to_vec());
        let source = torrentzip_at(
            &[("Quest (Europe).bin", &track), ("Quest (Europe).cue", &cue)],
            9,
        );
        let roms = [
            expected("Quest (USA).bin", &track),
            expected("Quest (USA).cue", &cue),
        ];
        let meter = crate::meter::Meter::default();
        let job = meter.start(
            1,
            crate::Workers {
                readers: 1,
                hashers: 1,
            },
        );
        let (set, library) = (job.tally(Some("set")), job.tally(Some("library")));
        let dest = tempfile::tempfile().unwrap();

        let hashed = copy_members(
            &dest,
            &[
                (&roms[1], "Quest (Europe).cue"),
                (&roms[0], "Quest (Europe).bin"),
            ],
            &source,
            &set,
            &library,
        )
        .unwrap();

        let original = bytes_of(&source);
        let sha = |bytes: &[u8]| crate::hex(&Sha256::digest(bytes));
        assert_eq!(hashed, Some((sha(&original), original.len() as u64)));
        // The same bytes a repack from the payloads writes: canonical TorrentZip.
        let repacked = tempfile::tempfile().unwrap();
        let (track_file, cue_file) = (tempfile::NamedTempFile::new().unwrap(), {
            tempfile::NamedTempFile::new().unwrap()
        });
        std::fs::write(track_file.path(), &track).unwrap();
        std::fs::write(cue_file.path(), &cue).unwrap();
        let source_of = |path| Source { path, member: None };
        repack(
            &repacked,
            &[
                (&roms[0], source_of(track_file.path())),
                (&roms[1], source_of(cue_file.path())),
            ],
            &Tally::default(),
            &Tally::default(),
        )
        .unwrap();
        assert_eq!(bytes_of(&dest), bytes_of(&repacked));
        // The source is read once in order, and only its directory, end records (twice) and local headers again:
        // first to check it is TorrentZip, then as it is hashed to its end.
        let names: Vec<u64> = torrentzip::central(&mut &source)
            .unwrap()
            .iter()
            .map(|m| torrentzip::encode_name(&m.name).0.len() as u64)
            .collect();
        let (central, local): (u64, u64) = (
            names.iter().map(|n| 46 + n).sum(),
            names.iter().map(|n| 30 + n).sum(),
        );
        assert_eq!(
            meter.root("set").read,
            original.len() as u64 + central + 2 * 44 + 22 + local
        );
        // Nothing is inflated: verifying is the only read of the new file's payloads.
        assert_eq!(meter.root("library").read, 0);
        verify(&dest, &roms, &library).unwrap();
        let stored: u64 = deflated(&dest).iter().map(|d| d.len() as u64).sum();
        assert_eq!(meter.root("library").read, stored);
    }

    #[test]
    fn a_member_copied_keeps_its_deflated_data_as_the_source_holds_it() {
        let payload = compressible();
        let source = torrentzip_at(&[("game (Europe).bin", &payload)], 1);
        assert_ne!(
            deflated(&source),
            deflated(&torrentzip_at(&[("game (Europe).bin", &payload)], 9)),
            "level 1 deflates this payload otherwise than level 9"
        );
        let rom = expected("Game (USA).bin", &payload);
        let dest = tempfile::tempfile().unwrap();

        copy_members(
            &dest,
            &[(&rom, "game (Europe).bin")],
            &source,
            &Tally::default(),
            &Tally::default(),
        )
        .unwrap()
        .unwrap();

        assert_eq!(deflated(&dest), deflated(&source));
        verify(&dest, &[rom], &Tally::default()).unwrap();
    }

    #[test]
    fn members_of_a_zip_that_is_not_torrentzip_are_not_copied() {
        let mut source = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut source, &zip_of(&[("game.bin", b"game")])).unwrap();
        let rom = expected("Game (USA).bin", b"game");
        let dest = tempfile::tempfile().unwrap();

        let copied = copy_members(
            &dest,
            &[(&rom, "game.bin")],
            &source,
            &Tally::default(),
            &Tally::default(),
        )
        .unwrap();

        assert_eq!(copied, None);
        assert_eq!(dest.metadata().unwrap().len(), 0);
    }

    #[test]
    fn a_zip_whose_directory_is_torrentzips_but_whose_local_headers_are_not_is_not_copied() {
        let source = torrentzip_at(&[("game.bin", b"game")], 9);
        let mut bytes = bytes_of(&source);
        // The local header's time, which TorrentZip fixes, and which only its central directory is read for.
        bytes[10] ^= 0x01;
        let mut odd = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut odd, &bytes).unwrap();
        assert!(torrentzip::central(&mut &odd).is_ok());
        let rom = expected("Game (USA).bin", b"game");
        let dest = tempfile::tempfile().unwrap();

        let copied = copy_members(
            &dest,
            &[(&rom, "game.bin")],
            &odd,
            &Tally::default(),
            &Tally::default(),
        )
        .unwrap();

        assert_eq!(copied, None);
        assert_eq!(dest.metadata().unwrap().len(), 0);
    }

    #[test]
    fn a_member_whose_data_is_damaged_is_copied_and_then_fails_to_verify() {
        let source = torrentzip_at(&[("game.bin", b"payload of the game")], 9);
        let mut bytes = bytes_of(&source);
        let at = 30 + "game.bin".len();
        bytes[at] ^= 0xFF;
        let mut damaged = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut damaged, &bytes).unwrap();
        let rom = expected("Game (USA).bin", b"payload of the game");
        let dest = tempfile::tempfile().unwrap();

        copy_members(
            &dest,
            &[(&rom, "game.bin")],
            &damaged,
            &Tally::default(),
            &Tally::default(),
        )
        .unwrap()
        .unwrap();

        assert!(verify(&dest, &[rom], &Tally::default()).is_err());
    }

    /// One pool for every Root.
    #[derive(Debug)]
    struct OnePool(std::sync::Arc<crate::pool::Pool>);

    impl crate::meter::RootLimits for OnePool {
        fn readers(&self, _: &str) -> std::sync::Arc<crate::pool::Pool> {
            self.0.clone()
        }
    }

    #[test]
    fn a_repack_holds_its_reader_until_every_source_is_finished_not_only_the_first() {
        let pool = std::sync::Arc::new(crate::pool::Pool::new(1));
        let meter = crate::meter::Meter::default();
        meter.share_limits(std::sync::Arc::new(OnePool(pool.clone())));
        let job = meter.start(
            1,
            crate::Workers {
                readers: 1,
                hashers: 1,
            },
        );
        let file_of = |bytes: &[u8]| {
            let mut file = tempfile::tempfile().unwrap();
            io::Write::write_all(&mut file, bytes).unwrap();
            file
        };
        let rom_of = |name: &str, bytes: &[u8]| ExpectedRom {
            name: name.into(),
            size: bytes.len() as u64,
            crc: Some(format!("{:08x}", crc32fast::hash(bytes))),
            md5: None,
            sha1: None,
            sha256: None,
            header: None,
        };
        // The ZIP is read for the first ROM, but its other member, stored and far larger than any read ahead of
        // it, only as it is finished, after every ROM is added; the loose source is read whole for the second ROM.
        let rest: Vec<u8> = (0..256u32 << 10)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("x.bin", stored).unwrap();
        io::Write::write_all(&mut zip, b"aaaa").unwrap();
        zip.start_file("rest.bin", stored).unwrap();
        io::Write::write_all(&mut zip, &rest).unwrap();
        let zip = file_of(&zip.finish().unwrap().into_inner());
        let zip_len = zip.metadata().unwrap().len();
        let loose = file_of(b"bbbbbb");
        let (a, b) = (rom_of("a.bin", b"aaaa"), rom_of("b.bin", b"bbbbbb"));
        // At each pause: how many of the Root's readers are taken, whether another Job waiting for one would get it,
        // and what the repack has read.
        let paused = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        REPACK_PAUSE.set(Some(Box::new({
            let (pool, paused, job) = (pool.clone(), paused.clone(), job.clone());
            let finished = std::cell::Cell::new(0);
            move |at: Repacked| {
                let taken = pool.taken();
                let other = pool.enter_unless(|| true);
                let at = match at {
                    Repacked::Added(rom) => format!("added {rom}"),
                    Repacked::Finished => {
                        finished.set(finished.get() + 1);
                        format!("finished source {}", finished.get() - 1)
                    }
                };
                paused
                    .borrow_mut()
                    .push((at, taken, other.is_some(), job.counted().read));
            }
        })));

        let (roms, library) = (job.tally(Some("roms")), job.tally(Some("library")));
        let dest = tempfile::tempfile().unwrap();
        repack_sources(
            &dest,
            &[(&a, 0, Some("x.bin")), (&b, 1, None)],
            &[(&zip, &roms), (&loose, &roms)],
            &library,
        )
        .unwrap();
        REPACK_PAUSE.set(None);

        let paused = paused.borrow();
        let held: Vec<_> = paused
            .iter()
            .map(|(at, taken, other, _)| (at.as_str(), *taken, *other))
            .collect();
        assert_eq!(
            held,
            [
                ("added a.bin", 1, false),
                ("added b.bin", 1, false),
                ("finished source 0", 1, false),
                ("finished source 1", 0, true),
            ],
            "the repack held the Root's only reader, and another Job waited, until its last source was finished"
        );
        assert!(
            paused[1].3 < rest.len() as u64 / 4 && paused[2].3 >= zip_len + 6,
            "most of the ZIP was read as it was finished, under the reader it still held: {paused:?}"
        );
        assert_eq!(pool.taken(), 0, "the repack gave its reader back");
    }

    fn zip_of(members: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for (name, bytes) in members {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            io::Write::write_all(&mut zip, bytes).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn probed(bytes: &[u8], limits: &ZipLimits) -> Probed {
        let mut file = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut file, bytes).unwrap();
        probe_within(&file, limits, &crate::meter::Tally::default()).unwrap()
    }

    fn refused(probed: Probed) -> String {
        match probed {
            Probed::Refused(why) => why,
            Probed::Read(probe) => panic!("read: {probe:?}"),
        }
    }

    #[test]
    fn a_zip_past_its_limits_or_holding_an_archive_is_refused_before_its_members_are_read() {
        let roomy = ZipLimits::default();
        let one_game = zip_of(&[("a.bin", b"aaaa"), ("b.bin", b"bbbb")]);
        assert!(matches!(probed(&one_game, &roomy), Probed::Read(p) if p.payloads.len() == 2));

        let few = ZipLimits {
            members: 1,
            ..roomy
        };
        assert!(refused(probed(&one_game, &few)).contains("2 members"));
        let small = ZipLimits {
            member_bytes: 3,
            ..roomy
        };
        assert!(refused(probed(&one_game, &small)).contains("a.bin expands to 4 bytes"));
        let tight = ZipLimits {
            total_bytes: 7,
            ..roomy
        };
        assert!(refused(probed(&one_game, &tight)).contains("expands to 8 bytes"));

        let by_name = zip_of(&[("game.bin", b"rom"), ("disc.7z", b"not really")]);
        assert!(refused(probed(&by_name, &roomy)).contains("disc.7z"));
        let by_magic = zip_of(&[("game.bin", b"rom"), ("data.bin", &one_game)]);
        assert!(refused(probed(&by_magic, &roomy)).contains("data.bin, which reads as ZIP"));
    }

    #[test]
    fn a_directory_declaring_more_members_than_allowed_is_refused_before_the_archive_is_opened() {
        let mut bytes = zip_of(&[("a.bin", b"aaaa")]);
        let end = bytes.len() - 22;
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        bytes[end + 8..end + 12].copy_from_slice(&[0x60, 0xea, 0x60, 0xea]);

        assert!(refused(probed(&bytes, &ZipLimits::default())).contains("60000 members"));
        // An Audit's probe allows any 32-bit count, but not a directory larger than its bound.
        bytes[end + 12..end + 16].copy_from_slice(&(100u32 << 20).to_le_bytes());
        let mut file = tempfile::tempfile().unwrap();
        io::Write::write_all(&mut file, &bytes).unwrap();
        let probe = probe(&file, &crate::meter::Tally::default()).unwrap();
        assert!(probe.payloads.is_empty(), "{probe:?}");
        assert!(probe.error.unwrap().contains("not read"));
    }

    #[test]
    fn a_member_that_expands_past_its_declared_size_is_refused_without_reading_on() {
        let mut bytes = zip_of(&[("zeros.bin", &[0u8; 100_000])]);
        // Declare 10 bytes, in both the local and central headers, for what expands to 100000.
        for (signature, offset) in [(b"PK\x03\x04", 22), (b"PK\x01\x02", 24)] {
            let at = bytes
                .windows(4)
                .position(|w| w == signature.as_slice())
                .unwrap();
            bytes[at + offset..at + offset + 4].copy_from_slice(&10u32.to_le_bytes());
        }

        match probed(&bytes, &ZipLimits::default()) {
            Probed::Refused(why) => assert!(why.contains("more than its archive says"), "{why}"),
            Probed::Read(probe) => {
                assert!(probe.payloads.is_empty(), "{probe:?}");
                assert!(probe.error.unwrap().contains("declared"));
            }
        }
    }
}
