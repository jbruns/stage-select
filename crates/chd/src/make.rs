//! Making a CD's, a GD-ROM's or a DVD's CHD (ADR 0035's second stage): the hunks, the map and the SHA-1s come from
//! chd-rs's writer; the layout, what each hunk holds and the track metadata, is this crate's, ported from MAME 0.289's
//! `cdrom_file::parse_cue`, `chdman`'s `createcd` and `chd_cd_compressor::read_data`, and `cdrom_file::write_metadata`.
//!
//! A CHD made here has the header SHA-1 chdman 0.289 gives the same input, `chdman verify` passes it, and `chdman
//! extractcd` or `extractdvd` gives back the original tracks byte for byte: the oracle tests check each layout this
//! module makes. A cue sheet that asks for a layout those tests don't cover is refused before anything is written
//! ([`Sheet::parse`]), never guessed at: a file other than `BINARY`, several tracks in one file, a track whose sectors
//! aren't 2,352 bytes, subchannel data, and the gaps chdman lays out in ways no test has confirmed.
//!
//! What a CHD in the making holds is bounded by its threads, each with its own codecs and one hunk in hand, and grows
//! with its hunk count only through chd-rs's writer: its map entry for each hunk, and an index of the distinct hunks
//! stored so far, which `docs/memory.md` measures.

use std::io::{self, Seek, SeekFrom, Write};
use std::num::NonZeroUsize;
use std::sync::mpsc;
use std::sync::{Condvar, Mutex, PoisonError};

use chd::metadata::MetadataTag;
use chd::write::{ChdWriteOptions, ChdWriter};

use crate::cd::{FRAME_BYTES, GD_HIGH_DENSITY, SECTOR_BYTES, TRACK_PADDING};

/// A CD's frames in each hunk, as chdman makes one.
pub const CD_FRAMES_PER_HUNK: u32 = 8;

/// The bytes of a DVD's sector, which an image must hold whole.
pub const DVD_SECTOR_BYTES: u64 = 2048;

/// The bytes of each hunk of a DVD, as chdman makes one: two sectors.
pub const DVD_HUNK_BYTES: u32 = 4096;

/// The largest DVD image a CHD is made of (#565), stated by the API. What making a CHD holds grows with its hunks, and
/// `docs/memory.md` states it for one this size, the most any CHD made here holds: no CHD is made of more hunks than
/// an image this size has ([`MOST_HUNKS`]), whatever the disc.
pub use stage_select_api::settings::DVD_IMAGE_LIMIT;

/// The most hunks a CHD made here holds: those of a DVD image of [`DVD_IMAGE_LIMIT`], 2,359,296.
pub const MOST_HUNKS: u64 = DVD_IMAGE_LIMIT / DVD_HUNK_BYTES as u64;

/// `bytes` in GiB, as a reader is told an image's size against a limit: whole, or else rounded up to the hundredth, so
/// that a size over a limit never reads as the limit; under 1 GiB, in bytes.
fn gib(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    match bytes.is_multiple_of(GIB) {
        _ if bytes < GIB => format!("{bytes} bytes"),
        true => format!("{} GiB", bytes / GIB),
        false => {
            let hundredths = (u128::from(bytes) * 100).div_ceil(u128::from(GIB));
            format!("{}.{:02} GiB", hundredths / 100, hundredths % 100)
        }
    }
}

/// Why no CHD is made of a DVD image of `bytes`, larger than `limit`: as [`Disc::dvd`] says it of one over
/// [`DVD_IMAGE_LIMIT`], or a caller of one over a smaller limit it sets.
pub fn image_too_large(bytes: u64, limit: u64) -> String {
    format!(
        "its image is {}, larger than {}, {LIMITED}",
        gib(bytes),
        gib(limit)
    )
}

/// Why no CHD is made past the limit, as a refusal ends.
const LIMITED: &str = "the largest a build makes a CHD of, so that making one holds no more memory than the \
     \"Large CHDs at once\" setting says";

/// `n` with its thousands grouped by commas, as a reader is told a count.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The bytes of a frame's subcode, which a CHD made here holds as zeros: no cue sheet with subchannel data is made.
const SUBCODE_BYTES: u32 = 96;

/// The disc a CHD is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disc {
    /// A CD or a GD-ROM, as its cue sheet lays it out.
    Cd(Sheet),
    /// A DVD, from its image of this many bytes.
    Dvd { bytes: u64 },
}

impl Disc {
    /// A DVD of an image of `bytes`, which must be whole 2,048-byte sectors, as chdman's `createdvd` refuses any other,
    /// and no larger than [`DVD_IMAGE_LIMIT`]: one a CHD is made of.
    pub fn dvd(bytes: u64) -> Result<Disc, String> {
        let disc = Disc::dvd_of_any_size(bytes)?;
        disc.within_limit()?;
        Ok(disc)
    }

    /// A DVD of an image of `bytes`, whole 2,048-byte sectors, whatever its size: what a CHD of it holds, its logical
    /// size and metadata, which a CHD found is checked against (#565). The limit bounds what making one holds, not what
    /// is known of the result; [`make`] makes none of an image over [`DVD_IMAGE_LIMIT`].
    pub fn dvd_of_any_size(bytes: u64) -> Result<Disc, String> {
        if bytes == 0 || !bytes.is_multiple_of(DVD_SECTOR_BYTES) {
            return Err(format!(
                "its image of {bytes} bytes isn't whole {DVD_SECTOR_BYTES}-byte sectors, which a DVD's CHD holds"
            ));
        }
        Ok(Disc::Dvd { bytes })
    }

    /// Why no CHD is made of it, if none is: it has more hunks than [`MOST_HUNKS`], those of a DVD image of
    /// [`DVD_IMAGE_LIMIT`], so making it would hold more than `docs/memory.md` states a CHD made here holds.
    pub fn within_limit(&self) -> Result<(), String> {
        match self {
            Disc::Dvd { bytes } if *bytes > DVD_IMAGE_LIMIT => {
                Err(image_too_large(*bytes, DVD_IMAGE_LIMIT))
            }
            _ if self.hunks() > MOST_HUNKS => Err(format!(
                "its tracks would make a CHD of {} hunks, more than the {} of a {} DVD image, {LIMITED}",
                grouped(self.hunks()),
                grouped(MOST_HUNKS),
                gib(DVD_IMAGE_LIMIT)
            )),
            _ => Ok(()),
        }
    }

    /// The metadata its CHD holds, each entry checksummed into its SHA-1: a CD's track list, as chdman writes it, each
    /// entry's text ending in a NUL; a DVD's tag, with an empty string, as chdman writes it.
    pub fn metadata(&self) -> Vec<crate::cd::Meta> {
        let meta = |tag: [u8; 4], text: String| {
            let mut data = text.into_bytes();
            data.push(0);
            crate::cd::Meta {
                tag,
                checksummed: true,
                data,
            }
        };
        match self {
            Disc::Cd(sheet) => sheet
                .metadata()
                .into_iter()
                .map(|(tag, text)| meta(tag, text))
                .collect(),
            Disc::Dvd { .. } => vec![meta(*b"DVD ", String::new())],
        }
    }

    /// The bytes its hunks expand to, its CHD's logical size: a CD's frames of data and subcode, each track padded to
    /// a multiple of four, or a DVD's image.
    pub fn logical_bytes(&self) -> u64 {
        match self {
            Disc::Cd(sheet) => sheet.frames() * u64::from(FRAME_BYTES),
            Disc::Dvd { bytes } => *bytes,
        }
    }

    /// The bytes of each of its hunks.
    pub fn hunk_bytes(&self) -> u32 {
        match self {
            Disc::Cd(_) => CD_FRAMES_PER_HUNK * FRAME_BYTES,
            Disc::Dvd { .. } => DVD_HUNK_BYTES,
        }
    }

    /// The hunks its CHD holds.
    pub fn hunks(&self) -> u64 {
        self.logical_bytes().div_ceil(u64::from(self.hunk_bytes()))
    }

