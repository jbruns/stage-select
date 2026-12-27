//! A CD's, a GD-ROM's or a DVD's tracks, as a CHD gives them back (ADR 0035): what `chdman extractcd -sb` writes for
//! a cue sheet of one file a track, or `chdman extractdvd` for an image, taken from the hunks as a [`Digester`]
//! expands them, in order, without a file written.
//!
//! The track layout is this crate's, ported from MAME 0.289's `cdrom_file` and `chdman`'s `do_extract_cd`: a CD's
//! track metadata (`CHTR`, `CHT2` or `CHGD`) says each track's frames, which chdman pads to a multiple of four in the
//! CHD; each frame is 2,352 bytes of data and 96 of subcode, which a cue sheet's tracks leave out; an audio track's
//! samples are stored big-endian and given back little-endian; and a GD-ROM's tracks give back, at their start, the
//! pregap stored at the end of the track before, as Redump lays one out.
//!
//! [`Digester`]: crate::Digester

use crate::header::Header;
use crate::{Digester, Failure, Source, Walker, read_exact};

/// The bytes of a CD frame as a CHD keeps it: its data and its subcode.
pub const FRAME_BYTES: u32 = 2448;

/// The bytes of a frame's data a cue sheet's track holds: a raw sector's, or an audio frame's.
pub const SECTOR_BYTES: u32 = 2352;

/// The sectors chdman pads each CD track to a multiple of, in the CHD.
pub const TRACK_PADDING: u32 = 4;

/// The most metadata entries read from a CHD for its tracks: a CD has at most 99.
const META_MAX: usize = 256;

/// The sector a GD-ROM's high-density area starts at.
pub const GD_HIGH_DENSITY: u32 = 45_000;

/// One track of a CD's CHD, as its metadata says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub number: u32,
    /// Its type as the metadata names it, such as `MODE1_RAW` or `AUDIO`.
    pub kind: String,
    /// The frames it takes in the CHD, before chdman's padding to a multiple of four; for a GD-ROM, its `pad` among
    /// them.
    pub frames: u32,
    /// For a GD-ROM, the frames at its end that chdman never gives back as its own: the next track's pregap, or the
    /// gap up to the high-density area.
    pub pad: u32,
    /// Its PREGAP, in frames, and whether the CHD holds those frames, at the track's start.
    pub pregap: u32,
    pub pregap_stored: bool,
    /// Its POSTGAP, in frames.
    pub postgap: u32,
}

impl Track {
    /// Whether its samples are audio, stored big-endian.
    fn audio(&self) -> bool {
        self.kind == "AUDIO"
    }

    /// The mode a cue sheet gives it, as chdman writes one: `MODE1/2352`, `MODE2/2352` or `AUDIO`; none for a type
    /// whose sectors aren't 2,352 bytes, which a cue sheet's tracks aren't read from.
    fn mode(&self) -> Option<&'static str> {
        match self.kind.as_str() {
            "MODE1_RAW" | "MODE1/2352" => Some("MODE1/2352"),
            "MODE2_RAW" | "MODE2/2352" | "CDI/2352" => Some("MODE2/2352"),
            "AUDIO" => Some("AUDIO"),
            _ => None,
        }
    }
}

/// A CD's tracks, as its CHD's metadata lists them, numbered 1 onwards; and whether it is a GD-ROM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toc {
    pub gd: bool,
    pub tracks: Vec<Track>,
}

/// A metadata entry of a CHD, as it holds it or as the maker writes it: its tag, whether it is checksummed into the
/// CHD's SHA-1, and its data.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Meta {
    pub tag: [u8; 4],
    pub checksummed: bool,
    pub data: Vec<u8>,
}

impl Meta {
    /// It as text: its tag, then its data, less the NUL chdman ends it with.
    pub fn shown(&self) -> String {
        let data = self.data.strip_suffix(&[0]).unwrap_or(&self.data);
        format!(
            "{} {}",
            String::from_utf8_lossy(&self.tag),
            String::from_utf8_lossy(data)
        )
    }
}

