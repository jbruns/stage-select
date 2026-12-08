//! A CHD chdman makes, of each kind and each set of codecs, verifies with both of its header's SHA-1s, every logical
//! byte hashed; and chdman's own report shows each case used the codecs it is for.

use std::path::Path;

use sha1::{Digest, Sha1};

use crate::{assert_verifies, chdman, header, noise, ours, run};
use stage_select_chd::Failure;
use stage_select_test_fixtures::chd::{avi, cd, hard_disk};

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

#[test]
fn an_uncompressed_chd_given_its_compressed_twins_sha1s_verifies_through_its_uncompressed_map() {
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
            "c.chd",
            "-hs",
            "512",
            "-us",
            "512",
        ],
    );
    run(
        &chdman,
        dir.path(),
        &["copy", "-i", "c.chd", "-o", "u.chd", "-c", "none"],
    );
    // chdman records no SHA-1 in an uncompressed CHD: the same data's, from its compressed twin, make one that has
    // something to verify, read through an uncompressed map.
    let twin = std::fs::read(dir.path().join("c.chd")).unwrap();
    let mut bytes = std::fs::read(dir.path().join("u.chd")).unwrap();
    bytes[64..104].copy_from_slice(&twin[64..104]);
    std::fs::write(dir.path().join("u.chd"), &bytes).unwrap();
    assert!(!header(&dir.path().join("u.chd")).compressed());
    assert_verifies(&dir.path().join("u.chd"));

    // A byte of its data changed is a mismatch, once every hunk is read: its map records no CRC to fail first.
    let at = bytes.len() / 2;
    bytes[at] ^= 0x5a;
    std::fs::write(dir.path().join("u.chd"), &bytes).unwrap();
    let (verified, _) = ours(&dir.path().join("u.chd"));
    assert!(
        matches!(verified, Err(Failure::Mismatch(_))),
        "{verified:?}"
    );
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