    /// The files it is read from, in order, by their names in the cue sheet: a DVD's one image has none.
    pub fn files(&self) -> Vec<&str> {
        match self {
            Disc::Cd(sheet) => sheet.files(),
            Disc::Dvd { .. } => Vec::new(),
        }
    }
}

/// A CD track's type, as chdman's `cdrom_file` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `MODE1`: chdman's type for no pregap, as its tracks start zeroed.
    Mode1,
    Mode1Raw,
    Mode2Raw,
    Audio,
}

impl Kind {
    /// Its name in the track metadata.
    fn name(self) -> &'static str {
        match self {
            Kind::Mode1 => "MODE1",
            Kind::Mode1Raw => "MODE1_RAW",
            Kind::Mode2Raw => "MODE2_RAW",
            Kind::Audio => "AUDIO",
        }
    }
}

/// One track of a cue sheet, as chdman's `parse_cue` and `createcd` leave it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Track {
    kind: Kind,
    /// The file it is read from, by its name in the cue sheet.
    file: String,
    /// Its frames in the CHD before the padding to a multiple of four, and that padding.
    frames: u32,
    extra: u32,
    /// Its pregap, in frames, the type of the pregap, and whether its file holds the pregap (an `INDEX 00`).
    pregap: u32,
    pregap_kind: Kind,
    pregap_stored: bool,
    postgap: u32,
    /// Where its frames start in its file, in bytes: past the pregap a GD-ROM's track gives the track before.
    offset: u64,
    /// For a GD-ROM: zero frames padding the single-density area up to the high-density area, and frames at its end
    /// taken from the next track's file, its pregap.
    pad: u32,
    split: u32,
}

/// What a cue sheet lays out, as chdman's `createcd` would make it: tracks of one file each, `BINARY`, of raw
/// 2,352-byte sectors or audio, with their gaps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    /// Whether it is a GD-ROM's, as Redump lays one out: a single-density area and a high-density one.
    pub gd: bool,
    tracks: Vec<Track>,
}

/// The longest line chdman's `parse_cue` reads whole, its line feed included: it reads with `fgets` into 511 bytes,
/// and reads the rest of a longer line as a line of its own.
const LONGEST_LINE: usize = 510;

/// The spaces chdman splits a line's words at: C's `isspace`, in the C locale.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// A line of a cue sheet as chdman reads it, its line feed kept, read word by word as chdman's `tokenize` reads it.
/// Every decision the parser takes is taken on what this gives, so it is the line chdman sees.
struct Line<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Line<'a> {
    fn new(bytes: &'a [u8]) -> Line<'a> {
        Line { bytes, at: 0 }
    }

    /// The next word: the spaces before it passed over, then every byte up to a space outside quotes. A double quote
    /// outside single quotes, or a single quote outside double quotes, opens or closes a quote and is dropped; a quote
    /// never closed takes the rest of the line, its line feed too.
    fn word(&mut self) -> String {
        self.at += self.spaces_at(self.at);
        let (mut single, mut double) = (false, false);
        let mut word = Vec::new();
        while let Some(&b) = self.bytes.get(self.at) {
            match b {
                b'"' if !single => double = !double,
                b'\'' if !double => single = !single,
                b if is_space(b) && !single && !double => break,
                b => word.push(b),
            }
            self.at += 1;
        }
        // Only ASCII bytes are dropped from UTF-8 text, and only at ASCII bytes is it cut.
        String::from_utf8(word).expect("a word of UTF-8 text is UTF-8")
    }

    /// How many bytes of spaces run from `at`.
    fn spaces_at(&self, at: usize) -> usize {
        self.bytes[at.min(self.bytes.len())..]
            .iter()
            .take_while(|b| is_space(**b))
            .count()
    }

    /// The line past the next spaces, as chdman reads a remark's words: from the line itself, not its words.
    fn rest(&self) -> &'a [u8] {
        &self.bytes[(self.at + self.spaces_at(self.at)).min(self.bytes.len())..]
    }
}

/// A track's or index's number, as chdman's `strtoul` reads it, or none if it might read it otherwise: digits alone.
fn number(word: &str, most: u32) -> Option<u32> {
    (!word.is_empty() && word.len() <= 3 && word.bytes().all(|b| b.is_ascii_digit()))
        .then(|| word.parse().ok())
        .flatten()
        .filter(|n| *n <= most)
}

/// A position or length in a cue sheet, `mm:ss:ff`, in frames.
fn frames_of(at: &str, line: &str) -> Result<u32, String> {
    let parts: Vec<u32> = at
        .split(':')
        .map(|p| number(p, 999))
        .collect::<Option<_>>()
        .filter(|p: &Vec<u32>| p.len() == 3 && p[1] < 60 && p[2] < 75)
        .ok_or_else(|| format!("its cue sheet has a position it can't read: {line}"))?;
    Ok((parts[0] * 60 + parts[1]) * 75 + parts[2])
}

/// One track as the cue sheet gives it, before its file's size is known.
struct Given {
    number: u32,
    kind: Kind,
    file: String,
    /// The last INDEX 00 and INDEX 01 it gives.
    index00: Option<u32>,
    index01: Option<u32>,
    /// chdman's reading of its indexes and pregap, line by line as `parse_cue` takes them: where it counts the track
    /// from (its `idx[0]`), its pregap, and whether its file holds that pregap (a `pgdatasize`).
    from: Option<u32>,
    pregap: u32,
    stored: bool,
    /// Whether it has a PREGAP line that changes chdman's reading (one of no length before any index doesn't), and
    /// the first way its indexes and pregap depart from Redump's order, which a
    /// GD-ROM's layout has no oracle test for.
    pregap_line: bool,
    unusual: Option<&'static str>,
    postgap: Option<u32>,
    high_density: bool,
}

impl Sheet {
    /// The file each of its tracks is read from, in order, by its name in the cue sheet.
    pub fn files(&self) -> Vec<&str> {
        self.tracks.iter().map(|t| t.file.as_str()).collect()
    }

