//! A CHD chdman makes, of each kind and each set of codecs, verifies with both of its header's SHA-1s, every logical
//! byte hashed; and chdman's own report shows each case used the codecs it is for.

use std::path::Path;

use sha1::{Digest, Sha1};

use crate::{assert_verifies, chdman, noise, ours, run};
use stage_select_chd::Failure;

/// The hunk size of the hard disk images, a sector's: small, so that an image of a few MiB has more hunks than one
/// checkpoint of the map covers.
const SECTOR: usize = 512;

/// A hard disk image of `sectors` sectors: zeros, 20 distinct sectors each first seen past the map's first checkpoint
/// and then repeated in turn, more than the reader keeps, so that each repeat is found from a checkpoint; noise; text;
/// and 16-bit audio, which FLAC compresses.
fn hard_disk(sectors: usize) -> Vec<u8> {
    let mut image = vec![0u8; sectors * SECTOR];
    let mut put = |sector: usize, bytes: &[u8]| {
        image[sector * SECTOR..(sector + 1) * SECTOR].copy_from_slice(bytes);
    };
    let distinct: Vec<Vec<u8>> = (0..20).map(|i| noise(100 + i, SECTOR)).collect();
    for (i, d) in distinct.iter().enumerate() {
        put(4100 + i, d);
    }
    for k in 0..400 {
        put(4200 + k, &distinct[k % distinct.len()]);
    }
    for k in 0..300 {
        put(10 + k * 7, &noise(k as u64, SECTOR));
    }
    let text: Vec<u8> = b"stage select reads its own hunks "
        .iter()
        .copied()
        .cycle()
        .take(SECTOR)
        .collect();
    for k in 0..200 {
        let mut t = text.clone();
        t[k % SECTOR] = k as u8;
        put(2500 + k, &t);
    }
    for k in 0..256 {
        let samples: Vec<u8> = (0..SECTOR / 4)
            .flat_map(|n| {
                let x = ((k * SECTOR / 4 + n) as f64 / 17.0).sin();
                let l = (x * 9000.0) as i16;
                let r = (x * 5000.0) as i16;
                [l.to_le_bytes(), r.to_le_bytes()].concat()
            })
            .collect();
        put(3000 + k, &samples);
    }
    image
}

/// Makes a hard disk CHD of [`hard_disk`] with chdman `verb` and `codecs`, and checks it; `name` is the codec chdman's
/// report must show used, if any.
fn hard_disk_case(verb: &str, codecs: &str, used: &[&str]) {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let image = hard_disk(8192);
    std::fs::write(dir.path().join("hd.img"), &image).unwrap();
    let mut args = vec![verb, "-i", "hd.img", "-o", "hd.chd", "-c", codecs];
    if verb == "createraw" {
        args.extend(["-hs", "512", "-us", "512"]);
    } else {
        args.extend(["-chs", "8,16,64", "-hs", "512"]);
    }
    run(&chdman, dir.path(), &args);
    assert_used(&chdman, dir.path(), "hd.chd", used);
    let header = assert_verifies(&dir.path().join("hd.chd"));
    let raw: [u8; 20] = Sha1::digest(&image).into();
    assert_eq!(header.raw_sha1, raw, "the raw SHA-1 is the image's");
}

/// Asserts chdman's report of `chd` in `dir` counts hunks of each codec in `used`.
fn assert_used(chdman: &Path, dir: &Path, chd: &str, used: &[&str]) {
    let info = run(chdman, dir, &["info", "-v", "-i", chd]);
    for name in used {
        let line = info
            .lines()
            .find(|l| l.trim_end().ends_with(&format!("%  {name}")))
            .unwrap_or_else(|| panic!("chdman used no {name} in {chd}: {info}"));
        assert!(
            !line.trim_start().starts_with('0'),
            "chdman used no {name}: {info}"
        );
    }
}

#[test]
fn a_hard_disk_in_lzma_verifies() {
    hard_disk_case("createraw", "lzma", &["LZMA", "Copy from self"]);
}

#[test]
fn a_hard_disk_in_zlib_verifies() {
    hard_disk_case("createraw", "zlib", &["Deflate"]);
}

#[test]
fn a_hard_disk_in_huffman_verifies() {
    hard_disk_case("createraw", "huff", &["Huffman"]);
}

#[test]
fn a_hard_disk_in_flac_verifies() {
    hard_disk_case("createraw", "flac", &["FLAC"]);
}