/// The most bytes of one metadata entry [`metadata`] reads: far more than a CD's or a DVD's CHD holds in one.
const META_DATA_MOST: usize = 64 * 1024;

/// Every metadata entry the CHD `src`, whose header is `header`, holds, in its order; only the metadata is read, never
/// its hunks. Why not, as a clause about the CHD: "its metadata can't be read: ...".
pub fn metadata(src: &impl Source, header: &Header) -> Result<Vec<Meta>, String> {
    let mut at = header.meta_offset;
    let mut entries = Vec::new();
    let unread = |e: Failure| match e {
        Failure::Io(e) => format!("its metadata can't be read: {e}"),
        _ => "its metadata can't be read: it ends before the metadata its header says it holds"
            .into(),
    };
    for _ in 0..META_MAX {
        if at == 0 {
            break;
        }
        let mut entry = [0u8; 16];
        read_exact(src, &mut entry, at, false).map_err(unread)?;
        let tag: [u8; 4] = entry[0..4].try_into().expect("4 bytes");
        let length = u32::from_be_bytes([0, entry[5], entry[6], entry[7]]) as usize;
        let next = u64::from_be_bytes(entry[8..16].try_into().expect("8 bytes"));
        if length > META_DATA_MOST {
            return Err(format!(
                "its metadata has an entry of {length} bytes, more than the {META_DATA_MOST} read"
            ));
        }
        let mut data = vec![0u8; length];
        read_exact(src, &mut data, at + 16, false).map_err(unread)?;
        entries.push(Meta {
            tag,
            checksummed: entry[4] & 1 != 0,
            data,
        });
        at = next;
    }
    if at != 0 {
        return Err(format!("it has more than {META_MAX} metadata entries"));
    }
    Ok(entries)
}

/// The tracks the CD's CHD `src`, whose header is `header`, lists in its metadata, by number; only the metadata is
/// read, never its hunks. Why not, as a clause about the CHD: "its metadata can't be read: ...".
pub fn toc(src: &impl Source, header: &Header) -> Result<Toc, String> {
    let mut entries = Vec::new();
    for meta in metadata(src, header)? {
        match &meta.tag {
            b"CHT2" | b"CHTR" | b"CHGD" => {
                entries.push((meta.tag, String::from_utf8_lossy(&meta.data).into_owned()));
            }
            b"CHCD" | b"CHGT" => {
                return Err("its track list is in an older form, which isn't read; convert it with a newer chdman".into());
            }
            _ => {}
        }
    }
    toc_of(&entries)
}

/// The tracks the track metadata `entries` list, each its tag and text, as a CHD holds them or as the maker writes
/// them (`make::Sheet::metadata`): so that what a CHD gives back can be told from what the maker would write.
pub fn toc_of(entries: &[([u8; 4], String)]) -> Result<Toc, String> {
    let (mut cd, mut gd) = (Vec::new(), Vec::new());
    for (tag, text) in entries {
        let field = |key: &str| {
            text.split(|c: char| c.is_whitespace() || c == '\0')
                .find_map(|word| word.strip_prefix(key)?.strip_prefix(':'))
                .map(str::to_owned)
        };
        let number = |key: &str| -> Result<u32, String> {
            field(key)
                .and_then(|v| v.parse().ok())
                .ok_or_else(|| format!("its track metadata has no {key} it can read: {text}"))
        };
        // Version 1 of the track metadata, `CHTR`, has no gaps.
        let gap = |key: &str| match tag {
            b"CHTR" => Ok(0),
            _ => number(key),
        };
        let pregap = gap("PREGAP")?;
        let track = Track {
            number: number("TRACK")?,
            kind: field("TYPE").unwrap_or_default(),
            frames: number("FRAMES")?,
            pad: if tag == b"CHGD" { number("PAD")? } else { 0 },
            pregap,
            // As chdman, a pregap is held in the file only when there is one.
            pregap_stored: pregap > 0 && field("PGTYPE").is_some_and(|t| t.starts_with('V')),
            postgap: gap("POSTGAP")?,
        };
        match tag {
            b"CHGD" => gd.push(track),
            b"CHT2" | b"CHTR" => cd.push(track),
            _ => {}
        }
    }
    let is_gd = !gd.is_empty();
    if is_gd && !cd.is_empty() {
        return Err("it lists both CD and GD-ROM tracks".into());
    }
    let mut tracks = if is_gd { gd } else { cd };
    tracks.sort_by_key(|t| t.number);
    if tracks
        .iter()
        .enumerate()
        .any(|(i, t)| t.number as usize != i + 1)
    {
        return Err("its tracks aren't numbered 1 onwards, each once".into());
    }
    Ok(Toc { gd: is_gd, tracks })
}

