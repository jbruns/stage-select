//! CHD (MAME's Compressed Hunks of Data): what a Play Library stores a disc as when its Storage Policy says so. Stage
//! Select makes each one itself, with chd-rs's writer under its own layout ([`make`]), then its own reader (ADR 0035)
//! takes every track back from it, without writing a file, to check each against the DAT before it is published, and
//! afterwards only its header is read. A placed CHD's tracks are taken the same way, by an Audit, a Return or a
//! cleanup, and a Disk's CHD (ADR 0026) is read every hunk of it: see [`verify_disk`] and [`verify`]. No other program
//! runs for any of it.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use stage_select_api::build::ExpectedRom;
use stage_select_api::storage::ChdKind;

use crate::hex;
use crate::meter::Tally;

/// The bytes of a CHD v5 header.
pub const V5_HEADER: usize = 124;

/// The bytes of a cue sheet read to find its tracks; a Redump sheet is a few kilobytes.
pub const CUE_MAX: u64 = 1 << 20;

/// What a CHD's header says of its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// The bytes its hunks expand to.
    pub logical_bytes: u64,
    /// The SHA-1 of its raw data, the expanded hunks alone, as hex: the same however it is compressed and whatever
    /// metadata it carries.
    pub raw_sha1: String,
    /// The SHA-1 of its raw data and its checksummed metadata, such as a CD's track list, together, as hex: the
    /// same however it is compressed, and what a CHD is checked by once it is verified.
    pub sha1: String,
    /// The combined SHA-1 of the parent CHD a delta CHD needs, as hex: none for a self-contained CHD, whose header
    /// holds zeros there.
    pub parent_sha1: Option<String>,
}

/// Why a CHD's header can't be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderRefusal {
    /// Its first bytes can't be read, or its header is cut short.
    Unread(String),
    /// It is no CHD.
    NotChd,
    /// It is a CHD of this version, one that isn't read where it was found.
    Version(u32),
}

impl HeaderRefusal {
    /// Why a CHD read as a Disk (ADR 0026, ADR 0035) can match none: one older than version 4 says to update it, and
    /// one newer than 5 that Stage Select doesn't read it yet.
    pub fn as_disk(self) -> String {
        match self {
            HeaderRefusal::Version(version) if version < 4 => format!(
                "it is a version {version} CHD, and only a version 4 or 5 CHD can match a disk; update it outside \
                 Stage Select, with chdman copy, then audit again"
            ),
            HeaderRefusal::Version(version) => format!(
                "it is a version {version} CHD, which Stage Select doesn't read yet; only a version 4 or 5 CHD can \
                 match a disk"
            ),
            refusal => refusal.why(),
        }
    }

    /// Why the CHD's header isn't read, where only versions 4 and 5 are.
    pub fn why(self) -> String {
        match self {
            HeaderRefusal::Unread(why) => why,
            HeaderRefusal::NotChd => "it is not a CHD".into(),
            HeaderRefusal::Version(version) => {
                format!("it is a version {version} CHD, and only versions 4 and 5 are read")
            }
        }
    }
}

/// The header of `file`, a CHD of version 4 or 5, read from its header's bytes alone: its tag, length and version are
/// checked, nothing past it is read. What a Build makes, and what a placed CHD is, is version 5; a Disk it copies
/// may be version 4 (ADR 0035).
pub fn header(file: &File) -> Result<Header, String> {
    read_header(file).map_err(HeaderRefusal::why)
}

/// The header of `file`, a CHD of version 4 or 5, as a Disk may be (ADR 0035), telling a header that can't be read
/// from one that is no CHD of those versions. Its tag, length and version are checked, nothing past it is read.
pub fn read_header(file: &File) -> Result<Header, HeaderRefusal> {
    crate_header(file).map(of)
}

/// What the CHD reader's header says, as hex.
fn of(h: stage_select_chd::Header) -> Header {
    Header {
        logical_bytes: h.logical_bytes,
        raw_sha1: hex(&h.raw_sha1),
        sha1: hex(&h.sha1),
        parent_sha1: h.parent_sha1.map(|p| hex(&p)),
    }
}

/// The header of `file` as the CHD reader reads it.
fn crate_header(file: &File) -> Result<stage_select_chd::Header, HeaderRefusal> {
    use stage_select_chd::Refusal;
    stage_select_chd::read_header(file).map_err(|refusal| match refusal {
        Refusal::Unread(e) => HeaderRefusal::Unread(format!("its CHD header can't be read: {e}")),
        Refusal::NotChd => HeaderRefusal::NotChd,
        Refusal::Version(version) => HeaderRefusal::Version(version),
        Refusal::CutShort => HeaderRefusal::Unread(
            "its CHD header can't be read: it is cut short, or its length isn't its version's header's".into(),
        ),
    })
}

/// The CHD `file`, read for its Disk: every byte of it, its header, map and metadata as well as its hunks, paid for
/// under the read cap of the Root it is counted in by `tally`, as a ZIP's central directory is with its members; but
/// counted as read only once its hunks are expanded and hashed ([`Tally::hashed`]), so that a disk's progress is the
/// bytes it holds, and its pace the bytes it takes on disk.
pub(crate) struct DiskFile<'a> {
    pub file: &'a File,
    pub tally: &'a Tally,
}

impl stage_select_chd::Source for DiskFile<'_> {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        self.tally.read_uncounted_at(self.file, buf, offset)
    }
}

/// What Stage Select's read of a Disk's CHD found, as its outcome (ADR 0035): what it holds not being what its header
/// says is a verdict on the file; a read stopped, or failing for a reason that says nothing of the file, is none.
pub(crate) fn unverified(failure: stage_select_chd::Failure) -> Unverified {
    use stage_select_chd::Failure;
    match failure {
        Failure::Io(ref e) if !crate::meter::is_cancelled(e) => {
            Unverified::Unchecked(failure.why())
        }
        Failure::Io(_) | Failure::Cancelled => {
            Unverified::Unchecked("you cancelled it before its CHD was read".into())
        }
        Failure::Damaged(_) | Failure::Unsupported(_) | Failure::NoSha1 | Failure::Mismatch(_) => {
            Unverified::Refuted(failure.why())
        }
    }
}

/// Verifies the Disk's CHD `file` on this thread, with Stage Select's own reader (ADR 0035): every hunk expanded and
/// its CRC checked, its map's CRC checked, and its raw and overall SHA-1s computed and found to be its header's. Its
/// hunks are read as payload under a permit of the Root's readers, as `tally` says, and `cancelled` is asked before
/// each. Returns the overall SHA-1, as hex. Nothing is written, and no other program runs.
pub fn verify_disk(
    file: &File,
    tally: &Tally,
    cancelled: &dyn Fn() -> bool,
) -> Result<String, Unverified> {
    let header = crate_header(file).map_err(|r| Unverified::Unchecked(r.as_disk()))?;
    let _reading = tally.reader();
    let source = DiskFile { file, tally };
    let verified = stage_select_chd::verify(&source, &header, cancelled, &mut |n| tally.hashed(n))
        .map_err(unverified)?;
    tally.file_read();
    Ok(hex(&verified.sha1))
}

/// The file each track of the cue sheet `cue` is read from, in order, by this reader's own reading, which isn't
/// chdman's: one `FILE` per track, each naming a plain file beside the sheet, as a Redump sheet does. A sheet with a
/// `FILE` holding no track or several is refused, since a CHD is made, and checked, one file a track. Only a sheet the
/// maker refuses is read this way ([`track_files`]): one chdman may have made a CHD of all the same.
fn cue_tracks(cue: &[u8]) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(cue).map_err(|_| "its cue sheet is not UTF-8 text")?;
    let mut files: Vec<(String, usize)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let mut words = line.splitn(2, char::is_whitespace);
        match words.next().map(str::to_ascii_uppercase).as_deref() {
            Some("FILE") => {
                let rest = words.next().unwrap_or_default().trim();
                let name = match rest.strip_prefix('"') {
                    Some(quoted) => quoted.split_once('"').map(|(name, _)| name),
                    None => rest.split_whitespace().next(),
                }
                .filter(|n| !n.is_empty())
                .ok_or_else(|| format!("its cue sheet has a FILE line naming no file: {line}"))?;
                if name.contains(['/', '\\']) || name == "." || name == ".." {
                    return Err(format!(
                        "its cue sheet names {name}, which is not a file beside it"
                    ));
                }
                files.push((name.to_owned(), 0));
            }
            Some("TRACK") => match files.last_mut() {
                Some((_, tracks)) => *tracks += 1,
                None => return Err("its cue sheet has a TRACK before any FILE".into()),
            },
            _ => {}
        }
    }
    if files.is_empty() {
        return Err("its cue sheet names no file".into());
    }
    if let Some((name, n)) = files.iter().find(|(_, n)| *n != 1) {
        return Err(format!(
            "its cue sheet reads {n} tracks from {name}, and a CHD is checked one track per file"
        ));
    }
    Ok(files.into_iter().map(|(name, _)| name).collect())
}

