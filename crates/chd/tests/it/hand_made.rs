//! CHDs this crate's tests write themselves, which chdman, the oracle, verifies too: a version 4 CHD, which chdman no
//! longer makes, and a version 5 CHD whose map holds many hunks that refer back. And headers the reader refuses.

use std::path::Path;

use crate::{assert_verifies, chdman, chdman_verifies, header, noise, ours};
use stage_select_chd::{Failure, Refusal, read_header};
use stage_select_test_fixtures::chd::{V5Hunk, v4, v5_references};

/// A hard disk image for a version 4 CHD: noise, text, zeros, a repeated 8-byte pattern and repeated hunks.
fn v4_image() -> Vec<u8> {
    let mut image = Vec::new();
    for i in 0..64u64 {
        match i % 6 {
            0 => image.extend(noise(i, 4096)),
            1 => image.extend(b"version four ".iter().copied().cycle().take(4096)),
            2 => image.extend([0u8; 4096]),
            3 => image.extend(i.to_be_bytes().iter().copied().cycle().take(4096)),
            4 => image.extend(noise(1, 4096)),
            _ => image.extend(noise(i / 2, 4096)),
        }
    }
    // A last hunk only part full.
    image.extend(noise(99, 1000));
    image
}

#[test]
fn a_version_4_chd_verifies_as_chdman_does() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v4.chd");
    std::fs::write(&path, v4(&v4_image(), 4096)).unwrap();

    let header = assert_verifies(&path);

    assert_eq!(header.version, 4);
    if let Some(chdman) = chdman() {
        assert!(chdman_verifies(&chdman, &path), "chdman verifies it too");
    }
}

#[test]
fn a_version_5_chd_of_hunks_referring_back_verifies_as_chdman_does() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refs.chd");
    // 20 stored hunks, more than are kept, and 10,000 references to them: in turn, so each is found again from a
    // checkpoint; runs of the same one; and jumps.
    std::fs::write(&path, v5_references(10_020, 512, references(20))).unwrap();

    assert_verifies(&path);
    if let Some(chdman) = chdman() {
        assert!(chdman_verifies(&chdman, &path), "chdman verifies it too");
    }
}

#[test]
fn a_version_5_chd_of_deflated_hunks_verifies_as_chdman_does() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("deflated.chd");
    // Deflated hunks, stored ones and references to both.
    let text = |h: u64| -> Vec<u8> {
        format!("hunk {h} deflates ")
            .bytes()
            .cycle()
            .take(4096)
            .collect()
    };
    let chd = v5_references(200, 4096, |h| match h {
        h if h % 10 == 3 => V5Hunk::Stored(noise(h, 4096)),
        h if h % 10 == 7 => V5Hunk::SameAs(h - 4),
        h => V5Hunk::Deflated(text(h)),
    });
    std::fs::write(&path, chd).unwrap();

    assert_verifies(&path);
    if let Some(chdman) = chdman() {
        assert!(chdman_verifies(&chdman, &path), "chdman verifies it too");
    }
}

/// Hunk `h` of a CHD whose first `stored` hunks are stored and the rest refer back: in turn at first, then in runs of
/// 300, then to every other one.
pub fn references(stored: u64) -> impl Fn(u64) -> V5Hunk {
    move |h| match h {
        h if h < stored => V5Hunk::Stored(noise(h, 512)),
        h if h < 5000 => V5Hunk::SameAs((h - stored) % stored),
        h if h < 8000 => V5Hunk::SameAs((h / 300) % stored),
        h => V5Hunk::SameAs((h * 2) % stored),
    }
}

/// `bytes` as a file in a new folder, and the folder.
fn file(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.chd");
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

fn refusal(path: &Path) -> Refusal {
    read_header(&std::fs::File::open(path).unwrap()).unwrap_err()
}

#[test]
fn a_version_3_chd_and_a_future_one_are_refused_by_their_version() {
    for version in [3u32, 6] {
        let mut bytes = v4(&v4_image(), 4096);
        bytes[12..16].copy_from_slice(&version.to_be_bytes());
        let (_dir, path) = file(&bytes);
        assert!(
            matches!(refusal(&path), Refusal::Version(v) if v == version),
            "{version}"
        );
    }
}

#[test]
fn a_file_that_is_no_chd_or_a_header_cut_short_is_refused() {
    let (_dir, path) = file(b"not a chd at all, though long enough to be one");
    assert!(matches!(refusal(&path), Refusal::NotChd));
    let bytes = v4(&v4_image(), 4096);
    let (_dir, path) = file(&bytes[..60]);
    assert!(matches!(refusal(&path), Refusal::CutShort));
}

#[test]
fn a_delta_chd_is_never_read_without_its_parent() {
    let mut bytes = v4(&v4_image(), 4096);
    // Version 4's flag for a CHD that needs a parent, and its parent's SHA-1.
    bytes[19] |= 1;
    bytes[68..88].copy_from_slice(&[7; 20]);
    let (_dir, path) = file(&bytes);

    assert_eq!(header(&path).parent_sha1, Some([7; 20]));
    let (verified, hashed) = ours(&path);
    assert!(
        matches!(&verified, Err(Failure::Unsupported(why)) if why.contains("parent")),
        "{verified:?}"
    );
    assert_eq!(hashed, 0);
}

#[test]
fn a_chd_compressed_with_a_codec_the_reader_doesnt_know_is_unsupported_never_guessed_at() {
    let mut bytes = v5_references(40, 512, references(20));
    bytes[16..20].copy_from_slice(b"xyzw");
    let (_dir, path) = file(&bytes);

    let (verified, _) = ours(&path);
    assert!(
        matches!(&verified, Err(Failure::Unsupported(why)) if why.contains("xyzw")),
        "{verified:?}"
    );
}

#[test]
fn a_chd_of_hunks_larger_than_chdman_makes_is_unsupported_and_none_of_it_is_read() {
    // chdman makes hunks of at most 1 MiB; one of 2 MiB would hold two in each reader.
    let bytes = v5_references(2, 2 << 20, |h| V5Hunk::Stored(noise(h, 2 << 20)));
    let (_dir, path) = file(&bytes);

    let (verified, hashed) = ours(&path);
    assert!(
        matches!(&verified, Err(Failure::Unsupported(why)) if why.contains("2097152 bytes")),
        "{verified:?}"
    );
    assert_eq!(hashed, 0);
}
