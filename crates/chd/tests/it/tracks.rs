//! The tracks Stage Select takes from a CHD are the ones chdman gives back, byte for byte: `chdman extractcd -sb` for a
//! CD or a GD-ROM, of data and audio tracks with and without their pregaps in the file, and `chdman extractdvd` for a
//! DVD. A CHD whose metadata lists more frames than its data holds, or whose hunk is damaged, gives back none.

use std::fs::File;
use std::path::{Path, PathBuf};

use stage_select_chd::cd::{Given, Layout, extract, toc};
use stage_select_chd::{Failure, read_header};

use crate::{chdman, noise, run};

/// The tracks Stage Select takes from the CHD at `path`, and their layout: a CD's as a cue sheet of one file a track,
/// or a DVD's image.
fn ours(path: &Path, dvd: bool) -> Result<(Vec<Given>, Vec<Vec<u8>>), Failure> {
    let file = File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    let layout = match dvd {
        true => Layout::image(&header),
        false => Layout::cue_bin(&toc(&file, &header).unwrap()).unwrap(),
    };
    let given = layout.tracks.clone();
    let mut tracks = vec![Vec::new(); given.len()];
    let mut expanded = 0;
    extract(
        &file,
        &header,
        layout,
        &|| false,
        &mut |n| expanded += n,
        &mut |i, bytes| {
            tracks[i].extend_from_slice(bytes);
            Ok(())
        },
    )?;
    assert_eq!(
        expanded, header.logical_bytes,
        "every logical byte is expanded"
    );
    for (track, bytes) in given.iter().zip(&tracks) {
        assert_eq!(track.bytes, bytes.len() as u64, "track {}", track.number);
    }
    Ok((given, tracks))
}

/// Track `n`'s bytes: noise, zeros and a repeated pattern, so that chdman's CD codecs each have something to do.
fn track(n: u64, frames: usize) -> Vec<u8> {
    (0..frames)
        .flat_map(|i| match i % 3 {
            0 => noise(n * 1000 + i as u64, 2352),
            1 => vec![0; 2352],
            _ => vec![n as u8; 2352],
        })
        .collect()
}

/// Writes a disc of tracks of `frames` each, as `t1.bin` onwards, and its cue sheet `cue` as `disc.cue`, in `dir`.
fn disc(dir: &Path, frames: &[usize], cue: &str) {
    for (i, &f) in frames.iter().enumerate() {
        std::fs::write(dir.join(format!("t{}.bin", i + 1)), track(i as u64 + 1, f)).unwrap();
    }
    std::fs::write(dir.join("disc.cue"), cue).unwrap();
}

/// The files `chdman extractcd -sb` gives back of `chd` in `dir`, in track order.
fn chdmans_tracks(chdman: &Path, dir: &Path, chd: &str, n: usize) -> Vec<Vec<u8>> {
    let out = dir.join("x");
    std::fs::create_dir(&out).unwrap();
    run(
        chdman,
        dir,
        &[
            "extractcd",
            "-i",
            chd,
            "-o",
            "x/x.cue",
            "-ob",
            "x/t%t.bin",
            "-sb",
        ],
    );
    let found = std::fs::read_dir(&out).unwrap().count();
    assert_eq!(found, n + 1, "a file a track, and the cue sheet");
    (1..=n)
        .map(|t| std::fs::read(out.join(format!("t{t}.bin"))).unwrap())
        .collect()
}

/// Makes `disc.chd` of the disc in `dir` with chdman, and asserts our tracks are the ones chdman gives back, and the
/// ones it was made of; returns our layout.
fn cd_case(dir: &Path, frames: &[usize]) -> Option<Vec<Given>> {
    let chdman = chdman()?;
    run(
        &chdman,
        dir,
        &["createcd", "-i", "disc.cue", "-o", "disc.chd"],
    );
    let (given, tracks) = ours(&dir.join("disc.chd"), false).unwrap();
    let theirs = chdmans_tracks(&chdman, dir, "disc.chd", frames.len());
    for (n, (ours, theirs)) in tracks.iter().zip(&theirs).enumerate() {
        assert!(ours == theirs, "track {} differs from chdman's", n + 1);
        let made = std::fs::read(dir.join(format!("t{}.bin", n + 1))).unwrap();
        assert!(
            *ours == made,
            "track {} isn't the one it was made of",
            n + 1
        );
    }
    Some(given)
}