/// The DAT's ROM for each track the cue sheet names, `names` as the maker or [`cue_tracks`] reads them, in its order: only when the
/// sheet names each of the DAT's `.bin` files exactly once, and nothing else. A track named twice could stand in for
/// one never named, which extraction would then never check.
pub fn cue_matches<'a>(
    names: &[String],
    roms: &'a [ExpectedRom],
) -> Result<Vec<&'a ExpectedRom>, String> {
    let bins: Vec<&ExpectedRom> = roms
        .iter()
        .filter(|r| !r.name.to_ascii_lowercase().ends_with(".cue"))
        .collect();
    let mut problems = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if !bins.iter().any(|r| r.name == *name) {
            problems.push(format!("names {name}, which the DAT doesn't list"));
        } else if names[..i].iter().filter(|n| *n == name).count() == 1 {
            problems.push(format!("names {name} more than once"));
        }
    }
    for rom in &bins {
        if !names.contains(&rom.name) {
            problems.push(format!("leaves out {}", rom.name));
        }
    }
    if !problems.is_empty() {
        return Err(format!(
            "its cue sheet must name each of the DAT's tracks once, but it {}",
            problems.join(", and ")
        ));
    }
    Ok(names
        .iter()
        .map(|name| {
            *bins
                .iter()
                .find(|r| r.name == *name)
                .expect("checked above")
        })
        .collect())
}

/// The size the DAT lists for the ROM `name` among `roms`, standing in for its file's before a build has checked it.
fn dat_size(roms: &[ExpectedRom], name: &str) -> std::io::Result<u64> {
    roms.iter()
        .find(|r| r.name == name)
        .map(|r| r.size)
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "the DAT lists no such ROM")
        })
}

/// Whether the CHD of the disc whose ROMs are `roms`, with its cue sheet `cue` for a CD, is a large one: more than
/// `threshold` hunks, as the maker lays it out from the DAT's sizes, a GD-ROM's padding up to its high-density area and
/// its pregaps moved included, or a DVD's image in 4,096-byte hunks.
pub fn is_large(
    kind: ChdKind,
    cue: Option<&[u8]>,
    roms: &[ExpectedRom],
    threshold: u64,
) -> Result<bool, String> {
    use stage_select_chd::make::{Disc, Sheet};
    let disc = match (kind, cue) {
        (ChdKind::Dvd, _) => {
            let iso = roms
                .iter()
                .find(|r| r.name.to_ascii_lowercase().ends_with(".iso"))
                .ok_or("a DVD is built from its .iso")?;
            Disc::dvd(iso.size)?
        }
        (ChdKind::Cd, Some(cue)) => Disc::Cd(Sheet::parse(cue, &mut |name| dat_size(roms, name))?),
        (ChdKind::Cd, None) => return Err("a CD is built from its .cue".into()),
    };
    Ok(disc.hunks() > threshold)
}

/// Why a CD whose ROMs are `roms` can't be made a CHD from its cue sheet `cue`, if it can't: what the maker refuses
/// (ADR 0035), or a sheet the readers a build matches and checks its tracks by can't follow. A plan and a build both
/// ask this of the same bytes, so a plan never lays out a CHD its build would refuse. The DAT's sizes stand in for the
/// files', which a build checks against them before it makes the CHD.
pub fn cue_refusal(cue: &[u8], roms: &[ExpectedRom]) -> Result<(), String> {
    let sheet = maker_sheet(cue, roms)?;
    cue_matches(&sheet_files(&sheet), roms)?;
    stage_select_chd::make::Disc::Cd(sheet).within_limit()
}

/// The largest DVD image a CHD is made of: the maker refuses a larger one (#565).
pub use stage_select_api::settings::DVD_IMAGE_LIMIT;

/// Why a DVD whose ROMs are `roms` can't be made a CHD of its `.iso`, if it can't: its image, by the DAT's size, is
/// larger than `limit`, which is [`DVD_IMAGE_LIMIT`] but where a test sets a smaller one, or the maker refuses it. A
/// plan and a build both ask this, so a plan never lays out a CHD its build would refuse, and a build refuses one an
/// older plan laid out before it writes anything for it.
pub fn image_refusal(roms: &[ExpectedRom], limit: u64) -> Result<(), String> {
    let iso = roms
        .iter()
        .find(|r| r.name.to_ascii_lowercase().ends_with(".iso"))
        .ok_or("a DVD is built from its .iso")?;
    if iso.size > limit {
        return Err(stage_select_chd::make::image_too_large(iso.size, limit));
    }
    stage_select_chd::make::Disc::dvd(iso.size).map(drop)
}

/// What the maker makes of the cue sheet `cue`, with the DAT's sizes of its files `roms`, or why it refuses it.
fn maker_sheet(cue: &[u8], roms: &[ExpectedRom]) -> Result<stage_select_chd::make::Sheet, String> {
    stage_select_chd::make::Sheet::parse(cue, &mut |name| dat_size(roms, name))
}

/// The file each track of `sheet` is read from, in order.
fn sheet_files(sheet: &stage_select_chd::make::Sheet) -> Vec<String> {
    sheet.files().into_iter().map(str::to_owned).collect()
}

/// The DAT's ROM for each track of the cue sheet `cue`, in order, as chdman reads the sheet: by the maker's reading
/// wherever it makes the disc, so that a sheet it makes is never refused by another reading. A sheet it refuses, of
/// which chdman may have made a CHD all the same, is read as [`cue_tracks`] reads it.
pub fn track_files<'r>(
    cue: &[u8],
    roms: &'r [ExpectedRom],
) -> Result<Vec<&'r ExpectedRom>, String> {
    match maker_sheet(cue, roms) {
        Ok(sheet) => cue_matches(&sheet_files(&sheet), roms),
        Err(_) => cue_matches(&cue_tracks(cue)?, roms),
    }
}

/// The sector a GD-ROM's high-density area starts at: chdman pads the single-density area up to it.
const GD_HIGH_DENSITY: u64 = stage_select_chd::cd::GD_HIGH_DENSITY as u64;

/// The tracks a CD's CHD `file` lists in its metadata, by number, and whether it is a GD-ROM; only the metadata is
/// read, never its hunks. Its header, of version 4 or 5, says where the metadata starts.
fn chd_tracks(file: &File) -> Result<stage_select_chd::cd::Toc, String> {
    let header = crate_header(file).map_err(HeaderRefusal::why)?;
    stage_select_chd::cd::toc(file, &header)
}

