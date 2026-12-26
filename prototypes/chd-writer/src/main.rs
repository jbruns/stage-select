//! PROTOTYPE for #519, throwaway: make CD, GD-ROM and DVD CHDs with chd-rs's writer, under our own layout.
//!
//! The question: can chd-rs 0.4.0's writer, with the cue sheet, track layout and metadata done here, make CHDs that
//! real chdman 0.289 accepts as its own: the same header SHA-1, `chdman verify` passing, and `chdman extractcd` /
//! `extractdvd` giving back the original tracks byte for byte?
//!
//! The layout is a port of chdman 0.289's `cdrom_file::parse_cue` (src/lib/util/cdrom.cpp), its `createcd` track
//! padding and `chd_cd_compressor::read_data` (src/tools/chdman.cpp), and `cdrom_file::write_metadata`. chd-rs gives
//! only the hunk writer, the codecs, the map and the SHA-1s.
//!
//!   chd-writer createcd  -i DISC.cue -o OUT.chd [--threads N]
//!   chd-writer createdvd -i DISC.iso -o OUT.chd [--threads N]
//!   chd-writer gen CASE DIR [SCALE]      synthetic inputs (see gen.rs); never commit them

mod gen;

use chd::write::{ChdWriteOptions, ChdWriter};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Instant;

const FRAME: usize = 2448;
const FRAMES_PER_HUNK: usize = 8;
const TRACK_PADDING: u32 = 4;

// cdrom.h's track types, in its enum order, and their `get_type_string` names.
const MODE1: u32 = 0;
const MODE1_RAW: u32 = 1;
const MODE2: u32 = 2;
const MODE2_FORM1: u32 = 3;
const MODE2_FORM2: u32 = 4;
const MODE2_FORM_MIX: u32 = 5;
const MODE2_RAW: u32 = 6;
const AUDIO: u32 = 7;
// Subcode types.
const SUB_NORMAL: u32 = 0;
const SUB_RAW: u32 = 1;
const SUB_NONE: u32 = 2;

fn type_string(t: u32) -> &'static str {
    match t {
        MODE1 => "MODE1",
        MODE1_RAW => "MODE1_RAW",
        MODE2 => "MODE2",
        MODE2_FORM1 => "MODE2_FORM1",
        MODE2_FORM2 => "MODE2_FORM2",
        MODE2_FORM_MIX => "MODE2_FORM_MIX",
        MODE2_RAW => "MODE2_RAW",
        AUDIO => "AUDIO",
        _ => "UNKNOWN",
    }
}

fn sub_string(s: u32) -> &'static str {
    match s {
        SUB_NORMAL => "RW",
        SUB_RAW => "RW_RAW",
        _ => "NONE",
    }
}

/// `get_info_from_type_string`: (type, data size), or None for a type chdman doesn't know.
fn type_info(s: &str) -> Option<(u32, u32)> {
    Some(match s {
        "MODE1" | "MODE1/2048" => (MODE1, 2048),
        "MODE1_RAW" | "MODE1/2352" => (MODE1_RAW, 2352),
        "MODE2" | "MODE2/2336" => (MODE2, 2336),
        "MODE2_FORM1" | "MODE2/2048" => (MODE2_FORM1, 2048),
        "MODE2_FORM2" | "MODE2/2324" => (MODE2_FORM2, 2324),
        "MODE2_FORM_MIX" => (MODE2_FORM_MIX, 2336),
        "MODE2_RAW" | "MODE2/2352" | "CDI/2352" => (MODE2_RAW, 2352),
        "AUDIO" => (AUDIO, 2352),
        _ => return None,
    })
}