fn given(
    number: u32,
    mode: &'static str,
    index00: Option<u32>,
    index01: u32,
    gaps: (Option<u32>, Option<u32>),
    frames: u64,
) -> Given {
    Given {
        number,
        mode,
        index00,
        index01,
        pregap: gaps.0,
        postgap: gaps.1,
        bytes: frames * 2352,
    }
}

#[test]
fn a_cds_data_and_audio_tracks_with_their_pregaps_are_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    // Sizes that aren't multiples of the four frames chdman pads each track to.
    let frames = [301, 227, 150, 77];
    disc(
        dir.path(),
        &frames,
        "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
         FILE \"t3.bin\" BINARY\n  TRACK 03 AUDIO\n    PREGAP 00:02:00\n    INDEX 01 00:00:00\n    POSTGAP 00:01:00\n\
         FILE \"t4.bin\" BINARY\n  TRACK 04 MODE2/2352\n    INDEX 00 00:00:00\n    INDEX 01 00:00:30\n",
    );
    let Some(layout) = cd_case(dir.path(), &frames) else {
        return;
    };
    assert_eq!(
        layout,
        [
            given(1, "MODE1/2352", None, 0, (None, None), 301),
            given(2, "AUDIO", Some(0), 150, (None, None), 227),
            given(3, "AUDIO", None, 0, (Some(150), Some(75)), 150),
            given(4, "MODE2/2352", Some(0), 30, (None, None), 77),
        ]
    );
}

#[test]
fn a_gd_roms_tracks_with_the_pregaps_moved_back_are_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    let frames = [300, 225, 500, 301];
    disc(
        dir.path(),
        &frames,
        "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
         REM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t4.bin\" BINARY\n  TRACK 04 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
    );
    let Some(layout) = cd_case(dir.path(), &frames) else {
        return;
    };
    assert_eq!(
        layout,
        [
            given(1, "MODE1/2352", None, 0, (None, None), 300),
            given(2, "AUDIO", Some(0), 150, (None, None), 225),
            given(3, "MODE1/2352", None, 0, (None, None), 500),
            given(4, "AUDIO", Some(0), 150, (None, None), 301),
        ]
    );
}

#[test]
fn a_gd_rom_ending_in_a_data_track_gives_it_its_longer_pregap_as_chdman_does() {
    let dir = tempfile::tempdir().unwrap();
    let frames = [300, 225, 500, 230, 400];
    disc(
        dir.path(),
        &frames,
        "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
         REM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t4.bin\" BINARY\n  TRACK 04 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
         FILE \"t5.bin\" BINARY\n  TRACK 05 MODE1/2352\n    INDEX 00 00:00:00\n    INDEX 01 00:03:00\n",
    );
    let Some(layout) = cd_case(dir.path(), &frames) else {
        return;
    };
    assert_eq!(
        layout[4],
        given(5, "MODE1/2352", Some(0), 225, (None, None), 400)
    );
}

#[test]
fn a_dvds_image_is_chdmans() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let image: Vec<u8> = (0..700)
        .flat_map(|i| match i % 2 {
            0 => noise(i, 2048),
            _ => vec![0; 2048],
        })
        .collect();
    std::fs::write(dir.path().join("dvd.iso"), &image).unwrap();
    run(
        &chdman,
        dir.path(),
        &["createdvd", "-i", "dvd.iso", "-o", "dvd.chd"],
    );
    run(
        &chdman,
        dir.path(),
        &["extractdvd", "-i", "dvd.chd", "-o", "back.iso"],
    );
    let (_, tracks) = ours(&dir.path().join("dvd.chd"), true).unwrap();
    assert!(tracks == [std::fs::read(dir.path().join("back.iso")).unwrap()]);
    assert!(tracks[0] == image);
}

/// A chdman-made CD's CHD in `dir`, of two tracks: its path.
fn two_track_cd(chdman: &Path, dir: &Path) -> PathBuf {
    disc(
        dir,
        &[300, 200],
        "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n",
    );
    run(
        chdman,
        dir,
        &["createcd", "-i", "disc.cue", "-o", "disc.chd"],
    );
    dir.join("disc.chd")
}

#[test]
fn a_cd_whose_metadata_lists_more_frames_than_its_data_holds_gives_back_nothing() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = two_track_cd(&chdman, dir.path());
    let mut bytes = std::fs::read(&path).unwrap();
    let at = bytes.windows(10).position(|w| w == b"FRAMES:200").unwrap();
    bytes[at..at + 10].copy_from_slice(b"FRAMES:900");
    std::fs::write(&path, &bytes).unwrap();
    let err = ours(&path, false).unwrap_err();
    assert!(
        matches!(&err, Failure::Damaged(why) if why.contains("more frames than its data holds")),
        "{err:?}"
    );
}