/// Whether the CHD `file` can hold no more than the disc whose files are `bins`, before its tracks are read:
/// a CD's `.bin` tracks in its cue sheet's order, or a DVD's image. A CD's track metadata, which chdman sizes what it
/// gives back by, must list those tracks, each in raw 2352-byte sectors, and as many sectors as the DAT's track; a
/// GD-ROM's tracks shift sectors between them, so their sectors together, less the padding up to its high-density
/// area, must be the DAT's. Its header's logical size must then be no more than those sectors, each track rounded up
/// to chdman's 4-sector padding, at 2448 bytes a sector, its data and subcode; a DVD's no more than its image in whole
/// 2048-byte sectors.
pub fn fits(file: &File, kind: ChdKind, bins: &[&ExpectedRom]) -> Result<(), String> {
    let logical = header(file)?.logical_bytes;
    let (bound, what) = match kind {
        ChdKind::Dvd => (
            bins.iter()
                .map(|r| r.size.div_ceil(2048) * 2048)
                .sum::<u64>(),
            "the DAT's image takes",
        ),
        ChdKind::Cd => {
            let stage_select_chd::cd::Toc { gd, tracks } = chd_tracks(file)?;
            if tracks.len() != bins.len() {
                return Err(format!(
                    "it has {} tracks, and the DAT's cue sheet lists {}",
                    tracks.len(),
                    bins.len()
                ));
            }
            let mut wanted = 0u64;
            for (track, rom) in tracks.iter().zip(bins) {
                let n = track.number;
                if !matches!(track.kind.as_str(), "MODE1_RAW" | "MODE2_RAW" | "AUDIO") {
                    return Err(format!(
                        "track {n} is {}, which doesn't give back the 2352-byte sectors the DAT's tracks hold",
                        track.kind
                    ));
                }
                if rom.size % 2352 != 0 {
                    return Err(format!("{} is not whole 2352-byte sectors", rom.name));
                }
                let sectors = rom.size / 2352;
                let (frames, pad) = (u64::from(track.frames), u64::from(track.pad));
                if pad > frames {
                    return Err(format!("track {n} pads more sectors than it has"));
                }
                if !gd && frames != sectors {
                    return Err(format!(
                        "track {n} has {frames} frames, and the DAT's {} has {sectors}",
                        rom.name
                    ));
                }
                wanted += sectors;
            }
            let given: u64 = tracks
                .iter()
                .map(|t| u64::from(t.frames - t.pad))
                .fold(0, u64::saturating_add);
            let pad: u64 = tracks
                .iter()
                .map(|t| u64::from(t.pad))
                .fold(0, u64::saturating_add);
            if gd && (given != wanted || pad > GD_HIGH_DENSITY) {
                return Err(format!(
                    "its tracks give back {given} sectors after {pad} of padding, and the DAT's hold {wanted}"
                ));
            }
            (
                tracks
                    .iter()
                    .map(|t| {
                        u64::from(t.frames)
                            .next_multiple_of(CD_TRACK_PADDING)
                            .saturating_mul(CD_FRAME)
                    })
                    .fold(0, u64::saturating_add),
                "its tracks take",
            )
        }
    };
    if logical > bound {
        return Err(format!(
            "its header says it expands to {logical} bytes, more than the {bound} {what}"
        ));
    }
    Ok(())
}

/// The bytes a CD's CHD keeps for each sector: 2352 of data and 96 of subcode.
const CD_FRAME: u64 = stage_select_chd::cd::FRAME_BYTES as u64;

/// The sectors chdman pads each CD track to a multiple of.
const CD_TRACK_PADDING: u64 = stage_select_chd::cd::TRACK_PADDING as u64;

/// Why making, checking or extracting a CHD stopped short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// You cancelled it.
    Cancelled,
    /// It failed, or what it gave back does not match the DAT: why.
    Failed(String),
    /// What the CHD gives back proves it doesn't hold the disc the DAT lists: a track or image of another size, other
    /// bytes or another count, or a CHD found damaged. Never a failure to read or write: that says nothing of what the
    /// CHD holds.
    Corrupt(String),
}

impl Stop {
    /// Why it stopped, however it did.
    pub fn why(&self) -> String {
        match self {
            Stop::Cancelled => "you cancelled it".into(),
            Stop::Failed(why) | Stop::Corrupt(why) => why.clone(),
        }
    }
}

/// Why a Disk's CHD isn't proven to hold the data its header's SHA-1s say (ADR 0026, ADR 0035).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unverified {
    /// It was read, and isn't what its header says: a SHA-1 its data doesn't hash to, a hunk or map that fails its
    /// CRC, a damaged or cut short file, no SHA-1 to check, as an uncompressed CHD has, or a codec or parent CHD it
    /// can't be read without. A verdict on the file, which holds while it is unchanged.
    Refuted(String),
    /// Nothing was learnt of it, as when it couldn't be read for a reason that says nothing of what it holds, or its
    /// read was stopped: it may verify once that is put right, so it is never kept as the file's read.
    Unchecked(String),
}

impl Unverified {
    /// Why it isn't verified, whichever it is.
    pub fn why(self) -> String {
        match self {
            Unverified::Refuted(why) | Unverified::Unchecked(why) => why,
        }
    }
}

impl From<String> for Stop {
    fn from(why: String) -> Stop {
        Stop::Failed(why)
    }
}

/// Makes the CHD `out`, a new file, of the disc whose files are written loose in the folder `input`, `main` being its
/// `.cue` or `.iso`, with Stage Select's own writer (ADR 0035): chd-rs's codecs and writer, under the layout chdman
/// 0.289's `createcd` and `createdvd` give the same input, which the oracle tests check. It compresses on `threads`
/// threads; what it reads and writes is counted to `tally`, and `cancelled` is asked before each hunk. A cue sheet
/// whose layout those tests don't cover is refused before anything is written, saying why. What `out` holds once it
/// fails is no CHD, and is for the caller to remove.
pub fn make(
    input: &Path,
    main: &str,
    kind: ChdKind,
    out: &Path,
    threads: NonZeroUsize,
    tally: &Tally,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), Stop> {
    use stage_select_chd::make::{Disc, Sheet};
    use std::os::unix::fs::FileExt;
    let open = |name: &str| {
        File::open(input.join(name)).map_err(|e| format!("{}: {e}", input.join(name).display()))
    };
    let size = |file: &File, name: &str| {
        file.metadata()
            .map(|m| m.len())
            .map_err(|e| format!("{name}: {e}"))
    };
    let main_file = open(main)?;
    let (disc, files) = match kind {
        ChdKind::Dvd => {
            let disc = Disc::dvd(size(&main_file, main)?)?;
            (disc, vec![main_file])
        }
        ChdKind::Cd => {
            let cue = read_cue(&main_file)?;
            let mut files: Vec<(String, File)> = Vec::new();
            let sheet = Sheet::parse(&cue, &mut |name| {
                let file = File::open(input.join(name))?;
                let bytes = file.metadata()?.len();
                files.push((name.to_owned(), file));
                Ok(bytes)
            })?;
            let disc = Disc::Cd(sheet);
            let files = disc
                .files()
                .iter()
                .map(|name| {
                    files
                        .iter()
                        .position(|(n, _)| n == name)
                        .map(|i| files.swap_remove(i).1)
                        .ok_or_else(|| format!("{name}: it was not opened"))
                })
                .collect::<Result<Vec<File>, String>>()?;
            (disc, files)
        }
    };
    let written = File::create_new(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let made = stage_select_chd::make::make(
        &disc,
        &mut |i, at, buf| {
            files[i].read_exact_at(buf, at)?;
            tally.read(buf.len())
        },
        crate::meter::Metered::new(&written, tally),
        threads,
        cancelled,
        &mut |_| {},
    );
    match made {
        Ok(_) => {}
        Err(stage_select_chd::make::Failure::Cancelled) => return Err(Stop::Cancelled),
        Err(stage_select_chd::make::Failure::Io(ref e)) if crate::meter::is_cancelled(e) => {
            return Err(Stop::Cancelled);
        }
        // A capped write stopped by a cancel reaches chd-rs's writer, which keeps only its kind: a failure once the
        // Job is cancelled is the cancel.
        Err(_) if cancelled() => return Err(Stop::Cancelled),
        Err(failure) => return Err(Stop::Failed(failure.why())),
    }
    written
        .sync_all()
        .map_err(|e| format!("{}: {e}", out.display()))?;
    tally.file_written();
    Ok(())
}

/// The disc a placed CHD holds, as its ROMs `roms` of Game `game` say: whether it is a CD or a DVD, a CD's cue sheet,
/// `cue`, which it doesn't hold, and the ROMs it gives back once extracted, in order: each track the cue sheet names,
/// or a DVD's image.
pub fn disc_of<'r>(
    game: &str,
    roms: &'r [ExpectedRom],
    cue: Option<&[u8]>,
) -> Result<(ChdKind, Vec<&'r ExpectedRom>), String> {
    let sized: Vec<(&str, u64)> = roms.iter().map(|r| (r.name.as_str(), r.size)).collect();
    let kind = stage_select_api::storage::chd_of(game, &sized).map_err(str::to_owned)?;
    let bins = match (kind, cue) {
        (ChdKind::Cd, Some(cue)) => track_files(cue, roms)?,
        (ChdKind::Cd, None) => return Err("a CD is extracted by its cue sheet".into()),
        (ChdKind::Dvd, _) => roms.iter().collect(),
    };
    Ok((kind, bins))
}