/// One track: cdrom.h's `track_info` and `track_input_entry` together. Fields start as chdman's `memset` leaves
/// them: zero, which for the pregap type is MODE1 and for the pregap subcode is RW.
#[derive(Clone)]
struct Track {
    trktype: u32,
    subtype: u32,
    datasize: u32,
    subsize: u32,
    frames: u32,
    extraframes: u32,
    pregap: u32,
    postgap: u32,
    pgtype: u32,
    pgsub: u32,
    pgdatasize: u32,
    session: u32,
    padframes: u32,
    splitframes: u32,
    physframeofs: u32,
    high_density: bool,
    // Input.
    fname: PathBuf,
    offset: u64,
    swap: bool,
    idx: [i32; 100],
    leadin: i32,
    leadout: i32,
}

impl Default for Track {
    fn default() -> Self {
        Track {
            trktype: 0,
            subtype: 0,
            datasize: 0,
            subsize: 0,
            frames: 0,
            extraframes: 0,
            pregap: 0,
            postgap: 0,
            pgtype: 0,
            pgsub: 0,
            pgdatasize: 0,
            session: 0,
            padframes: 0,
            splitframes: 0,
            physframeofs: 0,
            high_density: false,
            fname: PathBuf::new(),
            offset: 0,
            swap: false,
            idx: [-1; 100],
            leadin: -1,
            leadout: -1,
        }
    }
}

struct Toc {
    tracks: Vec<Track>,
    gdrom: bool,
}