    /// The layout of the cue sheet `cue`, whose files' sizes `size_of` gives by name: what chdman's `createcd` would
    /// make of it, or why it isn't made. Only a layout the oracle tests cover is made; the reason given for any other
    /// says what it asks for.
    pub fn parse(
        cue: &[u8],
        size_of: &mut dyn FnMut(&str) -> io::Result<u64>,
    ) -> Result<Sheet, String> {
        std::str::from_utf8(cue).map_err(|_| "its cue sheet is not UTF-8 text")?;
        if cue.contains(&0) {
            return Err(
                "its cue sheet holds a NUL byte, where chdman stops reading its line".into(),
            );
        }
        let lines: Vec<&[u8]> = cue.split_inclusive(|b| *b == b'\n').collect();
        if lines.iter().any(|l| l.len() > LONGEST_LINE) {
            return Err(format!(
                "its cue sheet has a line longer than the {LONGEST_LINE} bytes chdman reads as one line"
            ));
        }
        let gd = is_gd_rom(&lines);
        let mut given: Vec<Given> = Vec::new();
        let mut file: Option<(String, usize)> = None;
        let mut files: Vec<String> = Vec::new();
        let mut high_density = false;
        let mut lead_out = false;
        for raw in &lines {
            let mut line = Line::new(raw);
            let command = line.word();
            if command.is_empty() {
                continue;
            }
            let text = std::str::from_utf8(raw).expect("checked above");
            let line_text = text.trim_end_matches(['\r', '\n']);
            let current = |given: &mut Vec<Given>| -> Result<(), String> {
                match given.is_empty() {
                    true => Err(format!("its cue sheet has {command} before any TRACK")),
                    false => Ok(()),
                }
            };
            // chdman reads the words it needs of a line and passes over any after them: words it never reads might
            // mean something it doesn't make.
            let more = || {
                format!("its cue sheet has more than chdman reads on a {command} line: {line_text}")
            };
            let ended = |line: &Line| -> Result<(), String> {
                match line.rest().is_empty() {
                    true => Ok(()),
                    false => Err(more()),
                }
            };
            // chdman reads its commands in upper case alone: it passes over a line of one in another case, as it
            // passes over any line it doesn't know, and so does this.
            match command.as_str() {
                // chdman reads a remark from the line itself, past `REM` and the spaces after it.
                "REM" => {
                    let rest = line.rest();
                    if rest.starts_with(b"SESSION") {
                        let (keyword, session) = (line.word(), line.word());
                        if keyword != "SESSION" || number(&session, 99).is_none_or(|n| n == 0) {
                            return Err(format!(
                                "its cue sheet has a REM SESSION line it can't read: {line_text}"
                            ));
                        }
                    } else if rest.starts_with(b"LEAD-OUT") {
                        if given.is_empty() {
                            return Err("its cue sheet has a REM LEAD-OUT before any TRACK".into());
                        }
                        lead_out = true;
                    } else if gd && rest.starts_with(SINGLE_DENSITY) {
                        high_density = false;
                    } else if gd && rest.starts_with(HIGH_DENSITY) {
                        high_density = true;
                    }
                    // A session's lead-in and pregap, and its lead-out in a sheet of several files, move no frame
                    // chdman makes: they are kept in no CHD.
                }
                "FILE" => {
                    let (name, kind) = (line.word(), line.word());
                    if kind.is_empty() {
                        return Err(format!(
                            "its cue sheet has a FILE line naming no file or no type: {line_text}"
                        ));
                    }
                    ended(&line)?;
                    if name.is_empty() || name.contains(['/', '\\']) || name == "." || name == ".."
                    {
                        return Err(format!(
                            "its cue sheet names {name:?}, which is not a file beside it"
                        ));
                    }
                    match kind.as_str() {
                        "BINARY" => {}
                        "MOTOROLA" => {
                            return Err(format!(
                                "its cue sheet reads {name} as MOTOROLA, big-endian samples, and a CHD is made only \
                                 of BINARY files: one made of big-endian samples isn't proven to give them back"
                            ));
                        }
                        "WAVE" => {
                            return Err(format!(
                                "its cue sheet reads {name} as a WAVE file, and a CHD is made only of BINARY files: \
                                 one never gives back a WAVE file's header, so its tracks couldn't match the DAT's"
                            ));
                        }
                        other => {
                            return Err(format!(
                                "its cue sheet reads {name} as {other}, and a CHD is made only of BINARY files"
                            ));
                        }
                    }
                    if files.contains(&name) {
                        return Err(format!(
                            "its cue sheet names {name} more than once, and a CHD is made of one file a track"
                        ));
                    }
                    if let Some((previous, 0)) = &file {
                        return Err(format!("its cue sheet's file {previous} holds no track"));
                    }
                    files.push(name.clone());
                    file = Some((name, 0));
                }
                "TRACK" => {
                    let Some((name, tracks)) = file.as_mut() else {
                        return Err("its cue sheet has a TRACK before any FILE".into());
                    };
                    *tracks += 1;
                    if *tracks > 1 {
                        return Err(format!(
                            "its cue sheet reads several tracks from {name}, and a CHD is made of one file a track"
                        ));
                    }
                    let number = number(&line.word(), 99).ok_or_else(|| {
                        format!("its cue sheet has a TRACK it can't read: {line_text}")
                    })?;
                    if number as usize != given.len() + 1 {
                        return Err(format!(
                            "its cue sheet numbers a track {number} where track {} is due: a CHD is made of tracks \
                             numbered 1 onwards, in order",
                            given.len() + 1
                        ));
                    }
                    let mode = line.word();
                    let kind = match mode.as_str() {
                        "MODE1/2352" | "MODE1_RAW" => Kind::Mode1Raw,
                        "MODE2/2352" | "MODE2_RAW" | "CDI/2352" => Kind::Mode2Raw,
                        "AUDIO" => Kind::Audio,
                        "MODE1/2048" | "MODE1" | "MODE2/2336" | "MODE2" | "MODE2/2048"
                        | "MODE2_FORM1" | "MODE2/2324" | "MODE2_FORM2" | "MODE2_FORM_MIX" => {
                            return Err(format!(
                                "its cue sheet's track {number} is {mode}, whose sectors aren't the 2352 bytes a \
                                 CHD gives back as a track, so it would never match the DAT's"
                            ));
                        }
                        _ => {
                            return Err(format!(
                                "its cue sheet's track {number} is of a type it doesn't know: {line_text}"
                            ));
                        }
                    };
                    let sub = line.word();
                    if sub == "RW" || sub == "RW_RAW" {
                        return Err(format!(
                            "its cue sheet's track {number} carries subchannel data ({sub}), which isn't made into a \
                             CHD"
                        ));
                    }
                    if !sub.is_empty() {
                        return Err(more());
                    }
                    given.push(Given {
                        number,
                        kind,
                        file: name.clone(),
                        index00: None,
                        index01: None,
                        from: None,
                        pregap: 0,
                        stored: false,
                        pregap_line: false,
                        unusual: None,
                        postgap: None,
                        high_density: gd && high_density,
                    });
                }
                "INDEX" => {
                    current(&mut given)?;
                    let track = given.last_mut().expect("checked above");
                    let n = number(&line.word(), 99).ok_or_else(|| {
                        format!("its cue sheet has an INDEX it can't read: {line_text}")
                    })?;
                    let at = frames_of(&line.word(), line_text)?;
                    ended(&line)?;
                    let unusual = match n {
                        0 if track.pregap_line => Some("both a PREGAP and an INDEX 00"),
                        0 if track.index00.is_some() || track.index01.is_some() => {
                            Some("an INDEX 00 after another INDEX")
                        }
                        0 if at > 0 => Some("an INDEX 00 past the start of its file"),
                        1 if track.index01.is_some() => Some("two INDEX 01 lines"),
                        2.. if track.index01.is_none() => Some("an index before its INDEX 01"),
                        _ => None,
                    };
                    track.unusual = track.unusual.or(unusual);
                    // chdman's: an INDEX 01 after an INDEX 00, with no pregap yet, gives the track a pregap its file
                    // holds, from the one to the other; with no INDEX 00 yet, the track is counted from it. A later
                    // index marks a place within the track, which a CHD doesn't keep.
                    match n {
                        0 => {
                            track.index00 = Some(at);
                            track.from = Some(at);
                        }
                        1 => {
                            track.index01 = Some(at);
                            match track.from {
                                Some(from) if track.pregap == 0 => {
                                    track.pregap = at.checked_sub(from).ok_or_else(|| {
                                        format!(
                                            "its cue sheet's track {} has its INDEX 01 before its INDEX 00",
                                            track.number
                                        )
                                    })?;
                                    track.stored = true;
                                }
                                Some(_) => {}
                                None => track.from = Some(at),
                            }
                        }
                        _ => {}
                    }
                }
                // chdman's: a PREGAP line sets the pregap, whatever came before it.
                "PREGAP" => {
                    current(&mut given)?;
                    let at = frames_of(&line.word(), line_text)?;
                    ended(&line)?;
                    let track = given.last_mut().expect("checked above");
                    let opens_track =
                        !track.pregap_line && track.index00.is_none() && track.index01.is_none();
                    // A pregap of none before any index sets what chdman's track starts with: nothing changes.
                    if opens_track && at == 0 {
                        continue;
                    }
                    if !opens_track {
                        track.unusual = track
                            .unusual
                            .or(Some("a PREGAP after an INDEX or another PREGAP"));
                    }
                    track.pregap_line = true;
                    track.pregap = at;
                }
                "POSTGAP" => {
                    current(&mut given)?;
                    let at = frames_of(&line.word(), line_text)?;
                    ended(&line)?;
                    let track = given.last_mut().expect("checked above");
                    if track.postgap.is_some() {
                        return Err(format!(
                            "its cue sheet's track {} has two POSTGAP lines",
                            track.number
                        ));
                    }
                    track.postgap = Some(at);
                }
                // chdman sets the flags of the track before the first, which isn't there.
                "FLAGS" => current(&mut given)?,
                // CATALOG, ISRC, PERFORMER, TITLE and the like: chdman keeps none of them, nor a track's FLAGS, in a
                // CHD.
                _ => {}
            }
        }
        if let Some((name, 0)) = &file {
            return Err(format!("its cue sheet's file {name} holds no track"));
        }
        // chdman reads a lead-out in a sheet of one file as where its track ends, if the disc has several sessions.
        if lead_out && files.len() == 1 {
            return Err(
                "its cue sheet has a REM LEAD-OUT in a sheet of one file, where chdman may end the track early: a \
                 layout Stage Select can't yet show it makes as chdman does"
                    .into(),
            );
        }
        if given.is_empty() {
            return Err("its cue sheet lists no track".into());
        }
        let mut tracks = Vec::with_capacity(given.len());
        for g in &given {
            let bytes = size_of(&g.file).map_err(|e| format!("{}: {e}", g.file))?;
            if bytes == 0 || !bytes.is_multiple_of(u64::from(SECTOR_BYTES)) {
                return Err(format!(
                    "{} is {bytes} bytes, not whole {SECTOR_BYTES}-byte sectors, so a CHD couldn't give it back",
                    g.file
                ));
            }
            let frames = u32::try_from(bytes / u64::from(SECTOR_BYTES))
                .map_err(|_| format!("{} holds more sectors than a disc can", g.file))?;
            let Some(index01) = g.index01 else {
                return Err(format!(
                    "its cue sheet's track {} has no INDEX 01",
                    g.number
                ));
            };
            if index01 >= frames {
                return Err(format!(
                    "its cue sheet starts track {}'s INDEX 01 past the end of {}",
                    g.number, g.file
                ));
            }
            // chdman types a pregap its file holds as the track's, and one it doesn't as MODE1.
            // chdman keeps a pregap's own kind only once it stores the pregap; otherwise it says MODE1.
            let pregap_kind = if g.stored { g.kind } else { Kind::Mode1 };
            let (pregap, pregap_stored) = (g.pregap, g.stored);
            tracks.push(Track {
                kind: g.kind,
                file: g.file.clone(),
                frames,
                extra: 0,
                pregap,
                pregap_kind,
                pregap_stored,
                postgap: g.postgap.unwrap_or(0),
                offset: 0,
                pad: 0,
                split: 0,
            });
        }
        if gd {
            gd_rom(&given, &mut tracks)?;
        }
        for t in &mut tracks {
            t.extra = t.frames.next_multiple_of(TRACK_PADDING) - t.frames;
        }
        Ok(Sheet { gd, tracks })
    }

