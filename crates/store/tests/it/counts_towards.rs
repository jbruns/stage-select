//! An Entry's ROMs narrowed to what it Counts Towards (ADR 0017's amendment of 2026-12-07): each reader outside the
//! engine asks the DAT Revision which ROMs an Entry's payload is, by size and checksums, so it needs no more than what
//! the Entry Counts Towards (#500). Here every Audit lists either every ROM an Entry's payload matches, as one does
//! now, or only those it Counts Towards, as one will (#499), and what each reader makes of it is the same.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::common::*;
use stage_select_api::report::RomRef;
use stage_select_api::{AuditEvidence, Entry, Report};
use stage_select_engine::dat::Dat as ParsedDat;
use stage_select_engine::matched::Matches;
use stage_select_engine::payload::Checksums;
use stage_select_engine::{Options, PayloadRead, PayloadReads};

/// Runs `f` with every Audit on this thread listing in each Entry's ROMs only those it Counts Towards, and checks that
/// one did.
pub(crate) fn narrowed<T>(f: impl FnOnce() -> T) -> T {
    struct Off;
    impl Drop for Off {
        fn drop(&mut self) {
            stage_select_engine::narrow_entries_on_this_thread(false);
        }
    }
    stage_select_engine::narrow_entries_on_this_thread(true);
    let off = Off;
    let out = f();
    std::mem::forget(off);
    let audits = stage_select_engine::narrow_entries_on_this_thread(false);
    assert!(audits > 0, "no Audit ran on this thread");
    out
}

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

/// An Audit of the Source Set at `set` against the DAT at `dat` reading as `evidence` says, listing in each Entry only
/// what it Counts Towards when `narrow`, with each read it recorded.
fn audit(
    dat: &Path,
    set: &Path,
    evidence: AuditEvidence,
    narrow: bool,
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
    let run = || stage_select_engine::audit_with(dat, set, &options).unwrap();
    let report = match narrow {
        true => narrowed(run),
        false => run(),
    };
    (report, reads.0.into_inner().unwrap())
}

/// The read of `entry`'s payload among `reads`.
fn read_of<'r>(reads: &'r HashMap<String, PayloadRead>, entry: &Entry) -> Option<&'r Checksums> {
    (reads.get(&entry.path)?.members.iter())
        .find(|(member, _)| member.as_deref() == entry.member.as_deref())
        .map(|(_, sums)| sums)
}

/// Audits the Source Set at `set` against the DAT at `dat` as `evidence` says, listing every ROM each Entry's payload
/// matches and then only those each Counts Towards, and checks that what the DAT says each narrowed Entry holds is
/// what the full list says, ROM for ROM and in order, and that Game Status is the same. Returns how many Entries listed
/// fewer ROMs narrowed.
fn holds_as_listed_in_full(dat: &Path, set: &Path, evidence: AuditEvidence) -> usize {
    let (full, _) = audit(dat, set, evidence, false);
    let (narrow, reads) = audit(dat, set, evidence, true);
    let parsed = ParsedDat::read(dat).unwrap();
    let matches = Matches::new(&parsed, &narrow.entries, |e| read_of(&reads, e));
    assert_eq!(full.entries.len(), narrow.entries.len());
    let mut fewer = 0;
    for (whole, counted) in full.entries.iter().zip(&narrow.entries) {
        assert_eq!(
            (&whole.path, &whole.member),
            (&counted.path, &counted.member)
        );
        // A claim that Counts Towards no ROM leaves nothing to tell its payload by: no read of it is kept. Nothing
        // plans a Repair or a Build from a claim; it only says a ROM is claimed.
        if counted.roms.is_empty() && evidence == AuditEvidence::Quick && whole.member.is_some() {
            assert!(matches.roms(counted).is_empty());
            continue;
        }
        let held: Vec<RomRef> = (matches.roms(counted).into_iter())
            .map(|r| RomRef {
                game: parsed.games[parsed.roms[r].game].clone(),
                name: parsed.roms[r].name.clone(),
            })
            .collect();
        assert_eq!(
            held, whole.roms,
            "{} {:?} counts towards {:?}, read {evidence:?}",
            whole.path, whole.member, counted.roms
        );
        fewer += usize::from(counted.roms.len() < whole.roms.len());
    }
    assert_eq!(full.games, narrow.games, "Game Status is unchanged");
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

    let fewer = holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 3, "{fewer}");
    holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Quick);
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

    let fewer = holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 2, "{fewer}");
    holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Quick);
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
    let fewer = holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Full);
    assert!(fewer >= 3, "{fewer}");
    holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Quick);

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
    holds_as_listed_in_full(&dat, f.set.path(), AuditEvidence::Full);
}

/// Tests of Repair and Build plans whose sources other Games share, each run again with every Entry listing only what it
/// Counts Towards: each plan is the same.
mod narrowed_twins {
    use super::narrowed;

    #[test]
    fn a_game_whose_track_is_only_inside_another_games_zip_is_filled_from_it() {
        narrowed(
            crate::repair::a_game_whose_track_is_only_inside_another_games_zip_is_filled_from_it,
        );
    }