/// How one track a CHD gives back is laid out, as chdman writes it in a cue sheet of one file a track: its mode, and
/// its gaps, in frames from the start of its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    pub number: u32,
    /// `MODE1/2352`, `MODE2/2352` or `AUDIO`.
    pub mode: &'static str,
    /// Where its INDEX 00 and 01 are, in frames from the start of its file: INDEX 00 only where its file holds its
    /// pregap.
    pub index00: Option<u32>,
    pub index01: u32,
    /// Its PREGAP where its file doesn't hold it, and its POSTGAP, in frames.
    pub pregap: Option<u32>,
    pub postgap: Option<u32>,
    /// The bytes its file holds.
    pub bytes: u64,
}

/// A run of frames of the CHD that one track gives back, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    track: usize,
    /// Its first frame in the CHD, and how many.
    first: u64,
    frames: u64,
    audio: bool,
}

/// What a CHD gives back, track by track, and where in it each is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// The tracks, in order; a DVD's image is its one.
    pub tracks: Vec<Given>,
    /// A CD's runs of frames, in the CHD's order; none for an image.
    runs: Option<Vec<Run>>,
    /// Whether every byte of the CHD's data that no track gives back must be zero, as the maker writes it: subcode,
    /// padding and any frame between runs ([`Layout::bare`]).
    bare: bool,
}

impl Layout {
    /// A DVD's: its image, the CHD's logical bytes as they are, as `chdman extractdvd` gives them back.
    pub fn image(header: &Header) -> Layout {
        Layout {
            tracks: vec![Given {
                number: 1,
                mode: "MODE1/2048",
                index00: None,
                index01: 0,
                pregap: None,
                postgap: None,
                bytes: header.logical_bytes,
            }],
            runs: None,
            bare: false,
        }
    }

    /// A CD's, as `chdman extractcd -sb` gives it back to a cue sheet: one file a track, its sectors' data without
    /// their subcode, its audio little-endian; a GD-ROM's tracks with the pregaps moved as a Redump cue sheet has them.
    /// Refuses a track whose sectors aren't 2,352 bytes, and a layout whose tracks aren't in the CHD's order.
    pub fn cue_bin(toc: &Toc) -> Result<Layout, String> {
        let mut info = Vec::with_capacity(toc.tracks.len());
        let (mut phys, mut chd) = (0u64, 0u64);
        for t in &toc.tracks {
            if t.mode().is_none() {
                return Err(format!(
                    "track {} is {}, which doesn't give back 2352-byte sectors",
                    t.number, t.kind
                ));
            }
            info.push(Span {
                frames: t.frames,
                pad: t.pad,
                pregap: t.pregap,
                pregap_stored: t.pregap_stored,
                split: 0,
                phys,
                chd,
                audio: t.audio(),
            });
            phys += u64::from(t.frames);
            chd += u64::from(t.frames.next_multiple_of(TRACK_PADDING));
        }
        if toc.gd {
            gd_rom_pregaps(&mut info);
        }
        let mut runs = Vec::new();
        let mut tracks = Vec::with_capacity(info.len());
        for (i, (t, track)) in info.iter().zip(&toc.tracks).enumerate() {
            let own = t
                .frames
                .checked_sub(t.pad)
                .ok_or_else(|| format!("track {} pads more sectors than it has", track.number))?;
            if t.split > 0 {
                let prev = &info[i - 1];
                let from = prev.frames.checked_sub(t.split).ok_or_else(|| {
                    format!(
                        "track {} has fewer sectors than the pregap it gives track {}",
                        toc.tracks[i - 1].number,
                        track.number
                    )
                })?;
                runs.push(Run {
                    track: i,
                    first: prev.chd + u64::from(from),
                    frames: u64::from(t.split),
                    audio: prev.audio,
                });
            }
            runs.push(Run {
                track: i,
                first: t.chd,
                frames: u64::from(own),
                audio: t.audio,
            });
            let (pregap, stored) = (t.pregap, t.pregap_stored);
            tracks.push(Given {
                number: track.number,
                mode: track.mode().expect("checked above"),
                index00: (pregap > 0 && stored).then_some(0),
                index01: if stored { pregap } else { 0 },
                pregap: (pregap > 0 && !stored).then_some(pregap),
                postgap: (track.postgap > 0).then_some(track.postgap),
                bytes: (u64::from(own) + u64::from(t.split)) * u64::from(SECTOR_BYTES),
            });
        }
        runs.retain(|r| r.frames > 0);
        if runs
            .windows(2)
            .any(|w| w[0].first + w[0].frames > w[1].first)
        {
            return Err("its tracks overlap in it, which isn't read".into());
        }
        Ok(Layout {
            tracks,
            runs: Some(runs),
            bare: false,
        })
    }