    /// The frames its CHD holds, each track's padded to a multiple of four.
    fn frames(&self) -> u64 {
        self.tracks
            .iter()
            .map(|t| u64::from(t.frames) + u64::from(t.extra))
            .sum()
    }

    /// The track metadata chdman writes for it, each entry's tag and text, as `cdrom_file::write_metadata` does:
    /// `CHT2` for a CD's track, `CHGD` for a GD-ROM's.
    pub fn metadata(&self) -> Vec<([u8; 4], String)> {
        self.tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let n = i + 1;
                let (kind, pregap, postgap) = (t.kind.name(), t.pregap, t.postgap);
                match self.gd {
                    true => (
                        *b"CHGD",
                        format!(
                            "TRACK:{n} TYPE:{kind} SUBTYPE:NONE FRAMES:{} PAD:{} PREGAP:{pregap} PGTYPE:{} \
                             PGSUB:NONE POSTGAP:{postgap}",
                            t.frames,
                            t.pad,
                            t.pregap_kind.name()
                        ),
                    ),
                    false => (
                        *b"CHT2",
                        format!(
                            "TRACK:{n} TYPE:{kind} SUBTYPE:NONE FRAMES:{} PREGAP:{pregap} PGTYPE:{}{} PGSUB:NONE \
                             POSTGAP:{postgap}",
                            t.frames,
                            if t.pregap_stored { "V" } else { "" },
                            t.pregap_kind.name()
                        ),
                    ),
                }
            })
            .collect()
    }
}

/// Whether the cue sheet of `lines` is a GD-ROM's, as chdman's `is_gdicue` tells: a remark names each density area.
fn is_gd_rom(lines: &[&[u8]]) -> bool {
    let area = |name: &[u8]| {
        lines.iter().any(|raw| {
            let mut line = Line::new(raw);
            line.word() == "REM" && line.rest().starts_with(name)
        })
    };
    area(SINGLE_DENSITY) && area(HIGH_DENSITY)
}

/// The remarks that open a GD-ROM's density areas, as chdman reads them: the start of what follows `REM`.
const SINGLE_DENSITY: &[u8] = b"SINGLE-DENSITY AREA";
const HIGH_DENSITY: &[u8] = b"HIGH-DENSITY AREA";

/// The pregap, in frames, chdman's `extractcd` gives each GD-ROM track but the first of each density area, and a last
/// track of data.
const GD_PREGAP: u32 = 150;
const GD_LAST_DATA_PREGAP: u32 = 225;

/// A GD-ROM's layout, as chdman's `parse_cue` makes it of Redump's sheet: each track's pregap moves to the end of the
/// track before, and the last single-density track is padded up to the high-density area, at sector 45,000.
fn gd_rom(given: &[Given], tracks: &mut [Track]) -> Result<(), String> {
    if given[0].high_density {
        return Err("its cue sheet's GD-ROM starts in its high-density area".into());
    }
    if let Some(w) = given
        .windows(2)
        .find(|w| w[0].high_density && !w[1].high_density)
    {
        return Err(format!(
            "its cue sheet's GD-ROM goes back to its single-density area at track {}",
            w[1].number
        ));
    }
    if !given.iter().any(|g| g.high_density) {
        return Err("its cue sheet's GD-ROM has no track in its high-density area".into());
    }
    if let Some((g, unusual)) = given.iter().find_map(|g| Some((g, g.unusual?))) {
        return Err(format!(
            "its cue sheet's GD-ROM track {} has {unusual}, a layout Stage Select can't yet show it makes as chdman \
             does",
            g.number
        ));
    }
    if let Some(g) = given.iter().find(|g| g.pregap_line || g.postgap.is_some()) {
        return Err(format!(
            "its cue sheet's GD-ROM track {} has a PREGAP or POSTGAP line, a layout Stage Select can't yet show it makes as chdman does",
            g.number
        ));
    }
    if tracks[0].pregap > 0 {
        return Err(
            "its cue sheet's GD-ROM track 1 has a pregap, a layout Stage Select can't yet show it makes as chdman does".into(),
        );
    }
    // chdman's extractcd gives the pregaps back only as Redump lays them out, and only when the single-density area
    // has more than one track (else its first track is padded, and it reads another layout): each track but the
    // first of each area starts with a pregap its file holds, of 150 frames, or 225 for a last track of data. A sheet
    // laid out otherwise makes a CHD whose tracks would not come back as the files they were made of.
    let first_high = given
        .iter()
        .position(|g| g.high_density)
        .expect("checked above");
    if first_high == 1 {
        return Err(
            "its cue sheet's GD-ROM has one track in its single-density area, a layout Stage Select can't yet show \
             it makes as chdman does"
                .into(),
        );
    }
    if let Some(g) = given
        .iter()
        .find(|g| g.index00.is_none() && g.index01.is_some_and(|at| at > 0))
    {
        return Err(format!(
            "its cue sheet's GD-ROM track {} starts its INDEX 01 past the start of its file with no INDEX 00, a \
             layout Stage Select can't yet show it makes as chdman does",
            g.number
        ));
    }
    for k in 1..tracks.len() {
        let last_data = k + 1 == tracks.len() && tracks[k].kind != Kind::Audio;
        let due = match (k == first_high, last_data) {
            (true, _) => 0,
            (false, true) => GD_LAST_DATA_PREGAP,
            (false, false) => GD_PREGAP,
        };
        if tracks[k].pregap != due {
            return Err(format!(
                "its cue sheet's GD-ROM track {} has a pregap of {} frames where chdman gives back {due}, a layout \
                 Stage Select can't yet show it makes as chdman does",
                k + 1,
                tracks[k].pregap
            ));
        }
    }
    for k in 1..tracks.len() {
        let pregap = tracks[k].pregap;
        if pregap >= tracks[k].frames {
            return Err(format!(
                "its cue sheet's GD-ROM track {} is no longer than its pregap",
                k + 1
            ));
        }
        let (before, rest) = tracks.split_at_mut(k);
        let (prev, this) = (&mut before[k - 1], &mut rest[0]);
        prev.frames += pregap;
        prev.split += pregap;
        this.offset += u64::from(pregap) * u64::from(SECTOR_BYTES);
        this.frames -= pregap;
        this.pregap = 0;
        this.pregap_kind = Kind::Mode1;
        this.pregap_stored = false;
    }
    let mut start = 0u32;
    for k in 1..tracks.len() {
        if given[k].high_density && !given[k - 1].high_density {
            let end = start + tracks[k - 1].frames;
            let gap = GD_HIGH_DENSITY.checked_sub(end).ok_or_else(|| {
                format!(
                    "its cue sheet's GD-ROM single-density area runs past sector {GD_HIGH_DENSITY}, where its \
                     high-density area starts"
                )
            })?;
            tracks[k - 1].frames += gap;
            tracks[k - 1].pad = gap;
            start = GD_HIGH_DENSITY;
        } else {
            start += tracks[k - 1].frames;
        }
    }
    Ok(())
}

