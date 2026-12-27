//! Synthetic discs, written at test time: a CD's or a GD-ROM's tracks, one file each, and its cue sheet as Redump lays
//! one out, or a DVD's image. Never committed.
//!
//! Data sectors carry their sync, header, EDC and ECC (Mode 1, Mode 2 Form 1 and Form 2), so a CD codec takes the path
//! that strips and rebuilds them. User data comes in runs of noise, text, zeros and a repeated block; audio is tones
//! with noise and stretches of silence. Pregaps hold low noise rather than silence, so a layout that drops or moves a
//! pregap's frame shows.

use std::fmt::Write as _;
use std::path::Path;

/// The bytes of a raw CD sector.
pub const SECTOR: usize = 2352;

/// What a track's sectors hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Data {
    /// Mode 1, with its EDC and ECC.
    Mode1,
    /// Mode 2, Form 1 and Form 2 in runs, as a PlayStation's or a CD-i's data track.
    Mode2,
    /// 16-bit stereo samples, little-endian, as a cue sheet's `BINARY` audio is.
    Audio,
}

/// One track of a synthetic CD, in its own file.
#[derive(Debug, Clone)]
pub struct Track {
    /// Its type as the cue sheet names it: `MODE1/2352`, `CDI/2352`, `AUDIO` and the like.
    pub mode: &'static str,
    pub data: Data,
    /// Frames its file holds before its INDEX 01, and whether the cue sheet marks them with an INDEX 00.
    pub before: u32,
    pub index00: bool,
    /// Frames from its INDEX 01 to the end of its file.
    pub frames: u32,
    /// Cue lines before its FILE line (a GD-ROM's density area, a session's), after its TRACK line (a PREGAP), and
    /// after its INDEX 01 (a POSTGAP, a later index).
    pub ahead: &'static str,
    pub after_track: &'static str,
    pub after_index: &'static str,
}

/// A track of `data` named `mode` in the cue sheet, of `frames` frames, with nothing before its INDEX 01.
pub fn track(mode: &'static str, data: Data, frames: u32) -> Track {
    Track {
        mode,
        data,
        before: 0,
        index00: false,
        frames,
        ahead: "",
        after_track: "",
        after_index: "",
    }
}

impl Track {
    /// With a pregap of `frames` in its file, marked by an INDEX 00.
    pub fn pregap(self, frames: u32) -> Track {
        Track {
            before: frames,
            index00: true,
            ..self
        }
    }
}

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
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

/// The tables for a sector's EDC and its ECC's Galois field.
struct Ecc {
    f: [u8; 256],
    b: [u8; 256],
    edc: [u32; 256],
}