/// `cdrom_file::tokenize`: whitespace-separated, with single and double quotes.
fn tokenize(line: &[u8], mut i: usize) -> (String, usize) {
    let mut tok = Vec::new();
    let (mut sq, mut dq) = (false, false);
    while i < line.len() && line[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < line.len() && line[i] != 0 {
        let c = line[i];
        if !sq && c == b'"' {
            dq = !dq;
        } else if !dq && c == b'\'' {
            sq = !sq;
        } else if !sq && !dq && c.is_ascii_whitespace() {
            break;
        } else {
            tok.push(c);
        }
        i += 1;
    }
    (String::from_utf8_lossy(&tok).into_owned(), i)
}

/// `msf_to_frames`: `m:s:f`, or a bare frame count.
fn msf_to_frames(tok: &str) -> i32 {
    let parts: Vec<&str> = tok.split(':').collect();
    let num = |s: &str| -> i32 {
        let s = s.trim();
        let end = s
            .char_indices()
            .find(|&(k, c)| !(c.is_ascii_digit() || (k == 0 && (c == '-' || c == '+'))))
            .map_or(s.len(), |(k, _)| k);
        s[..end].parse().unwrap_or(0)
    };
    if parts.len() == 1 {
        return num(parts[0]);
    }
    let (m, s, f) = (
        num(parts[0]),
        num(parts.get(1).copied().unwrap_or("0")),
        num(parts.get(2).copied().unwrap_or("0")),
    );
    f + (s + m * 60) * 75
}

fn file_size(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

/// `cdrom_file::is_gdicue`: a Redump multi-area cue sheet names both density areas.
fn is_gdicue(text: &[u8]) -> bool {
    let (mut sd, mut hd) = (false, false);
    for line in text.split(|&b| b == b'\n') {
        let (tok, mut i) = tokenize(line, 0);
        if tok == "REM" {
            while i < line.len() && line[i].is_ascii_whitespace() {
                i += 1;
            }
            let rest = &line[i..];
            sd |= rest.starts_with(b"SINGLE-DENSITY AREA");
            hd |= rest.starts_with(b"HIGH-DENSITY AREA");
        }
    }
    sd && hd
}

/// A port of chdman 0.289's `cdrom_file::parse_cue`, less WAVE files.
fn parse_cue(cue: &Path) -> Result<Toc, String> {
    let text = std::fs::read(cue).map_err(|e| format!("{}: {e}", cue.display()))?;
    let dir = cue.parent().unwrap_or(Path::new("")).to_path_buf();
    let gdrom = is_gdicue(&text);
    let mut t: Vec<Track> = vec![Track::default(); 100];
    let mut trknum: i32 = -1;
    let mut sessionnum: u32 = 0;
    let mut session_pregap: i32 = 0;
    let mut multisession = false;
    let mut high_density = false;
    let mut is_multibin = false;
    let mut leadin: i32 = -1;
    let mut lastfname: Option<PathBuf> = None;

    for line in text.split(|&b| b == b'\n') {
        // chdman reads 511-byte lines with fgets; cue lines are short.
        let (tok, i) = tokenize(line, 0);
        let cur = |n: i32| -> Result<usize, String> {
            if n < 0 {
                Err("cue sheet: command before the first TRACK".into())
            } else {
                Ok(n as usize)
            }
        };
        match tok.as_str() {
            "REM" => {
                let mut j = i;
                while j < line.len() && line[j].is_ascii_whitespace() {
                    j += 1;
                }
                let rest = &line[j..];
                if rest.starts_with(b"SESSION") {
                    let (_, k) = tokenize(line, j);
                    let (n, _) = tokenize(line, k);
                    sessionnum = n.parse::<u32>().unwrap_or(1).wrapping_sub(1);
                    if sessionnum >= 1 {
                        multisession = true;
                    }
                } else if multisession && rest.starts_with(b"PREGAP") {
                    let (_, k) = tokenize(line, j);
                    let (n, _) = tokenize(line, k);
                    session_pregap = msf_to_frames(&n);
                } else if rest.starts_with(b"LEAD-OUT") {
                    let (_, k) = tokenize(line, j);
                    let (n, _) = tokenize(line, k);
                    t[cur(trknum)?].leadout = msf_to_frames(&n);
                } else if rest.starts_with(b"LEAD-IN") {
                    let (_, k) = tokenize(line, j);
                    let (n, _) = tokenize(line, k);
                    leadin = msf_to_frames(&n);
                } else if gdrom && rest.starts_with(b"SINGLE-DENSITY AREA") {
                    high_density = false;
                } else if gdrom && rest.starts_with(b"HIGH-DENSITY AREA") {
                    high_density = true;
                }
            }
            "FILE" => {
                let (name, k) = tokenize(line, i);
                let fname = dir.join(&name);
                if !is_multibin {
                    is_multibin = lastfname.as_ref().is_some_and(|p| *p != fname);
                }
                lastfname = Some(fname);
                let (kind, _) = tokenize(line, k);
                let next = (trknum + 1) as usize;
                match kind.as_str() {
                    "BINARY" => t[next].swap = false,
                    "MOTOROLA" => t[next].swap = true,
                    other => {
                        return Err(format!("unhandled file type {other} (WAVE is not ported)"))
                    }
                }
            }
            "TRACK" => {
                let (n, k) = tokenize(line, i);
                trknum = n
                    .parse::<i32>()
                    .map_err(|_| format!("bad track number {n}"))?
                    - 1;
                let tr = &mut t[cur(trknum)?];
                let (ty, k) = tokenize(line, k);
                tr.session = sessionnum;
                tr.subtype = SUB_NONE;
                tr.subsize = 0;
                tr.pgsub = SUB_NONE;
                tr.pregap = 0;
                tr.padframes = 0;
                tr.datasize = 0;
                tr.high_density = gdrom && high_density;
                tr.offset = 0;
                tr.idx = [-1; 100];
                tr.leadout = -1;
                tr.leadin = leadin;
                leadin = -1;
                if session_pregap != 0 {
                    tr.leadin = if tr.leadin == -1 {
                        session_pregap
                    } else {
                        tr.leadin + session_pregap
                    };
                    session_pregap = 0;
                }
                tr.fname = lastfname.clone().unwrap_or_default();
                let (trktype, datasize) =
                    type_info(&ty).ok_or_else(|| format!("unknown track type {ty}"))?;
                tr.trktype = trktype;
                tr.datasize = datasize;
                let (sub, _) = tokenize(line, k);
                match sub.as_str() {
                    "RW" => (tr.subtype, tr.subsize) = (SUB_NORMAL, 96),
                    "RW_RAW" => (tr.subtype, tr.subsize) = (SUB_RAW, 96),
                    _ => {}
                }
            }
            "INDEX" => {
                let (n, k) = tokenize(line, i);
                let idx: usize = n.parse().map_err(|_| format!("bad index {n}"))?;
                let (m, _) = tokenize(line, k);
                let frames = msf_to_frames(&m);
                if idx > 99 {
                    return Err(format!("invalid index {idx}"));
                }
                let tr = &mut t[cur(trknum)?];
                tr.idx[idx] = frames;
                if idx == 1 {
                    if tr.pregap == 0 && tr.idx[0] != -1 {
                        tr.pregap = (frames - tr.idx[0]) as u32;
                        tr.pgtype = tr.trktype;
                        tr.pgdatasize = tr.datasize;
                    } else if tr.idx[0] == -1 {
                        tr.idx[0] = frames;
                    }
                }
            }
            "PREGAP" => {
                let (m, _) = tokenize(line, i);
                t[cur(trknum)?].pregap = msf_to_frames(&m) as u32;
            }
            "POSTGAP" => {
                let (m, _) = tokenize(line, i);
                t[cur(trknum)?].postgap = msf_to_frames(&m) as u32;
            }
            _ => {}
        }
    }

    let n = (trknum + 1) as usize;
    if n == 0 {
        return Err("cue sheet has no tracks".into());
    }
    t.truncate(n);

    for k in 0..n {
        if t[k].idx[1] == -1 {
            return Err(format!("track {} is missing INDEX 01", k + 1));
        }
        if t[k].trktype == AUDIO {
            t[k].swap = true;
        }
        if t[k].offset != 0 {
            continue;
        }
        let bpf = |tr: &Track| u64::from(tr.datasize + tr.subsize);
        if k + 1 >= n && k > 0 && t[k].fname == t[k - 1].fname {
            let tlen = file_size(&t[k].fname);
            if tlen == 0 {
                return Err(format!("couldn't find bin file {}", t[k].fname.display()));
            }
            t[k].offset = t[k - 1].offset + u64::from(t[k - 1].frames) * bpf(&t[k - 1]);
            t[k].frames = ((tlen - t[k].offset) / bpf(&t[k])) as u32;
        } else if k + 1 < n && t[k].fname == t[k + 1].fname {
            t[k].frames = (t[k + 1].idx[0] - t[k].idx[0]) as u32;
            if t[k].frames == 0 {
                return Err(format!("unable to determine size of track {}", k + 1));
            }
            if k > 0 {
                t[k].offset = t[k - 1].offset + u64::from(t[k - 1].frames) * bpf(&t[k - 1]);
            }
        } else if t[k].frames == 0 {
            let tlen = file_size(&t[k].fname);
            if tlen == 0 {
                return Err(format!("couldn't find bin file {}", t[k].fname.display()));
            }
            t[k].frames = (tlen / bpf(&t[k])) as u32;
            t[k].offset = 0;
        }

        if multisession {
            if is_multibin {
                if t[k].leadout == -1 && k + 1 < n && t[k].session != t[k + 1].session {
                    t[k].leadout = if t[k].session == 0 { 6750 } else { 2250 };
                }
                if t[k].leadin == -1 && k > 0 && t[k].session != t[k - 1].session {
                    t[k].leadin = 4500;
                }
            } else {
                if t[k].leadout != -1 {
                    let endframes = t[k].leadout - t[k].idx[0];
                    if t[k].frames as i32 >= endframes {
                        t[k].frames = endframes as u32;
                        if k + 1 < n {
                            t[k].leadout = t[k + 1].idx[0] - t[k].leadout;
                        }
                    }
                }
                if k > 0 && t[k - 1].leadout != -1 {
                    let img = t[k - 1].fname.to_string_lossy().ends_with(".img");
                    if !img {
                        let lo = t[k - 1].leadout as u32;
                        t[k - 1].padframes += lo;
                        t[k].frames -= lo;
                        t[k].offset += u64::from(lo) * bpf(&t[k]);
                    }
                }
            }
        }
    }

    if gdrom {
        // Redump's pregaps move to the end of the track before, as in TOSEC's layout.
        for k in 1..n {
            let pg = t[k].pregap;
            let off = u64::from(pg) * u64::from(t[k].datasize + t[k].subsize);
            t[k - 1].frames += pg;
            t[k - 1].splitframes += pg;
            t[k].offset += off;
            t[k].frames -= pg;
            t[k].idx[1] -= pg as i32;
            t[k].pregap = 0;
            t[k].pgtype = 0;
        }
        // The high-density area starts at LBA 45000: the last single-density track is padded up to it.
        for k in 1..n {
            if t[k].high_density && !t[k - 1].high_density {
                t[k].physframeofs = 45000;
                let dif = 45000u32.wrapping_sub(t[k - 1].frames + t[k - 1].physframeofs);
                t[k - 1].frames = t[k - 1].frames.wrapping_add(dif);
                t[k - 1].padframes = dif;
            } else {
                t[k].physframeofs = t[k - 1].physframeofs + t[k - 1].frames;
            }
        }
    }

    // createcd: each track padded to a 4-frame boundary.
    for tr in &mut t {
        tr.extraframes = tr.frames.div_ceil(TRACK_PADDING) * TRACK_PADDING - tr.frames;
    }
    Ok(Toc { tracks: t, gdrom })
}

/// `cdrom_file::write_metadata`'s text for each track, NUL-terminated as `chd_file::write_metadata` stores a string.
fn track_metadata(toc: &Toc) -> Vec<(Tag, Vec<u8>)> {
    toc.tracks
        .iter()
        .enumerate()
        .map(|(i, tr)| {
            let mut s = if toc.gdrom {
                format!(
                    "TRACK:{} TYPE:{} SUBTYPE:{} FRAMES:{} PAD:{} PREGAP:{} PGTYPE:{} PGSUB:{} POSTGAP:{}",
                    i + 1,
                    type_string(tr.trktype),
                    sub_string(tr.subtype),
                    tr.frames,
                    tr.padframes,
                    tr.pregap,
                    type_string(tr.pgtype),
                    sub_string(tr.pgsub),
                    tr.postgap
                )
            } else {
                let submode = if tr.pgdatasize > 0 {
                    format!("V{}", type_string(tr.pgtype))
                } else {
                    type_string(tr.pgtype).to_string()
                };
                format!(
                    "TRACK:{} TYPE:{} SUBTYPE:{} FRAMES:{} PREGAP:{} PGTYPE:{} PGSUB:{} POSTGAP:{}",
                    i + 1,
                    type_string(tr.trktype),
                    sub_string(tr.subtype),
                    tr.frames,
                    tr.pregap,
                    submode,
                    sub_string(tr.pgsub),
                    tr.postgap
                )
            }
            .into_bytes();
            s.push(0);
            let tag = Tag(u32::from_be_bytes(if toc.gdrom { *b"CHGD" } else { *b"CHT2" }));
            (tag, s)
        })
        .collect()
}

/// A metadata tag, as its four characters big-endian.
#[derive(Clone, Copy)]
struct Tag(u32);

impl chd::metadata::MetadataTag for Tag {
    fn metatag(&self) -> u32 {
        self.0
    }
}

/// The CD's frames in CHD order: a port of `chd_cd_compressor::read_data`, one frame at a time.
struct CdFrames<'t> {
    tracks: &'t [Track],
    track: usize,
    frame: u32,
    file: Option<(PathBuf, File)>,
}

impl CdFrames<'_> {
    fn open(&mut self, p: &Path) -> std::io::Result<&mut File> {
        if self.file.as_ref().is_none_or(|(q, _)| q != p) {
            self.file = Some((p.to_path_buf(), File::open(p)?));
        }
        Ok(&mut self.file.as_mut().unwrap().1)
    }

    /// Fills `dest` (one frame) with the next frame; false at the end of the disc.
    fn next(&mut self, dest: &mut [u8]) -> std::io::Result<bool> {
        loop {
            let Some(tr) = self.tracks.get(self.track) else {
                return Ok(false);
            };
            if self.frame < tr.frames + tr.extraframes {
                break;
            }
            self.track += 1;
            self.frame = 0;
        }
        let tracks = self.tracks;
        let k = self.track;
        let tr = &tracks[k];
        dest.fill(0);
        let bpf = u64::from(tr.datasize + tr.subsize);
        let start = tr.offset;
        let end = start + bpf * u64::from(tr.frames);
        let split = if tr.splitframes == 0 {
            u64::MAX
        } else {
            end - u64::from(tr.splitframes) * bpf
        };
        let pad = end - u64::from(tr.splitframes) * bpf - u64::from(tr.padframes) * bpf;
        let src = start + u64::from(self.frame) * bpf;
        if src < end {
            if src >= pad && src < split {
                // Pad frames are zeroes.
            } else {
                let (path, at) = if src >= split {
                    (&tracks[k + 1].fname, src - split)
                } else {
                    (&tr.fname, src)
                };
                let f = self.open(path)?;
                f.seek(SeekFrom::Start(at))?;
                f.read_exact(&mut dest[..bpf as usize])?;
            }
            if tr.swap && std::env::var_os("P519_BREAK_NOSWAP").is_none() {
                for pair in dest[..2352].chunks_exact_mut(2) {
                    pair.swap(0, 1);
                }
            }
        }
        self.frame += 1;
        Ok(true)
    }
}