/// A CHD metadata tag, its four characters.
struct Tag([u8; 4]);

impl MetadataTag for Tag {
    fn metatag(&self) -> u32 {
        u32::from_be_bytes(self.0)
    }
}

/// Why a CHD wasn't made.
#[derive(Debug)]
pub enum Failure {
    /// Reading its input or writing it failed.
    Io(io::Error),
    /// chd-rs's writer refused or failed.
    Writer(String),
    /// It was stopped before it was done.
    Cancelled,
    /// No CHD is made of the disc ([`Disc::within_limit`]): why.
    Refused(String),
}

impl Failure {
    /// Why, as a clause about the CHD.
    pub fn why(&self) -> String {
        match self {
            Failure::Io(e) => format!("its CHD couldn't be written: {e}"),
            Failure::Writer(e) => format!("its CHD couldn't be made: {e}"),
            Failure::Cancelled => "its CHD was stopped before it was made".into(),
            Failure::Refused(why) => why.clone(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why())
    }
}

impl std::error::Error for Failure {}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Failure {
        Failure::Io(e)
    }
}

/// chd-rs's error, as a failure. Its writer keeps no I/O error's cause, only its kind.
fn writer(e: chd::Error) -> Failure {
    Failure::Writer(e.to_string())
}

/// Where a disc's bytes are read from: `read_exact_at(file, offset, buf)` fills `buf` from file `file` (its index in
/// [`Disc::files`], or 0 for a DVD's image) at `offset`.
pub type Input<'a> = dyn FnMut(usize, u64, &mut [u8]) -> io::Result<()> + 'a;

/// Fills one hunk after another with a disc's frames, in its CHD's order.
struct Frames<'s> {
    disc: &'s Disc,
    /// The track reached, and the frame within it; a DVD's bytes read so far.
    track: usize,
    frame: u32,
    read: u64,
}

impl Frames<'_> {
    /// Fills `hunk` with the next hunk's bytes: a CD's frames as chdman's `chd_cd_compressor::read_data` gives them, or
    /// a DVD's image, the last hunk padded with zeros.
    fn fill(&mut self, hunk: &mut [u8], input: &mut Input<'_>) -> io::Result<()> {
        hunk.fill(0);
        match self.disc {
            Disc::Dvd { bytes } => {
                let n = (bytes - self.read).min(hunk.len() as u64) as usize;
                input(0, self.read, &mut hunk[..n])?;
                self.read += n as u64;
            }
            Disc::Cd(sheet) => {
                for frame in hunk.as_chunks_mut::<{ FRAME_BYTES as usize }>().0 {
                    self.cd_frame(sheet, frame, input)?;
                }
            }
        }
        Ok(())
    }

    /// The next frame of the CD `sheet` into `frame`, zeroed: none past its last track.
    fn cd_frame(
        &mut self,
        sheet: &Sheet,
        frame: &mut [u8],
        input: &mut Input<'_>,
    ) -> io::Result<()> {
        let tracks = &sheet.tracks;
        while let Some(t) = tracks.get(self.track) {
            if self.frame < t.frames + t.extra {
                break;
            }
            self.track += 1;
            self.frame = 0;
        }
        let k = self.track;
        let Some(t) = tracks.get(k) else {
            return Ok(());
        };
        let f = self.frame;
        self.frame += 1;
        // Past its frames, the padding to a multiple of four, zeros.
        if f >= t.frames {
            return Ok(());
        }
        let data = &mut frame[..SECTOR_BYTES as usize];
        let own = t.frames - t.split - t.pad;
        if f < own {
            input(k, t.offset + u64::from(f) * u64::from(SECTOR_BYTES), data)?;
        } else if f >= own + t.pad {
            // The next track's pregap, from the start of its file.
            input(
                k + 1,
                u64::from(f - own - t.pad) * u64::from(SECTOR_BYTES),
                data,
            )?;
        }
        // As chdman, by the track's own type, even for frames from the next track's file.
        if t.kind == Kind::Audio {
            let (pairs, _) = data.as_chunks_mut::<2>();
            for pair in pairs {
                pair.swap(0, 1);
            }
        }
        debug_assert_eq!(frame.len() as u32, SECTOR_BYTES + SUBCODE_BYTES);
        Ok(())
    }
}

/// A file a CHD is written to, through a buffer: chd-rs's writer seeks before each hunk, which would flush a
/// [`io::BufWriter`] every time, so a seek to where it already is goes no further.
struct Appender<W: Write + Seek> {
    inner: io::BufWriter<W>,
    at: u64,
}

impl<W: Write + Seek> Write for Appender<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.at += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl<W: Write + Seek> Seek for Appender<W> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if to == SeekFrom::Start(self.at) {
            return Ok(self.at);
        }
        self.at = self.inner.seek(to)?;
        Ok(self.at)
    }
}

/// The bytes of [`Appender`]'s buffer.
const OUT_BUFFER: usize = 1 << 16;

/// What `f` gives, or a failure of the writer if it panics.
fn unwinding<T>(f: impl FnOnce() -> Result<T, Failure>) -> Result<T, Failure> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(Failure::Writer("its codec failed unexpectedly".into())))
}

/// What [`make`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Made {
    /// The hunks it wrote, and the bytes they expand to.
    pub hunks: u64,
    pub logical_bytes: u64,
}

