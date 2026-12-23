//! What reading an Audit's summary costs. The workbench reads summaries whenever a Job ends or its event stream
//! resyncs, and the DATs page reads every Source Set's history, so a summary's cost mustn't grow with the Entries
//! of the Audits it summarises: during a full Audit of the MAME Source Set, reads that touched every retained Entry
//! held the store's reader connections for minutes, and `/metrics` waited behind them (#549).

use stage_select_api::AuditEvidence;
use stage_select_api::roots::RootSpec;
use stage_select_store::{Store, pages_read};
use stage_select_test_fixtures::{BiosFamily, write_bios_family};

/// A store with the Source Set `mame`, a generated arcade family of `games` Games, audited in full twice.
fn audited(games: usize) -> (tempfile::TempDir, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let set = tmp.path().join("sets/mame");
    std::fs::create_dir_all(&set).unwrap();
    let family = BiosFamily {
        bios_roms: 2,
        games,
        bios_zip: true,
        absent_every: None,
        torrentzip: false,
    };
    let xml = write_bios_family(tmp.path(), &set, &family);
    let store = Store::open(&tmp.path().join("store")).unwrap();
    crate::register(&store, &[RootSpec::new("sets", tmp.path().join("sets"))]);
    let (revision, _) = store.import_dat(&xml, None).unwrap();
    store.add_source_set("sets", "mame", &revision.dat).unwrap();
    for _ in 0..2 {
        store
            .audit_source_set("mame", None, AuditEvidence::Full)
            .unwrap();
    }
    (tmp, store)
}

/// The pages each summary read touches: the Source Set's history, the list of Source Sets, its own row of that list,
/// and its latest Audit's summary.
fn pages_of_summaries(store: &Store) -> [(&'static str, u64); 4] {
    let latest = store.history("mame").unwrap()[0].id;
    let pages = |read: &dyn Fn()| {
        let before = pages_read();
        read();
        pages_read() - before
    };
    [
        ("history", pages(&|| drop(store.history("mame").unwrap()))),
        (
            "source set summaries",
            pages(&|| drop(store.source_set_summaries().unwrap())),
        ),
        (
            "source set summary",
            pages(&|| drop(store.source_set_summary("mame").unwrap())),
        ),
        ("audit", pages(&|| drop(store.audit(latest).unwrap()))),
    ]
}

/// A full Audit has no claim to count. A quick Audit's count reads its claims from their index alone, so it grows
/// with its claims, not with its other Entries.
#[test]
fn a_full_audits_summary_reads_as_many_pages_however_many_entries_it_has() {
    let (_small_dir, small) = audited(8);
    let (_large_dir, large) = audited(800);
    assert_eq!(
        pages_of_summaries(&large),
        pages_of_summaries(&small),
        "800 Games' Audits against 8 Games'"
    );
}
