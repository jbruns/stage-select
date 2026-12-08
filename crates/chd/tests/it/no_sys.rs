//! What this crate brings into the workspace is pure Rust (ADR 0035): its dependency tree, resolved with its own
//! features alone, has no `-sys` crate and no C compiler. The workspace links C zlib for TorrentZip (ADR 0007) and
//! zstd for 7z; those are its own choices, not this crate's.

use std::path::Path;
use std::process::Command;

#[test]
fn no_sys_crate_or_c_compiler_enters_the_lock_through_the_chd_reader() {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| env!("CARGO").into());
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = Command::new(cargo)
        .args([
            "tree",
            "--locked",
            "--package",
            "stage-select-chd",
            "--edges",
            "normal,build",
            "--target",
            "all",
            "--prefix",
            "none",
        ])
        .current_dir(&workspace)
        .output()
        .unwrap();
    let tree = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(tree.contains("chd v0.4.0"), "the tree holds chd-rs: {tree}");
    let crates: Vec<&str> = tree
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .collect();
    let native: Vec<&&str> = crates
        .iter()
        .filter(|name| name.ends_with("-sys") || matches!(**name, "cc" | "cmake" | "pkg-config"))
        .collect();
    assert!(
        native.is_empty(),
        "{native:?} came in through chd-rs: {tree}"
    );
}