/// What the CHD `file` gives back of the disc whose files are `bins`, in order: a CD's tracks as a cue sheet of one file
/// a track lays them out, or a DVD's image, each the size of its ROM; and its header. Its header and a CD's track
/// metadata are first checked not to say it holds more than the disc does ([`fits`]).
pub(crate) fn layout_of(
    file: &File,
    kind: ChdKind,
    bins: &[&ExpectedRom],
) -> Result<(stage_select_chd::Header, stage_select_chd::cd::Layout), Stop> {
    use stage_select_chd::cd::{Layout, toc};
    let unfit = |why: String| Stop::Corrupt(format!("{why}; it was not read further"));
    fits(file, kind, bins).map_err(unfit)?;
    let header = crate_header(file).map_err(|r| Stop::Failed(r.why()))?;
    let layout = match kind {
        ChdKind::Dvd => Layout::image(&header),
        ChdKind::Cd => Layout::cue_bin(&toc(file, &header).map_err(unfit)?).map_err(unfit)?,
    };
    if layout.tracks.len() != bins.len() {
        return Err(Stop::Corrupt(format!(
            "it gives back {} tracks, not the {} the DAT lists",
            layout.tracks.len(),
            bins.len()
        )));
    }
    for (given, rom) in layout.tracks.iter().zip(bins) {
        if given.bytes != rom.size {
            return Err(Stop::Corrupt(format!(
                "{}: it gives back {} bytes, not the DAT's {}",
                rom.name, given.bytes, rom.size
            )));
        }
    }
    Ok((header, layout))
}

/// Takes each track the CHD `file` gives back of the disc whose files are `bins`, in order, with Stage Select's own
/// reader (ADR 0035): every hunk read through `file`, expanded and checked against its CRC, each track's bytes hashed
/// and handed to `out` with its index as they come, and each checked to hash to its ROM once all are taken. `file` must
/// hold still, by its size, modification time and change time, from before it is read until after. Its hunks are read
/// as a Disk's are, paid for under the read cap of the Root `tally` counts, and counted as read as they expand; under a
/// permit of its readers. `cancelled` is asked before each hunk. Once all are read, its data and metadata are checked
/// to hash to the SHA-1s its header records. With `made`, the disc the maker makes of the DAT's files, it must also be
/// the CHD the maker writes of it ([`same_as_made`]). Returns its header.
fn take_tracks(
    file: &File,
    kind: ChdKind,
    bins: &[&ExpectedRom],
    made: Option<&stage_select_chd::make::Disc>,
    tally: &Tally,
    cancelled: &dyn Fn() -> bool,
    out: &mut stage_select_chd::cd::Sink<'_, String>,
) -> Result<Header, Stop> {
    use stage_select_chd::Failure;
    let seen = |file: &File| {
        file.metadata()
            .ok()
            .and_then(|m| crate::FileStamp::from_metadata(&m))
            .ok_or_else(|| {
                Stop::Failed("it can't be told whether it changed while it was read".into())
            })
    };
    let before = seen(file)?;
    let (header, layout) = layout_of(file, kind, bins)?;
    let layout = match made {
        Some(disc) => {
            same_as_made(file, &header, disc)?;
            layout.bare()
        }
        None => layout,
    };
    let mut hashers: Vec<crate::payload::Hasher> = bins
        .iter()
        .map(|r| crate::payload::Hasher::with_header(r.header))
        .collect();
    let mut refused = None;
    let taken = {
        let _reading = tally.reader();
        let source = DiskFile { file, tally };
        stage_select_chd::cd::extract(
            &source,
            &header,
            layout,
            cancelled,
            &mut |n| tally.hashed(n),
            &mut |i, bytes| {
                hashers[i].update(bytes);
                out(i, bytes).map_err(|why| {
                    refused = Some(why);
                    Failure::Cancelled
                })
            },
        )
    };
    tally.file_read();
    match taken {
        Ok(()) => {}
        Err(_) if let Some(why) = refused.take() => return Err(Stop::Failed(why)),
        Err(Failure::Cancelled) => return Err(Stop::Cancelled),
        Err(failure @ Failure::Io(_)) => return Err(Stop::Failed(failure.why())),
        Err(failure) => return Err(Stop::Corrupt(failure.why())),
    }
    if seen(file)? != before {
        return Err(Stop::Failed("it changed while it was read".into()));
    }
    for (hasher, rom) in hashers.into_iter().zip(bins) {
        if !crate::build::matches(&hasher.finish(), rom) {
            return Err(Stop::Corrupt(format!(
                "it gave back other bytes: {}: it does not hash to the DAT's ROM",
                rom.name
            )));
        }
    }
    Ok(of(header))
}

/// Whether the CHD `file`, whose header is `header`, is the one the maker writes of `disc` in all its header and
/// metadata say of the disc: the same logical size, and the same metadata, every entry's tag, text and checksum flag
/// alike, so the same track list, CD or GD-ROM, pads and pregaps. Its data is the maker's once each track gives back the
/// DAT's bytes and every other byte is zero ([`stage_select_chd::cd::Layout::bare`]); its header's SHA-1s are then the
/// maker's, as the read checks them against what it holds.
fn same_as_made(
    file: &File,
    header: &stage_select_chd::Header,
    disc: &stage_select_chd::make::Disc,
) -> Result<(), Stop> {
    let not = |why: String| {
        Stop::Failed(format!(
            "it is not the CHD a build makes of the DAT's files: {why}"
        ))
    };
    if header.logical_bytes != disc.logical_bytes() {
        return Err(not(format!(
            "it holds {} bytes of data, not {}",
            header.logical_bytes,
            disc.logical_bytes()
        )));
    }
    let mut found = stage_select_chd::cd::metadata(file, header).map_err(not)?;
    let mut made = disc.metadata();
    found.sort();
    made.sort();
    let missing = made.iter().find(|m| !found.contains(m));
    let extra = found.iter().find(|m| !made.contains(m));
    let checksum = |m: &stage_select_chd::cd::Meta| match m.checksummed {
        true => "",
        false => ", which its SHA-1 doesn't cover",
    };
    match (extra, missing) {
        (None, None) => Ok(()),
        (Some(extra), Some(missing)) => Err(not(format!(
            "its metadata holds `{}`{}, where a build writes `{}`",
            extra.shown(),
            checksum(extra),
            missing.shown()
        ))),
        (Some(extra), None) => Err(not(format!(
            "its metadata holds `{}`{}, which a build doesn't write",
            extra.shown(),
            checksum(extra)
        ))),
        (None, Some(missing)) => Err(not(format!(
            "its metadata lacks `{}`, which a build writes",
            missing.shown()
        ))),
    }
}

/// The disc's files a CHD gives back, as the DAT lists them: each track its cue sheet `cue` names, in order, or a DVD's
/// image.
fn files_given<'r>(
    kind: ChdKind,
    cue: Option<&[u8]>,
    roms: &'r [ExpectedRom],
) -> Result<Vec<&'r ExpectedRom>, Stop> {
    match (kind, cue) {
        (ChdKind::Cd, Some(cue)) => Ok(track_files(cue, roms)?),
        (ChdKind::Dvd, None) => Ok(roms.iter().collect()),
        _ => Err(Stop::Failed("a CD is checked by its cue sheet".into())),
    }
}

/// Checks what the CHD `file` gives back against the disc's ROMs `roms`, as [`take_tracks`] reads it: each track
/// against the `.bin` its cue sheet `cue` names, or the image against the `.iso`. Nothing is written. Returns its header
/// once every one matches. The cue sheet itself is not in the CHD; it was checked against the DAT before it was made.
pub fn verify(
    file: &File,
    kind: ChdKind,
    cue: Option<&[u8]>,
    roms: &[ExpectedRom],
    tally: &Tally,
    cancelled: &dyn Fn() -> bool,
) -> Result<Header, Stop> {
    let bins = files_given(kind, cue, roms)?;
    take_tracks(
        file,
        kind,
        &bins,
        None,
        tally,
        cancelled,
        &mut |_, _| Ok(()),
    )
}