    /// It, taken so that every byte of the CHD's data no track gives back must be zero, as the maker writes subcode
    /// and padding: so a CHD whose tracks give back the DAT's bytes is the one the maker writes of them, byte for
    /// byte. A CHD with subcode, as chdman makes of a sheet with subchannel data, isn't taken so.
    pub fn bare(mut self) -> Layout {
        self.bare = true;
        self
    }

    /// The bytes its tracks hold together.
    pub fn bytes(&self) -> u64 {
        self.tracks.iter().map(|t| t.bytes).sum()
    }
}

/// Where a CD's track is in its CHD, and what it gives back, as chdman's `cdrom_file` and `do_extract_cd` track it.
struct Span {
    frames: u32,
    pad: u32,
    pregap: u32,
    pregap_stored: bool,
    /// The frames at the end of the track before that it gives back first.
    split: u32,
    /// Its first frame on the disc, and in the CHD, where each track before it takes a multiple of four.
    phys: u64,
    chd: u64,
    audio: bool,
}

/// Moves a GD-ROM's pregaps as `chdman extractcd` does for a cue sheet, which follows Redump's layout: each track but
/// the first of each density area starts with its pregap, which the CHD keeps at the end of the track before.
fn gd_rom_pregaps(info: &mut [Span]) {
    let n = info.len();
    // A CHD made from a GDI keeps the next track's pregap in its pad, rather than in its own frames.
    let physical = info.first().is_some_and(|t| t.pad == 0);
    for i in 1..n {
        if info[i].pregap_stored {
            break;
        }
        if info[i].phys == u64::from(GD_HIGH_DENSITY) {
            continue;
        }
        let last_data = i + 1 >= n && !info[i].audio;
        let (before, rest) = info.split_at_mut(i);
        let (prev, this) = (&mut before[i - 1], &mut rest[0]);
        if physical {
            let extra = if last_data { 225 } else { 150 };
            prev.pad = extra;
            this.pregap += extra;
            this.split = extra;
            this.pregap_stored = true;
            continue;
        }
        this.pregap += prev.pad;
        if last_data && !prev.audio {
            prev.pad += 225;
            this.pregap += 225;
            this.split = 225;
            this.pregap_stored = true;
        } else if last_data {
            prev.frames = prev.frames.saturating_sub(75);
            this.pregap += 75;
        }
    }
}

/// Where each track's bytes go, in order, with the track's index: an error ends the read.
pub type Sink<'a, E> = dyn FnMut(usize, &[u8]) -> Result<(), E> + 'a;