#[test]
fn a_hard_disk_in_zstandard_verifies() {
    hard_disk_case("createraw", "zstd", &["Zstandard"]);
}

#[test]
fn a_hard_disk_with_its_geometry_in_every_default_codec_verifies_with_its_metadata() {
    hard_disk_case(
        "createhd",
        "lzma,zlib,huff,flac",
        &["LZMA", "Copy from self"],
    );
}

#[test]
fn an_uncompressed_chd_records_no_sha1_so_it_is_never_verified() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hd.img"), hard_disk(8192)).unwrap();
    run(
        &chdman,
        dir.path(),
        &[
            "createraw",
            "-i",
            "hd.img",
            "-o",
            "hd.chd",
            "-hs",
            "512",
            "-us",
            "512",
            "-c",
            "none",
        ],
    );
    let (verified, hashed) = ours(&dir.path().join("hd.chd"));
    assert!(matches!(verified, Err(Failure::NoSha1)), "{verified:?}");
    assert_eq!(hashed, 0, "nothing is read to no purpose");
}

/// A CD of a data track of `data` frames and an audio track of `audio`, as a cue sheet and one `.bin` per track.
fn cd(dir: &Path, data: usize, audio: usize) {
    let mut bin = Vec::new();
    for i in 0..data {
        let frame = match i % 5 {
            0 => noise(i as u64, 2352),
            1 | 2 => vec![0; 2352],
            3 => b"stage select "
                .iter()
                .copied()
                .cycle()
                .take(2352)
                .collect(),
            _ => vec![(i % 5) as u8; 2352],
        };
        bin.extend_from_slice(&frame);
    }
    std::fs::write(dir.join("t1.bin"), &bin).unwrap();
    let mut wav = Vec::new();
    for n in 0..audio * 588 {
        let l = (9000.0 * (n as f64 / 23.0).sin()) as i16;
        let r = (7000.0 * (n as f64 / 31.0).sin()) as i16;
        wav.extend_from_slice(&l.to_le_bytes());
        wav.extend_from_slice(&r.to_le_bytes());
    }
    std::fs::write(dir.join("t2.bin"), &wav).unwrap();
    std::fs::write(
        dir.join("cd.cue"),
        "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"t2.bin\" BINARY\n  TRACK 02 \
         AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
    )
    .unwrap();
}

fn cd_case(codecs: Option<&str>, used: &[&str]) {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    cd(dir.path(), 600, 900);
    let mut args = vec!["createcd", "-i", "cd.cue", "-o", "cd.chd"];
    if let Some(codecs) = codecs {
        args.extend(["-c", codecs]);
    }
    run(&chdman, dir.path(), &args);
    assert_used(&chdman, dir.path(), "cd.chd", used);
    assert_verifies(&dir.path().join("cd.chd"));
}

#[test]
fn a_cd_in_its_default_codecs_verifies_with_its_track_metadata() {
    cd_case(None, &["CD LZMA", "CD FLAC"]);
}

#[test]
fn a_cd_in_cd_zlib_verifies() {
    cd_case(Some("cdzl"), &["CD Deflate"]);
}

#[test]
fn a_cd_in_cd_zstandard_verifies() {
    cd_case(Some("cdzs"), &["CD Zstandard"]);
}

#[test]
fn a_dvd_verifies() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut iso = Vec::new();
    for i in 0..600 {
        match i % 3 {
            0 => iso.extend_from_slice(&noise(i, 2048)),
            1 => iso.extend_from_slice(&[0; 2048]),
            _ => iso.extend(b"dvd sector ".iter().copied().cycle().take(2048)),
        }
    }
    std::fs::write(dir.path().join("dvd.iso"), &iso).unwrap();
    run(
        &chdman,
        dir.path(),
        &["createdvd", "-i", "dvd.iso", "-o", "dvd.chd"],
    );
    let header = assert_verifies(&dir.path().join("dvd.chd"));
    let raw: [u8; 20] = Sha1::digest(&iso).into();
    assert_eq!(header.raw_sha1, raw);
}

