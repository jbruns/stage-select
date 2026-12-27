//! The CHDs Stage Select makes are the ones chdman makes (ADR 0035's second stage). For each layout it makes, of
//! synthetic discs: the header SHA-1 and the raw SHA-1 are those `chdman createcd` or `createdvd` gives the same input,
//! `chdman verify` passes it, and `chdman extractcd -sb` or `extractdvd` gives back every original file byte for byte.
//! Without chdman, outside CI, Stage Select's own reader checks the last two.
//!
//! Each case exercises a part of the layout the maker ports from chdman: an audio track's pregap held in its file, a
//! PREGAP and a POSTGAP line, an INDEX 01 past the start of its file with no INDEX 00, a later index, a CD-Extra's
//! sessions, Mode 2 sectors under each name a cue sheet gives them, a GD-ROM's pregaps moved back and its
//! single-density area padded, and a DVD whose last hunk is half full. Respelt cue sheets pin the words chdman
//! reads: quotes, spaces and line ends it reads alike, and remarks it takes for a GD-ROM's, or doesn't, by how they
//! are spelt. Track lengths are odd, never a multiple of the
//! four frames chdman pads each track to.

use std::fs::File;
use std::num::NonZeroUsize;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use stage_select_chd::cd::{Layout, extract, toc};
use stage_select_chd::make::{self, Disc, Sheet};
use stage_select_chd::read_header;
use stage_select_test_fixtures::disc::{self, Data, Track, track};

use crate::{assert_verifies, chdman, chdman_verifies, header, run};

