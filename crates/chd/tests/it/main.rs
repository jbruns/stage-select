//! Stage Select's CHD reader against chdman, the oracle (ADR 0035): CHDs chdman makes of synthetic data, one for each
//! set of codecs, verify with both of their header's SHA-1s, and damaged ones never do.
//!
//! The tests that run chdman find it as the Service does: `STAGE_SELECT_CHDMAN`, else `chdman` on the `PATH`. Where it
//! is missing they are skipped, except in CI, where they fail.

mod damage;
mod hand_made;
mod made_by_chdman;
mod no_sys;

use std::path::{Path, PathBuf};
use std::process::Command;

use stage_select_chd::{Failure, Header, Verified, read_header, verify};

/// chdman, as the Service finds it; `None`, outside CI, where it isn't there.
pub fn chdman() -> Option<PathBuf> {
    let found = std::env::var_os("STAGE_SELECT_CHDMAN")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|dir| dir.join("chdman"))
                .find(|p| p.is_file())
        });
    match found {
        Some(path) if path.is_file() => Some(path),
        found if std::env::var_os("CI").is_some() => {
            panic!("CI runs these tests with chdman: {found:?}")
        }
        _ => {
            eprintln!("skipped: chdman isn't here; set STAGE_SELECT_CHDMAN to run this test");
            None
        }
    }
}

/// Runs chdman with `args` in `dir`, which must succeed; returns what it printed.
pub fn run(chdman: &Path, dir: &Path, args: &[&str]) -> String {
    let out = Command::new(chdman)
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "chdman {args:?}: {said}");
    said
}

/// Whether chdman verifies the CHD at `path`, both SHA-1s.
pub fn chdman_verifies(chdman: &Path, path: &Path) -> bool {
    let out = Command::new(chdman)
        .args(["verify", "-i"])
        .arg(path)
        .output()
        .unwrap();
    out.status.success()
        && String::from_utf8_lossy(&out.stdout).contains("Overall SHA1 verification successful!")
}

/// `len` bytes of deterministic noise from `seed`.
pub fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

/// The header of the CHD at `path`.
pub fn header(path: &Path) -> Header {
    read_header(&std::fs::File::open(path).unwrap()).unwrap()
}

/// Verifies the CHD at `path` with Stage Select's reader, returning also the bytes it hashed.
pub fn ours(path: &Path) -> (Result<Verified, Failure>, u64) {
    let file = std::fs::File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    let mut hashed = 0;
    let verified = verify(&file, &header, &|| false, &mut |n| hashed += n);
    (verified, hashed)
}

/// Asserts that Stage Select's reader verifies the CHD at `path`: both SHA-1s, the header's, every logical byte hashed.
pub fn assert_verifies(path: &Path) -> Header {
    let header = header(path);
    let (verified, hashed) = ours(path);
    let verified = verified.unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(verified.raw_sha1, header.raw_sha1);
    assert_eq!(verified.sha1, header.sha1);
    assert_eq!(hashed, header.logical_bytes);
    header
}