/// Takes each track a CHD gives back, as [`Layout`] says, from its hunks' logical bytes, fed in order.
pub struct Tracks {
    layout: Layout,
    /// The logical bytes fed so far.
    at: u64,
    /// The run reached.
    run: usize,
    /// A frame being swapped.
    frame: Vec<u8>,
    /// For a bare layout: the logical bytes checked or given to a track so far, and the first byte found that is
    /// neither and isn't zero.
    accounted: u64,
    stray: Option<u64>,
}

impl Tracks {
    /// Ready to take `layout`'s tracks from the CHD whose header is `header`: a CD's hunks must hold whole frames.
    pub fn new(layout: Layout, header: &Header) -> Result<Tracks, Failure> {
        if layout.runs.is_some() && !header.hunk_bytes.is_multiple_of(FRAME_BYTES) {
            return Err(Failure::Damaged(format!(
                "its hunks of {} bytes don't hold whole CD frames of {FRAME_BYTES} bytes",
                header.hunk_bytes
            )));
        }
        Ok(Tracks {
            layout,
            at: 0,
            run: 0,
            frame: vec![0; SECTOR_BYTES as usize],
            accounted: 0,
            stray: None,
        })
    }

    /// Takes what the next of the CHD's logical `bytes` give back, handing each track's bytes, in order, to `out`
    /// with the track's index; stops at the first error `out` returns.
    pub fn feed<E>(&mut self, bytes: &[u8], out: &mut Sink<'_, E>) -> Result<(), E> {
        let start = self.at;
        self.at += bytes.len() as u64;
        let Some(runs) = &self.layout.runs else {
            return match bytes.is_empty() {
                true => Ok(()),
                false => out(0, bytes),
            };
        };
        let frame_bytes = u64::from(FRAME_BYTES);
        let bare = self.layout.bare;
        // Checks that the bytes from what is accounted for up to `to`, in this hunk, are zero.
        let zeros = |accounted: &mut u64, stray: &mut Option<u64>, to: u64| {
            let from = (*accounted).max(start);
            if bare && stray.is_none() && to > from {
                let gap = &bytes[(from - start) as usize..(to - start) as usize];
                *stray = gap.iter().position(|&b| b != 0).map(|i| from + i as u64);
            }
            *accounted = (*accounted).max(to);
        };
        // A hunk holds whole frames, but the last may be cut short by the logical size.
        let mut frame = start.div_ceil(frame_bytes);
        let mut end = self.at;
        while let Some(run) = runs.get(self.run) {
            if frame >= run.first + run.frames {
                self.run += 1;
                continue;
            }
            frame = frame.max(run.first);
            let offset = frame * frame_bytes;
            if offset + u64::from(SECTOR_BYTES) > self.at {
                end = end.min(offset.max(start));
                break;
            }
            zeros(&mut self.accounted, &mut self.stray, offset);
            self.accounted = offset + u64::from(SECTOR_BYTES);
            let at = (offset - start) as usize;
            let data = &bytes[at..at + SECTOR_BYTES as usize];
            if run.audio {
                let (pairs, _) = data.as_chunks::<2>();
                let (swapped, _) = self.frame.as_chunks_mut::<2>();
                for (pair, to) in pairs.iter().zip(swapped) {
                    *to = [pair[1], pair[0]];
                }
                out(run.track, &self.frame)?;
            } else {
                out(run.track, data)?;
            }
            frame += 1;
        }
        zeros(&mut self.accounted, &mut self.stray, end);
        Ok(())
    }

    /// The tracks it takes.
    pub fn count(&self) -> usize {
        self.layout.tracks.len()
    }

    /// Once every hunk is fed: whether they held every track's frames.
    pub fn finish(self) -> Result<(), Failure> {
        match &self.layout.runs {
            Some(runs) if self.run < runs.len() => Err(Failure::Damaged(
                "its tracks list more frames than its data holds".into(),
            )),
            _ => match self.stray {
                Some(at) => Err(Failure::Mismatch(format!(
                    "it holds data no track gives back, from byte {at} of its data, where a CHD made of the \
                     tracks holds zeros"
                ))),
                None => Ok(()),
            },
        }
    }
}

