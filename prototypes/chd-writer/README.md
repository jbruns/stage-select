# chd-writer: throwaway prototype for #519

This crate is not part of the Stage Select workspace and is never merged. It answers one question: can chd-rs's
writer, with our own CD, GD-ROM and DVD layout on top, replace `chdman createcd` and `createdvd` in a Build?

## Design

- **chd-rs 0.4.0, as published and pinned** (`=0.4.0`, `default-features = false`, `features = ["std", "encode"]`).
  The lock has no `-sys` crate. The prototype uses only `ChdWriter`, `ChdWriteOptions::cd()` / `dvd()` (chdman's
  default codecs and hunk sizes: `cdlz, cdzl, cdfl` at 8 frames of 2,448 bytes; `lzma, zlib, huff, flac` at 4,096
  bytes), `compressor()` / `write_compressed_hunk()` for threads, and `add_metadata`. Nothing in chd-rs is changed.
  chd-rs has no cue-sheet or track code in the library, so the whole layout is ours.
- **The layout is a port of chdman 0.289**, `src/lib/util/cdrom.cpp` and `src/tools/chdman.cpp` at tag `mame0289`:
  - `parse_cue`: tracks, `INDEX 00` pregaps stored in the file, `PREGAP` and `POSTGAP` directives, single-bin and
    one-file-a-track sheets, multisession `REM SESSION` / `LEAD-IN` / `LEAD-OUT` / `PREGAP`, and Redump's GD-ROM
    sheet (`REM SINGLE-DENSITY AREA` / `REM HIGH-DENSITY AREA`). For a GD-ROM, each pregap moves to the end of the
    track before it (`splitframes`), and the last single-density track is padded to LBA 45,000 (`padframes`). WAVE
    files are not ported.
  - `createcd`: each track padded to a 4-frame boundary (`extraframes`); logical size is the padded frame count
    times 2,448.
  - `chd_cd_compressor::read_data`: each frame read at its source offset, split frames taken from the start of the
    next track's file, pad frames left as zeroes, audio byte-swapped to big-endian.
  - `write_metadata`: `CHT2` text for a CD (`PGTYPE` prefixed with `V` when the pregap is stored), `CHGD` for a
    GD-ROM, each a NUL-terminated string with the checksum flag. A DVD gets a `DVD ` tag of one NUL byte.
- **Threads**: `--threads N` reads 16·N hunks, compresses them on N threads, each with its own `HunkCompressor`,
  then writes them in order. The writer checks again for duplicate hunks.
- **Prints** the parsed tracks, the metadata, and at the end the time and peak RSS (`VmHWM`).

## Run

```sh
prototypes/chd-writer/run.sh                    # every case (about an hour; needs Docker and ~40 GB on its volume)
prototypes/chd-writer/run.sh gd-5 dvd::0         # CASE[:SCALE[:THREADS]], THREADS 0 = every core
KEEP=1 prototypes/chd-writer/run.sh cd-gaps     # keep the inputs and extractions on the p519-work volume
```

`run.sh` builds the repository's pinned chdman from the Dockerfile's `chdman` target (MAME 0.289, the way CI gets
it) into `$OUT/chdman` (default `/tmp/p519`), builds chd-writer in `rust:1.99.1-bookworm`, then runs `compare.sh`
for each case in a throwaway `debian:12-slim` container, on the Docker volume `p519-work`. Nothing it makes lands in
the checkout. For each case `compare.sh`:

1. generates the synthetic disc (`chd-writer gen`);
2. makes a CHD with real `chdman createcd`/`createdvd -np THREADS`, then with `chd-writer --threads THREADS`, each
   under GNU `time` (wall, CPU, peak RSS), with the page cache dropped first;
3. compares `chdman info -v` of the two: header SHA-1, data SHA-1 and the metadata text;
4. runs real `chdman verify` on ours;
5. extracts ours and chdman's with real `chdman extractcd -sb` (or `extractdvd`, or one bin for a single-bin
   sheet) and compares every track with the input byte for byte.

## Cases (`chd-writer gen CASE DIR [SCALE]`)

Data sectors have real sync, headers, EDC and ECC (Mode 1, Mode 2 Form 1 and Form 2), so the CD codecs take their
ECC path. User data runs are random, text-like, zero or repeated. Audio is tones with noise and silences. Pregaps
hold low noise, not silence, so a lost or moved pregap frame changes the result. Track lengths are odd, never a
multiple of the 4-frame padding.

| Case | What |
|---|---|
| `cd-single` | one `.bin`: MODE1/2352 data and three audio tracks with `INDEX 00` pregaps |
| `cd-multi` | the same in Redump's one-file-a-track layout |
| `cd-gaps` | `POSTGAP` on data, `PREGAP` directive on audio, a 105-frame `INDEX 00` pregap with `POSTGAP`, and a MODE2/2352 data track with an `INDEX 00` pregap after the audio |
| `cd-multisession` | CD-Extra as Redump writes it: two songs, then `REM LEAD-OUT`, `REM SESSION 02`, `LEAD-IN`, `PREGAP` and a MODE2/2352 track |
| `cd-mode2` | a PlayStation-style MODE2/2352 track (Form 1 and Form 2 sectors) and two songs |
| `gd-3` | a Redump GD-ROM: single-density data and audio, then one high-density data track |
| `gd-5` | a GD-ROM whose high-density area has data, audio, then data with a 3-second pregap |
| `dvd` | a 32,767-sector ISO (an odd sector count, so the last hunk is half full) |
| `cd-big` | 79:59.74 in all: 179,999 data frames and ten songs |
| `gd-big` | a full GD-ROM: 503,529 high-density frames (1.2 GB) in four tracks |
| `dvd-big` | a dual-layer DVD-9: 4,171,712 sectors, 8.5 GB |

The binary also takes `P519_BREAK_NOSWAP=1`, which leaves audio unswapped. It is the negative control: the
header SHA-1 then differs from chdman's and `extractcd` gives back different audio tracks, but `chdman verify`
still passes, because a CHD is consistent with itself.

## Evidence

The verdict, with the results table, is on #519 and #514.
