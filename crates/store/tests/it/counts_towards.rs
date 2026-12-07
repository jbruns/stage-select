//! An Entry's ROMs list only what it Counts Towards (ADR 0017's amendment of 2026-12-07, #499): each reader outside the
//! engine asks the DAT Revision which ROMs an Entry's payload is, by size and checksums (#500). Here what the DAT says
//! each Entry holds is every ROM its payload matches, as the Audit matched it, worked out again from the DAT and the
//! Audit's reads, though the Entry lists fewer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::common::*;
use stage_select_api::report::RomRef;
use stage_select_api::{AuditEvidence, Entry, Finding, Report};
use stage_select_engine::dat::Dat as ParsedDat;
use stage_select_engine::matched::Matches;
use stage_select_engine::payload::Checksums;
use stage_select_engine::{Options, PayloadRead, PayloadReads};

/// Every read an Audit records, by path, as the store keeps them.
#[derive(Default)]
struct Reads(Mutex<HashMap<String, PayloadRead>>);

impl PayloadReads for Reads {
    fn prior(&self, _: &str) -> Option<PayloadRead> {
        None
    }

    fn record(&self, path: &str, read: &PayloadRead) {
        self.0.lock().unwrap().insert(path.to_owned(), read.clone());
    }
}

/// An Audit of the Source Set at `set` against the DAT at `dat` reading as `evidence` says, with each read it recorded.
fn audit(
    dat: &Path,
    set: &Path,
    evidence: AuditEvidence,
) -> (Report, HashMap<String, PayloadRead>) {
    let reads = Reads::default();
    let options = Options {
        file: "test.dat".into(),
        confine: None,
        workers: stage_select_engine::ONE_WORKER_EACH,
        pools: None,
        progress: None,
        evidence,
        reads: Some(&reads),
        tally: Default::default(),
        placed: &[],
        disks: None,
    };
    let report = stage_select_engine::audit_with(dat, set, &options).unwrap();
    (report, reads.0.into_inner().unwrap())
}

/// The read of `entry`'s payload among `reads`.
fn read_of<'r>(reads: &'r HashMap<String, PayloadRead>, entry: &Entry) -> Option<&'r Checksums> {
    (reads.get(&entry.path)?.members.iter())
        .find(|(member, _)| member.as_deref() == entry.member.as_deref())
        .map(|(_, sums)| sums)
}

/// Every ROM of `dat` that `entry`'s payload, `sums`, matches, as the Audit matched it: for a Matched Entry, those
/// named as it is; else every one. Worked out here from the DAT alone, apart from the engine's lookup.
fn payload_matches(dat: &ParsedDat, entry: &Entry, sums: &Checksums) -> Vec<RomRef> {
    let name = stage_select_engine::entry_name(&entry.path, entry.member.as_deref());
    (dat.roms.iter())
        .filter(|rom| sums.matches(rom))
        .filter(|rom| entry.finding != Finding::Matched || rom.name == name)
        .map(|rom| RomRef {
            game: dat.games[rom.game].clone(),
            name: rom.name.clone(),
        })
        .collect()
}

/// Audits the Source Set at `set` against the DAT at `dat` as `evidence` says, and checks that what the DAT says each
/// Entry whose payload matched holds is every ROM that payload matches, ROM for ROM and in order, of which it lists
/// those it Counts Towards. Returns how many Entries list fewer.
fn holds_what_its_payload_matches(dat: &Path, set: &Path, evidence: AuditEvidence) -> usize {
    let (report, reads) = audit(dat, set, evidence);
    let parsed = ParsedDat::read(dat).unwrap();
    let matches = Matches::new(&parsed, &report.entries, |e| {
        read_of(&reads, e).map(stage_select_engine::matched::Payload::read)
    });
    let mut fewer = 0;
    for entry in report
        .entries
        .iter()
        .filter(|e| stage_select_engine::matched::matched(e.finding))
    {
        let held: Vec<RomRef> = (matches.roms(entry).into_iter())
            .map(|r| RomRef {
                game: parsed.games[parsed.roms[r].game].clone(),
                name: parsed.roms[r].name.clone(),
            })
            .collect();
        // A claim that Counts Towards no ROM leaves nothing to tell its payload by: no read of it is kept. Nothing
        // plans a Repair or a Build from a claim; it only says a ROM is claimed.
        let Some(sums) = read_of(&reads, entry) else {
            assert_eq!(evidence, AuditEvidence::Quick, "{entry:?}");
            if entry.roms.is_empty() {
                assert!(held.is_empty(), "{entry:?}");
            }
            continue;
        };
        let all = payload_matches(&parsed, entry, sums);
        assert_eq!(
            held, all,
            "{} {:?} counts towards {:?}, read {evidence:?}",
            entry.path, entry.member, entry.roms
        );
        // What it lists, by its name or, in its own family's file, by its checksums alone, its payload matches.
        assert!(
            entry.roms.iter().all(|listed| {
                (parsed.roms.iter()).any(|rom| {
                    parsed.games[rom.game] == listed.game
                        && rom.name == listed.name
                        && sums.matches(rom)
                })
            }),
            "{entry:?} lists a ROM its payload doesn't match"
        );
        fewer += usize::from(entry.roms.len() < all.len());
    }
    fewer
}