/// As [`verify`], for a CHD a build did not make, such as one you laid out yourself: it is adopted only as the CHD the
/// maker writes of the DAT's files, a CD's from its cue sheet `cue` or a DVD's image, in everything the maker determines
/// of it: its logical size, its metadata, and its data, each track the DAT's bytes and every other byte zero. Its
/// compression and hunk size may be other, which change neither. A CD whose cue sheet the maker refuses has no CHD a
/// build makes, so none is adopted for it. A DVD's is adopted whatever its image's size, even one larger than a build
/// makes a CHD of (#565): its logical size, metadata and data are the DAT's image's all the same, and reading it holds
/// what an Audit's read holds, a few MiB whatever its hunks. A Build makes its CHD from the DAT's files, so it is the maker's by
/// construction; a CHD you made is not.
pub fn verify_adopted(
    file: &File,
    kind: ChdKind,
    cue: Option<&[u8]>,
    roms: &[ExpectedRom],
    tally: &Tally,
    cancelled: &dyn Fn() -> bool,
) -> Result<Header, Stop> {
    let bins = files_given(kind, cue, roms)?;
    let made = match (kind, cue) {
        (ChdKind::Cd, Some(cue)) => maker_sheet(cue, roms)
            .map(stage_select_chd::make::Disc::Cd)
            .map_err(|why| {
                Stop::Failed(format!(
                    "a build can't make a CHD of the DAT's cue sheet, so none is adopted for it: {why}"
                ))
            })?,
        // Whatever the image's size: the limit bounds making a CHD, not what one holds (#565).
        _ => stage_select_chd::make::Disc::dvd_of_any_size(bins.iter().map(|r| r.size).sum())
            .map_err(Stop::Failed)?,
    };
    take_tracks(
        file,
        kind,
        &bins,
        Some(&made),
        tally,
        cancelled,
        &mut |_, _| Ok(()),
    )
}

