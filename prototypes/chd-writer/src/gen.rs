//! PROTOTYPE for #519: synthetic disc images, never committed.
//!
//! Data sectors carry real sync, headers, EDC and ECC (Mode 1, Mode 2 Form 1 and Form 2), so chdman's CD codecs
//! take their ECC-stripping path. User data comes in runs of random, text-like, zero and repeated content; audio is
//! tones with noise and stretches of digital silence. Pregaps hold low-level noise rather than silence, so a layout
//! that drops or moves a pregap frame shows up in the comparison.
//!
//!   gen CASE DIR [SCALE]
//!
//! Cases: cd-single, cd-multi, cd-gaps, cd-multisession, cd-mode2, gd-3, gd-5, dvd, cd-big, gd-big, dvd-big.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn fill(&mut self, buf: &mut [u8]) {
        for c in buf.chunks_mut(8) {
            let v = self.next().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

struct Ecc {
    f: [u8; 256],
    b: [u8; 256],
    edc: [u32; 256],
}

impl Ecc {
    fn new() -> Self {
        let mut f = [0u8; 256];
        let mut b = [0u8; 256];
        let mut edc = [0u32; 256];
        for i in 0..256u32 {
            let j = (i << 1) ^ if i & 0x80 != 0 { 0x11D } else { 0 };
            f[i as usize] = j as u8;
            b[(i ^ j) as usize & 0xFF] = i as u8;
            let mut e = i;
            for _ in 0..8 {
                e = (e >> 1) ^ if e & 1 != 0 { 0xD801_8001 } else { 0 };
            }
            edc[i as usize] = e;
        }
        Ecc { f, b, edc }
    }

    fn edc(&self, data: &[u8]) -> u32 {
        data.iter().fold(0u32, |e, &x| {
            (e >> 8) ^ self.edc[((e ^ u32::from(x)) & 0xFF) as usize]
        })
    }

    fn block(
        &self,
        s: &mut [u8],
        major_count: usize,
        minor_count: usize,
        major_mult: usize,
        minor_inc: usize,
        dest: usize,
    ) {
        let size = major_count * minor_count;
        for major in 0..major_count {
            let mut index = (major >> 1) * major_mult + (major & 1);
            let (mut a, mut b) = (0u8, 0u8);
            for _ in 0..minor_count {
                let t = s[0xC + index];
                index += minor_inc;
                if index >= size {
                    index -= size;
                }
                a ^= t;
                b ^= t;
                a = self.f[a as usize];
            }
            a = self.b[(self.f[a as usize] ^ b) as usize];
            s[dest + major] = a;
            s[dest + major + major_count] = a ^ b;
        }
    }

    /// P and Q parity over a 2352-byte sector; Mode 2 computes it with the header zeroed.
    fn ecc(&self, s: &mut [u8], zero_address: bool) {
        let saved: [u8; 4] = s[12..16].try_into().unwrap();
        if zero_address {
            s[12..16].fill(0);
        }
        self.block(s, 86, 24, 2, 86, 0x81C);
        self.block(s, 52, 43, 86, 88, 0x8C8);
        if zero_address {
            s[12..16].copy_from_slice(&saved);
        }
    }
}

fn bcd(v: u32) -> u8 {
    ((v / 10) << 4 | (v % 10)) as u8
}

const SYNC: [u8; 12] = [
    0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0,
];

const WORDS: &[&str] = &[
    "stage", "select", "the", "a", "disc", "track", "sector", "of", "and", "to", "hunk", "frame",
    "audio", "data", "level", "player", "score", "press", "start", "game", "over", "continue",
    "loading", "please", "wait",
];

/// User data, `n` bytes: random, text-like, zeroes or a repeated block, by the run the sector falls in.
fn user_data(rng: &mut Rng, run_kind: u64, out: &mut [u8]) {
    match run_kind {
        0..=34 => rng.fill(out),
        35..=64 => {
            let mut i = 0;
            while i < out.len() {
                let w = WORDS[rng.below(WORDS.len() as u64) as usize].as_bytes();
                for &c in w.iter().chain(b" ") {
                    if i < out.len() {
                        out[i] = c;
                        i += 1;
                    }
                }
            }
        }
        65..=84 => out.fill(0),
        _ => {
            for (i, b) in out.iter_mut().enumerate() {
                *b = (i as u8).wrapping_mul(37) ^ 0x5A;
            }
        }
    }
}

struct Gen {
    rng: Rng,
    ecc: Ecc,
    run_kind: u64,
}

impl Gen {
    fn new(seed: u64) -> Self {
        Gen {
            rng: Rng(seed),
            ecc: Ecc::new(),
            run_kind: 0,
        }
    }

    fn header(s: &mut [u8], lba: u32, mode: u8) {
        s[..12].copy_from_slice(&SYNC);
        let a = lba + 150;
        s[12] = bcd(a / 75 / 60);
        s[13] = bcd(a / 75 % 60);
        s[14] = bcd(a % 75);
        s[15] = mode;
    }

    fn next_run(&mut self, i: u32) {
        if i % 16 == 0 {
            self.run_kind = self.rng.below(100);
        }
    }

    fn mode1(&mut self, lba: u32, i: u32) -> [u8; 2352] {
        self.next_run(i);
        let mut s = [0u8; 2352];
        Self::header(&mut s, lba, 1);
        user_data(&mut self.rng, self.run_kind, &mut s[16..2064]);
        let e = self.ecc.edc(&s[..2064]);
        s[2064..2068].copy_from_slice(&e.to_le_bytes());
        self.ecc.ecc(&mut s, false);
        s
    }

    fn mode2(&mut self, lba: u32, i: u32) -> [u8; 2352] {
        self.next_run(i);
        let mut s = [0u8; 2352];
        Self::header(&mut s, lba, 2);
        let form2 = self.run_kind % 7 == 3;
        let sub = [0u8, 0, if form2 { 0x20 } else { 0x08 }, 0];
        s[16..20].copy_from_slice(&sub);
        s[20..24].copy_from_slice(&sub);
        if form2 {
            user_data(&mut self.rng, self.run_kind, &mut s[24..2348]);
            let e = self.ecc.edc(&s[16..2348]);
            s[2348..2352].copy_from_slice(&e.to_le_bytes());
        } else {
            user_data(&mut self.rng, self.run_kind, &mut s[24..2072]);
            let e = self.ecc.edc(&s[16..2072]);
            s[2072..2076].copy_from_slice(&e.to_le_bytes());
            self.ecc.ecc(&mut s, true);
        }
        s
    }

    /// A frame of 588 stereo samples, little-endian as a cue sheet's BINARY audio is.
    fn audio(&mut self, i: u32, quiet: bool) -> [u8; 2352] {
        let mut s = [0u8; 2352];
        if !quiet && (i / 300) % 5 == 4 {
            return s; // digital silence between "songs"
        }
        for n in 0..588u32 {
            let t = (i * 588 + n) as f64 / 44100.0;
            let noise = (self.rng.below(64) as f64) - 32.0;
            let (l, r) = if quiet {
                (noise / 4.0, noise / 4.0)
            } else {
                (
                    8000.0 * (t * 440.0 * std::f64::consts::TAU).sin()
                        + 3000.0 * (t * 660.0 * std::f64::consts::TAU).sin()
                        + noise,
                    7000.0 * (t * 554.0 * std::f64::consts::TAU).sin() + noise,
                )
            };
            s[(n * 4) as usize..(n * 4 + 2) as usize].copy_from_slice(&(l as i16).to_le_bytes());
            s[(n * 4 + 2) as usize..(n * 4 + 4) as usize]
                .copy_from_slice(&(r as i16).to_le_bytes());
        }
        s
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Mode1,
    Mode2,
    Audio,
}

/// One track of a synthetic disc: its kind, the pregap frames stored in its file (INDEX 00), its frames after
/// INDEX 01, and cue lines that go after INDEX 01 (POSTGAP) or before it instead of INDEX 00 (PREGAP).
struct T {
    kind: Kind,
    stored_pregap: u32,
    frames: u32,
    pregap_directive: Option<&'static str>,
    postgap: Option<&'static str>,
    /// Cue lines before the track's FILE line: a GD-ROM's density areas, a session's REM lines.
    pre: Option<&'static str>,
}

fn t(kind: Kind, stored_pregap: u32, frames: u32) -> T {
    T {
        kind,
        stored_pregap,
        frames,
        pregap_directive: None,
        postgap: None,
        pre: None,
    }
}

fn msf(f: u32) -> String {
    format!("{:02}:{:02}:{:02}", f / 75 / 60, f / 75 % 60, f % 75)
}

fn type_name(k: Kind) -> &'static str {
    match k {
        Kind::Mode1 => "MODE1/2352",
        Kind::Mode2 => "MODE2/2352",
        Kind::Audio => "AUDIO",
    }
}

/// Writes the tracks, one file each (Redump's layout) or all in one, and the cue sheet.
fn cd(dir: &Path, tracks: &[T], single: bool, seed: u64) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut g = Gen::new(seed);
    let mut cue = String::new();
    let mut lba: u32 = 0;
    let mut file_at: u32 = 0; // frames into the single file
    let mut single_out = if single {
        Some(BufWriter::new(
            File::create(dir.join("disc.bin")).map_err(|e| e.to_string())?,
        ))
    } else {
        None
    };
    if single {
        cue.push_str("FILE \"disc.bin\" BINARY\n");
    }
    for (n, tr) in tracks.iter().enumerate() {
        if let Some(a) = tr.pre {
            cue.push_str(a);
            cue.push('\n');
        }
        let name = format!("disc (Track {}).bin", n + 1);
        let mut own = None;
        if !single {
            cue.push_str(&format!("FILE \"{name}\" BINARY\n"));
            file_at = 0;
            own = Some(BufWriter::new(
                File::create(dir.join(&name)).map_err(|e| e.to_string())?,
            ));
        }
        cue.push_str(&format!("  TRACK {:02} {}\n", n + 1, type_name(tr.kind)));
        if let Some(p) = tr.pregap_directive {
            cue.push_str(&format!("    PREGAP {p}\n"));
        }
        if tr.stored_pregap > 0 {
            cue.push_str(&format!("    INDEX 00 {}\n", msf(file_at)));
        }
        cue.push_str(&format!(
            "    INDEX 01 {}\n",
            msf(file_at + tr.stored_pregap)
        ));
        if let Some(p) = tr.postgap {
            cue.push_str(&format!("    POSTGAP {p}\n"));
        }
        let out: &mut BufWriter<File> = own.as_mut().or(single_out.as_mut()).unwrap();
        for i in 0..tr.stored_pregap + tr.frames {
            let pre = i < tr.stored_pregap;
            let s = match tr.kind {
                Kind::Mode1 => g.mode1(lba, i),
                Kind::Mode2 => g.mode2(lba, i),
                Kind::Audio => g.audio(i, pre),
            };
            out.write_all(&s).map_err(|e| e.to_string())?;
            lba += 1;
        }
        file_at += tr.stored_pregap + tr.frames;
        if let Some(mut o) = own {
            o.flush().map_err(|e| e.to_string())?;
        }
    }
    if let Some(mut o) = single_out {
        o.flush().map_err(|e| e.to_string())?;
    }
    std::fs::write(dir.join("disc.cue"), cue).map_err(|e| e.to_string())?;
    Ok(())
}