/// Takes each track the CHD `src`, whose header is `header`, gives back, as `layout` says, on this thread: every hunk
/// read, expanded and checked against its CRC, as [`Walker`] and [`Digester`] say, and each track's bytes handed to
/// `out` in order with its index; and, once all are read, its data and metadata checked to hash to the SHA-1s its
/// header records. `cancelled` is asked before each hunk, and `expanded` told the logical bytes of each. A failure
/// `out` returns ends it, as [`Failure`] itself.
pub fn extract<S: Source>(
    src: &S,
    header: &Header,
    layout: Layout,
    cancelled: &dyn Fn() -> bool,
    expanded: &mut dyn FnMut(u64),
    out: &mut Sink<'_, Failure>,
) -> Result<(), Failure> {
    let mut walker = Walker::new(src, header)?;
    let mut digester = Digester::new(header)?;
    let mut tracks = Tracks::new(layout, header)?;
    loop {
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        let Some(work) = walker.next()? else { break };
        let bytes = digester.expand(work)?;
        expanded(bytes.len() as u64);
        tracks.feed(bytes, out)?;
    }
    tracks.finish()?;
    walker.finish(digester.finish()).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The data of a CD's CHD of one data track of `frames` sectors, each sector filled with its number plus one,
    /// subcode and padding zero; and its header, in hunks of eight frames.
    fn one_track(frames: u32) -> (Toc, Header, Vec<u8>) {
        let toc = toc_of(&[(
            *b"CHT2",
            format!("TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:{frames} PREGAP:0 PGTYPE:MODE1 PGSUB:NONE POSTGAP:0"),
        )])
        .unwrap();
        let padded = frames.next_multiple_of(TRACK_PADDING);
        let mut data = vec![0u8; (padded * FRAME_BYTES) as usize];
        for f in 0..frames {
            let at = (f * FRAME_BYTES) as usize;
            data[at..at + SECTOR_BYTES as usize].fill(f as u8 + 1);
        }
        let header = Header {
            version: 5,
            logical_bytes: data.len() as u64,
            hunk_bytes: 8 * FRAME_BYTES,
            unit_bytes: FRAME_BYTES,
            hunk_count: u64::from(padded.div_ceil(8)),
            codecs: [0; 4],
            map_offset: 0,
            meta_offset: 0,
            raw_sha1: [0; 20],
            sha1: [0; 20],
            parent_sha1: None,
        };
        (toc, header, data)
    }

    /// Feeds `data` to the tracks of `toc`, bare or not, in hunks of `header`'s: what finishing says.
    fn taken(toc: &Toc, header: &Header, data: &[u8], bare: bool) -> Result<(), Failure> {
        let layout = Layout::cue_bin(toc).unwrap();
        let layout = if bare { layout.bare() } else { layout };
        let mut tracks = Tracks::new(layout, header).unwrap();
        for hunk in data.chunks(header.hunk_bytes as usize) {
            tracks.feed::<()>(hunk, &mut |_, _| Ok(())).unwrap();
        }
        tracks.finish()
    }

    /// A bare layout takes a CHD only if every byte no track gives back is zero, as the maker writes it: a stray byte
    /// of subcode or of padding fails it, and saying where. One not bare takes either.
    #[test]
    fn a_bare_layout_takes_only_zeros_outside_its_tracks() {
        let (toc, header, data) = one_track(10);
        assert!(taken(&toc, &header, &data, true).is_ok());
        let subcode = (3 * FRAME_BYTES + SECTOR_BYTES + 5) as usize;
        let pad = (10 * FRAME_BYTES + 7) as usize;
        for at in [subcode, pad] {
            let mut stray = data.clone();
            stray[at] = 1;
            assert!(taken(&toc, &header, &stray, false).is_ok());
            let failed = taken(&toc, &header, &stray, true).unwrap_err();
            assert!(
                matches!(&failed, Failure::Mismatch(why) if why.contains(&format!("from byte {at} "))),
                "{failed:?}"
            );
        }
    }
}