/// A synthetic disc: its name, and its tracks, or a DVD's sectors.
enum Case {
    Cd(&'static str, Vec<Track>),
    /// A disc whose cue sheet is respelt: the same tokens to chdman, or tokens chdman reads otherwise.
    Spelt(&'static str, Vec<Track>, fn(&str) -> String),
    Dvd(&'static str, usize),
}

/// Redump's GD-ROM of three tracks: a single-density area of data and audio, and a high-density area of data.
fn gd3() -> Vec<Track> {
    use Data::*;
    vec![
        Track {
            ahead: "REM SINGLE-DENSITY AREA\n",
            ..track("MODE1/2352", Mode1, 300)
        },
        track("AUDIO", Audio, 225).pregap(150),
        Track {
            ahead: "REM HIGH-DENSITY AREA\n",
            ..track("MODE1/2352", Mode1, 1003)
        },
    ]
}

/// The commonest CD: a data track, then songs whose files hold their pregaps.
fn songs() -> Vec<Track> {
    use Data::*;
    vec![
        track("MODE1/2352", Mode1, 301),
        track("AUDIO", Audio, 205).pregap(150),
        track("AUDIO", Audio, 135).pregap(150),
        track("AUDIO", Audio, 163).pregap(150),
    ]
}

fn cases() -> Vec<Case> {
    use Data::*;
    vec![
        // Redump's commonest: a data track, then songs whose files hold their pregaps.
        Case::Cd("cd", songs()),
        // A PREGAP line with an INDEX 00, before it and after the INDEX 01, and after an INDEX 01 alone: chdman keeps
        // the last pregap it reads, stored in the file if an INDEX 00 came first.
        Case::Cd(
            "pregapindex",
            vec![
                track("MODE1/2352", Mode1, 301),
                Track {
                    after_track: "    PREGAP 00:01:00\n",
                    ..track("AUDIO", Audio, 205).pregap(150)
                },
                Track {
                    after_index: "    PREGAP 00:01:00\n",
                    ..track("AUDIO", Audio, 135).pregap(150)
                },
                Track {
                    after_index: "    PREGAP 00:00:30\n",
                    ..track("MODE1/2352", Mode1, 99)
                },
            ],
        ),
        // Indexes out of the usual order: later indexes reversed, an INDEX 00 after the INDEX 01, two INDEX 00s, an
        // index before the INDEX 01 and two INDEX 01s, and an INDEX 00 past the start of its file.
        Case::Cd(
            "orders",
            vec![
                Track {
                    after_index: "    INDEX 03 00:00:20\n    INDEX 02 00:00:10\n",
                    ..track("MODE1/2352", Mode1, 301)
                },
                Track {
                    before: 150,
                    after_index: "    INDEX 00 00:00:00\n",
                    ..track("AUDIO", Audio, 205)
                },
                Track {
                    after_track: "    INDEX 00 00:00:10\n",
                    ..track("AUDIO", Audio, 135).pregap(150)
                },
                Track {
                    before: 150,
                    after_track: "    INDEX 02 00:00:05\n",
                    after_index: "    INDEX 01 00:02:10\n",
                    ..track("AUDIO", Audio, 163)
                },
                Track {
                    before: 30,
                    after_track: "    INDEX 00 00:00:10\n",
                    ..track("MODE2/2352", Mode2, 77)
                },
            ],
        ),
        // Commands in lower or mixed case, which chdman passes over as it does any line it doesn't know.
        Case::Cd(
            "lower",
            vec![
                Track {
                    after_index: "    postgap 00:02:00\n    flags DCP\n",
                    ..track("MODE1/2352", Mode1, 301)
                },
                Track {
                    before: 150,
                    after_track: "    index 00 00:00:00\n    pregap 00:01:00\n",
                    ..track("AUDIO", Audio, 205)
                },
                Track {
                    ahead: "rem SESSION 02\n",
                    after_index: "    Index 02 00:00:10\n",
                    ..track("AUDIO", Audio, 135).pregap(150)
                },
            ],
        ),
        // Lines chdman passes over, whose words no other reader may read either: a known command in mixed case with
        // words that aren't a position.
        Case::Cd(
            "ignored",
            vec![
                Track {
                    after_index: "iNdEx 00 ignored\n    Pregap soon\n",
                    ..track("AUDIO", Audio, 301)
                },
                Track {
                    after_track: "    index 01 later\n    PostGap none\n",
                    after_index: "    Index 00 00:00:99\n    fLaGs anything\n",
                    ..track("AUDIO", Audio, 205).pregap(150)
                },
            ],
        ),
        // Tracks after the first with no pregap: songs run straight on, and data after a song.
        Case::Cd(
            "nogap",
            vec![
                track("AUDIO", Audio, 211),
                track("AUDIO", Audio, 157),
                track("AUDIO", Audio, 123).pregap(150),
                track("MODE1/2352", Mode1, 205),
            ],
        ),
        // The same, its words spelt as chdman reads them alike: quoted and single-quoted commands and types, tabs,
        // vertical tabs and form feeds between words, and lines ending in a carriage return.
        Case::Spelt("spelt", songs(), |cue| {
            cue.replace("FILE ", "\"FILE\"\t")
                .replace("  TRACK", "\x0c'TRACK'")
                .replace(" AUDIO", " \"AUDIO\"")
                .replace("INDEX 01", "\"INDEX\"\x0b01")
                .replace('\n', "\r\n")
        }),
        // The gaps a cue sheet can give: a POSTGAP, a PREGAP line, a short pregap with a POSTGAP, an INDEX 01 past
        // the start of a file with no INDEX 00, a later index, a track's FLAGS, which a CHD doesn't keep, and Mode 2
        // data after audio, with its pregap held.
        Case::Cd(
            "gaps",
            vec![
                Track {
                    after_index: "    POSTGAP 00:02:00\n",
                    ..track("MODE1/2352", Mode1, 301)
                },
                Track {
                    after_track: "    PREGAP 00:02:00\n",
                    ..track("AUDIO", Audio, 123)
                },
                Track {
                    after_index: "    POSTGAP 00:01:00\n",
                    ..track("AUDIO", Audio, 101).pregap(105)
                },
                Track {
                    before: 37,
                    after_track: "    FLAGS DCP PRE\n",
                    after_index: "    INDEX 02 00:01:00\n",
                    ..track("AUDIO", Audio, 99)
                },
                track("MODE2/2352", Mode2, 77).pregap(150),
            ],
        ),
        // CD-Extra as Redump writes it: songs in the first session, a data track in the second.
        Case::Cd(
            "extra",
            vec![
                Track {
                    ahead: "REM SESSION 01\n",
                    ..track("AUDIO", Audio, 201)
                },
                track("AUDIO", Audio, 153).pregap(150),
                Track {
                    ahead: "REM LEAD-OUT 01:30:00\nREM SESSION 02\nREM LEAD-IN 01:00:00\nREM PREGAP 00:02:00\n",
                    ..track("MODE2/2352", Mode2, 301)
                },
            ],
        ),
        // The same, its session remarks quoted: chdman reads each from the line past its first word.
        Case::Spelt(
            "extraquoted",
            vec![
                Track {
                    ahead: "\"REM\" SESSION 01\n",
                    ..track("AUDIO", Audio, 201)
                },
                track("AUDIO", Audio, 153).pregap(150),
                Track {
                    ahead: "'REM' LEAD-OUT 01:30:00\n\"REM\"\tSESSION 02\n\"REM\" LEAD-IN 01:00:00\n\
                            \"REM\" PREGAP 00:02:00\n",
                    ..track("MODE2/2352", Mode2, 301)
                },
            ],
            str::to_owned,
        ),
        // Mode 2 under each name: a PlayStation's, a CD-i's, and the names chdman's own cue sheets use; and a Mode 1
        // track after it whose file holds its pregap.
        Case::Cd(
            "mode2",
            vec![
                track("MODE2/2352", Mode2, 503),
                track("CDI/2352", Mode2, 101).pregap(150),
                track("MODE2_RAW", Mode2, 99),
                track("MODE1_RAW", Mode1, 97).pregap(150),
                track("AUDIO", Audio, 103).pregap(150),
            ],
        ),
        // Redump's GD-ROM: a single-density area of data and audio, and a high-density area of data.
        Case::Cd("gd3", gd3()),
        // chdman reads a remark's words from the line itself after its first word, whatever quotes that word: these
        // name both density areas, so they are a GD-ROM's.
        Case::Spelt("gdquoted", gd3(), |cue| {
            cue.replace("REM SINGLE-DENSITY", "\"REM\" SINGLE-DENSITY")
                .replace("REM HIGH-DENSITY", "\x0b'REM'\t \x0cHIGH-DENSITY")
        }),
        // And these don't, so they are a CD's: a quoted area, an area with a tab inside it, and a quote never closed,
        // which takes the rest of the line into the first word.
        Case::Spelt("gdunquoted", gd3(), |cue| {
            cue.replace("REM SINGLE-DENSITY AREA", "REM \"SINGLE-DENSITY AREA\"")
        }),
        Case::Spelt("gdtab", gd3(), |cue| {
            cue.replace("HIGH-DENSITY AREA", "HIGH-DENSITY\tAREA")
        }),
        Case::Spelt("gdopen", gd3(), |cue| {
            cue.replace("REM HIGH-DENSITY AREA", "\"REM HIGH-DENSITY AREA")
        }),
        // A GD-ROM of three single-density tracks, and a high-density area of two data tracks, the last with its
        // three-second pregap.
        Case::Cd(
            "gd6",
            vec![
                Track {
                    ahead: "REM SINGLE-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 300)
                },
                track("AUDIO", Audio, 225).pregap(150),
                track("AUDIO", Audio, 177).pregap(150),
                Track {
                    ahead: "REM HIGH-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 601)
                },
                track("MODE1/2352", Mode1, 403).pregap(225),
            ],
        ),
        // A GD-ROM whose tracks with a pregap also have a PREGAP line of no length before their indexes, which leaves
        // chdman's reading as it was.
        Case::Cd(
            "gdzero",
            vec![
                Track {
                    ahead: "REM SINGLE-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 300)
                },
                Track {
                    after_track: "    PREGAP 00:00:00\n",
                    ..track("AUDIO", Audio, 228).pregap(150)
                },
                Track {
                    ahead: "REM HIGH-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 501)
                },
                Track {
                    after_track: "    PREGAP 00:00:00\n",
                    ..track("MODE1/2352", Mode1, 403).pregap(225)
                },
            ],
        ),
        // A GD-ROM whose high-density area ends in audio.
        Case::Cd(
            "gd4",
            vec![
                Track {
                    ahead: "REM SINGLE-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 300)
                },
                track("AUDIO", Audio, 225).pregap(150),
                Track {
                    ahead: "REM HIGH-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 501)
                },
                track("AUDIO", Audio, 251).pregap(150),
            ],
        ),
        // A GD-ROM whose high-density area is data, audio, and data with a three-second pregap.
        Case::Cd(
            "gd5",
            vec![
                Track {
                    ahead: "REM SINGLE-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 300)
                },
                track("AUDIO", Audio, 225).pregap(150),
                Track {
                    ahead: "REM HIGH-DENSITY AREA\n",
                    ..track("MODE1/2352", Mode1, 501)
                },
                track("AUDIO", Audio, 151).pregap(150),
                track("MODE1/2352", Mode1, 403).pregap(225),
            ],
        ),
        // A DVD whose last hunk holds one sector of two.
        Case::Dvd("dvd", 1023),
    ]
}

/// Writes `case` into `dir`, returning the name of its cue sheet or image, and its tracks' or image's files in order.
fn write(case: &Case, dir: &Path) -> (String, Vec<PathBuf>) {
    match case {
        Case::Cd(name, tracks) | Case::Spelt(name, tracks, _) => {
            let cue = disc::cd(dir, name, tracks, name.len() as u64);
            if let Case::Spelt(_, _, respell) = case {
                std::fs::write(dir.join(format!("{name}.cue")), respell(&cue)).unwrap();
            }
            let files = (1..=tracks.len())
                .map(|n| dir.join(format!("{name} (Track {n}).bin")))
                .collect();
            (format!("{name}.cue"), files)
        }
        Case::Dvd(name, sectors) => {
            let iso = dir.join(format!("{name}.iso"));
            std::fs::write(&iso, disc::dvd(*sectors, 99)).unwrap();
            (format!("{name}.iso"), vec![iso])
        }
    }
}

/// Makes the CHD of the disc whose cue sheet or image is `main`, in `dir`, at `out`, on `threads` threads; returns the
/// disc.
pub fn ours(dir: &Path, main: &str, out: &Path, threads: usize) -> Disc {
    let disc = match main.ends_with(".iso") {
        true => Disc::dvd(std::fs::metadata(dir.join(main)).unwrap().len()).unwrap(),
        false => Disc::Cd(
            Sheet::parse(&std::fs::read(dir.join(main)).unwrap(), &mut |name| {
                std::fs::metadata(dir.join(name)).map(|m| m.len())
            })
            .unwrap(),
        ),
    };
    let files: Vec<File> = match &disc {
        Disc::Dvd { .. } => vec![File::open(dir.join(main)).unwrap()],
        Disc::Cd(_) => disc
            .files()
            .iter()
            .map(|f| File::open(dir.join(f)).unwrap())
            .collect(),
    };
    let mut read = 0;
    let made = make::make(
        &disc,
        &mut |i, at, buf| files[i].read_exact_at(buf, at),
        File::create(out).unwrap(),
        NonZeroUsize::new(threads).unwrap(),
        &|| false,
        &mut |n| read += n,
    )
    .unwrap();
    assert_eq!(read, made.hunks * u64::from(disc.hunk_bytes()));
    disc
}

/// What Stage Select's reader gives back of the CHD at `path`, file by file: a CD's tracks or a DVD's image, every
/// other byte of its data checked to be zero, as the maker writes subcode and padding.
fn given_back(path: &Path, dvd: bool) -> Vec<Vec<u8>> {
    let file = File::open(path).unwrap();
    let header = read_header(&file).unwrap();
    let layout = match dvd {
        true => Layout::image(&header),
        false => Layout::cue_bin(&toc(&file, &header).unwrap()).unwrap(),
    };
    let layout = layout.bare();
    let mut tracks = vec![Vec::new(); layout.tracks.len()];
    extract(
        &file,
        &header,
        layout,
        &|| false,
        &mut |_| {},
        &mut |i, bytes| {
            tracks[i].extend_from_slice(bytes);
            Ok(())
        },
    )
    .unwrap();
    tracks
}

/// What `chdman info -v` says of the CHD at `path` after its header lines: its metadata.
fn metadata(chdman: &Path, path: &Path) -> String {
    let info = run(
        chdman,
        path.parent().unwrap(),
        &["info", "-v", "-i", path.to_str().unwrap()],
    );
    info.lines()
        .skip_while(|l| !l.starts_with("Metadata"))
        .take_while(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What chdman gives back of the CHD at `path`, file by file, extracted into `dir`.
fn chdman_gives_back(chdman: &Path, path: &Path, dir: &Path, dvd: bool) -> Vec<Vec<u8>> {
    std::fs::create_dir(dir).unwrap();
    let chd = path.to_str().unwrap();
    if dvd {
        run(chdman, dir, &["extractdvd", "-i", chd, "-o", "x.iso"]);
        return vec![std::fs::read(dir.join("x.iso")).unwrap()];
    }
    run(
        chdman,
        dir,
        &[
            "extractcd",
            "-i",
            chd,
            "-o",
            "x.cue",
            "-ob",
            "t%02t.bin",
            "-sb",
        ],
    );
    (1..)
        .map(|n| dir.join(format!("t{n:02}.bin")))
        .take_while(|p| p.exists())
        .map(|p| std::fs::read(p).unwrap())
        .collect()
}

#[test]
fn every_layout_made_is_chdmans_by_its_sha1s_verify_and_extraction() {
    let chdman = chdman();
    for case in cases() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        std::fs::create_dir(&input).unwrap();
        let (main, files) = write(&case, &input);
        let dvd = matches!(case, Case::Dvd(..));
        let originals: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
        let made = dir.path().join("ours.chd");
        let disc = ours(&input, &main, &made, 2);
        let header = assert_verifies(&made);
        let opened = File::open(&made).unwrap();
        assert_eq!(
            stage_select_chd::cd::metadata(&opened, &read_header(&opened).unwrap()),
            Ok(disc.metadata()),
            "{main}: the CHD holds the metadata the maker says it writes"
        );
        assert_eq!(header.logical_bytes, disc.logical_bytes(), "{main}");
        assert_eq!(header.parent_sha1, None, "{main}: no parent");
        assert!(
            given_back(&made, dvd) == originals,
            "{main}: Stage Select's reader gives back the original files"
        );
        let Some(chdman) = &chdman else { continue };
        let theirs = dir.path().join("chdman.chd");
        let verb = if dvd { "createdvd" } else { "createcd" };
        run(
            chdman,
            &input,
            &[
                verb,
                "-i",
                &main,
                "-o",
                theirs.to_str().unwrap(),
                "-np",
                "1",
            ],
        );
        let (ours_h, theirs_h) = (header, crate::header(&theirs));
        assert_eq!(
            ours_h.sha1, theirs_h.sha1,
            "{main}: the header SHA-1 is chdman's"
        );
        assert_eq!(
            ours_h.raw_sha1, theirs_h.raw_sha1,
            "{main}: the raw SHA-1 is chdman's"
        );
        assert_eq!(
            (ours_h.logical_bytes, ours_h.hunk_bytes, ours_h.unit_bytes),
            (
                theirs_h.logical_bytes,
                theirs_h.hunk_bytes,
                theirs_h.unit_bytes
            ),
            "{main}"
        );
        assert_eq!(
            metadata(chdman, &made),
            metadata(chdman, &theirs),
            "{main}: chdman's metadata"
        );
        assert!(chdman_verifies(chdman, &made), "{main}: chdman verifies it");
        assert!(
            chdman_gives_back(chdman, &made, &dir.path().join("x"), dvd) == originals,
            "{main}: chdman gives back the original files"
        );
    }
}

#[test]
fn a_chd_made_on_one_thread_or_several_holds_the_same() {
    let case = &cases()[1];
    let dir = tempfile::tempdir().unwrap();
    let (main, _) = write(case, dir.path());
    let (one, four) = (dir.path().join("one.chd"), dir.path().join("four.chd"));
    ours(dir.path(), &main, &one, 1);
    ours(dir.path(), &main, &four, 4);
    assert_eq!(header(&one).sha1, header(&four).sha1);
    assert_verifies(&four);
}