fn dvd(dir: &Path, sectors: u64, seed: u64) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut g = Gen::new(seed);
    let mut out = BufWriter::with_capacity(
        1 << 20,
        File::create(dir.join("disc.iso")).map_err(|e| e.to_string())?,
    );
    let mut s = [0u8; 2048];
    for i in 0..sectors {
        if i % 16 == 0 {
            g.run_kind = g.rng.below(100);
        }
        user_data(&mut g.rng, g.run_kind, &mut s);
        out.write_all(&s).map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())
}

pub fn main(args: &[String]) -> Result<(), String> {
    let (Some(case), Some(dir)) = (args.first(), args.get(1)) else {
        return Err("gen CASE DIR [SCALE]".into());
    };
    let scale: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let sc = |f: u32| ((f as f64) * scale) as u32 | 1; // odd, so never a multiple of the 4-frame padding
    let dir = Path::new(dir);
    use Kind::*;
    match case.as_str() {
        "cd-single" | "cd-multi" => cd(
            dir,
            &[t(Mode1, 0, sc(3001)), t(Audio, 150, sc(2053)), t(Audio, 150, sc(1351)), t(Audio, 150, sc(1627))],
            case == "cd-single",
            1,
        ),
        "cd-gaps" => cd(
            dir,
            &[
                T { postgap: Some("00:02:00"), ..t(Mode1, 0, sc(3001)) },
                T { pregap_directive: Some("00:02:00"), ..t(Audio, 0, sc(1203)) },
                T { postgap: Some("00:01:00"), ..t(Audio, 105, sc(1001)) },
                t(Mode2, 150, sc(777)),
            ],
            false,
            2,
        ),
        // CD-Extra, as Redump writes it: songs in the first session, a data track in the second.
        "cd-multisession" => cd(
            dir,
            &[
                T { pre: Some("REM SESSION 01"), ..t(Audio, 0, sc(2001)) },
                t(Audio, 150, sc(1503)),
                T { pre: Some("REM LEAD-OUT 01:30:00\nREM SESSION 02\nREM LEAD-IN 01:00:00\nREM PREGAP 00:02:00"), ..t(Mode2, 0, sc(3001)) },
            ],
            false,
            10,
        ),
        "cd-mode2" => cd(dir, &[t(Mode2, 0, sc(5003)), t(Audio, 150, sc(1999)), t(Audio, 150, sc(1003))], false, 3),
        "gd-3" => cd(
            dir,
            &[
                T { pre: Some("REM SINGLE-DENSITY AREA"), ..t(Mode1, 0, 300) },
                t(Audio, 150, 225),
                T { pre: Some("REM HIGH-DENSITY AREA"), ..t(Mode1, 0, sc(20003)) },
            ],
            false,
            4,
        ),
        "gd-5" => cd(
            dir,
            &[
                T { pre: Some("REM SINGLE-DENSITY AREA"), ..t(Mode1, 0, 300) },
                t(Audio, 150, 225),
                T { pre: Some("REM HIGH-DENSITY AREA"), ..t(Mode1, 0, sc(10001)) },
                t(Audio, 150, sc(1501)),
                t(Mode1, 225, sc(8003)),
            ],
            false,
            5,
        ),
        // 79:59.74 in all: one data track and ten songs, Redump's layout.
        "cd-big" => {
            let mut tracks = vec![t(Mode1, 0, 179_999)];
            for _ in 0..10 {
                tracks.push(t(Audio, 150, 17_851));
            }
            cd(dir, &tracks, false, 6)
        }
        // A full GD-ROM: the high-density area holds up to 504,150 frames past LBA 45,000 (about 1.1 GB).
        "gd-big" => cd(
            dir,
            &[
                T { pre: Some("REM SINGLE-DENSITY AREA"), ..t(Mode1, 0, 300) },
                t(Audio, 150, 225),
                T { pre: Some("REM HIGH-DENSITY AREA"), ..t(Mode1, 0, 300_001) },
                t(Audio, 150, 40_001),
                t(Audio, 150, 40_001),
                t(Mode1, 225, 123_001),
            ],
            false,
            7,
        ),
        "dvd" => dvd(dir, u64::from(sc(32_767)), 8),
        // A dual-layer DVD-9: 4,171,712 sectors, 8.5 GB.
        "dvd-big" => dvd(dir, 4_171_712, 9),
        _ => Err(format!("unknown case {case}")),
    }
}