impl Ecc {
    fn new() -> Ecc {
        let (mut f, mut b, mut edc) = ([0u8; 256], [0u8; 256], [0u32; 256]);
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

    /// P and Q parity over a sector; Mode 2 computes it with its header zeroed.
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
    "audio", "data",
];

/// User data: noise, text, zeros or a repeated block, by the run it falls in.
fn user_data(rng: &mut Rng, run: u64, out: &mut [u8]) {
    match run {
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

/// Writes sectors, each at its own address.
struct Sectors {
    rng: Rng,
    ecc: Ecc,
    run: u64,
}

impl Sectors {
    fn header(s: &mut [u8], lba: u32, mode: u8) {
        s[..12].copy_from_slice(&SYNC);
        let a = lba + 150;
        s[12] = bcd(a / 75 / 60);
        s[13] = bcd(a / 75 % 60);
        s[14] = bcd(a % 75);
        s[15] = mode;
    }

    fn next_run(&mut self, i: u32) {
        if i.is_multiple_of(16) {
            self.run = self.rng.below(100);
        }
    }

    fn mode1(&mut self, lba: u32, i: u32) -> [u8; SECTOR] {
        self.next_run(i);
        let mut s = [0u8; SECTOR];
        Self::header(&mut s, lba, 1);
        user_data(&mut self.rng, self.run, &mut s[16..2064]);
        let e = self.ecc.edc(&s[..2064]);
        s[2064..2068].copy_from_slice(&e.to_le_bytes());
        self.ecc.ecc(&mut s, false);
        s
    }

    fn mode2(&mut self, lba: u32, i: u32) -> [u8; SECTOR] {
        self.next_run(i);
        let mut s = [0u8; SECTOR];
        Self::header(&mut s, lba, 2);
        let form2 = self.run % 7 == 3;
        let sub = [0u8, 0, if form2 { 0x20 } else { 0x08 }, 0];
        s[16..20].copy_from_slice(&sub);
        s[20..24].copy_from_slice(&sub);
        if form2 {
            user_data(&mut self.rng, self.run, &mut s[24..2348]);
            let e = self.ecc.edc(&s[16..2348]);
            s[2348..2352].copy_from_slice(&e.to_le_bytes());
        } else {
            user_data(&mut self.rng, self.run, &mut s[24..2072]);
            let e = self.ecc.edc(&s[16..2072]);
            s[2072..2076].copy_from_slice(&e.to_le_bytes());
            self.ecc.ecc(&mut s, true);
        }
        s
    }

    /// 588 stereo samples, little-endian: tones and noise, silence between "songs", and low noise for a pregap.
    fn audio(&mut self, i: u32, quiet: bool) -> [u8; SECTOR] {
        let mut s = [0u8; SECTOR];
        if !quiet && (i / 300) % 5 == 4 {
            return s;
        }
        for n in 0..588u32 {
            let t = f64::from(i * 588 + n) / 44100.0;
            let noise = (self.rng.below(64) as f64) - 32.0;
            let (l, r) = match quiet {
                true => (noise / 4.0, noise / 4.0),
                false => (
                    8000.0 * (t * 440.0 * std::f64::consts::TAU).sin()
                        + 3000.0 * (t * 660.0 * std::f64::consts::TAU).sin()
                        + noise,
                    7000.0 * (t * 554.0 * std::f64::consts::TAU).sin() + noise,
                ),
            };
            let at = (n * 4) as usize;
            s[at..at + 2].copy_from_slice(&(l as i16).to_le_bytes());
            s[at + 2..at + 4].copy_from_slice(&(r as i16).to_le_bytes());
        }
        s
    }
}

/// `frames` as a cue sheet writes a position, `mm:ss:ff`.
fn msf(frames: u32) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        frames / 75 / 60,
        frames / 75 % 60,
        frames % 75
    )
}

/// Writes a CD of `tracks` into `dir`, each as `<name> (Track N).bin`, and returns its cue sheet, which it also writes
/// as `<name>.cue`. `seed` chooses its bytes.
pub fn cd(dir: &Path, name: &str, tracks: &[Track], seed: u64) -> String {
    let mut sectors = Sectors {
        rng: Rng(seed),
        ecc: Ecc::new(),
        run: 0,
    };
    let mut cue = String::new();
    let mut lba = 0u32;
    for (n, t) in tracks.iter().enumerate() {
        let n = n + 1;
        let file = format!("{name} (Track {n}).bin");
        cue.push_str(t.ahead);
        let _ = writeln!(cue, "FILE \"{file}\" BINARY");
        let _ = writeln!(cue, "  TRACK {n:02} {}", t.mode);
        cue.push_str(t.after_track);
        if t.index00 {
            let _ = writeln!(cue, "    INDEX 00 00:00:00");
        }
        let _ = writeln!(cue, "    INDEX 01 {}", msf(t.before));
        cue.push_str(t.after_index);
        let mut bytes = Vec::with_capacity((t.before + t.frames) as usize * SECTOR);
        for i in 0..t.before + t.frames {
            let s = match t.data {
                Data::Mode1 => sectors.mode1(lba, i),
                Data::Mode2 => sectors.mode2(lba, i),
                Data::Audio => sectors.audio(i, i < t.before),
            };
            bytes.extend_from_slice(&s);
            lba += 1;
        }
        std::fs::write(dir.join(&file), bytes).unwrap();
    }
    std::fs::write(dir.join(format!("{name}.cue")), &cue).unwrap();
    cue
}

/// A DVD's image of `sectors` 2,048-byte sectors, from `seed`.
pub fn dvd(sectors: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut run = 0;
    let mut out = vec![0u8; sectors * 2048];
    for (i, s) in out.as_chunks_mut::<2048>().0.iter_mut().enumerate() {
        if i % 16 == 0 {
            run = rng.below(100);
        }
        user_data(&mut rng, run, s);
    }
    out
}