    #[test]
    fn a_renamed_game_is_left_when_its_track_is_the_last_copy_of_one_the_dat_pins_more_closely() {
        narrowed(crate::repair::a_renamed_game_is_left_when_its_track_is_the_last_copy_of_one_the_dat_pins_more_closely);
    }

    #[test]
    fn a_repair_never_moves_a_file_under_a_nodump_roms_name_to_the_game_it_matches_by_default() {
        narrowed(crate::repair::a_repair_never_moves_a_file_under_a_nodump_roms_name_to_the_game_it_matches_by_default);
    }

    #[test]
    fn a_covered_game_is_built_from_a_rom_an_uncovered_game_shares_and_the_uncovered_games_file_stays()
     {
        narrowed(crate::coverage::a_covered_game_is_built_from_a_rom_an_uncovered_game_shares_and_the_uncovered_games_file_stays);
    }

    #[test]
    fn a_clones_rom_counted_from_its_parents_zip_under_another_name_has_no_source_yet() {
        narrowed(crate::builds::a_clones_rom_counted_from_its_parents_zip_under_another_name_has_no_source_yet);
    }

    #[test]
    fn a_family_stored_in_any_layout_audits_complete_and_needs_no_repair_under_that_layout() {
        narrowed(crate::finalburn_neo::a_family_stored_in_any_layout_audits_complete_and_needs_no_repair_under_that_layout);
    }

    #[test]
    fn a_split_family_repaired_non_merged_gets_zips_holding_their_bios_roms() {
        narrowed(crate::finalburn_neo::a_split_family_repaired_non_merged_gets_zips_holding_their_bios_roms);
    }

    #[test]
    fn a_non_merged_zip_is_filled_from_a_siblings_copy_of_a_shared_rom_which_stays() {
        narrowed(crate::set_layout::a_non_merged_zip_is_filled_from_a_siblings_copy_of_a_shared_rom_which_stays);
    }

    #[test]
    fn a_conflicting_entry_you_choose_to_keep_aside_with_the_last_copy_of_a_rom_says_you_can_restore_it()
     {
        narrowed(crate::set_layout::a_conflicting_entry_you_choose_to_keep_aside_with_the_last_copy_of_a_rom_says_you_can_restore_it);
    }

    #[test]
    fn a_default_plan_in_any_layout_only_repacks_and_never_leaves_a_rom_payload_only_in_the_kept_files()
     {
        narrowed(crate::set_layout::a_default_plan_in_any_layout_only_repacks_and_never_leaves_a_rom_payload_only_in_the_kept_files);
    }

    #[test]
    fn single_copy_places_no_zip_another_game_is_repacked_from() {
        narrowed(crate::arcade_build::single_copy_places_no_zip_another_game_is_repacked_from);
    }

    #[test]
    fn a_placed_parent_going_home_is_read_first_by_its_clone() {
        narrowed(crate::arcade_build::a_placed_parent_going_home_is_read_first_by_its_clone);
    }
}

/// Tests of placing Games under Single Copy, and of Games placed, each run again with every Entry listing only what it
/// Counts Towards: what is placed, carried to the Placed Game's Entries and audited there is the same.
mod narrowed_placements {
    use super::narrowed;

    #[test]
    fn converting_a_game_whose_rom_another_game_shares_leaves_the_folder_fresh() {
        narrowed(crate::single_copy::converting_a_game_whose_rom_another_game_shares_leaves_the_folder_fresh);
    }

    #[test]
    fn a_game_converted_as_it_is_placed_leaves_its_source_set_unchanged() {
        narrowed(
            crate::single_copy::a_game_converted_as_it_is_placed_leaves_its_source_set_unchanged,
        );
    }

    #[test]
    fn a_conversion_the_service_stopped_in_leaves_exactly_one_recorded_copy() {
        narrowed(crate::single_copy::a_conversion_the_service_stopped_in_leaves_exactly_one_recorded_copy);
    }

    #[test]
    fn single_copy_converts_an_ordinary_zip_with_its_dependencies_evidence() {
        narrowed(crate::arcade_build::single_copy_converts_an_ordinary_zip_with_its_dependencies_evidence);
    }

    #[test]
    fn single_copy_places_a_built_self_contained_zip_with_its_dependencies_evidence() {
        narrowed(crate::arcade_build::single_copy_places_a_built_self_contained_zip_with_its_dependencies_evidence);
    }

    #[test]
    fn a_placed_game_whose_roms_another_game_needs_is_never_deleted_but_can_be_sent_back() {
        narrowed(crate::placements::a_placed_game_whose_roms_another_game_needs_is_never_deleted_but_can_be_sent_back);
    }

    #[test]
    fn a_repair_replaces_a_placed_games_file_from_its_own_files_and_never_from_another_games() {
        narrowed(crate::placements::a_repair_replaces_a_placed_games_file_from_its_own_files_and_never_from_another_games);
    }

    #[test]
    fn a_changed_placed_game_gets_its_finding_and_an_incremental_audit_reuses_reads_of_unchanged_ones()
     {
        narrowed(crate::placements::a_changed_placed_game_gets_its_finding_and_an_incremental_audit_reuses_reads_of_unchanged_ones);
    }
}