/// A Redump DAT of discs whose second track is one common audio track.
fn disc_dat(f: &Fixture) -> PathBuf {
    f.dat(&[
        (
            "Quarterback '97 (USA)",
            vec![
                rom("Quarterback '97 (USA) (Track 1).bin", b"qb data"),
                rom("Quarterback '97 (USA) (Track 2).bin", b"common audio"),
            ],
        ),
        (
            "House (Europe)",
            vec![
                rom("House (Europe) (Track 1).bin", b"house data"),
                rom("House (Europe) (Track 2).bin", b"common audio"),
            ],
        ),
        (
            "Rally (Japan)",
            vec![
                rom("Rally (Japan) (Track 1).bin", b"rally data"),
                rom("Rally (Japan) (Track 2).bin", b"common audio"),
            ],
        ),
    ])
}

#[test]
fn a_disc_sets_entries_hold_the_track_other_games_share_whatever_they_count_towards() {
    let f = Fixture::new();
    let dat = disc_dat(&f);
    // Each Game in its own folder, the common track under its own name.
    write_loose_folder(
        f.set.path(),
        "House (Europe)",
        &[
            rom("House (Europe) (Track 1).bin", b"house data"),
            rom("House (Europe) (Track 2).bin", b"common audio"),
        ],
    );
    // A duplicate under an older name, which singles out Quarterback '97 alone.
    write_zip(
        &f.set_path("Quarterback 97 (USA).zip"),
        &[
            ("Quarterback 97 (USA) (Track 1).bin", b"qb data"),
            ("Quarterback 97 (USA) (Track 2).bin", b"common audio"),
        ],
    );
    // Rally's ZIP holding its common track under an old title, and House's first track, which it Counts Towards
    // nothing: House's is in Rally's ZIP.
    write_zip(
        &f.set_path("Rally (Japan).zip"),
        &[
            ("Rally (Japan) (Track 1).bin", b"rally data"),
            ("Old Rally (Track 2).bin", b"common audio"),
            ("House (Europe) (Track 1).bin", b"house data"),
        ],
    );
    // A loose track in the Source Set's own folder, which Counts Towards every Game its payload matches.
    write_file(&f.set_path("audio.bin"), b"common audio");

    let fewer = holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 3, "{fewer}");
    holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Quick);
}

#[test]
fn a_no_intro_sets_entries_hold_a_rom_two_games_list_whatever_they_count_towards() {
    let f = Fixture::new();
    // Two releases with the same bytes, and a third Game of its own.
    let dat = f.dat(&[
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Pong (Europe)", vec![rom("Pong (Europe).a26", b"pong")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
    ]);
    write_zip(
        &f.set_path("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    // Europe's ZIP under another name: it Counts Towards Europe's ROM alone.
    write_zip(&f.set_path("Pong (Europe).zip"), &[("pong.a26", b"pong")]);
    // Combat's ROM inside Pong (USA)'s folder, which Counts Towards nothing.
    write_file(&f.set_path("Pong (USA)/Combat (USA).a26"), b"combat");
    // Loose, misnamed, in the Source Set's own folder.
    write_file(&f.set_path("pong copy.a26"), b"pong");

    let fewer = holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 2, "{fewer}");
    holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Quick);
}

/// A BIOS; a parent on it and its clone, which lists the parent's graphics under a name of its own; and another Game
/// on the BIOS: each non-merged ZIP holds the BIOS's ROM.
fn family_listxml(f: &Fixture) -> PathBuf {
    let xml = listxml(&[
        (
            "acmebios",
            r#"isbios="yes""#,
            mame_rom_xml("bios.u1", None, b"bios"),
        ),
        (
            "blaster",
            r#"romof="acmebios""#,
            format!(
                "{}{}{}",
                mame_rom_xml("bios.u1", Some("bios.u1"), b"bios"),
                mame_rom_xml("prog.u3", None, b"program"),
                mame_rom_xml("gfx.u4", None, b"graphics")
            ),
        ),
        (
            "blasterj",
            r#"cloneof="blaster" romof="blaster""#,
            format!(
                "{}{}{}",
                mame_rom_xml("bios.u1", Some("bios.u1"), b"bios"),
                mame_rom_xml("progj.u3", None, b"program j"),
                mame_rom_xml("gfxj.u4", Some("gfx.u4"), b"graphics")
            ),
        ),
        (
            "racer",
            r#"romof="acmebios""#,
            format!(
                "{}{}",
                mame_rom_xml("bios.u1", Some("bios.u1"), b"bios"),
                mame_rom_xml("race.u3", None, b"race")
            ),
        ),
    ]);
    let path = f.dat_dir.path().join("mame.xml");
    std::fs::write(&path, xml).unwrap();
    path
}