fn peak_rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|v| v.parse().ok()))
        })
        .unwrap_or(0)
}

/// Writes every hunk `fill` gives, compressing `batch` hunks at a time on `threads` threads, in order.
fn write_hunks(
    chd: &mut ChdWriter<BufWriter<File>>,
    hunk_bytes: usize,
    threads: usize,
    mut fill: impl FnMut(&mut [u8]) -> std::io::Result<bool>,
) -> Result<(), String> {
    let per = 16;
    let batch = threads * per;
    let mut bufs: Vec<Vec<u8>> = (0..batch).map(|_| vec![0u8; hunk_bytes]).collect();
    let mut compressors: Vec<_> = (0..threads)
        .map(|_| chd.compressor().map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    loop {
        let mut have = 0;
        for b in bufs.iter_mut() {
            if !fill(b).map_err(|e| e.to_string())? {
                break;
            }
            have += 1;
        }
        if have == 0 {
            return Ok(());
        }
        let ready = &bufs[..have];
        if threads == 1 {
            for h in ready {
                let c = compressors[0].compress(h).map_err(|e| e.to_string())?;
                chd.write_compressed_hunk(c).map_err(|e| e.to_string())?;
            }
        } else {
            let results: Vec<Result<Vec<_>, String>> = std::thread::scope(|s| {
                let handles: Vec<_> = compressors
                    .iter_mut()
                    .zip(ready.chunks(per))
                    .map(|(comp, chunk)| {
                        s.spawn(move || {
                            chunk
                                .iter()
                                .map(|h| comp.compress(h).map_err(|e| e.to_string()))
                                .collect::<Result<Vec<_>, _>>()
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for r in results {
                for c in r? {
                    chd.write_compressed_hunk(c).map_err(|e| e.to_string())?;
                }
            }
        }
        if have < batch {
            return Ok(());
        }
    }
}

fn create(kind: &str, input: &Path, output: &Path, threads: usize) -> Result<(), String> {
    let t0 = Instant::now();
    let out = BufWriter::with_capacity(1 << 20, File::create(output).map_err(|e| e.to_string())?);
    let (chd, hunk_bytes, logical) = match kind {
        "createcd" => {
            let toc = parse_cue(input)?;
            let total: u64 = toc
                .tracks
                .iter()
                .map(|t| u64::from(t.frames + t.extraframes))
                .sum();
            let logical = total * FRAME as u64;
            for (i, t) in toc.tracks.iter().enumerate() {
                eprintln!(
                    "track {:2}: {} frames {} extra {} pad {} split {} pregap {} pg {} postgap {} offset {} {}",
                    i + 1,
                    type_string(t.trktype),
                    t.frames,
                    t.extraframes,
                    t.padframes,
                    t.splitframes,
                    t.pregap,
                    type_string(t.pgtype),
                    t.postgap,
                    t.offset,
                    t.fname.display()
                );
            }
            let opts = ChdWriteOptions::cd().logical_bytes(logical);
            let mut chd = ChdWriter::new(out, opts).map_err(|e| e.to_string())?;
            for (tag, data) in track_metadata(&toc) {
                eprintln!(
                    "metadata {}: {}",
                    String::from_utf8_lossy(&tag.0.to_be_bytes()),
                    String::from_utf8_lossy(&data[..data.len() - 1])
                );
                chd.add_metadata(tag, data.as_slice(), true)
                    .map_err(|e| e.to_string())?;
            }
            let mut frames = CdFrames {
                tracks: &toc.tracks,
                track: 0,
                frame: 0,
                file: None,
            };
            let mut done = false;
            write_hunks(&mut chd, FRAME * FRAMES_PER_HUNK, threads, |hunk| {
                if done {
                    return Ok(false);
                }
                hunk.fill(0);
                let mut any = false;
                for f in hunk.chunks_exact_mut(FRAME) {
                    if !frames.next(f)? {
                        done = true;
                        break;
                    }
                    any = true;
                }
                Ok(any)
            })?;
            (chd, FRAME * FRAMES_PER_HUNK, logical)
        }
        "createdvd" => {
            let mut f = File::open(input).map_err(|e| e.to_string())?;
            let logical = f.metadata().map_err(|e| e.to_string())?.len();
            if logical % 2048 != 0 {
                return Err(format!(
                    "data size {logical} is not divisible by sector size 2048"
                ));
            }
            let opts = ChdWriteOptions::dvd().logical_bytes(logical);
            let mut chd = ChdWriter::new(out, opts).map_err(|e| e.to_string())?;
            // chdman writes the DVD tag as an empty C string: one NUL byte, checksummed.
            chd.add_metadata(Tag(u32::from_be_bytes(*b"DVD ")), &[0u8][..], true)
                .map_err(|e| e.to_string())?;
            let mut left = logical;
            write_hunks(&mut chd, 4096, threads, |hunk| {
                if left == 0 {
                    return Ok(false);
                }
                let n = left.min(hunk.len() as u64) as usize;
                hunk.fill(0);
                f.read_exact(&mut hunk[..n])?;
                left -= n as u64;
                Ok(true)
            })?;
            (chd, 4096, logical)
        }
        _ => unreachable!(),
    };
    let stored = chd.bytes_stored();
    chd.finish().map_err(|e| e.to_string())?;
    let size = file_size(output);
    eprintln!(
        "done: logical {logical} hunk {hunk_bytes} stored {stored} file {size} threads {threads} secs {:.2} peak_rss_kib {}",
        t0.elapsed().as_secs_f64(),
        peak_rss_kib()
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage =
        "usage: chd-writer createcd|createdvd -i IN -o OUT [--threads N] | gen CASE DIR [SCALE]";
    let Some(cmd) = args.first() else {
        eprintln!("{usage}");
        std::process::exit(2);
    };
    let result = match cmd.as_str() {
        "createcd" | "createdvd" => {
            let mut input = None;
            let mut output = None;
            let mut threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-i" => input = it.next().map(PathBuf::from),
                    "-o" => output = it.next().map(PathBuf::from),
                    "--threads" => {
                        threads = it.next().and_then(|v| v.parse().ok()).unwrap_or(1).max(1)
                    }
                    _ => {
                        eprintln!("{usage}");
                        std::process::exit(2);
                    }
                }
            }
            match (input, output) {
                (Some(i), Some(o)) => create(cmd, &i, &o, threads),
                _ => Err(usage.into()),
            }
        }
        "gen" => gen::main(&args[1..]),
        _ => Err(usage.into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