/// An uncompressed AVI of `frames` frames of `width` by `height` YUY2 video, with 16-bit stereo audio at 48 kHz, 30
/// frames a second: what chdman's `createld` takes for a laserdisc.
fn avi(width: u32, height: u32, frames: u32) -> Vec<u8> {
    const RATE: u32 = 48_000;
    const FPS: u32 = 30;
    let per_frame = RATE / FPS;
    let chunk = |tag: &[u8], data: &[u8]| {
        let mut c = tag.to_vec();
        c.extend_from_slice(&(data.len() as u32).to_le_bytes());
        c.extend_from_slice(data);
        if data.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let list = |tag: &[u8], data: &[u8]| {
        let mut c = b"LIST".to_vec();
        c.extend_from_slice(&(data.len() as u32 + 4).to_le_bytes());
        c.extend_from_slice(tag);
        c.extend_from_slice(data);
        c
    };
    let le32 = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    let frame_bytes = width * height * 2;
    let avih = le32(&[
        1_000_000 / FPS,
        0,
        0,
        0x10,
        frames,
        0,
        2,
        0,
        width,
        height,
        0,
        0,
        0,
        0,
    ]);
    let strh = |kind: &[u8], handler: &[u8], rate: u32, length: u32, size: u32, align: u16| {
        let mut h = kind.to_vec();
        h.extend_from_slice(handler);
        h.extend(le32(&[0]));
        h.extend([0u8; 4]);
        h.extend(le32(&[0, 1, rate, 0, length, size, u32::MAX]));
        h.extend((align as u32).to_le_bytes());
        h.extend([0u8; 8]);
        h
    };
    let mut vstrf = le32(&[40, width, height]);
    vstrf.extend(1u16.to_le_bytes());
    vstrf.extend(16u16.to_le_bytes());
    vstrf.extend(b"YUY2");
    vstrf.extend(le32(&[frame_bytes, 0, 0, 0, 0]));
    let mut astrf = Vec::new();
    astrf.extend(1u16.to_le_bytes());
    astrf.extend(2u16.to_le_bytes());
    astrf.extend(le32(&[RATE, RATE * 4]));
    astrf.extend(4u16.to_le_bytes());
    astrf.extend(16u16.to_le_bytes());
    let vstrl = [
        chunk(
            b"strh",
            &strh(b"vids", b"YUY2", FPS, frames, frame_bytes, 0),
        ),
        chunk(b"strf", &vstrf),
    ]
    .concat();
    let astrl = [
        chunk(
            b"strh",
            &strh(b"auds", &[0; 4], RATE, frames * per_frame, per_frame * 4, 4),
        ),
        chunk(b"strf", &astrf),
    ]
    .concat();
    let hdrl = list(
        b"hdrl",
        &[
            chunk(b"avih", &avih),
            list(b"strl", &vstrl),
            list(b"strl", &astrl),
        ]
        .concat(),
    );
    let (mut movi, mut idx, mut at) = (Vec::new(), Vec::new(), 4u32);
    for f in 0..frames {
        let video: Vec<u8> = (0..height)
            .flat_map(|y| (0..width * 2).map(move |x| ((x / 16 + y / 8 + f) & 3) as u8 | 0x80))
            .collect();
        let audio: Vec<u8> = (0..per_frame)
            .flat_map(|i| {
                let n = (f * per_frame + i) as f64;
                let l = (8000.0 * (n / 9.0).sin()) as i16;
                let r = (6000.0 * (n / 13.0).sin()) as i16;
                [l.to_le_bytes(), r.to_le_bytes()].concat()
            })
            .collect();
        for (tag, data) in [(b"00dc", video), (b"01wb", audio)] {
            idx.extend_from_slice(tag);
            idx.extend(le32(&[0x10, at, data.len() as u32]));
            let c = chunk(tag, &data);
            at += c.len() as u32;
            movi.extend(c);
        }
    }
    let body = [
        b"AVI ".to_vec(),
        hdrl,
        list(b"movi", &movi),
        chunk(b"idx1", &idx),
    ]
    .concat();
    [
        b"RIFF".to_vec(),
        (body.len() as u32).to_le_bytes().to_vec(),
        body,
    ]
    .concat()
}

#[test]
fn a_laserdisc_in_av_huffman_verifies_with_its_metadata() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ld.avi"), avi(64, 32, 6)).unwrap();
    run(
        &chdman,
        dir.path(),
        &["createld", "-i", "ld.avi", "-o", "ld.chd"],
    );
    assert_used(&chdman, dir.path(), "ld.chd", &["A/V Huffman"]);
    assert_verifies(&dir.path().join("ld.chd"));
}
