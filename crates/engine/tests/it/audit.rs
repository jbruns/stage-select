use crate::common::*;
use crate::sevenz_fixtures;
use sha2::Digest;
use stage_select_engine::{
    AvailableElsewhere, CompleteIn, EvidenceLevel, Finding, GameStatus, RomRef, audit,
};

#[test]
fn loose_file_whose_payload_matches_its_named_rom_is_matched() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Pong (USA).a26"), b"pong");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].finding, Finding::Matched);
    assert_eq!(report.games[0].status, GameStatus::Complete);
}

fn finding_of(report: &stage_select_engine::Report, path: &str) -> Finding {
    report
        .entries
        .iter()
        .find(|e| e.path == path)
        .unwrap()
        .finding
}

fn status_of(report: &stage_select_engine::Report, game: &str) -> GameStatus {
    report.games.iter().find(|g| g.name == game).unwrap().status
}

#[test]
fn payload_of_a_rom_under_a_name_the_dat_lacks_is_misnamed_and_completes_that_game() {
    let f = Fixture::new();
    let dat = f.dat(&[(
        "Asteroids (USA)",
        vec![rom("Asteroids (USA).a26", b"rocks")],
    )]);
    write_file(&f.set_path("Asteroids (USA) (Anthology).a26"), b"rocks");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(
        finding_of(&report, "Asteroids (USA) (Anthology).a26"),
        Finding::Misnamed
    );
    assert_eq!(status_of(&report, "Asteroids (USA)"), GameStatus::Complete);
}

#[test]
fn payload_of_one_rom_under_another_roms_name_is_conflicting_and_completes_the_payloads_game() {
    let f = Fixture::new();
    let dat = f.dat(&[
        (
            "Breakout (Europe)",
            vec![rom("Breakout (Europe).a26", b"rev0")],
        ),
        (
            "Breakout (Europe) (Rev 1)",
            vec![rom("Breakout (Europe) (Rev 1).a26", b"rev1")],
        ),
    ]);
    write_file(&f.set_path("Breakout (Europe).a26"), b"rev1");

    let report = audit(&dat, f.set.path()).unwrap();

    let entry = &report.entries[0];
    assert_eq!(entry.finding, Finding::Conflicting);
    assert_eq!(entry.roms[0].game, "Breakout (Europe) (Rev 1)");
    assert_eq!(entry.named_rom.as_ref().unwrap().game, "Breakout (Europe)");
    assert_eq!(
        status_of(&report, "Breakout (Europe) (Rev 1)"),
        GameStatus::Complete
    );
    assert_eq!(status_of(&report, "Breakout (Europe)"), GameStatus::Missing);
}

#[test]
fn named_rom_whose_payload_matches_no_rom_is_mismatched() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Pong (USA).a26"), b"pong, corrupted");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries[0].finding, Finding::Mismatched);
    assert_eq!(
        report.entries[0].named_rom.as_ref().unwrap().name,
        "Pong (USA).a26"
    );
    assert_eq!(status_of(&report, "Pong (USA)"), GameStatus::Missing);
}

#[test]
fn file_matching_no_rom_by_name_or_payload_is_unmatched() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Homebrew.a26"), b"homebrew");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries[0].finding, Finding::Unmatched);
    assert!(report.entries[0].roms.is_empty());
}

#[test]
fn zip_members_are_entries_and_a_partly_present_multi_rom_game_is_incomplete() {
    let f = Fixture::new();
    let dat = f.dat(&[(
        "Music Game (USA)",
        vec![
            rom("Music Game (USA).a26", b"code"),
            rom("Track 1.wav", b"track one"),
            rom("Track 2.wav", b"track two"),
        ],
    )]);
    write_zip(
        &f.set_path("Music Game (USA).zip"),
        &[
            ("Music Game (USA).a26", b"code"),
            ("Track 1.wav", b"track one"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let members: Vec<_> = report
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.member.as_deref(), e.finding))
        .collect();
    assert_eq!(
        members,
        [
            (
                "Music Game (USA).zip",
                Some("Music Game (USA).a26"),
                Finding::Matched
            ),
            (
                "Music Game (USA).zip",
                Some("Track 1.wav"),
                Finding::Matched
            ),
        ]
    );
    let game = &report.games[0];
    assert_eq!(game.status, GameStatus::Incomplete);
    assert_eq!(game.missing_roms, ["Track 2.wav"]);
}

#[test]
fn archive_that_cannot_be_read_is_one_unreadable_entry_and_the_audit_continues() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Broken.zip"), b"PK\x03\x04 not really a zip");
    write_file(&f.set_path("Pong (USA).a26"), b"pong");

    let report = audit(&dat, f.set.path()).unwrap();

    let broken = &report.entries[0];
    assert_eq!(
        (broken.path.as_str(), broken.finding),
        ("Broken.zip", Finding::Unreadable)
    );
    assert!(broken.reason.as_deref().is_some_and(|r| !r.is_empty()));
    assert_eq!(finding_of(&report, "Pong (USA).a26"), Finding::Matched);
}

#[test]
fn zip_member_failing_its_crc_is_unreadable() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    let zip = f.set_path("Pong (USA).zip");
    write_stored_zip(&zip, &[("Pong (USA).a26", b"pong")]);
    // Stored member: flip its payload bytes in place so the stored CRC no longer agrees.
    let mut bytes = std::fs::read(&zip).unwrap();
    let at = bytes.windows(4).position(|w| w == b"pong").unwrap();
    bytes[at..at + 4].copy_from_slice(b"PONG");
    std::fs::write(&zip, bytes).unwrap();

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries[0].member.as_deref(), Some("Pong (USA).a26"));
    assert_eq!(report.entries[0].finding, Finding::Unreadable);
}

#[test]
fn evidence_records_the_algorithms_each_rom_supplies() {
    let f = Fixture::new();
    let dat = f.dat(&[
        ("New (USA)", vec![rom("New (USA).a26", b"new")]),
        (
            "Old (USA)",
            vec![rom_without_sha256("Old (USA).a26", b"old")],
        ),
    ]);
    write_file(&f.set_path("New (USA).a26"), b"new");
    write_file(&f.set_path("Old (USA).a26"), b"old");

    let report = audit(&dat, f.set.path()).unwrap();

    let algorithms = |path| {
        let e = report.entries.iter().find(|e| e.path == path).unwrap();
        let evidence = e.evidence.as_ref().unwrap();
        assert_eq!(evidence.level, EvidenceLevel::Payload);
        evidence.algorithms.clone()
    };
    assert_eq!(
        algorithms("New (USA).a26"),
        ["size", "crc32", "md5", "sha1", "sha256"]
    );
    assert_eq!(
        algorithms("Old (USA).a26"),
        ["size", "crc32", "md5", "sha1"]
    );
}