/// Extracts the CHD `file` of a disc whose files are `bins`, in order, into the new folder `out`, as [`take_tracks`]
/// reads it: a file `t1.bin` onwards for each track of a CD, or `x.iso` for a DVD's image, each checked to hash to its
/// ROM. No file is written past its ROM's size. What is read of `file` is counted to `from`, what is written to `to`.
/// Returns its header, and each ROM's name with the file that holds it.
pub fn extract(
    file: &File,
    kind: ChdKind,
    bins: &[&ExpectedRom],
    out: &Path,
    (from, to): (&Tally, &Tally),
    cancelled: &dyn Fn() -> bool,
) -> Result<(Header, Vec<(String, PathBuf)>), Stop> {
    std::fs::create_dir(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let paths: Vec<PathBuf> = match kind {
        ChdKind::Cd => (1..=bins.len())
            .map(|n| out.join(format!("t{n}.bin")))
            .collect(),
        ChdKind::Dvd => vec![out.join("x.iso")],
    };
    let mut files = Vec::with_capacity(paths.len());
    for path in &paths {
        let file = File::create_new(path).map_err(|e| format!("{}: {e}", path.display()))?;
        files.push(std::io::BufWriter::with_capacity(1 << 16, file));
    }
    let mut written = vec![0u64; bins.len()];
    let header = take_tracks(file, kind, bins, None, from, cancelled, &mut |i, bytes| {
        written[i] += bytes.len() as u64;
        if written[i] > bins[i].size {
            return Err(format!(
                "{}: it gives back more than the DAT's {} bytes",
                bins[i].name, bins[i].size
            ));
        }
        std::io::Write::write_all(&mut crate::meter::Metered::new(&mut files[i], to), bytes)
            .map_err(|e| format!("{}: {e}", paths[i].display()))
    })?;
    for (writer, path) in files.into_iter().zip(&paths) {
        writer
            .into_inner()
            .map_err(|e| e.into_error())
            .and_then(|f| f.sync_all())
            .map_err(|e| Stop::Failed(format!("{}: {e}", path.display())))?;
        to.file_written();
    }
    let named = bins.iter().map(|r| r.name.clone()).zip(paths).collect();
    Ok((header, named))
}

/// Reads at most [`CUE_MAX`] bytes of the cue sheet `file` from its start.
pub fn read_cue(file: &File) -> Result<Vec<u8>, String> {
    let mut reader = file;
    reader.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    reader
        .take(CUE_MAX + 1)
        .read_to_end(&mut out)
        .map_err(|e| e.to_string())?;
    if out.len() as u64 > CUE_MAX {
        return Err(format!("its cue sheet is more than {CUE_MAX} bytes"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn v5(raw: [u8; 20], sha1: [u8; 20]) -> Vec<u8> {
        let mut h = vec![0u8; V5_HEADER];
        h[0..8].copy_from_slice(b"MComprHD");
        h[8..12].copy_from_slice(&(V5_HEADER as u32).to_be_bytes());
        h[12..16].copy_from_slice(&5u32.to_be_bytes());
        h[32..40].copy_from_slice(&4096u64.to_be_bytes());
        h[64..84].copy_from_slice(&raw);
        h[84..104].copy_from_slice(&sha1);
        h
    }

    fn file_of(bytes: &[u8]) -> File {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(bytes).unwrap();
        f
    }

    #[test]
    fn a_v5_header_gives_its_raw_and_combined_sha1() {
        let mut bytes = v5([0xab; 20], [0x01; 20]);
        bytes.extend_from_slice(&[0xff; 64]);
        let h = header(&file_of(&bytes)).unwrap();
        assert_eq!(h.raw_sha1, "ab".repeat(20));
        assert_eq!(h.sha1, "01".repeat(20));
        assert_eq!(h.logical_bytes, 4096);
    }

    #[test]
    fn anything_but_a_v4_or_v5_chd_is_refused() {
        let mut v3 = v5([0; 20], [0; 20]);
        v3[12..16].copy_from_slice(&3u32.to_be_bytes());
        assert!(header(&file_of(&v3)).unwrap_err().contains("version 3"));
        assert_eq!(
            header(&file_of(&[0u8; V5_HEADER])).unwrap_err(),
            "it is not a CHD"
        );
        assert!(header(&file_of(b"MComprHD")).is_err());
    }

    #[test]
    fn a_cue_sheet_names_one_file_per_track() {
        let cue = b"FILE \"A (Track 1).bin\" BINARY\r\n  TRACK 01 MODE2/2352\r\n    INDEX 01 00:00:00\r\n\
                    file \"A (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n";
        assert_eq!(
            cue_tracks(cue).unwrap(),
            vec!["A (Track 1).bin".to_string(), "A (Track 2).bin".into()]
        );
        assert!(cue_tracks(b"FILE \"a.bin\" BINARY\n TRACK 01 AUDIO\n TRACK 02 AUDIO\n").is_err());
        assert!(cue_tracks(b"FILE \"../a.bin\" BINARY\n TRACK 01 AUDIO\n").is_err());
        assert!(cue_tracks(b"TRACK 01 AUDIO\n").is_err());
        assert!(cue_tracks(b"REM nothing\n").is_err());
    }

    fn rom(name: &str) -> ExpectedRom {
        ExpectedRom {
            name: name.into(),
            size: 2352,
            crc: None,
            md5: None,
            sha1: None,
            sha256: None,
            header: None,
        }
    }

    fn sized(name: &str, size: u64) -> ExpectedRom {
        ExpectedRom { size, ..rom(name) }
    }

    /// A disc is large past the threshold by the hunks the maker lays out: a CD's frames, each track padded to four,
    /// a GD-ROM's single-density area padded up to its high-density area, and a DVD's image, each on both sides of it.
    #[test]
    fn a_disc_is_large_by_the_hunks_the_maker_lays_out_on_either_side_of_the_threshold() {
        use stage_select_api::settings::LARGE_CHD_HUNKS as AT;
        let large = |kind, cue: Option<&str>, roms: &[ExpectedRom]| {
            is_large(kind, cue.map(str::as_bytes), roms, AT).unwrap()
        };
        let cd = "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        let frames = |n: u64| [sized("t1.bin", 2352 * n)];
        assert!(
            !large(ChdKind::Cd, Some(cd), &frames(AT * 8)),
            "exactly the threshold"
        );
        assert!(
            large(ChdKind::Cd, Some(cd), &frames(AT * 8 + 1)),
            "a frame more, padded to four"
        );

        let dvd = |bytes: u64| [sized("x.iso", bytes)];
        assert!(!large(ChdKind::Dvd, None, &dvd(AT * 4096)));
        assert!(large(ChdKind::Dvd, None, &dvd(AT * 4096 + 2048)));

        // As the input's tracks count, 300 + 228 + 2,096,624 frames come to the threshold exactly; the maker pads the
        // single-density area up to sector 45,000, past it.
        let gd = "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                  FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
                  REM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n";
        let tracks = |third: u64| {
            [
                sized("t1.bin", 2352 * 300),
                sized("t2.bin", 2352 * 228),
                sized("t3.bin", 2352 * third),
            ]
        };
        assert_eq!((300 + 228 + 2_096_624_u64).div_ceil(8), AT);
        assert!(large(ChdKind::Cd, Some(gd), &tracks(2_096_624)));
        let made = |third| {
            let sheet = stage_select_chd::make::Sheet::parse(gd.as_bytes(), &mut |n| {
                dat_size(&tracks(third), n)
            })
            .unwrap();
            stage_select_chd::make::Disc::Cd(sheet).hunks()
        };
        // Track 2's pregap moves to track 1, 450 frames padded to 452; track 2's 78 are padded up to sector 45,000 and to
        // four, 44,552: 2,141,628 frames.
        assert_eq!(made(2_096_624), 267_704);
        // The high-density area's last track as long as leaves the CHD at the threshold, and the next frame that passes
        // it, once padded to four.
        let last = 2_096_624 - (267_704 - AT) * 8 + 4;
        assert_eq!((made(last), made(last + 1)), (AT, AT + 1));
        assert!(!large(ChdKind::Cd, Some(gd), &tracks(last)));
        assert!(large(ChdKind::Cd, Some(gd), &tracks(last + 1)));
    }

    /// The memory stated for one large CHD is the figure measured at the limit: `docs/memory.md`'s row for an image of
    /// the limit holds the peak the chd crate's `memory` test measured, within the API's `LARGE_CHD_MIB`, which the
    /// rule, the README's and the setting's help (built from it) state.
    #[test]
    fn the_memory_stated_for_a_large_chd_is_the_one_measured_at_the_limit() {
        use stage_select_api::settings::LARGE_CHD_MIB;
        const MEMORY: &str = include_str!("../../../docs/memory.md");
        const README: &str = include_str!("../../../README.md");
        assert_eq!(DVD_IMAGE_LIMIT / 4096, 2_359_296);
        let row = MEMORY
            .lines()
            .find(|l| l.starts_with("| DVD, 2,359,296 hunks, a 9 GiB image, the limit "))
            .expect("docs/memory.md measures an image at the limit");
        let peak: f64 = row
            .split('|')
            .nth(3)
            .unwrap()
            .trim()
            .trim_end_matches(" MiB")
            .parse()
            .unwrap();
        let stated = LARGE_CHD_MIB as f64;
        assert!(
            peak <= stated && peak > stated - 1.0,
            "{peak} MiB measured, {LARGE_CHD_MIB} MiB stated"
        );
        let term = format!("`large_chds` × {LARGE_CHD_MIB} MiB");
        assert!(MEMORY.contains(&format!("> of the largest disc of at most 262,144 hunks it makes a CHD of (30.25 MiB at most) + {term}")));
        assert!(MEMORY.contains(&format!("at most {LARGE_CHD_MIB} MiB (`LARGE_CHD_MIB`)")));
        assert!(README.contains(&format!(
            "> of its largest disc up to 262,144 (at most about 30 MiB) + {term}"
        )));
        // The worked example of each counts one large CHD at the same figure.
        assert!(MEMORY.contains(&format!("| Large CHDs: 1 × {LARGE_CHD_MIB} ")));
        let readme = README.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(readme.contains(&format!("{LARGE_CHD_MIB} MiB for one large CHD")));
        // The worked example's total is the sum of its terms, and the README's example, and its suggested starting
        // point of 2G, give that same total.
        let mib = |cell: &str| cell.trim().replace(',', "").parse::<f64>().unwrap();
        let rows: Vec<&str> = MEMORY
            .lines()
            .skip_while(|l| !l.starts_with("| Term "))
            .skip(2)
            .take_while(|l| l.starts_with('|'))
            .collect();
        let (all, terms) = rows
            .split_last()
            .expect("docs/memory.md has a worked example");
        assert!(all.starts_with("| In all "), "{all}");
        let total = all.split('|').nth(2).unwrap().trim();
        let sum: f64 = terms
            .iter()
            .map(|r| mib(r.split('|').nth(2).unwrap()))
            .sum();
        assert_eq!(
            sum,
            mib(total),
            "the worked example's terms sum to {sum}, not {total}"
        );
        assert!(MEMORY.contains(&format!("{total} MiB with 7z, CHD making and a large CHD")));
        assert!(readme.contains(&format!("{total} MiB in all")));
        assert!(readme.contains(&format!(
            "2G is a reasonable limit to start from. It covers the example above, {total} MiB"
        )));
        assert!(readme.contains("No CHD is made of a DVD image over 9 GiB"));
        assert!(README.contains(&format!(
            "Making one of a 9 GiB image holds {LARGE_CHD_MIB} MiB, measured"
        )));
    }

    #[test]
    fn a_dvd_image_over_the_limit_is_refused_by_the_dats_size_and_a_cd_by_its_hunks() {
        const GIB: u64 = 1 << 30;
        assert_eq!(DVD_IMAGE_LIMIT, 9 * GIB);
        let iso = |bytes: u64| [sized("x.iso", bytes)];
        assert_eq!(image_refusal(&iso(9 * GIB), DVD_IMAGE_LIMIT), Ok(()));
        let why = image_refusal(&iso(9 * GIB + 2048), DVD_IMAGE_LIMIT).unwrap_err();
        assert!(why.contains("larger than 9 GiB"), "{why}");
        // A smaller limit, as a test sets, refuses by it.
        assert_eq!(image_refusal(&iso(8192), 8192), Ok(()));
        assert!(image_refusal(&iso(10_240), 8192).is_err());
        // Never past the maker's own limit, nor of an image the maker refuses otherwise.
        assert!(image_refusal(&iso(10 * GIB), u64::MAX).is_err());
        assert!(image_refusal(&iso(2049), DVD_IMAGE_LIMIT).is_err());
        assert!(image_refusal(&[sized("x.bin", 2048)], DVD_IMAGE_LIMIT).is_err());

        // A CD whose tracks would come to more hunks than a 9 GiB image's is refused as the maker would refuse it.
        let cue = "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n";
        let hunks = 9 * GIB / 4096;
        let cd = |frames: u64| [sized("t.cue", 70), sized("t1.bin", 2352 * frames)];
        assert_eq!(cue_refusal(cue.as_bytes(), &cd(hunks * 8)), Ok(()));
        let why = cue_refusal(cue.as_bytes(), &cd(hunks * 8 + 1)).unwrap_err();
        assert!(why.contains("hunks"), "{why}");
    }

    #[test]
    fn a_disc_is_refused_only_as_the_maker_refuses_it_or_names_the_dats_tracks_otherwise() {
        let roms = [
            sized("a.cue", 200),
            sized("a (Track 1).bin", 300 * 2352),
            sized("a (Track 2).bin", 375 * 2352),
        ];
        let cue = "FILE \"a (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                   FILE \"a (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n";
        assert_eq!(cue_refusal(cue.as_bytes(), &roms), Ok(()));
        // The maker's refusal: subchannel data.
        let sub = cue.replace("MODE1/2352", "MODE1/2352 RW");
        assert!(
            cue_refusal(sub.as_bytes(), &roms)
                .unwrap_err()
                .contains("subchannel")
        );
        // A track the DAT doesn't list, which the maker can't size.
        let other = cue.replace("a (Track 2).bin", "b.bin");
        assert!(cue_refusal(other.as_bytes(), &roms).is_err());
        // Spellings chdman reads, as the maker does, that the older readers read otherwise: a quoted FILE, and a line
        // it passes over whose words aren't a position.
        let quoted = cue.replace("FILE ", "\"FILE\" ");
        assert_eq!(cue_refusal(quoted.as_bytes(), &roms), Ok(()));
        for ignored in ["iNdEx 00 ignored\n", "Pregap soon\n", "index 01 later\n"] {
            let sheet = format!("{cue}{ignored}");
            assert_eq!(cue_refusal(sheet.as_bytes(), &roms), Ok(()), "{ignored}");
            let names: Vec<&str> = track_files(sheet.as_bytes(), &roms)
                .unwrap()
                .iter()
                .map(|r| r.name.as_str())
                .collect();
            assert_eq!(names, ["a (Track 1).bin", "a (Track 2).bin"]);
        }
        // A FILE in lower case, which chdman passes over, leaves two tracks in one file, which the maker refuses.
        let lower = cue.replacen("FILE", "file", 2).replacen("file", "FILE", 1);
        assert!(cue_refusal(lower.as_bytes(), &roms).is_err());
        // A sheet naming a DAT track twice, which the maker would make, but which would leave a track unchecked.
        let twice = cue.replace("a (Track 2).bin", "a (Track 1).bin");
        assert!(
            cue_refusal(twice.as_bytes(), &roms)
                .unwrap_err()
                .contains("more than once")
        );
    }

    #[test]
    fn a_cue_sheet_names_each_of_the_dats_tracks_exactly_once() {
        let roms = [rom("x.cue"), rom("a.bin"), rom("b.bin"), rom("c.bin")];
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let matched = cue_matches(&names(&["a.bin", "b.bin", "c.bin"]), &roms).unwrap();
        assert_eq!(
            matched.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["a.bin", "b.bin", "c.bin"]
        );
        // A repeated track hides an omitted one.
        let error = cue_matches(&names(&["a.bin", "c.bin", "a.bin"]), &roms).unwrap_err();
        assert!(
            error.contains("a.bin") && error.contains("b.bin"),
            "{error}"
        );
        let error = cue_matches(&names(&["a.bin", "c.bin"]), &roms).unwrap_err();
        assert!(error.contains("b.bin"), "{error}");
        let error = cue_matches(&names(&["a.bin", "b.bin", "c.bin", "d.bin"]), &roms).unwrap_err();
        assert!(error.contains("d.bin"), "{error}");
    }

    /// A v5 CHD's header saying it expands to `logical` bytes, and its metadata `entries`, each a tag and its text, as
    /// chdman writes them; no hunks.
    fn chd_of_metadata(logical: u64, entries: &[(&[u8; 4], String)]) -> File {
        let mut out = vec![0u8; V5_HEADER];
        out[0..8].copy_from_slice(b"MComprHD");
        out[8..12].copy_from_slice(&(V5_HEADER as u32).to_be_bytes());
        out[12..16].copy_from_slice(&5u32.to_be_bytes());
        out[32..40].copy_from_slice(&logical.to_be_bytes());
        out[48..56].copy_from_slice(&(V5_HEADER as u64).to_be_bytes());
        for (i, (tag, text)) in entries.iter().enumerate() {
            let mut data = text.clone().into_bytes();
            data.push(0);
            let next = match i + 1 == entries.len() {
                true => 0,
                false => (out.len() + 16 + data.len()) as u64,
            };
            out.extend_from_slice(*tag);
            out.push(0x01);
            out.extend_from_slice(&(data.len() as u32).to_be_bytes()[1..]);
            out.extend_from_slice(&next.to_be_bytes());
            out.extend_from_slice(&data);
        }
        file_of(&out)
    }

    fn cd_track(n: u32, kind: &str, frames: u64) -> (&'static [u8; 4], String) {
        (
            b"CHT2",
            format!(
                "TRACK:{n} TYPE:{kind} SUBTYPE:NONE FRAMES:{frames} PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0"
            ),
        )
    }

    fn gd_track(n: u32, frames: u64, pad: u64) -> (&'static [u8; 4], String) {
        (
            b"CHGD",
            format!(
                "TRACK:{n} TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:{frames} PAD:{pad} PREGAP:0 PGTYPE:MODE1 PGSUB:NONE \
                 POSTGAP:0"
            ),
        )
    }

    #[test]
    fn a_cds_track_metadata_must_fit_the_dats_tracks_before_it_is_extracted() {
        let bins = [
            sized("a (Track 1).bin", 2352 * 301),
            sized("a (Track 2).bin", 2352 * 200),
        ];
        let bins: Vec<&ExpectedRom> = bins.iter().collect();
        // As chdman 0.289 made it from these tracks: 304 and 200 sectors, at 2448 bytes each.
        let made = [cd_track(1, "MODE1_RAW", 301), cd_track(2, "AUDIO", 200)];
        assert_eq!(
            fits(&chd_of_metadata(1_233_792, &made), ChdKind::Cd, &bins),
            Ok(())
        );

        let inflated = [cd_track(1, "MODE1_RAW", 90_000), cd_track(2, "AUDIO", 200)];
        let why = fits(&chd_of_metadata(1_233_792, &inflated), ChdKind::Cd, &bins).unwrap_err();
        assert!(why.contains("track 1 has 90000 frames"), "{why}");
        let fewer = [cd_track(1, "MODE1_RAW", 301)];
        let why = fits(&chd_of_metadata(1_233_792, &fewer), ChdKind::Cd, &bins).unwrap_err();
        assert!(why.contains("it has 1 tracks"), "{why}");
        let cooked = [cd_track(1, "MODE1", 301), cd_track(2, "AUDIO", 200)];
        assert!(fits(&chd_of_metadata(1_233_792, &cooked), ChdKind::Cd, &bins).is_err());
        let why = fits(&chd_of_metadata(1_233_793, &made), ChdKind::Cd, &bins).unwrap_err();
        assert!(
            why.contains("its header says it expands to 1233793 bytes"),
            "{why}"
        );
    }

    #[test]
    fn a_version_4_chds_metadata_is_found_where_its_header_says() {
        // A version 4 hard disk: its one metadata entry is its geometry, which lists no track.
        let image: Vec<u8> = (0..8u8).flat_map(|i| vec![i; 4096]).collect();
        let file = file_of(&stage_select_test_fixtures::chd::v4(&image, 4096));
        assert_eq!(
            chd_tracks(&file).unwrap(),
            stage_select_chd::cd::Toc {
                gd: false,
                tracks: Vec::new()
            }
        );
        let error = fits(&file, ChdKind::Cd, &[&rom("a.bin")]).unwrap_err();
        assert_eq!(error, "it has 0 tracks, and the DAT's cue sheet lists 1");
    }

    #[test]
    fn a_gd_roms_padding_to_its_high_density_area_fits() {
        // As chdman 0.289 made a GD-ROM of tracks of 300, 225 and 500 sectors: the high-density area starts at
        // sector 45000, padded to by track 2.
        let bins = [
            sized("t1.bin", 2352 * 300),
            sized("t2.bin", 2352 * 225),
            sized("t3.bin", 2352 * 500),
        ];
        let bins: Vec<&ExpectedRom> = bins.iter().collect();
        let made = [
            gd_track(1, 450, 0),
            gd_track(2, 44_550, 44_475),
            gd_track(3, 500, 0),
        ];
        assert_eq!(
            fits(&chd_of_metadata(111_393_792, &made), ChdKind::Cd, &bins),
            Ok(())
        );
        let padded = [
            gd_track(1, 450, 0),
            gd_track(2, 90_550, 90_475),
            gd_track(3, 500, 0),
        ];
        assert!(fits(&chd_of_metadata(225_000_000, &padded), ChdKind::Cd, &bins).is_err());
    }

    #[test]
    fn a_dvds_header_must_fit_its_image() {
        let iso = [sized("a.iso", 2048 * 400)];
        let iso: Vec<&ExpectedRom> = iso.iter().collect();
        assert_eq!(
            fits(&chd_of_metadata(819_200, &[]), ChdKind::Dvd, &iso),
            Ok(())
        );
        assert!(fits(&chd_of_metadata(819_201, &[]), ChdKind::Dvd, &iso).is_err());
    }

    /// A synthetic GD-ROM, made and extracted by Stage Select.
    #[test]
    fn a_gd_rom_made_fits_and_gives_back_its_cue_sheets_layout() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        std::fs::create_dir(&input).unwrap();
        let mut roms = Vec::new();
        for (n, frames) in [(1u8, 300u64), (2, 225), (3, 500)] {
            let bytes: Vec<u8> = (0..2352 * frames)
                .map(|i| (i * 31 + u64::from(n)) as u8)
                .collect();
            let name = format!("t{n}.bin");
            std::fs::write(input.join(&name), &bytes).unwrap();
            roms.push(ExpectedRom {
                sha1: Some(hex(&<sha1::Sha1 as sha1::Digest>::digest(&bytes))),
                ..sized(&name, bytes.len() as u64)
            });
        }
        let cue = "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                   FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
                   REM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n";
        std::fs::write(input.join("g.cue"), cue).unwrap();
        roms.push(sized("g.cue", cue.len() as u64));
        let made = dir.path().join("out.chd");
        make(
            &input,
            "g.cue",
            ChdKind::Cd,
            &made,
            NonZeroUsize::MIN,
            &Tally::default(),
            &|| false,
        )
        .unwrap();
        let bins: Vec<&ExpectedRom> = roms[..3].iter().collect();
        let made = File::open(made).unwrap();
        assert_eq!(fits(&made, ChdKind::Cd, &bins), Ok(()));
        let tally = Tally::default();
        verify_adopted(
            &made,
            ChdKind::Cd,
            Some(cue.as_bytes()),
            &roms,
            &tally,
            &|| false,
        )
        .unwrap();
        // A cue sheet of another layout, with the same tracks, is not this CHD's: here, one the maker refuses, so no
        // CHD is adopted for it.
        let other = cue.replace(
            "    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
            "    INDEX 01 00:00:00\n",
        );
        let stop = verify_adopted(
            &made,
            ChdKind::Cd,
            Some(other.as_bytes()),
            &roms,
            &tally,
            &|| false,
        )
        .unwrap_err();
        assert!(
            matches!(&stop, Stop::Failed(why) if why.contains("can't make a CHD of the DAT's cue sheet")),
            "{stop:?}"
        );
    }

    /// Makes a CHD of the disc whose tracks are `frames` sectors each and whose cue sheet is `cue`, in `dir`: the
    /// CHD, opened, and the DAT's ROMs, its tracks' then its cue sheet's.
    fn made_of(dir: &Path, frames: &[u64], cue: &str) -> (File, Vec<ExpectedRom>) {
        let input = dir.join("in");
        std::fs::create_dir_all(&input).unwrap();
        let mut roms = Vec::new();
        for (n, frames) in (1u8..).zip(frames) {
            let bytes: Vec<u8> = (0..2352 * frames)
                .map(|i| (i * 31 + u64::from(n)) as u8)
                .collect();
            let name = format!("t{n}.bin");
            std::fs::write(input.join(&name), &bytes).unwrap();
            roms.push(ExpectedRom {
                sha1: Some(hex(&<sha1::Sha1 as sha1::Digest>::digest(&bytes))),
                ..sized(&name, bytes.len() as u64)
            });
        }
        std::fs::write(input.join("d.cue"), cue).unwrap();
        roms.push(sized("d.cue", cue.len() as u64));
        let made = dir.join("out.chd");
        make(
            &input,
            "d.cue",
            ChdKind::Cd,
            &made,
            NonZeroUsize::MIN,
            &Tally::default(),
            &|| false,
        )
        .unwrap();
        (File::open(made).unwrap(), roms)
    }

    /// A CHD found in place is adopted only as the CHD the maker would write of the DAT's cue sheet: an ordinary CD
    /// made of a GD-ROM's tracks gives back the same tracks, indexes and gaps, but isn't a GD-ROM, so it isn't adopted
    /// for one, while the GD-ROM made of that sheet is.
    #[test]
    fn a_cd_made_of_a_gd_roms_tracks_is_not_adopted_for_the_gd_rom() {
        let gd = "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                  FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    PREGAP 00:00:00\n    INDEX 00 00:00:00\n\
                  \x20   INDEX 01 00:02:00\nREM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n\
                  \x20   INDEX 01 00:00:00\n";
        let cd = gd
            .replace("REM SINGLE-DENSITY AREA\n", "")
            .replace("REM HIGH-DENSITY AREA\n", "")
            .replace("    PREGAP 00:00:00\n", "");
        let frames = [300, 225, 500];
        let tally = Tally::default();
        let dir = tempfile::tempdir().unwrap();
        let (gd_chd, gd_roms) = made_of(&dir.path().join("gd"), &frames, gd);
        let (cd_chd, cd_roms) = made_of(&dir.path().join("cd"), &frames, &cd);
        assert_eq!(gd_roms[..3], cd_roms[..3], "the same tracks");
        let adopt = |chd: &File| {
            verify_adopted(
                chd,
                ChdKind::Cd,
                Some(gd.as_bytes()),
                &gd_roms,
                &tally,
                &|| false,
            )
        };
        adopt(&gd_chd).unwrap();
        let stop = adopt(&cd_chd).unwrap_err();
        assert!(
            matches!(&stop, Stop::Failed(why) if why.contains("not the CHD")),
            "{stop:?}"
        );
    }

    /// A CD made from a sheet chdman reads otherwise than as written is adopted by that sheet: what it gives back is
    /// compared with what the maker wrote.
    #[test]
    fn a_cd_made_from_a_sheet_read_as_chdman_reads_it_is_adopted_by_that_sheet() {
        for track2 in [
            "    PREGAP 00:02:00\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
            "    INDEX 00 00:00:00\n    INDEX 01 00:02:00\niNdEx 00 ignored\n",
            "    INDEX 01 00:02:00\n    INDEX 00 00:00:00\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let input = dir.path().join("in");
            std::fs::create_dir(&input).unwrap();
            let mut roms = Vec::new();
            for (n, frames) in [(1u8, 300u64), (2, 375)] {
                let bytes: Vec<u8> = (0..2352 * frames)
                    .map(|i| (i * 17 + u64::from(n)) as u8)
                    .collect();
                let name = format!("t{n}.bin");
                std::fs::write(input.join(&name), &bytes).unwrap();
                roms.push(ExpectedRom {
                    sha1: Some(hex(&<sha1::Sha1 as sha1::Digest>::digest(&bytes))),
                    ..sized(&name, bytes.len() as u64)
                });
            }
            let cue = format!(
                "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                 FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n{track2}"
            );
            std::fs::write(input.join("c.cue"), &cue).unwrap();
            roms.push(sized("c.cue", cue.len() as u64));
            assert_eq!(cue_refusal(cue.as_bytes(), &roms), Ok(()), "{track2}");
            let made = dir.path().join("out.chd");
            make(
                &input,
                "c.cue",
                ChdKind::Cd,
                &made,
                NonZeroUsize::MIN,
                &Tally::default(),
                &|| false,
            )
            .unwrap();
            let made = File::open(made).unwrap();
            let adopted = verify_adopted(
                &made,
                ChdKind::Cd,
                Some(cue.as_bytes()),
                &roms,
                &Tally::default(),
                &|| false,
            );
            assert!(adopted.is_ok(), "{track2}: {adopted:?}");
        }
    }

    #[test]
    fn what_making_a_chd_reads_and_writes_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        // Three sectors: the last hunk holds one of its two.
        std::fs::write(
            dir.path().join("d.iso"),
            (0..6144u32).map(|i| (i % 251) as u8).collect::<Vec<u8>>(),
        )
        .unwrap();
        let meter = crate::meter::Meter::default();
        let job = meter.start(1, crate::ONE_WORKER_EACH);
        let out = dir.path().join("out.chd");
        make(
            dir.path(),
            "d.iso",
            ChdKind::Dvd,
            &out,
            NonZeroUsize::MIN,
            &job.tally(None),
            &|| false,
        )
        .unwrap();
        let counted = job.counted();
        assert_eq!(counted.read, 6144, "the image, once");
        // Every byte written, the CHD's, and its header written again once its hunks are: a few hundred more.
        let len = std::fs::metadata(&out).unwrap().len();
        assert!(
            (len..len + 1024).contains(&counted.written),
            "{} counted of {len}",
            counted.written
        );
        assert_eq!(
            header(&File::open(&out).unwrap()).unwrap().logical_bytes,
            6144
        );
    }

    #[test]
    fn making_a_chd_you_cancel_stops_before_its_next_hunk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("d.iso"), vec![7u8; 4096 * 64]).unwrap();
        let asked = std::cell::Cell::new(0);
        let stop = make(
            dir.path(),
            "d.iso",
            ChdKind::Dvd,
            &dir.path().join("out.chd"),
            NonZeroUsize::new(2).unwrap(),
            &Tally::default(),
            &|| {
                asked.set(asked.get() + 1);
                asked.get() > 3
            },
        )
        .unwrap_err();
        assert_eq!(stop, Stop::Cancelled);
        assert_eq!(
            asked.get(),
            4,
            "asked before each hunk, and stopped at once"
        );
    }

    #[test]
    fn a_cue_sheet_whose_layout_isnt_proven_is_refused_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("t1.bin"), vec![0u8; 2352 * 4]).unwrap();
        std::fs::write(
            dir.path().join("d.cue"),
            "FILE \"t1.bin\" MOTOROLA\n  TRACK 01 AUDIO\n    INDEX 01 00:00:00\n",
        )
        .unwrap();
        let out = dir.path().join("out.chd");
        let stop = make(
            dir.path(),
            "d.cue",
            ChdKind::Cd,
            &out,
            NonZeroUsize::MIN,
            &Tally::default(),
            &|| false,
        )
        .unwrap_err();
        assert!(
            matches!(&stop, Stop::Failed(why) if why.contains("MOTOROLA")),
            "{stop:?}"
        );
        assert!(!out.exists(), "nothing written");
    }
}