#[test]
fn an_arcade_familys_entries_hold_the_bios_rom_it_shares_whatever_they_count_towards() {
    // Non-merged: every ZIP holds the BIOS's ROM, which each Counts Towards for its own Game alone.
    let f = Fixture::new();
    let dat = family_listxml(&f);
    type Members<'a> = &'a [(&'a str, &'a [u8])];
    let zips: [(&str, Members); 4] = [
        ("acmebios.zip", &[("bios.u1", b"bios")]),
        (
            "blaster.zip",
            &[
                ("bios.u1", b"bios"),
                ("prog.u3", b"program"),
                ("gfx.u4", b"graphics"),
            ],
        ),
        (
            "blasterj.zip",
            &[
                ("bios.u1", b"bios"),
                ("progj.u3", b"program j"),
                ("gfxj.u4", b"graphics"),
            ],
        ),
        ("racer.zip", &[("bios.u1", b"bios"), ("race.u3", b"race")]),
    ];
    for (zip, members) in zips {
        write_zip(&f.set_path(zip), members);
    }
    let fewer = holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 3, "{fewer}");
    holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Quick);

    // Split: the BIOS's ROM only in its own ZIP, the clone's graphics only in its parent's.
    let f = Fixture::new();
    let dat = family_listxml(&f);
    write_zip(&f.set_path("acmebios.zip"), &[("bios.u1", b"bios")]);
    write_zip(
        &f.set_path("blaster.zip"),
        &[("prog.u3", b"program"), ("gfx.u4", b"graphics")],
    );
    write_zip(&f.set_path("blasterj.zip"), &[("progj.u3", b"program j")]);
    write_zip(&f.set_path("racer.zip"), &[("race.u3", b"race")]);
    holds_what_its_payload_matches(&dat, f.set.path(), AuditEvidence::Full);
}

/// How many other Games list a ROM identical to an Entry's payload is looked up in the DAT Revision when asked: the
/// Entry lists only the ROMs it Counts Towards.
#[test]
fn an_entrys_other_games_with_an_identical_rom_are_looked_up_in_the_dat_revision() {
    use stage_select_api::roots::RootSpec;
    let tmp = tempfile::tempdir().unwrap();
    let set = tmp.path().join("sets/Discs");
    std::fs::create_dir_all(&set).unwrap();
    let f = Fixture::new();
    let dat = disc_dat(&f);
    let store = stage_select_store::Store::open(&tmp.path().join("store")).unwrap();
    crate::register(&store, &[RootSpec::new("sets", tmp.path().join("sets"))]);
    let (revision, _) = store.import_dat(&dat, None).unwrap();
    store
        .add_source_set("sets", "Discs", &revision.dat)
        .unwrap();
    write_loose_folder(
        &set,
        "Quarterback '97 (USA)",
        &[
            rom("Quarterback '97 (USA) (Track 1).bin", b"qb data"),
            rom("Quarterback '97 (USA) (Track 2).bin", b"common audio"),
        ],
    );
    // House's first track, inside Rally's ZIP: it Counts Towards nothing.
    write_zip(
        &set.join("Rally (Japan).zip"),
        &[("House (Europe) (Track 1).bin", b"house data")],
    );
    let audit = store
        .audit_source_set("Discs", None, AuditEvidence::Full)
        .unwrap();
    let (entries, _) = store.entries(audit.id, None, 100, None).unwrap();
    let others = |member: &str| {
        let row = (entries.iter())
            .find(|r| {
                r.entry
                    .member
                    .as_deref()
                    .unwrap_or(&r.entry.path)
                    .ends_with(member)
            })
            .unwrap();
        store.identical_roms(audit.id, row.seq).unwrap().other_games
    };

    // The common track Counts Towards Quarterback's alone; House and Rally list it too.
    assert_eq!(others("Quarterback '97 (USA) (Track 2).bin"), Some(2));
    assert_eq!(others("Quarterback '97 (USA) (Track 1).bin"), Some(0));
    // Listing nothing, it is told by the Audit's read: House lists it.
    assert_eq!(others("House (Europe) (Track 1).bin"), Some(1));
}