#[test]
fn report_pins_the_dat_revision_and_summarises_findings_and_game_statuses() {
    let f = Fixture::new();
    let dat = f.dat(&[
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
    ]);
    write_file(&f.set_path("Pong (USA).a26"), b"pong");
    write_file(&f.set_path("Homebrew.a26"), b"homebrew");

    let report = audit(&dat, f.set.path()).unwrap();

    let expected_sha256: String = sha2::Sha256::digest(std::fs::read(&dat).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(report.dat_revision.sha256, expected_sha256);
    assert_eq!(report.dat_revision.name, "Test - System");
    assert_eq!(report.dat_revision.version, "20260101-000000");
    assert_eq!(report.summary.findings.get(&Finding::Matched), Some(&1));
    assert_eq!(report.summary.findings.get(&Finding::Unmatched), Some(&1));
    assert_eq!(report.summary.games.get(&GameStatus::Complete), Some(&1));
    assert_eq!(report.summary.games.get(&GameStatus::Missing), Some(&1));
    assert!(report.started_at <= report.finished_at);
}

fn snapshot(root: &std::path::Path) -> Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut out: Vec<_> = walkdir::WalkDir::new(root)
        .into_iter()
        .map(|e| e.unwrap())
        .map(|e| {
            let bytes = if e.file_type().is_file() {
                std::fs::read(e.path()).unwrap()
            } else {
                Vec::new()
            };
            (
                e.path().to_path_buf(),
                bytes,
                e.metadata().unwrap().modified().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn audit_leaves_the_source_set_unchanged() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_zip(
        &f.set_path("Pong (USA).zip"),
        &[("Pong (USA).a26", b"pong")],
    );
    write_file(&f.set_path("sub/Homebrew.a26"), b"homebrew");
    write_file(&f.set_path("Broken.zip"), b"not a zip");
    let before = snapshot(f.set.path());

    audit(&dat, f.set.path()).unwrap();

    assert_eq!(snapshot(f.set.path()), before);
}

#[test]
fn rom_listed_without_a_crc_is_matched_by_its_other_checksums() {
    let f = Fixture::new();
    let dat = f.dat(&[(
        "Prototype (USA)",
        vec![rom_without_crc("Prototype (USA).a26", b"proto")],
    )]);
    write_file(&f.set_path("Prototype (USA).a26"), b"proto");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries[0].finding, Finding::Matched);
    assert_eq!(
        report.entries[0].evidence.as_ref().unwrap().algorithms,
        ["size", "sha1"]
    );
    assert_eq!(status_of(&report, "Prototype (USA)"), GameStatus::Complete);
}

#[test]
fn identical_rom_shared_by_two_games_completes_both() {
    let f = Fixture::new();
    let dat = f.dat(&[
        (
            "Game A (USA)",
            vec![rom("bios.bin", b"bios"), rom("a.bin", b"a")],
        ),
        (
            "Game B (USA)",
            vec![rom("bios.bin", b"bios"), rom("b.bin", b"b")],
        ),
    ]);
    write_zip(
        &f.set_path("Game A (USA).zip"),
        &[("bios.bin", b"bios"), ("a.bin", b"a")],
    );
    write_zip(
        &f.set_path("Game B (USA).zip"),
        &[("bios.bin", b"bios"), ("b.bin", b"b")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Game A (USA)"), GameStatus::Complete);
    assert_eq!(status_of(&report, "Game B (USA)"), GameStatus::Complete);
}

#[test]
fn mismatched_entry_evidence_is_only_the_size_and_crc32_lookup() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Pong (USA).a26"), b"gnop");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries[0].finding, Finding::Mismatched);
    assert_eq!(
        report.entries[0].evidence.as_ref().unwrap().algorithms,
        ["size", "crc32"]
    );
}

#[cfg(unix)]
#[test]
fn a_symlinked_file_or_folder_is_unreadable_naming_the_symlink_and_counts_toward_no_game() {
    let f = Fixture::new();
    let dat = f.dat(&[
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Tetris (USA)", vec![rom("Tetris (USA).a26", b"tetris")]),
        ("Combat (USA)", vec![rom("Combat (USA).a26", b"combat")]),
    ]);
    // A file linked from outside the Source Set, a folder linked from inside it, and one linked from outside it.
    write_file(&f.dat_dir.path().join("elsewhere.a26"), b"pong");
    std::os::unix::fs::symlink(
        f.dat_dir.path().join("elsewhere.a26"),
        f.set_path("Pong (USA).a26"),
    )
    .unwrap();
    write_file(&f.set_path("real/Tetris (USA).a26"), b"tetris");
    std::os::unix::fs::symlink(f.set_path("real"), f.set_path("alias")).unwrap();
    write_file(
        &f.dat_dir.path().join("outside/Combat (USA).a26"),
        b"combat",
    );
    std::os::unix::fs::symlink(f.dat_dir.path().join("outside"), f.set_path("away")).unwrap();

    for confine in [None, Some(f.set.path().canonicalize().unwrap())] {
        let options = stage_select_engine::Options {
            file: "test.dat".into(),
            confine: confine.as_deref(),
            workers: stage_select_engine::ONE_WORKER_EACH,
            pools: None,
            progress: None,
            evidence: stage_select_engine::AuditEvidence::Full,
            reads: None,
            tally: Default::default(),
            placed: &[],
            disks: None,
        };
        let report = stage_select_engine::audit_with(&dat, f.set.path(), &options).unwrap();

        for link in ["Pong (USA).a26", "alias", "away"] {
            let entry = report.entries.iter().find(|e| e.path == link).unwrap();
            assert_eq!(entry.finding, Finding::Unreadable, "{link}");
            assert_eq!(
                entry.reason.as_deref(),
                Some("a symlink, which an audit never follows"),
                "{link}"
            );
        }
        assert!(
            !report
                .entries
                .iter()
                .any(|e| e.path.starts_with("alias/") || e.path.starts_with("away/")),
            "{:?}",
            report.entries
        );
        assert_eq!(status_of(&report, "Pong (USA)"), GameStatus::Missing);
        assert_eq!(status_of(&report, "Combat (USA)"), GameStatus::Missing);
        // Tetris is complete from its real folder, never from the link to it.
        assert_eq!(status_of(&report, "Tetris (USA)"), GameStatus::Complete);
        assert_eq!(
            report
                .entries
                .iter()
                .filter(|e| e.finding == Finding::Matched)
                .count(),
            1
        );
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_directory_is_unreadable_without_stopping_the_audit() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Pong (USA).a26"), b"pong");
    write_file(&f.set_path("locked/Homebrew.a26"), b"homebrew");
    std::fs::set_permissions(f.set_path("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();

    let report = audit(&dat, f.set.path());
    std::fs::set_permissions(f.set_path("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let report = report.unwrap();

    assert_eq!(finding_of(&report, "Pong (USA).a26"), Finding::Matched);
    assert_eq!(finding_of(&report, "locked"), Finding::Unreadable);
}

#[test]
fn many_workers_produce_the_same_report_and_report_progress_for_every_file() {
    let fx = Fixture::new();
    let mut games = Vec::new();
    for i in 0..12 {
        let name: &'static str = Box::leak(format!("Game {i:02}.bin").into_boxed_str());
        let payload = format!("payload {i}").repeat(10_000 * (i + 1));
        games.push((name, vec![rom(name, payload.as_bytes())]));
        if i % 2 == 0 {
            write_file(&fx.set_path(name), payload.as_bytes());
        } else {
            let zip_name = format!("Game {i:02}.zip");
            write_zip(&fx.set_path(&zip_name), &[(name, payload.as_bytes())]);
        }
    }
    let games: Vec<(&str, Vec<RomSpec>)> = games;
    let dat = fx.dat(&games);
    let run = |workers: stage_select_engine::Workers| {
        let seen = std::sync::Mutex::new(Vec::new());
        let progress = |p: stage_select_engine::Progress| seen.lock().unwrap().push(p);
        let options = stage_select_engine::Options {
            file: "test.dat".into(),
            confine: None,
            workers,
            pools: None,
            progress: Some(&progress),
            evidence: stage_select_engine::AuditEvidence::Full,
            reads: None,
            tally: Default::default(),
            placed: &[],
            disks: None,
        };
        let report = stage_select_engine::audit_with(&dat, fx.set.path(), &options).unwrap();
        (report, seen.into_inner().unwrap())
    };

    let (one, one_progress) = run(stage_select_engine::ONE_WORKER_EACH);
    let (many, many_progress) = run(stage_select_engine::Workers {
        readers: 4,
        hashers: 3,
    });
    assert_eq!(many.summary.findings.get(&Finding::Matched), Some(&12));

    // Each payload's read time is its own.
    let unread = |report: stage_select_engine::Report| {
        let mut entries = report.entries;
        for e in &mut entries {
            e.evidence.as_mut().unwrap().read_at = None;
        }
        entries
    };
    assert_eq!(one.games, many.games);
    assert_eq!(unread(one), unread(many));

    for progress in [one_progress, many_progress] {
        assert_eq!(progress.len(), 12);
        assert!(progress.iter().all(|p| p.files_total == 12));
        let mut done: Vec<_> = progress.iter().map(|p| p.files_done).collect();
        done.sort();
        assert_eq!(done, (1..=12).collect::<Vec<_>>());
    }
}

#[test]
fn stage_selects_own_entries_in_a_source_set_are_not_audited() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    write_file(&f.set_path("Pong (USA).a26"), b"pong");
    write_file(&f.set_path(".stage-select/marker"), b"{}");
    write_file(&f.set_path(".stage-select/retained/1/old.a26"), b"old");
    write_file(&f.set_path(".stage-select/retained/.deleting/7"), b"gone");
    write_file(&f.set_path(".stage-select/staging/0.zip"), b"partial");
    write_file(&f.set_path(".stage-select/new-1-2-3"), b"partial");
    write_file(&f.set_path(".hidden.a26"), b"pong");
    write_file(&f.set_path(".deleting/9"), b"x");

    let report = audit(&dat, f.set.path()).unwrap();

    let paths: Vec<&str> = report.entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, [".deleting/9", ".hidden.a26", "Pong (USA).a26"]);
}

#[test]
fn a_disc_set_of_loose_folders_beside_zips_audits_every_track_verified() {
    let f = Fixture::new();
    // A first track larger than any read buffer, so each payload is hashed across many reads.
    let alpha = disc("Alpha (USA)", 3, (1 << 20) + 7, 1);
    let beta = disc("Beta (Europe)", 1, 4096, 2);
    let gamma = disc("Gamma (Japan)", 2, 8192, 3);
    let dat = f.dat(&[
        ("Alpha (USA)", disc("Alpha (USA)", 3, (1 << 20) + 7, 1)),
        ("Beta (Europe)", disc("Beta (Europe)", 1, 4096, 2)),
        ("Gamma (Japan)", disc("Gamma (Japan)", 2, 8192, 3)),
    ]);
    write_loose_folder(f.set.path(), "Alpha (USA)", &alpha);
    write_loose_folder(f.set.path(), "Beta (Europe)", &beta);
    let members: Vec<(&str, &[u8])> = gamma.iter().map(|r| (r.name, &r.payload[..])).collect();
    write_zip(&f.set_path("Gamma (Japan).zip"), &members);

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(report.entries.len(), 4 + 2 + 3, "{:#?}", report.entries);
    for entry in &report.entries {
        assert_eq!(entry.finding, Finding::Matched, "{entry:?}");
        let evidence = entry.evidence.as_ref().unwrap();
        assert_eq!(evidence.level, EvidenceLevel::Payload, "{entry:?}");
        assert!(
            evidence.algorithms.iter().any(|a| a == "sha256"),
            "{entry:?}"
        );
    }
    assert!(
        report
            .entries
            .iter()
            .any(|e| e.path == "Alpha (USA)/Alpha (USA) (Track 3).bin"),
        "{:#?}",
        report.entries
    );
    for game in ["Alpha (USA)", "Beta (Europe)", "Gamma (Japan)"] {
        assert_eq!(status_of(&report, game), GameStatus::Complete, "{game}");
    }
}

/// A Redump-style DAT where Game B's second track is byte-identical to Game A's.
fn shared_track_dat(f: &Fixture) -> std::path::PathBuf {
    f.dat(&[
        (
            "Game A (USA)",
            vec![
                rom("Game A (USA) (Track 1).bin", b"a data"),
                rom("Game A (USA) (Track 2).bin", b"shared audio"),
            ],
        ),
        (
            "Game B (Europe)",
            vec![
                rom("Game B (Europe) (Track 1).bin", b"b data"),
                rom("Game B (Europe) (Track 2).bin", b"shared audio"),
            ],
        ),
    ])
}

fn game_of<'r>(
    report: &'r stage_select_engine::Report,
    name: &str,
) -> &'r stage_select_engine::Game {
    report.games.iter().find(|g| g.name == name).unwrap()
}

#[test]
fn a_track_inside_another_games_zip_leaves_the_game_missing_with_that_rom_available_elsewhere() {
    let f = Fixture::new();
    let dat = shared_track_dat(&f);
    // Game A's ZIP from before a rename: its members match by payload only, so each counts towards every Game its
    // payload matches.
    write_zip(
        &f.set_path("Game A (USA).zip"),
        &[
            ("Old Title (USA) (Track 1).bin", b"a data"),
            ("Old Title (USA) (Track 2).bin", b"shared audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let a = game_of(&report, "Game A (USA)");
    assert_eq!(a.status, GameStatus::Complete);
    assert!(a.available_elsewhere.is_empty());
    let b = game_of(&report, "Game B (Europe)");
    assert_eq!(b.status, GameStatus::Missing);
    assert_eq!(
        b.missing_roms,
        [
            "Game B (Europe) (Track 1).bin",
            "Game B (Europe) (Track 2).bin"
        ]
    );
    assert_eq!(
        b.available_elsewhere,
        [AvailableElsewhere {
            rom: "Game B (Europe) (Track 2).bin".into(),
            game: "Game A (USA)".into(),
            other_games: 0,
        }]
    );
    assert_eq!(report.summary.games[&GameStatus::Missing], 1);
    // Per-Entry Findings are unchanged: the shared member is still Misnamed. It lists the one ROM it Counts Towards,
    // Game A's, not Game B's, whose copy it holds only inside Game A's ZIP (ADR 0017's amendment of 2026-12-07).
    let shared = report
        .entries
        .iter()
        .find(|e| e.member.as_deref() == Some("Old Title (USA) (Track 2).bin"))
        .unwrap();
    assert_eq!(shared.finding, Finding::Misnamed);
    assert_eq!(
        shared.roms,
        [RomRef {
            game: "Game A (USA)".into(),
            name: "Game A (USA) (Track 2).bin".into(),
        }]
    );
}

#[test]
fn a_misnamed_track_in_another_games_folder_is_available_elsewhere() {
    let f = Fixture::new();
    let dat = shared_track_dat(&f);
    write_file(
        &f.set_path("Game A (USA)/Game A (USA) (Track 1).bin"),
        b"a data",
    );
    write_file(&f.set_path("Game A (USA)/Track 02.bin"), b"shared audio");
    write_file(
        &f.set_path("Game B (Europe)/Game B (Europe) (Track 1).bin"),
        b"b data",
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Game A (USA)"), GameStatus::Complete);
    let b = game_of(&report, "Game B (Europe)");
    assert_eq!(b.status, GameStatus::Incomplete);
    assert_eq!(b.missing_roms, ["Game B (Europe) (Track 2).bin"]);
    assert_eq!(
        b.available_elsewhere,
        [AvailableElsewhere {
            rom: "Game B (Europe) (Track 2).bin".into(),
            game: "Game A (USA)".into(),
            other_games: 0,
        }]
    );
}

#[test]
fn a_misnamed_loose_file_or_a_member_of_the_games_own_zip_still_counts_towards_it() {
    let f = Fixture::new();
    let dat = shared_track_dat(&f);
    write_zip(
        &f.set_path("Game B (Europe).zip"),
        &[("Track 01.bin", b"b data")],
    );
    write_file(&f.set_path("shared.bin"), b"shared audio");

    let report = audit(&dat, f.set.path()).unwrap();

    let b = game_of(&report, "Game B (Europe)");
    assert_eq!(b.status, GameStatus::Complete);
    assert!(b.available_elsewhere.is_empty());
    assert_eq!(status_of(&report, "Game A (USA)"), GameStatus::Incomplete);
}

#[test]
fn a_track_named_for_its_own_game_inside_another_games_zip_is_available_elsewhere_too() {
    let f = Fixture::new();
    let dat = shared_track_dat(&f);
    write_zip(
        &f.set_path("Game A (USA).zip"),
        &[
            ("Game A (USA) (Track 1).bin", b"a data"),
            ("Game A (USA) (Track 2).bin", b"shared audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Game A (USA)"), GameStatus::Complete);
    let b = game_of(&report, "Game B (Europe)");
    assert_eq!(b.status, GameStatus::Missing);
    assert_eq!(
        b.available_elsewhere,
        [AvailableElsewhere {
            rom: "Game B (Europe) (Track 2).bin".into(),
            game: "Game A (USA)".into(),
            other_games: 0,
        }]
    );
}

#[test]
fn a_file_nested_deeper_in_another_games_folder_is_available_elsewhere() {
    let f = Fixture::new();
    let dat = shared_track_dat(&f);
    write_file(&f.set_path("Game A (USA)/tracks/Track 01.bin"), b"a data");
    write_file(
        &f.set_path("Game A (USA)/tracks/Track 02.bin"),
        b"shared audio",
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Game A (USA)"), GameStatus::Complete);
    let b = game_of(&report, "Game B (Europe)");
    assert_eq!(b.status, GameStatus::Missing);
    assert_eq!(b.available_elsewhere[0].game, "Game A (USA)");
}

/// Three Redump-style Games whose second tracks are byte-identical, as a common audio track is.
fn common_track_dat(f: &Fixture) -> std::path::PathBuf {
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
fn a_zip_named_for_no_game_counts_its_entries_for_the_one_game_they_single_out() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    // A duplicate under an older name: no Game owns it, and its first track matches one Game alone.
    write_zip(
        &f.set_path("Quarterback 97 (USA).zip"),
        &[
            ("Quarterback 97 (USA) (Track 1).bin", b"qb data"),
            ("Quarterback 97 (USA) (Track 2).bin", b"common audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(
        status_of(&report, "Quarterback '97 (USA)"),
        GameStatus::Complete
    );
    for game in ["House (Europe)", "Rally (Japan)"] {
        let g = game_of(&report, game);
        assert_eq!(g.status, GameStatus::Missing, "{game}");
        assert!(g.available_elsewhere.is_empty(), "{game}");
    }
    // The Entry lists only the ROM it Counts Towards, of the one Game its ZIP singles out (ADR 0017's amendment of
    // 2026-12-07), though its payload is the other Games' too.
    let common = report
        .entries
        .iter()
        .find(|e| e.member.as_deref() == Some("Quarterback 97 (USA) (Track 2).bin"))
        .unwrap();
    assert_eq!(common.finding, Finding::Misnamed);
    assert_eq!(
        common.roms,
        [RomRef {
            game: "Quarterback '97 (USA)".into(),
            name: "Quarterback '97 (USA) (Track 2).bin".into(),
        }]
    );
}

#[test]
fn a_rom_available_in_several_games_names_the_first_and_counts_the_others() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    for game in ["Quarterback '97 (USA)", "House (Europe)"] {
        write_file(
            &f.set_path(&format!("{game}/{game} (Track 2).bin")),
            b"common audio",
        );
    }

    let report = audit(&dat, f.set.path()).unwrap();

    let rally = game_of(&report, "Rally (Japan)");
    assert_eq!(rally.status, GameStatus::Missing);
    assert_eq!(
        serde_json::to_value(&rally.available_elsewhere).unwrap(),
        serde_json::json!([
            { "rom": "Rally (Japan) (Track 2).bin", "game": "Quarterback '97 (USA)", "other_games": 1 }
        ])
    );
    // Each track Counts Towards its own Game's alone.
    for e in &report.entries {
        assert_eq!(e.roms.len(), 1, "{e:?}");
    }
}

#[test]
fn a_duplicates_entries_name_the_correctly_named_file_their_game_is_complete_in() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_zip(
        &f.set_path("Quarterback '97 (USA).zip"),
        &[
            ("Quarterback '97 (USA) (Track 1).bin", b"qb data"),
            ("Quarterback '97 (USA) (Track 2).bin", b"common audio"),
        ],
    );
    write_zip(
        &f.set_path("Quarterback 97 (USA).zip"),
        &[
            ("Quarterback 97 (USA) (Track 1).bin", b"qb data"),
            ("Quarterback 97 (USA) (Track 2).bin", b"common audio"),
        ],
    );
    // House has no complete file: its old-named ZIP holds only its first track.
    write_zip(
        &f.set_path("House (Old).zip"),
        &[("House (Old) (Track 1).bin", b"house data")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let complete_in = |path: &str| {
        (report.entries.iter())
            .filter(|e| e.path == path)
            .map(|e| e.complete_in.clone())
            .collect::<Vec<_>>()
    };
    let named = CompleteIn {
        game: "Quarterback '97 (USA)".into(),
        path: "Quarterback '97 (USA).zip".into(),
    };
    assert_eq!(
        complete_in("Quarterback 97 (USA).zip"),
        [Some(named.clone()), Some(named)]
    );
    for entry in &report.entries {
        assert_eq!(
            entry.finding == Finding::Misnamed,
            entry.path != "Quarterback '97 (USA).zip"
        );
    }
    assert_eq!(complete_in("Quarterback '97 (USA).zip"), [None, None]);
    assert_eq!(complete_in("House (Old).zip"), [None]);
    assert_eq!(status_of(&report, "House (Europe)"), GameStatus::Incomplete);
}

#[test]
fn a_folder_named_for_no_game_counts_its_files_for_the_one_game_they_single_out() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_file(&f.set_path("old names/Track 01.bin"), b"qb data");
    write_file(&f.set_path("old names/Track 02.bin"), b"common audio");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(
        status_of(&report, "Quarterback '97 (USA)"),
        GameStatus::Complete
    );
    assert_eq!(status_of(&report, "House (Europe)"), GameStatus::Missing);
    assert_eq!(status_of(&report, "Rally (Japan)"), GameStatus::Missing);
}

#[test]
fn a_zip_named_for_no_game_whose_entries_single_out_no_one_game_counts_each_for_every_match() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_zip(
        &f.set_path("Audio (USA).zip"),
        &[("Track 02.bin", b"common audio")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    for game in ["Quarterback '97 (USA)", "House (Europe)", "Rally (Japan)"] {
        assert_eq!(status_of(&report, game), GameStatus::Incomplete, "{game}");
    }
}

#[test]
fn a_zip_named_for_no_game_whose_entries_single_out_two_games_counts_each_for_every_match() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_zip(
        &f.set_path("Mixed (USA).zip"),
        &[
            ("Track 01.bin", b"house data"),
            ("Track 02.bin", b"rally data"),
            ("Track 03.bin", b"common audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "House (Europe)"), GameStatus::Complete);
    assert_eq!(status_of(&report, "Rally (Japan)"), GameStatus::Complete);
    assert_eq!(
        status_of(&report, "Quarterback '97 (USA)"),
        GameStatus::Incomplete
    );
}

#[test]
fn a_name_alone_never_singles_out_a_game_whose_payload_another_game_shares() {
    let f = Fixture::new();
    // Two Games whose tracks have the same payloads under different names.
    let dat = f.dat(&[
        (
            "Twin A (USA)",
            vec![
                rom("Twin A (USA) (Track 1).bin", b"twin data"),
                rom("Twin A (USA) (Track 2).bin", b"twin audio"),
            ],
        ),
        (
            "Twin B (Europe)",
            vec![
                rom("Twin B (Europe) (Track 1).bin", b"twin data"),
                rom("Twin B (Europe) (Track 2).bin", b"twin audio"),
            ],
        ),
    ]);
    // Its first track is named for A, but its payload is B's too: nothing in the ZIP singles out one Game.
    write_zip(
        &f.set_path("Twins (Old).zip"),
        &[
            ("Twin A (USA) (Track 1).bin", b"twin data"),
            ("Track 02.bin", b"twin audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Twin A (USA)"), GameStatus::Complete);
    assert_eq!(
        status_of(&report, "Twin B (Europe)"),
        GameStatus::Incomplete
    );
}

#[test]
fn a_folder_named_for_no_game_counts_its_nested_files_together() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_file(&f.set_path("old names/Track 01.bin"), b"qb data");
    write_file(&f.set_path("old names/audio/Track 02.bin"), b"common audio");

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(
        status_of(&report, "Quarterback '97 (USA)"),
        GameStatus::Complete
    );
    for game in ["House (Europe)", "Rally (Japan)"] {
        assert_eq!(status_of(&report, game), GameStatus::Missing, "{game}");
    }
}

#[test]
fn a_duplicate_names_a_game_folder_complete_with_files_in_its_subfolders() {
    let f = Fixture::new();
    let dat = common_track_dat(&f);
    write_file(
        &f.set_path("Quarterback '97 (USA)/Quarterback '97 (USA) (Track 1).bin"),
        b"qb data",
    );
    write_file(
        &f.set_path("Quarterback '97 (USA)/audio/Quarterback '97 (USA) (Track 2).bin"),
        b"common audio",
    );
    write_zip(
        &f.set_path("Quarterback 97 (USA).zip"),
        &[
            ("Quarterback 97 (USA) (Track 1).bin", b"qb data"),
            ("Quarterback 97 (USA) (Track 2).bin", b"common audio"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(
        status_of(&report, "Quarterback '97 (USA)"),
        GameStatus::Complete
    );
    let named = CompleteIn {
        game: "Quarterback '97 (USA)".into(),
        path: "Quarterback '97 (USA)".into(),
    };
    for entry in &report.entries {
        let duplicate = entry.path == "Quarterback 97 (USA).zip";
        assert_eq!(entry.finding == Finding::Misnamed, duplicate, "{entry:?}");
        assert_eq!(
            entry.complete_in,
            duplicate.then(|| named.clone()),
            "{entry:?}"
        );
    }
}

/// A parent, its clone sharing one ROM with it and having one of its own, and an unrelated Game sharing the parent's
/// other ROM.
fn parent_and_clone_dat(f: &Fixture) -> std::path::PathBuf {
    f.dat_with_clones(&[
        (
            "Fighter (World)",
            None,
            vec![rom("program.bin", b"program"), rom("gfx.bin", b"graphics")],
        ),
        (
            "Fighter (Japan)",
            Some("Fighter (World)"),
            vec![
                rom("program.bin", b"program"),
                rom("text-jp.bin", b"japanese"),
            ],
        ),
        (
            "Other Fighter (USA)",
            None,
            vec![rom("gfx.bin", b"graphics")],
        ),
    ])
}

#[test]
fn a_clone_in_a_merged_set_is_complete_from_its_parents_zip_and_an_unrelated_game_is_not() {
    let f = Fixture::new();
    let dat = parent_and_clone_dat(&f);
    write_zip(
        &f.set_path("Fighter (World).zip"),
        &[
            ("program.bin", b"program"),
            ("gfx.bin", b"graphics"),
            ("text-jp.bin", b"japanese"),
        ],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Fighter (World)"), GameStatus::Complete);
    let clone = game_of(&report, "Fighter (Japan)");
    assert_eq!(clone.status, GameStatus::Complete);
    assert!(clone.available_elsewhere.is_empty());
    let other = game_of(&report, "Other Fighter (USA)");
    assert_eq!(other.status, GameStatus::Missing);
    assert_eq!(
        other.available_elsewhere,
        [AvailableElsewhere {
            rom: "gfx.bin".into(),
            game: "Fighter (World)".into(),
            other_games: 0,
        }]
    );
}

#[test]
fn a_clone_in_a_split_set_counts_the_roms_it_shares_from_its_parents_zip() {
    let f = Fixture::new();
    let dat = parent_and_clone_dat(&f);
    write_zip(
        &f.set_path("Fighter (World).zip"),
        &[("program.bin", b"program"), ("gfx.bin", b"graphics")],
    );
    write_zip(
        &f.set_path("Fighter (Japan).zip"),
        &[("text-jp.bin", b"japanese")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let clone = game_of(&report, "Fighter (Japan)");
    assert_eq!(clone.status, GameStatus::Complete);
    assert!(clone.available_elsewhere.is_empty());
    assert_eq!(status_of(&report, "Fighter (World)"), GameStatus::Complete);
}

#[test]
fn a_7z_in_a_source_set_is_one_opaque_file_whose_members_are_not_read() {
    let f = Fixture::new();
    let dat = f.dat(&[("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")])]);
    sevenz_fixtures::write_7z(
        &f.set_path("Pong (USA).7z"),
        &[("Pong (USA).a26", b"pong")],
        sevenz_fixtures::Method::Lzma2,
        true,
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let entries: Vec<_> = report
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.member.as_deref(), e.finding))
        .collect();
    assert_eq!(entries, [("Pong (USA).7z", None, Finding::Unmatched)]);
    assert_eq!(status_of(&report, "Pong (USA)"), GameStatus::Missing);
}

#[test]
fn an_audit_counts_every_payload_byte_it_reads_for_its_job_its_root_and_in_total() {
    let fx = Fixture::new();
    let loose = noise(1, 300_000);
    // Repeated, so it is stored in far fewer bytes than it holds.
    let member = noise(2, 1000).repeat(120);
    write_file(&fx.set_path("Loose.bin"), &loose);
    write_zip(&fx.set_path("Zipped.zip"), &[("Zipped.bin", &member)]);
    let dat = fx.dat(&[
        ("Loose", vec![rom("Loose.bin", &loose)]),
        ("Zipped", vec![rom("Zipped.bin", &member)]),
    ]);
    let meter = stage_select_engine::meter::Meter::default();
    let job = meter.start(
        7,
        stage_select_engine::Workers {
            readers: 2,
            hashers: 2,
        },
    );
    // Another Job reading elsewhere at the same time.
    meter
        .start(8, stage_select_engine::ONE_WORKER_EACH)
        .tally(None)
        .read(5)
        .unwrap();
    let options = stage_select_engine::Options {
        file: "test.dat".into(),
        confine: None,
        workers: stage_select_engine::Workers {
            readers: 2,
            hashers: 2,
        },
        pools: None,
        progress: None,
        evidence: stage_select_engine::AuditEvidence::Full,
        reads: None,
        tally: job.tally(Some("sets")),
        placed: &[],
        disks: None,
    };

    stage_select_engine::audit_with(&dat, fx.set.path(), &options).unwrap();

    // A loose file's bytes, and a ZIP member's as stored: not its directory or headers, nor what it decompresses to.
    let stored = zip::ZipArchive::new(std::fs::File::open(fx.set_path("Zipped.zip")).unwrap())
        .unwrap()
        .by_index(0)
        .unwrap()
        .compressed_size();
    assert!(stored < member.len() as u64 / 10);
    let payload = loose.len() as u64 + stored;
    assert_eq!(job.counted().read, payload);
    assert_eq!(job.counted().files_read, 2);
    assert_eq!(meter.root("sets").read, payload);
    assert_eq!(meter.total().read, payload + 5);
    assert_eq!(meter.total().written, 0, "an audit writes nothing");
}

#[test]
fn a_game_with_no_roms_is_nothing_to_check_and_in_no_other_count() {
    let f = Fixture::new();
    let dat = f.dat(&[
        ("Pong (USA)", vec![rom("Pong (USA).a26", b"pong")]),
        ("Device", vec![]),
    ]);

    let report = audit(&dat, f.set.path()).unwrap();

    assert_eq!(status_of(&report, "Device"), GameStatus::NothingToCheck);
    let games = &report.summary.games;
    assert_eq!(games.get(&GameStatus::NothingToCheck), Some(&1));
    assert_eq!(games.get(&GameStatus::Missing), Some(&1));
    assert_eq!(games.get(&GameStatus::Complete), Some(&0));
    assert_eq!(games.get(&GameStatus::Incomplete), Some(&0));
}

/// A synthetic ListXML of a ROM-less device, a machine of nodump ROMs, one of optional ROMs, and one of a Disk alone.
/// Its names and checksums are invented.
const NOTHING_TO_CHECK_LISTXML: &str = r#"<?xml version="1.0"?>
<mame build="0.289 (mame0289)" debug="no" mameconfig="10">
  <machine name="z80" isdevice="yes" runnable="no"><description>Zilog Z80</description></machine>
  <machine name="undumped">
    <description>Undumped</description>
    <rom name="pal.u1" size="260" status="nodump" region="plds" offset="0"/>
    <disk name="undumped-hdd" status="nodump" region="ide:0:hdd" index="0" writable="no"/>
  </machine>
  <machine name="extras">
    <description>Extras</description>
    <rom name="snd.u2" size="8" crc="5d000002" sha1="5d00000000000000000000000000000000000002" optional="yes" region="audio" offset="0"/>
  </machine>
  <machine name="hddonly">
    <description>Disk Only</description>
    <disk name="hddonly" sha1="d15c000000000000000000000000000000000003" region="ide:0:hdd" index="0" writable="no"/>
  </machine>
</mame>
"#;

#[test]
fn a_machine_of_only_nodump_or_optional_roms_is_nothing_to_check_and_a_disk_only_machine_is_missing()
 {
    let f = Fixture::new();
    let dat = f.dat_dir.path().join("nothing-to-check.xml");
    write_file(&dat, NOTHING_TO_CHECK_LISTXML.as_bytes());

    let report = audit(&dat, f.set.path()).unwrap();

    for game in ["z80", "undumped", "extras"] {
        assert_eq!(
            status_of(&report, game),
            GameStatus::NothingToCheck,
            "{game}"
        );
    }
    assert_eq!(status_of(&report, "hddonly"), GameStatus::Missing);
    assert_eq!(
        report.summary.games.get(&GameStatus::NothingToCheck),
        Some(&3)
    );
    assert_eq!(report.summary.games.get(&GameStatus::Missing), Some(&1));
}

/// A DAT, ListXML or else Logiqx, of `game`, which lists a good ROM, an 8-byte nodump ROM, a baddump ROM and an
/// optional ROM, and `half`, which lists a ROM and an optional ROM. Its names and payloads are invented.
fn dump_status_dat(f: &Fixture, listxml: bool) -> std::path::PathBuf {
    let with = |spec: RomSpec, attr: &str| rom_xml(&spec).replace("/>", &format!(" {attr}/>"));
    let body = format!(
        r#"<{game} name="game"><description>Game</description>
    {}
    <rom name="pal.u1" size="8" status="nodump"/>
    {}
    {}
  </{game}>
  <{game} name="half"><description>Half</description>
    {}
    {}
  </{game}>"#,
        rom_xml(&rom("good.6e", b"good-rom")),
        with(rom("bad.7f", b"bad-dump"), r#"status="baddump""#),
        with(rom("snd.u2", b"optional"), r#"optional="yes""#),
        rom_xml(&rom("half.a", b"half-rom")),
        with(rom("half.b", b"half-opt"), r#"optional="yes""#),
        game = if listxml { "machine" } else { "game" },
    );
    let (file, xml) = match listxml {
        true => (
            "mame.xml",
            format!(r#"<?xml version="1.0"?><mame build="0.289 (mame0289)">{body}</mame>"#),
        ),
        false => (
            "test.dat",
            format!(
                r#"<?xml version="1.0"?><datafile><header><name>Test - System</name></header>{body}</datafile>"#
            ),
        ),
    };
    let path = f.dat_dir.path().join(file);
    write_file(&path, xml.as_bytes());
    path
}

fn entry<'r>(
    report: &'r stage_select_engine::Report,
    member: &str,
) -> &'r stage_select_engine::Entry {
    report
        .entries
        .iter()
        .find(|e| e.member.as_deref().unwrap_or(&e.path) == member)
        .unwrap()
}

#[test]
fn a_payload_of_a_nodump_roms_size_matches_nothing_and_a_file_under_its_name_is_mismatched() {
    for listxml in [true, false] {
        let f = Fixture::new();
        let dat = dump_status_dat(&f, listxml);
        write_zip(
            &f.set_path("game.zip"),
            &[
                ("good.6e", b"good-rom"),
                ("bad.7f", b"bad-dump"),
                ("pal.u1", b"8 bytes!"),
            ],
        );
        write_file(&f.set_path("stray.bin"), b"8 bytes!");

        let report = audit(&dat, f.set.path()).unwrap();

        let pal = entry(&report, "pal.u1");
        assert_eq!(pal.finding, Finding::Mismatched, "listxml {listxml}");
        assert!(pal.roms.is_empty(), "listxml {listxml}");
        assert_eq!(pal.named_rom.as_ref().unwrap().name, "pal.u1");
        assert_eq!(pal.reason.as_deref(), Some("no good dump known"));
        let stray = entry(&report, "stray.bin");
        assert_eq!(stray.finding, Finding::Unmatched, "listxml {listxml}");
        assert_eq!(stray.reason, None);
        let game = report.games.iter().find(|g| g.name == "game").unwrap();
        assert_eq!(game.status, GameStatus::Complete, "listxml {listxml}");
        assert_eq!(game.not_dumped, ["pal.u1"]);
        assert_eq!(game.missing_roms, ["pal.u1", "snd.u2"]);
    }
}

#[test]
fn a_game_whose_only_absent_roms_are_optional_or_nodump_is_complete() {
    for listxml in [true, false] {
        let f = Fixture::new();
        let dat = dump_status_dat(&f, listxml);
        write_zip(
            &f.set_path("game.zip"),
            &[("good.6e", b"good-rom"), ("bad.7f", b"bad-dump")],
        );
        write_zip(&f.set_path("half.zip"), &[("half.b", b"half-opt")]);

        let report = audit(&dat, f.set.path()).unwrap();

        let game = report.games.iter().find(|g| g.name == "game").unwrap();
        assert_eq!(game.status, GameStatus::Complete, "listxml {listxml}");
        assert_eq!(game.optional_roms, ["snd.u2"]);
        // An optional ROM that is present doesn't make up for a needed one that is absent.
        assert_eq!(
            status_of(&report, "half"),
            GameStatus::Incomplete,
            "listxml {listxml}"
        );
        let games = &report.summary.games;
        assert_eq!(games.get(&GameStatus::Complete), Some(&1));
        assert_eq!(games.get(&GameStatus::Incomplete), Some(&1));
    }
}

#[test]
fn a_baddump_rom_is_verified_on_payload_evidence() {
    for listxml in [true, false] {
        let f = Fixture::new();
        let dat = dump_status_dat(&f, listxml);
        write_zip(
            &f.set_path("game.zip"),
            &[("good.6e", b"good-rom"), ("bad.7f", b"bad-dump")],
        );

        let report = audit(&dat, f.set.path()).unwrap();

        let bad = entry(&report, "bad.7f");
        assert_eq!(bad.finding, Finding::Matched, "listxml {listxml}");
        assert_eq!(
            bad.evidence.as_ref().unwrap().level,
            EvidenceLevel::Payload,
            "listxml {listxml}"
        );
        let game = report.games.iter().find(|g| g.name == "game").unwrap();
        assert_eq!(game.bad_dumps, ["bad.7f"]);
        assert_eq!(game.status, GameStatus::Complete);
    }
}

#[test]
fn a_file_under_a_name_two_games_list_is_mismatched_against_the_rom_of_the_game_holding_it() {
    let f = Fixture::new();
    let dat = f.dat_dir.path().join("mame.xml");
    let xml = format!(
        r#"<?xml version="1.0"?><mame build="0.289 (mame0289)">
  <machine name="first"><description>First</description>{}</machine>
  <machine name="second"><description>Second</description><rom name="pal.u1" size="8" status="nodump"/></machine>
</mame>"#,
        rom_xml(&rom("pal.u1", b"pal-good"))
    );
    write_file(&dat, xml.as_bytes());
    write_zip(&f.set_path("first.zip"), &[("pal.u1", b"8 bytes!")]);
    write_zip(&f.set_path("second.zip"), &[("pal.u1", b"8 bytes!")]);

    let report = audit(&dat, f.set.path()).unwrap();

    let named = |path: &str| {
        let e = report.entries.iter().find(|e| e.path == path).unwrap();
        assert_eq!(e.finding, Finding::Mismatched, "{path}");
        (
            e.named_rom.as_ref().unwrap().game.as_str(),
            e.reason.as_deref(),
        )
    };
    assert_eq!(named("first.zip"), ("first", None));
    assert_eq!(named("second.zip"), ("second", Some("no good dump known")));
}

#[test]
fn a_file_in_a_parents_zip_is_mismatched_against_the_parents_rom_before_a_clones() {
    let f = Fixture::new();
    let dat = f.dat_dir.path().join("mame.xml");
    // The clone comes first, and a parent's ZIP holds its clones' files too, so either Game's `pal.u1` could name it.
    let xml = format!(
        r#"<?xml version="1.0"?><mame build="0.289 (mame0289)">
  <machine name="clone" cloneof="parent" romof="parent"><description>Clone</description>{}</machine>
  <machine name="parent"><description>Parent</description>{}<rom name="pal.u1" size="8" status="nodump"/></machine>
</mame>"#,
        rom_xml(&rom("pal.u1", b"pal-good")),
        rom_xml(&rom("main.1", b"main-rom"))
    );
    write_file(&dat, xml.as_bytes());
    write_zip(
        &f.set_path("parent.zip"),
        &[("main.1", b"main-rom"), ("pal.u1", b"8 bytes!")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let pal = entry(&report, "pal.u1");
    assert_eq!(pal.finding, Finding::Mismatched);
    assert_eq!(pal.named_rom.as_ref().unwrap().game, "parent");
    assert_eq!(pal.reason.as_deref(), Some("no good dump known"));
}

#[test]
fn a_file_in_a_parents_zip_under_a_name_two_clones_list_is_mismatched_against_the_nodump_one() {
    let f = Fixture::new();
    let dat = f.dat_dir.path().join("mame.xml");
    let xml = format!(
        r#"<?xml version="1.0"?><mame build="0.289 (mame0289)">
  <machine name="dumped" cloneof="parent" romof="parent"><description>Dumped</description>{}</machine>
  <machine name="undumped" cloneof="parent" romof="parent"><description>Undumped</description><rom name="pal.u1" size="8" status="nodump"/></machine>
  <machine name="parent"><description>Parent</description>{}</machine>
</mame>"#,
        rom_xml(&rom("pal.u1", b"pal-good")),
        rom_xml(&rom("main.1", b"main-rom"))
    );
    write_file(&dat, xml.as_bytes());
    write_zip(
        &f.set_path("parent.zip"),
        &[("main.1", b"main-rom"), ("pal.u1", b"8 bytes!")],
    );

    let report = audit(&dat, f.set.path()).unwrap();

    let pal = entry(&report, "pal.u1");
    assert_eq!(pal.finding, Finding::Mismatched);
    assert_eq!(pal.named_rom.as_ref().unwrap().game, "undumped");
    assert_eq!(pal.reason.as_deref(), Some("no good dump known"));
}