/// Makes the CHD of `disc` into `out`, from start to end, reading its bytes through `input`: its metadata first, then
/// every hunk in order, compressed on `threads` threads with chdman's codecs for its kind, then its map, SHA-1s and
/// header. This thread reads each hunk's bytes, asking `cancelled` before each, and `read` is told each hunk's bytes
/// once read, a whole hunk even where the last holds less of the disc. Each thread holds its codecs and one hunk at a time, and there are twice as many hunks in hand as
/// threads at most. On a failure what `out` holds is no CHD: its header is written last. A disc of more hunks than
/// [`MOST_HUNKS`] is refused before anything is held for it or written.
pub fn make<W: Write + Seek + Send>(
    disc: &Disc,
    input: &mut Input<'_>,
    out: W,
    threads: NonZeroUsize,
    cancelled: &dyn Fn() -> bool,
    read: &mut dyn FnMut(u64),
) -> Result<Made, Failure> {
    disc.within_limit().map_err(Failure::Refused)?;
    let logical_bytes = disc.logical_bytes();
    let hunk_bytes = disc.hunk_bytes() as usize;
    let hunks = disc.hunks();
    let options = match disc {
        Disc::Cd(_) => ChdWriteOptions::cd(),
        Disc::Dvd { .. } => ChdWriteOptions::dvd(),
    }
    .logical_bytes(logical_bytes);
    let out = Appender {
        inner: io::BufWriter::with_capacity(OUT_BUFFER, out),
        at: 0,
    };
    let mut chd = ChdWriter::new(out, options).map_err(writer)?;
    for meta in disc.metadata() {
        chd.add_metadata(Tag(meta.tag), meta.data.as_slice(), meta.checksummed)
            .map_err(writer)?;
    }
    let threads = threads.get();
    let compressors = (0..threads)
        .map(|_| chd.compressor().map_err(writer))
        .collect::<Result<Vec<_>, _>>()?;
    let mut frames = Frames {
        disc,
        track: 0,
        frame: 0,
        read: 0,
    };
    let turn = Turn {
        state: Mutex::new(Ordered {
            chd: Some(chd),
            next: 0,
            failed: None,
        }),
        moved: Condvar::new(),
    };
    let (free_tx, free_rx) = mpsc::channel::<Vec<u8>>();
    for _ in 0..threads * 2 {
        free_tx
            .send(vec![0u8; hunk_bytes])
            .expect("the receiver is here");
    }
    let (work_tx, work_rx) = mpsc::sync_channel::<(u64, Vec<u8>)>(threads);
    let work_rx = Mutex::new(work_rx);
    let stopped = std::thread::scope(|scope| -> Result<(), Failure> {
        // Dropped as the reading ends, however it does, so that each thread finds no more work once it has written
        // what it holds.
        let work_tx = work_tx;
        for mut compressor in compressors {
            let (turn, work_rx, free_tx) = (&turn, &work_rx, free_tx.clone());
            scope.spawn(move || {
                loop {
                    let next = work_rx
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .recv();
                    let Ok((n, hunk)) = next else { break };
                    {
                        // A codec that panics fails the CHD rather than leave the threads after it waiting for
                        // their turn: each hunk's turn passes however its thread fared.
                        let compressed = unwinding(|| compressor.compress(&hunk).map_err(writer));
                        let mut state = turn.wait_for(n);
                        if state.failed.is_none() {
                            let written = compressed.and_then(|c| {
                                let chd = state.chd.as_mut().expect("held until the end");
                                unwinding(|| chd.write_compressed_hunk(c).map_err(writer))
                            });
                            if let Err(e) = written {
                                state.failed = Some(e);
                            }
                        }
                        state.next += 1;
                    }
                    turn.moved.notify_all();
                    let _ = free_tx.send(hunk);
                }
            });
        }
        drop(free_tx);
        for n in 0..hunks {
            if cancelled() {
                return Err(Failure::Cancelled);
            }
            if turn.failed() {
                break;
            }
            let Ok(mut hunk) = free_rx.recv() else { break };
            frames.fill(&mut hunk, input)?;
            read(hunk.len() as u64);
            if work_tx.send((n, hunk)).is_err() {
                break;
            }
        }
        Ok(())
    });
    // Every worker has finished once the scope ends, its hunk written or its failure kept.
    let state = turn
        .state
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    stopped?;
    if let Some(failed) = state.failed {
        return Err(failed);
    }
    let chd = state.chd.expect("held until the end");
    if chd.bytes_written() != hunks * hunk_bytes as u64 {
        return Err(Failure::Writer(format!(
            "it holds {} bytes of hunks, not the {}",
            chd.bytes_written(),
            hunks * hunk_bytes as u64
        )));
    }
    let mut out = chd.finish().map_err(writer)?;
    out.flush()?;
    out.inner
        .into_inner()
        .map_err(|e| Failure::Io(e.into_error()))?;
    Ok(Made {
        hunks,
        logical_bytes,
    })
}

/// The writer the threads take turns at, in hunk order.
struct Turn<W: Write + Seek> {
    state: Mutex<Ordered<W>>,
    moved: Condvar,
}

struct Ordered<W: Write + Seek> {
    chd: Option<ChdWriter<Appender<W>>>,
    /// The hunk to write next.
    next: u64,
    /// Why it stopped, once it has.
    failed: Option<Failure>,
}

