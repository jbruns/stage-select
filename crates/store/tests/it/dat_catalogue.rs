//! What reading the DAT catalogue costs. The workbench reads it on most pages, and during a full Audit of the MAME
//! Source Set it read it many times a second, so its cost mustn't grow with the cue sheets the DATs list or their
//! cue packs hold: counting each revision's uncovered cue sheets on every read matched every listed sheet against every
//! kept one, and those reads held the store's reader connections while `/metrics` waited behind them (#549).

use stage_select_api::{CuePackOrigin, ImportOutcome};
use stage_select_store::{Store, pages_read};
use stage_select_test_fixtures::{RomSpec, rom_xml, zip_bytes};

const DAT: &str = "Redump/Test - Disc Console";

/// Game `g`'s cue sheet, of 1 to 3 tracks, as Redump lists one.
fn cue(g: usize) -> (String, Vec<u8>) {
    let name = format!("Game {g} (USA)");
    let sheet: String = (1..=1 + g % 3)
        .map(|t| format!("FILE \"{name} (Track {t}).bin\" BINARY\n  TRACK {t:02} MODE2/2352\n    INDEX 01 00:00:00\n"))
        .collect();
    (name, sheet.into_bytes())
}

/// A Redump DAT Revision `version` of `games` Games, each a cue sheet and its track.
fn disc_dat(version: &str, games: usize) -> String {
    let mut xml = format!(
        "<?xml version=\"1.0\"?>\n<datafile>\n  <header>\n    <name>Test - Disc Console</name>\n    \
         <version>{version}</version>\n    <homepage>redump.org</homepage>\n  </header>\n"
    );
    for g in 0..games {
        let (name, sheet) = cue(g);
        let spec = |file: String, payload: Vec<u8>| RomSpec {
            name: Box::leak(file.into_boxed_str()),
            payload,
            sha256: false,
            crc: true,
            sha1: true,
            optional: false,
        };
        xml += &format!(
            "  <game name=\"{name}\">\n    {}\n    {}\n  </game>\n",
            rom_xml(&spec(format!("{name}.cue"), sheet)),
            rom_xml(&spec(
                format!("{name} (Track 1).bin"),
                name.clone().into_bytes()
            )),
        );
    }
    xml + "</datafile>\n"
}

/// A store with two revisions of a disc DAT of `games` Games, and a kept cue pack holding the cue sheets of half
/// of them.
fn catalogued(games: usize) -> (tempfile::TempDir, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::open(&tmp.path().join("store")).unwrap();
    for (n, version) in ["20260101-000000", "20260201-000000"]
        .into_iter()
        .enumerate()
    {
        store
            .import_dat_bytes(
                disc_dat(version, games).as_bytes(),
                &format!("disc-{n}.dat"),
                None,
            )
            .unwrap();
    }
    import_pack(&store, "cues.zip", &pack(0..games / 2));
    (tmp, store)
}

/// A cue pack holding the cue sheets of `games`.
fn pack(games: std::ops::Range<usize>) -> Vec<u8> {
    let sheets: Vec<(String, Vec<u8>)> = games
        .map(|g| {
            let (name, sheet) = cue(g);
            (format!("{name}.cue"), sheet)
        })
        .collect();
    let members: Vec<(&str, &[u8])> = sheets
        .iter()
        .map(|(n, b)| (n.as_str(), b.as_slice()))
        .collect();
    zip_bytes(&members)
}

fn import_pack(store: &Store, file: &str, bytes: &[u8]) -> ImportOutcome {
    store
        .import_cue_pack_bytes(bytes, file, DAT, None, CuePackOrigin::Import)
        .unwrap()
        .1
}

/// Each revision's cue sheets, and how many of them no kept cue pack holds.
type Sheets = Vec<(Option<u64>, Option<u64>)>;

/// The pages reading the catalogue touches, and what it says of each revision's cue sheets.
fn read(store: &Store) -> (u64, Sheets) {
    let before = pages_read();
    let revisions = store.dat_revisions().unwrap();
    let pages = pages_read() - before;
    let sheets = revisions
        .iter()
        .map(|r| (r.cue_sheets, r.cue_sheets_uncovered))
        .collect();
    (pages, sheets)
}

#[test]
fn reading_the_catalogue_touches_as_many_pages_however_many_cue_sheets_its_dats_list() {
    let (_small_dir, small) = catalogued(8);
    let (_large_dir, large) = catalogued(800);
    let (small_pages, small_sheets) = read(&small);
    let (large_pages, large_sheets) = read(&large);
    assert_eq!(small_sheets, [(Some(8), Some(4)), (Some(8), Some(4))]);
    assert_eq!(
        large_sheets,
        [(Some(800), Some(400)), (Some(800), Some(400))]
    );
    assert_eq!(
        large_pages, small_pages,
        "800 cue sheets' catalogue against 8's"
    );
}

/// The count kept with each revision follows every change to its DAT's kept cue packs: a newer pack, retention
/// deleting an older one's file, removing a pack, importing a deleted one again, and the store opening.
#[test]
fn each_revisions_uncovered_cue_sheets_follow_its_dats_kept_cue_packs() {
    let (tmp, store) = catalogued(8);
    let uncovered = |store: &Store| -> Vec<Option<u64>> {
        store
            .dat_revisions()
            .unwrap()
            .iter()
            .map(|r| r.cue_sheets_uncovered)
            .collect()
    };
    assert_eq!(
        uncovered(&store),
        [Some(4), Some(4)],
        "the first pack holds games 0 to 3"
    );

    // The newer pack holds games 4 and 5, and retention deletes the first pack's file.
    assert_eq!(
        import_pack(&store, "newer.zip", &pack(4..6)),
        ImportOutcome::Added
    );
    assert!(!store.cue_packs().unwrap()[0].blob_present);
    assert_eq!(
        uncovered(&store),
        [Some(6), Some(6)],
        "the newer pack alone"
    );

    let newest = store.cue_packs().unwrap()[1].sha256.clone();
    store.remove_cue_pack(&newest).unwrap();
    assert_eq!(uncovered(&store), [Some(8), Some(8)], "no pack's file kept");

    assert_eq!(
        import_pack(&store, "cues.zip", &pack(0..4)),
        ImportOutcome::Restored
    );
    assert_eq!(
        uncovered(&store),
        [Some(4), Some(4)],
        "the first pack again"
    );

    // A count left wrong, as a store migrated to 27 has none, is recounted when the store opens.
    drop(store);
    let db = tmp.path().join("store").join("stage-select.sqlite");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("UPDATE dat_revisions SET cue_sheets_uncovered = NULL", [])
        .unwrap();
    let store = Store::open(&tmp.path().join("store")).unwrap();
    assert_eq!(uncovered(&store), [Some(4), Some(4)]);
}
