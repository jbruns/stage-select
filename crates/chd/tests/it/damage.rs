//! A damaged CHD is never verified: a hunk or a map that fails its CRC or can't be decoded is damaged, a file cut short
//! is damaged, and a header whose SHA-1s its data doesn't hash to is a mismatch. chdman, the oracle, agrees.

use std::path::{Path, PathBuf};

use crate::hand_made::references;
use crate::{chdman, chdman_verifies, noise, ours, run};
use stage_select_chd::Failure;
use stage_select_test_fixtures::chd::{v4, v5_references};

/// A CHD chdman makes of a hard disk in LZMA, in `dir`; its path.
fn made(chdman: &Path, dir: &Path) -> PathBuf {
    let mut image = Vec::new();
    for i in 0..256u64 {
        match i % 3 {
            0 => image.extend(noise(i, 512)),
            1 => image.extend(b"damage ".iter().copied().cycle().take(512)),
            _ => image.extend([0u8; 512]),
        }
    }
    std::fs::write(dir.join("hd.img"), &image).unwrap();
    run(
        chdman,
        dir,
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
            "lzma",
        ],
    );
    dir.join("hd.chd")
}

/// Alters the byte at `at` of the file at `path`.
fn flip(path: &Path, at: u64) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes[at as usize] ^= 0x5a;
    std::fs::write(path, bytes).unwrap();
}

fn be64(path: &Path, at: usize) -> u64 {
    let bytes = std::fs::read(path).unwrap();
    u64::from_be_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn assert_damaged(path: &Path, what: &str) {
    let (verified, _) = ours(path);
    assert!(
        matches!(&verified, Err(Failure::Damaged(why)) if why.contains(what)),
        "{verified:?}"
    );
}

#[test]
fn a_chd_whose_compressed_hunk_is_damaged_is_damaged() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = made(&chdman, dir.path());
    // The first hunk's stored bytes follow the header.
    flip(&path, 124 + 4);

    assert_damaged(&path, "hunk 0");
    assert!(!chdman_verifies(&chdman, &path));
}

#[test]
fn a_chd_whose_compressed_map_is_damaged_is_damaged() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = made(&chdman, dir.path());
    let map = be64(&path, 40);
    let len = std::fs::metadata(&path).unwrap().len();
    // A byte of its entries, past the map's own header and its tree.
    flip(&path, map + 16 + (len - map - 16) * 3 / 4);

    let (verified, _) = ours(&path);
    assert!(
        matches!(&verified, Err(Failure::Damaged(_))),
        "{verified:?}"
    );
    assert!(!chdman_verifies(&chdman, &path));
}

#[test]
fn a_chd_whose_map_crc_fails_is_damaged_though_every_hunk_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refs.chd");
    std::fs::write(&path, v5_references(1_000, 512, references(20))).unwrap();
    let map = be64(&path, 40);
    // The CRC the map's header records.
    flip(&path, map + 10);

    assert_damaged(&path, "its hunk map doesn't match the CRC it records");
    if let Some(chdman) = chdman() {
        assert!(!chdman_verifies(&chdman, &path));
    }
}

#[test]
fn a_chd_whose_stored_hunk_is_damaged_is_damaged_in_either_version() {
    let dir = tempfile::tempdir().unwrap();
    let v5 = dir.path().join("v5.chd");
    std::fs::write(&v5, v5_references(100, 512, references(20))).unwrap();
    // The stored hunks follow the header and its metadata.
    let meta = be64(&v5, 48);
    flip(&v5, meta + 200);
    assert_damaged(&v5, "doesn't match the CRC its map records");

    let image: Vec<u8> = (0..16).flat_map(|i| noise(i, 4096)).collect();
    let old = dir.path().join("v4.chd");
    std::fs::write(&old, v4(&image, 4096)).unwrap();
    let len = std::fs::metadata(&old).unwrap().len();
    flip(&old, len - 100);
    assert_damaged(&old, "doesn't match the CRC its map records");
    if let Some(chdman) = chdman() {
        assert!(!chdman_verifies(&chdman, &v5));
        assert!(!chdman_verifies(&chdman, &old));
    }
}

#[test]
fn a_chd_cut_short_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refs.chd");
    let bytes = v5_references(100, 512, references(20));
    std::fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();

    let (verified, _) = ours(&path);
    assert!(
        matches!(&verified, Err(Failure::Damaged(_))),
        "{verified:?}"
    );
}

#[test]
fn a_chd_whose_header_sha1s_its_data_doesnt_hash_to_is_a_mismatch_once_every_hunk_is_read() {
    let Some(chdman) = chdman() else { return };
    for (at, which) in [(64, "its data hashes to"), (84, "its data and metadata")] {
        let dir = tempfile::tempdir().unwrap();
        let path = made(&chdman, dir.path());
        flip(&path, at + 5);

        let (verified, hashed) = ours(&path);
        assert!(
            matches!(&verified, Err(Failure::Mismatch(why)) if why.contains(which)),
            "{verified:?}"
        );
        assert_eq!(hashed, 256 * 512, "every hunk was read");
        assert!(!chdman_verifies(&chdman, &path));
    }
}

#[test]
fn a_chd_recording_data_past_the_end_any_file_can_have_is_damaged_not_unread() {
    let image: Vec<u8> = (0..16).flat_map(|i| noise(i, 4096)).collect();
    let dir = tempfile::tempdir().unwrap();
    // A version 4 map follows its header: its first entry's offset, past what `pread` takes.
    let mut hunk = v4(&image, 4096);
    hunk[108..116].copy_from_slice(&0xffff_ffff_ffff_0000u64.to_be_bytes());
    // Its metadata's offset, where adding the entry's header would overflow.
    let mut meta = v4(&image, 4096);
    meta[36..44].copy_from_slice(&(u64::MAX - 4).to_be_bytes());
    for (name, bytes) in [("hunk", hunk), ("meta", meta)] {
        let path = dir.path().join(format!("{name}.chd"));
        std::fs::write(&path, bytes).unwrap();
        assert_damaged(&path, "past the end any file can have");
    }
}