impl<W: Write + Seek> Turn<W> {
    /// Waits until hunk `n` is the next to write.
    fn wait_for(&self, n: u64) -> std::sync::MutexGuard<'_, Ordered<W>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while state.next != n {
            state = self
                .moved
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state
    }

    fn failed(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .failed
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized<'a>(files: &'a [(&'a str, u64)]) -> impl FnMut(&str) -> io::Result<u64> + 'a {
        move |name| {
            files
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, s)| *s)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such file"))
        }
    }

    fn parse(cue: &str, files: &[(&str, u64)]) -> Result<Sheet, String> {
        Sheet::parse(cue.as_bytes(), &mut sized(files))
    }

    const S: u64 = SECTOR_BYTES as u64;

    #[test]
    fn a_cds_track_metadata_is_chdmans() {
        // As chdman 0.289 wrote it for this cue sheet: a data track, and an audio track whose file holds its pregap.
        let sheet = parse(
            "FILE \"a (Track 1).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
             FILE \"a (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
            &[("a (Track 1).bin", 301 * S), ("a (Track 2).bin", 350 * S)],
        )
        .unwrap();
        assert_eq!(
            sheet.metadata(),
            [
                (
                    *b"CHT2",
                    "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:301 PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0".into()
                ),
                (
                    *b"CHT2",
                    "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:350 PREGAP:150 PGTYPE:VAUDIO PGSUB:NONE POSTGAP:0".into()
                ),
            ]
        );
        // 304 and 352 frames once padded, at 2448 bytes.
        assert_eq!(Disc::Cd(sheet).logical_bytes(), 656 * 2448);
    }

    #[test]
    fn indexes_and_pregaps_are_read_line_by_line_as_chdman_reads_them() {
        let files = [("a.bin", 300 * S)];
        let meta = |lines: &str| {
            let sheet = parse(
                &format!("FILE a.bin BINARY\nTRACK 01 AUDIO\n{lines}"),
                &files,
            )
            .unwrap();
            let text = sheet.metadata()[0].1.clone();
            let field = |k: &str| {
                text.split(' ')
                    .find_map(|w| w.strip_prefix(k)?.strip_prefix(':'))
                    .unwrap()
                    .to_owned()
            };
            (field("PREGAP"), field("PGTYPE"), field("FRAMES"))
        };
        let m = |p: &str, t: &str| (p.to_owned(), t.to_owned(), "300".to_owned());
        // A PREGAP line before the indexes wins, and isn't held; after them it sets a pregap held in the file.
        assert_eq!(
            meta("PREGAP 00:01:00\nINDEX 00 00:00:00\nINDEX 01 00:02:00\n"),
            m("75", "MODE1")
        );
        assert_eq!(
            meta("INDEX 00 00:00:00\nINDEX 01 00:02:00\nPREGAP 00:01:00\n"),
            m("75", "VAUDIO")
        );
        // An INDEX 00 after the INDEX 01 gives no pregap; a second INDEX 01 one from the first.
        assert_eq!(
            meta("INDEX 01 00:02:00\nINDEX 00 00:00:00\n"),
            m("0", "MODE1")
        );
        assert_eq!(
            meta("INDEX 01 00:02:00\nINDEX 01 00:02:10\n"),
            m("10", "VAUDIO")
        );
        // An INDEX 00 past the start of the file: the pregap runs from it, and the track is still the whole file.
        assert_eq!(
            meta("INDEX 00 00:00:10\nINDEX 01 00:00:40\n"),
            m("30", "VAUDIO")
        );
        // Commands in lower case are passed over.
        assert_eq!(
            meta("index 00 00:00:00\npregap 00:01:00\nINDEX 01 00:02:00\n"),
            m("0", "MODE1")
        );
    }

    #[test]
    fn a_pregap_or_postgap_line_is_kept_but_not_stored() {
        let sheet = parse(
            "FILE t1.bin BINARY\nTRACK 01 MODE2/2352\nINDEX 01 00:00:00\nPOSTGAP 00:02:00\n\
             FILE t2.bin BINARY\nTRACK 02 AUDIO\nPREGAP 00:01:00\nINDEX 01 00:00:00\n",
            &[("t1.bin", 10 * S), ("t2.bin", 11 * S)],
        )
        .unwrap();
        let meta = sheet.metadata();
        assert!(
            meta[0].1.contains("TYPE:MODE2_RAW") && meta[0].1.ends_with("POSTGAP:150"),
            "{meta:?}"
        );
        assert!(meta[1].1.contains("PREGAP:75 PGTYPE:MODE1 "), "{meta:?}");
    }

    #[test]
    fn a_gd_roms_pregaps_move_back_and_its_single_density_area_is_padded() {
        // As chdman 0.289 made a GD-ROM of tracks of 300, 225 and 500 sectors, the second with a 150-sector pregap.
        let sheet = parse(
            "REM SINGLE-DENSITY AREA\nFILE t1.bin BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
             FILE t2.bin BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
             REM HIGH-DENSITY AREA\nFILE t3.bin BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n",
            &[("t1.bin", 300 * S), ("t2.bin", 225 * S), ("t3.bin", 500 * S)],
        )
        .unwrap();
        assert!(sheet.gd);
        let frames: Vec<(u32, u32)> = sheet
            .metadata()
            .iter()
            .map(|(tag, text)| {
                assert_eq!(tag, b"CHGD");
                let field = |k: &str| {
                    text.split(' ')
                        .find_map(|w| w.strip_prefix(k)?.strip_prefix(':'))
                        .unwrap()
                        .parse::<u32>()
                        .unwrap()
                };
                (field("FRAMES"), field("PAD"))
            })
            .collect();
        assert_eq!(frames, [(450, 0), (44_550, 44_475), (500, 0)]);
    }

    #[test]
    fn what_isnt_proven_against_chdman_is_refused_and_says_why() {
        let files = [("a.bin", 10 * S), ("b.bin", 10 * S)];
        let refused = |cue: &str| parse(cue, &files).unwrap_err();
        let one = |mode: &str| format!("FILE a.bin BINARY\nTRACK 01 {mode}\nINDEX 01 00:00:00\n");
        assert!(refused(&one("MODE1/2048")).contains("aren't the 2352 bytes"));
        assert!(refused(&one("MODE2/2336")).contains("aren't the 2352 bytes"));
        assert!(refused(&one("MODE1/2352 RW")).contains("subchannel"));
        assert!(refused(&one("MODE1/2352 RW_RAW")).contains("subchannel"));
        assert!(
            refused("FILE a.bin MOTOROLA\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n")
                .contains("MOTOROLA")
        );
        assert!(refused("FILE a.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n").contains("WAVE"));
        assert!(
            refused("FILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:05\n")
                .contains("several tracks from a.bin")
        );
        assert!(
            refused("FILE a.bin BINARY\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n")
                .contains("track 1 is due")
        );
        assert!(
            refused("FILE a.bin BINARY\nTRACK 01 AUDIO\nINDEX 00 00:00:00\n")
                .contains("no INDEX 01")
        );
        assert!(
            refused("FILE a.bin BINARY\nTRACK 01 AUDIO\nINDEX 00 00:00:05\nINDEX 01 00:00:02\n")
                .contains("INDEX 01 before its INDEX 00")
        );
        assert!(
            refused("FILE ../a.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n")
                .contains("not a file beside it")
        );
        // A GD-ROM held in one file is several tracks in one file.
        assert!(
            refused(
                "REM SINGLE-DENSITY AREA\nFILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n\
                 REM HIGH-DENSITY AREA\nTRACK 02 MODE1/2352\nINDEX 01 00:00:05\n"
            )
            .contains("several tracks")
        );
        let odd = parse(&one("AUDIO"), &[("a.bin", 10 * S + 1)]).unwrap_err();
        assert!(odd.contains("not whole 2352-byte sectors"), "{odd}");
    }

    #[test]
    fn a_dvd_image_must_be_whole_sectors() {
        assert_eq!(Disc::dvd(4096 * 3 + 2048), Ok(Disc::Dvd { bytes: 14_336 }));
        assert!(Disc::dvd(2049).is_err());
        assert!(Disc::dvd(0).is_err());
        assert_eq!(Disc::Dvd { bytes: 14_336 }.hunks(), 4);
    }

    #[test]
    fn a_dvd_image_of_up_to_9_gib_is_made_and_a_larger_one_is_refused() {
        const GIB: u64 = 1 << 30;
        assert_eq!(Disc::dvd(9 * GIB), Ok(Disc::Dvd { bytes: 9 * GIB }));
        assert_eq!(Disc::dvd(9 * GIB).unwrap().hunks(), 2_359_296);
        let why = Disc::dvd(9 * GIB + 2048).unwrap_err();
        assert!(why.contains("9.01 GiB, larger than 9 GiB"), "{why}");
        let why = Disc::dvd(25_025_314_816).unwrap_err();
        assert!(why.contains("23.31 GiB, larger than 9 GiB"), "{why}");
        // What a CHD of it holds is known all the same.
        let large = Disc::dvd_of_any_size(25_025_314_816).unwrap();
        assert_eq!(large.logical_bytes(), 25_025_314_816);
        assert!(large.within_limit().is_err());
        assert!(Disc::dvd_of_any_size(2049).is_err());
    }

    /// Makes `disc` into a buffer, its input failing the test if it is read, and stopping at the first hunk.
    fn made_until_read(disc: &Disc) -> (Result<Made, Failure>, Vec<u8>) {
        let mut out = io::Cursor::new(Vec::new());
        let asked = std::cell::Cell::new(0);
        let made = make(
            disc,
            &mut |_, _, _| panic!("nothing is read"),
            &mut out,
            NonZeroUsize::MIN,
            &|| {
                asked.set(asked.get() + 1);
                true
            },
            &mut |_| {},
        );
        (made, out.into_inner())
    }

    #[test]
    fn the_maker_refuses_a_disc_over_the_limit_before_it_writes_anything() {
        let over = Disc::Dvd {
            bytes: (9 << 30) + 2048,
        };
        let (made, out) = made_until_read(&over);
        match made {
            Err(Failure::Refused(why)) => assert!(why.contains("larger than 9 GiB"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert!(out.is_empty(), "{} bytes written", out.len());

        // A CD's hunks count alike: one of more hunks than a 9 GiB image's is refused too.
        let frames = (2_359_296 + 1) * u64::from(CD_FRAMES_PER_HUNK);
        let sheet = parse(
            "FILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n",
            &[("a.bin", frames * 2352)],
        )
        .unwrap();
        let (made, out) = made_until_read(&Disc::Cd(sheet));
        match made {
            Err(Failure::Refused(why)) => {
                assert!(
                    why.starts_with(
                        "its tracks would make a CHD of 2,359,297 hunks, more than the 2,359,296 of a 9 GiB DVD \
                         image, the largest a build makes a CHD of"
                    ),
                    "{why}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert!(out.is_empty());
    }

    #[test]
    fn the_maker_begins_a_dvd_image_at_the_limit() {
        let (made, _) = made_until_read(&Disc::dvd(9 << 30).unwrap());
        assert!(matches!(made, Err(Failure::Cancelled)), "{made:?}");
    }

    #[test]
    fn a_line_is_read_word_by_word_as_chdman_tokenizes_it() {
        let mut line = Line::new(b"  \"FILE\"\t'a \"b\" c.bin'\x0bBINARY\r\n");
        assert_eq!(line.word(), "FILE");
        assert_eq!(line.word(), "a \"b\" c.bin");
        assert_eq!(line.word(), "BINARY");
        assert_eq!(line.word(), "");
        // A quote never closed takes the rest of the line into the word, its line feed too.
        assert_eq!(
            Line::new(b"\"REM HIGH-DENSITY AREA\n").word(),
            "REM HIGH-DENSITY AREA\n"
        );
        // chdman's spaces are C's: a no-break space is none.
        assert_eq!(
            Line::new("REM\u{a0}SESSION".as_bytes()).word(),
            "REM\u{a0}SESSION"
        );
        // A remark's words are read from the line after its first word, quoted or not.
        let mut line = Line::new(b"\"REM\" \t SINGLE-DENSITY AREA\n");
        assert_eq!(line.word(), "REM");
        assert!(line.rest().starts_with(b"SINGLE-DENSITY AREA"));
    }

    #[test]
    fn a_gd_rom_is_told_by_its_remarks_as_chdman_reads_them() {
        let files = [
            ("t1.bin", 300 * S),
            ("t2.bin", 225 * S),
            ("t3.bin", 500 * S),
        ];
        let sheet = |single: &str, high: &str| {
            parse(
                &format!(
                    "{single}\nFILE t1.bin BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
                     FILE t2.bin BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
                     {high}\nFILE t3.bin BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n"
                ),
                &files,
            )
            .unwrap()
        };
        let gd = |single: &str, high: &str| sheet(single, high).gd;
        assert!(gd("REM SINGLE-DENSITY AREA", "REM HIGH-DENSITY AREA"));
        assert!(gd(
            "\"REM\" SINGLE-DENSITY AREA",
            "'REM'\tHIGH-DENSITY AREA"
        ));
        assert!(gd(
            "\x0cREM \x0b SINGLE-DENSITY AREA",
            "REM HIGH-DENSITY AREAS"
        ));
        assert!(!gd("REM \"SINGLE-DENSITY AREA\"", "REM HIGH-DENSITY AREA"));
        assert!(!gd("REM SINGLE-DENSITY AREA", "REM HIGH-DENSITY\tAREA"));
        assert!(!gd("REM SINGLE-DENSITY AREA", "\"REM HIGH-DENSITY AREA"));
        assert!(!gd("REM SINGLE-DENSITY AREA", "REM\u{a0}HIGH-DENSITY AREA"));
        assert!(!gd("REM SINGLE-DENSITY AREA", "REMARK HIGH-DENSITY AREA"));
    }

    #[test]
    fn a_gd_rom_whose_pregaps_chdman_would_not_give_back_is_refused() {
        // chdman's extractcd gives each GD-ROM track but the first of each density area a pregap of 150 frames taken
        // from the track before, 225 for a last track of data: a sheet whose pregaps differ would not come back.
        let sizes = |n: usize| -> Vec<(String, u64)> {
            (1..=n).map(|k| (format!("t{k}.bin"), 1000 * S)).collect()
        };
        let gd = |tracks: &[(&str, &str, &str)]| {
            let mut cue = String::new();
            for (k, (area, mode, index)) in tracks.iter().enumerate() {
                cue.push_str(area);
                cue.push_str(&format!(
                    "FILE t{}.bin BINARY\nTRACK {:02} {mode}\n{index}",
                    k + 1,
                    k + 1
                ));
            }
            let files = sizes(tracks.len());
            let files: Vec<(&str, u64)> = files.iter().map(|(n, s)| (n.as_str(), *s)).collect();
            parse(&cue, &files)
        };
        const SD: &str = "REM SINGLE-DENSITY AREA\n";
        const HD: &str = "REM HIGH-DENSITY AREA\n";
        const NONE: &str = "INDEX 01 00:00:00\n";
        const P150: &str = "INDEX 00 00:00:00\nINDEX 01 00:02:00\n";
        const P225: &str = "INDEX 00 00:00:00\nINDEX 01 00:03:00\n";
        const P75: &str = "INDEX 00 00:00:00\nINDEX 01 00:01:00\n";
        const LATE: &str = "INDEX 01 00:02:00\n";
        // Redump's, as the oracle tests make them.
        assert!(
            gd(&[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", NONE)
            ])
            .is_ok()
        );
        assert!(
            gd(&[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                ("", "MODE1/2352", P225)
            ])
            .is_ok()
        );
        let refused = |tracks: &[(&str, &str, &str)], why: &str| {
            let refused = gd(tracks).unwrap_err();
            assert!(refused.contains(why), "{refused}");
        };
        // Track 2 with no pregap, or one of other than two seconds.
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", NONE),
                (HD, "MODE1/2352", NONE),
            ],
            "track 2",
        );
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P75),
                (HD, "MODE1/2352", NONE),
            ],
            "track 2",
        );
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P225),
                (HD, "MODE1/2352", NONE),
            ],
            "track 2",
        );
        // In the high-density area: a pregap on its first track, and a last data track's of 150, not 225.
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", P150),
            ],
            "track 3",
        );
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                ("", "MODE1/2352", P150),
            ],
            "track 5",
        );
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", NONE),
                ("", "AUDIO", NONE),
            ],
            "track 4",
        );
        // A single-density area of one track, which chdman extracts by another rule.
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                (HD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
            ],
            "one track",
        );
        // An INDEX 01 past the start of its file with no INDEX 00, which a GD-ROM's layout has no place for.
        refused(
            &[
                (SD, "MODE1/2352", NONE),
                ("", "AUDIO", P150),
                (HD, "MODE1/2352", LATE),
            ],
            "INDEX 01",
        );
    }

    #[test]
    fn a_lead_out_in_a_sheet_of_one_file_is_refused() {
        // chdman cuts the one track of a sheet of several sessions short at its lead-out.
        let files = [("a.bin", 20 * S)];
        for cue in [
            "REM SESSION 02\nFILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\nREM LEAD-OUT 00:00:16\n",
            "FILE a.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n\"REM\" LEAD-OUT 00:00:16\n",
        ] {
            let refused = parse(cue, &files).unwrap_err();
            assert!(refused.contains("REM LEAD-OUT"), "{refused}");
        }
    }

    #[test]
    fn a_line_chdman_reads_otherwise_is_refused() {
        let files = [("a.bin", 10 * S)];
        let refused = |cue: &str| parse(cue, &files).unwrap_err();
        let one = |index: &str| format!("FILE a.bin BINARY\nTRACK 01 AUDIO\n{index}\n");
        // chdman reads a line of 510 bytes at most, and splits a longer one.
        let long = format!("REM {}\n{}", "x".repeat(506), one("INDEX 01 00:00:00"));
        assert!(refused(&long).contains("longer"), "{long}");
        assert!(parse(&long.replacen('x', "", 1), &files).is_ok());
        assert!(refused(&format!("REM \0\n{}", one("INDEX 01 00:00:00"))).contains("NUL"));
        // Numbers it reads otherwise, or not at all.
        assert!(refused(&one("INDEX 01 +0:00:00")).contains("can't read"));
        assert!(refused(&one("INDEX +1 00:00:00")).contains("can't read"));
        assert!(refused(&one("INDEX 01 150")).contains("can't read"));
        assert!(
            refused("FILE a.bin BINARY\nTRACK +1 AUDIO\nINDEX 01 00:00:00\n")
                .contains("can't read")
        );
        // Words it passes over.
        assert!(refused(&one("INDEX 01 00:00:00 00:00:01")).contains("more than"));
        assert!(
            refused("FILE a.bin BINARY x\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n")
                .contains("more than")
        );
        assert!(
            refused("FILE a.bin BINARY\nTRACK 01 AUDIO\nPREGAP 00:02:00 x\nINDEX 01 00:00:00\n")
                .contains("more than")
        );
        assert!(
            refused(&format!("FLAGS DCP\n{}", one("INDEX 01 00:00:00")))
                .contains("FLAGS before any TRACK")
        );
        // Session remarks it reads otherwise.
        assert!(refused(&format!("REM SESSION\n{}", one("INDEX 01 00:00:00"))).contains("SESSION"));
        assert!(
            refused(&format!("REM SESSIONS 2\n{}", one("INDEX 01 00:00:00"))).contains("SESSION")
        );
    }
}