#[test]
fn a_cd_with_a_damaged_hunk_gives_back_nothing() {
    let Some(chdman) = chdman() else { return };
    let dir = tempfile::tempdir().unwrap();
    let path = two_track_cd(&chdman, dir.path());
    let mut bytes = std::fs::read(&path).unwrap();
    // Stored hunks follow the header and its metadata; a version 5 map is at the end.
    for b in &mut bytes[4096..4128] {
        *b ^= 0x5a;
    }
    std::fs::write(&path, &bytes).unwrap();
    let err = ours(&path, false).unwrap_err();
    assert!(matches!(err, Failure::Damaged(_)), "{err:?}");
}

#[test]
fn a_cd_whose_last_hunk_holds_fewer_frames_than_a_hunk_gives_back_every_track() {
    let dir = tempfile::tempdir().unwrap();
    // 500 frames, a multiple of four but not of the eight a hunk holds: the last hunk is cut short.
    let frames = [300, 200];
    disc(
        dir.path(),
        &frames,
        "FILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n",
    );
    cd_case(dir.path(), &frames);
}

/// Makes `disc.chd` of the GD-ROM `disc.gdi` in `dir` with chdman, and asserts our tracks are the ones chdman gives
/// back.
fn gdi_case(dir: &Path, gdi: &str, files: &[(&str, usize)]) {
    let Some(chdman) = chdman() else { return };
    for (i, (name, frames)) in files.iter().enumerate() {
        std::fs::write(dir.join(name), track(i as u64 + 1, *frames)).unwrap();
    }
    std::fs::write(dir.join("disc.gdi"), gdi).unwrap();
    run(
        &chdman,
        dir,
        &["createcd", "-i", "disc.gdi", "-o", "disc.chd"],
    );
    let (_, tracks) = ours(&dir.join("disc.chd"), false).unwrap();
    let theirs = chdmans_tracks(&chdman, dir, "disc.chd", files.len());
    for (n, (ours, theirs)) in tracks.iter().zip(&theirs).enumerate() {
        assert!(ours == theirs, "track {} differs from chdman's", n + 1);
    }
}

#[test]
fn a_gd_rom_made_from_a_gdi_without_its_pregaps_is_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    gdi_case(
        dir.path(),
        "3\n1 0 4 2352 t1.bin 0\n2 450 0 2352 t2.raw 0\n3 45000 4 2352 t3.bin 0\n",
        &[("t1.bin", 300), ("t2.raw", 225), ("t3.bin", 500)],
    );
}

#[test]
fn a_gd_rom_from_a_gdi_with_two_data_tracks_in_its_high_density_area_is_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    gdi_case(
        dir.path(),
        "4\n1 0 4 2352 t1.bin 0\n2 450 0 2352 t2.raw 0\n3 45000 4 2352 t3.bin 0\n4 45725 4 2352 t4.bin 0\n",
        &[
            ("t1.bin", 300),
            ("t2.raw", 225),
            ("t3.bin", 500),
            ("t4.bin", 400),
        ],
    );
}

#[test]
fn a_gd_rom_with_two_data_tracks_in_its_high_density_area_is_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    let frames = [300, 225, 500, 400];
    disc(
        dir.path(),
        &frames,
        "REM SINGLE-DENSITY AREA\nFILE \"t1.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t2.bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 00 00:00:00\n    INDEX 01 00:02:00\n\
         REM HIGH-DENSITY AREA\nFILE \"t3.bin\" BINARY\n  TRACK 03 MODE1/2352\n    INDEX 01 00:00:00\n\
         FILE \"t4.bin\" BINARY\n  TRACK 04 MODE1/2352\n    INDEX 00 00:00:00\n    INDEX 01 00:03:00\n",
    );
    cd_case(dir.path(), &frames);
}

#[test]
fn a_gd_rom_from_a_gdi_ending_in_a_data_track_after_audio_is_chdmans() {
    let dir = tempfile::tempdir().unwrap();
    gdi_case(
        dir.path(),
        "5\n1 0 4 2352 t1.bin 0\n2 450 0 2352 t2.raw 0\n3 45000 4 2352 t3.bin 0\n4 45650 0 2352 t4.raw 0\n\
         5 46025 4 2352 t5.bin 0\n",
        &[
            ("t1.bin", 300),
            ("t2.raw", 225),
            ("t3.bin", 500),
            ("t4.raw", 225),
            ("t5.bin", 400),
        ],
    );
}
