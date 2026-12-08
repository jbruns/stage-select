//! A CHD with a few of its bytes changed at random is never proven where chdman, the oracle, refuses it, and never
//! panics outside a codec or hangs. A changed byte no hunk, map or metadata covers, such as one a codec doesn't read
//! past the end of a hunk's compressed stream, may still verify, as it does for chdman.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::{chdman, chdman_verifies, run};
use stage_select_chd::{read_header, verify};
use stage_select_test_fixtures::chd::{V5Hunk, cd, hard_disk, noise, v4, v5_references};

/// The changes made to each base CHD: enough to catch a regression in the suite's time.
const ROUNDS: usize = 60;

/// A xorshift generator, so that a failure is found again from its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Whether Stage Select's reader verifies the CHD at `path`, failing on a panic or a read that doesn't end.
fn proven(path: &Path, label: &str) -> bool {
    let file = std::fs::File::open(path).unwrap();
    let Ok(header) = read_header(&file) else {
        return false;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let started = Instant::now();
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            verify(
                &file,
                &header,
                &|| started.elapsed() > Duration::from_secs(20),
                &mut |_| {},
            )
            .is_ok()
        }));
        let _ = tx.send(read);
    });
    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(proven)) => proven,
        Ok(Err(_)) => panic!("{label}: the read panicked"),
        Err(_) => panic!("{label}: the read never ended"),
    }
}

/// Changes 1 to 4 bytes of `base`, past its tag, length and version, `ROUNDS` times from `seed`: each change Stage
/// Select's reader proves, chdman must verify too.
fn mutate(chdman: Option<&Path>, base: &[u8], name: &str, seed: u64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!("{name}.chd"));
    std::fs::write(&path, base).unwrap();
    assert!(proven(&path, name), "{name}: the base verifies");
    let header = if base[15] == 4 { 108 } else { 124 };
    let mut rng = Rng(seed);
    for round in 0..ROUNDS {
        let mut bytes = base.to_vec();
        let mut changed = Vec::new();
        for _ in 0..1 + rng.next() % 4 {
            // A third of the changes fall in the header.
            let at = match rng.next() % 3 {
                0 => 16 + rng.next() as usize % (header - 16),
                _ => 16 + rng.next() as usize % (bytes.len() - 16),
            };
            bytes[at] ^= 1 + (rng.next() % 255) as u8;
            changed.push(at);
        }
        std::fs::write(&path, &bytes).unwrap();
        let label = format!("{name} round {round}, bytes {changed:?} changed");
        if proven(&path, &label)
            && let Some(chdman) = chdman
        {
            assert!(
                chdman_verifies(chdman, &path),
                "{label}: chdman refuses what was proven"
            );
        }
    }
}

#[test]
fn a_chd_with_bytes_changed_is_proven_only_where_chdman_verifies_it_too() {
    let chdman = chdman();
    let image: Vec<u8> = (0..64u64)
        .flat_map(|k| match k % 4 {
            0 => noise(k, 4096),
            1 => vec![0; 4096],
            2 => noise(1, 4096),
            _ => k.to_be_bytes().iter().copied().cycle().take(4096).collect(),
        })
        .collect();
    mutate(chdman.as_deref(), &v4(&image, 4096), "v4", 1);
    let refs = v5_references(3000, 512, |h| match h {
        h if h < 20 => V5Hunk::Stored(noise(h, 512)),
        h => V5Hunk::SameAs((h * 7) % 20),
    });
    mutate(chdman.as_deref(), &refs, "refs", 2);
    let Some(chdman) = chdman else { return };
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
            "4096",
            "-us",
            "512",
        ],
    );
    let hd = std::fs::read(dir.path().join("hd.chd")).unwrap();
    mutate(Some(&chdman), &hd, "hd", 3);
    cd(dir.path(), 300, 300);
    run(
        &chdman,
        dir.path(),
        &["createcd", "-i", "cd.cue", "-o", "cd.chd"],
    );
    let cd = std::fs::read(dir.path().join("cd.chd")).unwrap();
    mutate(Some(&chdman), &cd, "cd", 4);
}
