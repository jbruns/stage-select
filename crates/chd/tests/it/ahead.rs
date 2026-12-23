//! A CHD's hunks expanded ahead of its digester, on other threads, as a Disk's read does when it is split across hash
//! workers (#517): the digester then only hashes them, and what it proves, or why it doesn't, is what it proves
//! expanding every hunk itself.

use std::path::Path;

use crate::hand_made::references;
use crate::{chdman, noise, run};
use stage_select_chd::{Digester, Failure, Verified, Walker, Work, read_header, verify};
use stage_select_test_fixtures::chd::{avi, hard_disk, v5_references};

/// Verifies the CHD at `path` with the hunks `ahead` picks, by their place in the walk, expanded first by an
/// [`stage_select_chd::Expander`] of their own, on another thread, as a hash worker's helper would.
fn verify_ahead(path: &Path, ahead: impl Fn(u64) -> bool) -> Result<Verified, Failure> {
    let file = std::fs::File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    let mut walker = Walker::new(&file, &header)?;
    let mut digester = Digester::new(&header)?;
    let mut expander = digester.expander();
    let mut at = 0;
    while let Some(mut work) = walker.next()? {
        if ahead(at) {
            work = std::thread::scope(|s| {
                s.spawn(|| {
                    expander.expand(&mut work);
                    work
                })
                .join()
                .unwrap()
            });
        }
        at += 1;
        digester.digest(work)?;
    }
    walker.finish(digester.finish())
}

/// Verifies the CHD at `path` on one thread, as [`verify`] does.
fn alone(path: &Path) -> Result<Verified, Failure> {
    let file = std::fs::File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    verify(&file, &header, &|| false, &mut |_| {})
}

/// Asserts that the CHD at `path` gives the same result with every hunk, every other one, or none expanded ahead.
fn assert_same_ahead(path: &Path) -> Result<Verified, Failure> {
    let expected = alone(path);
    for (what, ahead) in [
        ("every hunk", &(|_| true) as &dyn Fn(u64) -> bool),
        ("every other hunk", &|at| at % 2 == 0),
        ("no hunk", &|_| false),
    ] {
        let got = verify_ahead(path, ahead);
        assert_eq!(
            format!("{got:?}"),
            format!("{expected:?}"),
            "{what} expanded ahead"
        );
    }
    expected
}

#[test]
fn a_hard_disk_in_every_default_codec_verifies_the_same_with_its_hunks_expanded_ahead() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("hd.img"), hard_disk(8192)).unwrap();
    run(
        &chdman,
        dir.path(),
        &[
            "createhd",
            "-i",
            "hd.img",
            "-o",
            "hd.chd",
            "-chs",
            "8,16,64",
            "-hs",
            "512",
            "-c",
            "lzma,zlib,huff,flac",
        ],
    );
    assert_same_ahead(&dir.path().join("hd.chd")).unwrap();
}

#[test]
fn a_laserdisc_verifies_the_same_with_its_hunks_expanded_ahead() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("ld.avi"), avi(64, 32, 6)).unwrap();
    run(
        &chdman,
        dir.path(),
        &["createld", "-i", "ld.avi", "-o", "ld.chd"],
    );
    assert_same_ahead(&dir.path().join("ld.chd")).unwrap();
}

#[test]
fn a_chd_of_stored_hunks_and_references_verifies_the_same_with_its_hunks_expanded_ahead() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refs.chd");
    std::fs::write(&path, v5_references(2_000, 512, references(20))).unwrap();
    assert_same_ahead(&path).unwrap();
}

#[test]
fn a_damaged_hunk_expanded_ahead_fails_as_it_does_expanded_in_turn() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let mut image = Vec::new();
    for i in 0..256u64 {
        match i % 3 {
            0 => image.extend(noise(i, 512)),
            1 => image.extend(b"ahead ".iter().copied().cycle().take(512)),
            _ => image.extend([0u8; 512]),
        }
    }
    std::fs::write(dir.path().join("hd.img"), &image).unwrap();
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
            "lzma",
        ],
    );
    let path = dir.path().join("hd.chd");
    // Damages two compressed hunks, far apart: the first in the walk is the one reported, whoever expands it.
    let mut bytes = std::fs::read(&path).unwrap();
    let len = bytes.len();
    bytes[124 + 4] ^= 0x5a;
    bytes[len / 2] ^= 0x5a;
    std::fs::write(&path, bytes).unwrap();

    let failed = assert_same_ahead(&path);
    assert!(
        matches!(&failed, Err(Failure::Damaged(why)) if why.contains("hunk 0")),
        "{failed:?}"
    );
}

#[test]
fn a_hunk_is_worth_expanding_ahead_only_when_it_is_stored_compressed() {
    let walked = |path: &Path| -> Vec<Work> {
        let file = std::fs::File::open(path).unwrap();
        let header = read_header(&file).unwrap();
        let mut walker = Walker::new(&file, &header).unwrap();
        std::iter::from_fn(|| walker.next().unwrap()).collect()
    };
    let dir = tempfile::tempdir().unwrap();
    let refs = dir.path().join("refs.chd");
    std::fs::write(&refs, v5_references(100, 512, references(20))).unwrap();
    let works = walked(&refs);
    assert_eq!(works.len(), 100);
    assert!(
        works.iter().all(|w| !w.is_compressed()),
        "stored as they are, or references"
    );

    let Some(chdman) = chdman() else { return };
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
            "lzma",
        ],
    );
    let works = walked(&dir.path().join("hd.chd"));
    let compressed = works.iter().filter(|w| w.is_compressed()).count();
    assert!(
        compressed > 0 && compressed < works.len(),
        "{compressed} of {} hunks compressed: its zeros and repeats aren't",
        works.len()
    );
}
