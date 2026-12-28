# 13. Disc Source Sets hold DAT-exact bytes; CHD exists only in Library Folders

Date: 2026-11-03

## Status

Accepted

## Context

Redump DATs hash each track's `.bin` or `.iso` and the `.cue`. Compressed disc formats such as CHD and RVZ don't
hash to those values without being decompressed, and a regenerated `.cue` rarely matches byte for byte, so a CHD in
a Source Set could be Verified only by decompressing it at every Audit, or trusted on claims. Disc Games have many
ROMs, so the Storage Policy keeps them TorrentZip (ADR 0010), which is slow for multi-gigabyte DVD images. Front
ends and emulators widely prefer CHD and `.m3u` playlists.

## Decision

- A Source Set holds a disc Game's ROMs exactly as the DAT lists them, so Audits verify it by payload hash like any
  other Game. CHD, RVZ and similar formats are never a Source Set format.
- The Storage Policy gains a loose folder format: `<game>/` holding the ROMs under their DAT names, open to any
  multi-ROM Game, and the default for disc systems.
- In Library Folders, a Build may convert a disc Game to CHD with a pinned `chdman` shipped in the image. A new CHD is
  verified once by extracting it and matching the DAT's hashes, which gives the trusted stamp ADR 0010 requires;
  Drift checks then read the SHA-1 the CHD records in its header.
  - The header SHA-1 is the CHD v5 combined SHA-1, of the raw data and the checksummed metadata such as the track
    list, recorded when the CHD is verified. Neither it nor the raw data SHA-1 depends on compression, so
    recompressing never causes Drift. Drift compares a file only with its own recorded value, so a `chdman` bump
    that writes metadata differently can't make an existing file drift; a rebuilt file records its own value at its
    own verification. The raw data SHA-1 is recorded too, so a Check can say whether the data or only the metadata
    changed.
  - A CD, a `.cue` and its `.bin` tracks, becomes a CHD with `createcd`; an `.iso` with `createdvd`. A disc that
    can't come back byte for byte, such as a track of partial sectors, stays TorrentZip with its release.
    A refusal stops new CHDs being made of that cue sheet; it never converts a CHD already in place and good (a
    recorded CHD at its target, matching the DAT, still as built). If that CHD shows Drift or is lost, the Game is built
    again as TorrentZip with its release (#520).
    A verdict is keyed by the SHA-256 of the cue sheet's bytes as read, its track files' names and sizes, and the
    maker's revision, and in a Library Folder only the Games it selects are judged and count (#520).
  - A CHD found in place is adopted only as the CHD the maker writes of the DAT's files in everything but
    compression: its logical size, its complete metadata, and its data (each track the DAT's bytes, every other byte
    zero, both SHA-1s checked against its header).
  - The CHD Storage Policy format is only a per-system Play Library override for disc systems, never a global
    default.
- Every Game of one release is stored in one format: a Multi-disc Game's discs, and every track of a disc, are
  never split across formats.
- Redump's `.cue` files are DAT ROMs, so its cue pack can fill or replace them in a Repair. SBI files are not DAT
  ROMs: Stage Select keeps them in its store and a Build places them beside a Game only when the system opts in.

## Considered Options

- CHD in Source Sets, Verified by decompressing at each Audit: keeps one copy, but turns every Audit into a full
  decompression and makes `.cue` provenance uncertain.
- CHD in Source Sets on claims only: cheap, but a Source Set would no longer be a verified preservation copy.

## Consequences

- A disc Source Set needs its full uncompressed size. If a system is too large to keep so, revisit for that system
  rather than weakening Evidence everywhere.
- RVZ, CSO and ZSO are later Build conversions, under the same verify-once rule.

## Amendment (2026-11-18): a DAT of compressed images

The rule is that a Source Set holds the bytes its DAT lists, not that some formats are banned. Some DATs list
compressed images themselves, such as No-Intro's NKit RVZ DATs of Redump's Wii and GameCube discs, which give each
`.rvz` file's own size and checksums. Against such a DAT, the `.rvz` is the DAT-exact file: an Audit verifies it by
payload like any other loose ROM, without decompressing it, so a Source Set may hold it. What stays excluded is a
compressed image held against a DAT of its uncompressed tracks or image, such as a CHD or RVZ against a Redump ISO DAT.

Such a DAT's header may name Redump's site without Redump having published it, so its DAT Provider is unknown and its
system is not a disc system. Its Source Sets then default to TorrentZip; a per-system Storage Policy override to loose
keeps each image as it is.

## Amendment (2026-12-26): Stage Select makes its CHDs; chdman is the oracle (#520)

A Build makes a CD's, a GD-ROM's and a DVD's CHD itself, with chd-rs's writer (pinned `=0.4.0`, its `encode` feature,
no `-sys` crate) under a layout of its own that ports chdman 0.289's `parse_cue`, `createcd`, `read_data` and
`write_metadata`, ADR 0035's second stage. The verify-once rule is unchanged: the CHD made is read back by Stage
Select's own reader and every track, or the image, matched against the DAT before it is put in place. chdman leaves
the image: no `--chdman`, no `STAGE_SELECT_CHDMAN`, no CHD time limits, no place at the archive gate.

- **chdman stays the judge, in CI alone.** `tools/chdman/Dockerfile` builds chdman at a pinned MAME release, and the
  chd crate's tests check every layout Stage Select makes: a CD of data and audio with pregaps, CD-Extra, every
  Mode 2 name, a three- and a five-track GD-ROM and a DVD each have chdman's header SHA-1, raw SHA-1 and metadata,
  pass `chdman verify`, and give back their tracks byte for byte through `chdman extractcd` or `extractdvd`. A Build's
  own check uses Stage Select's reader, so a mistake shared by the writer and the reader could cancel out there; this
  oracle is what rules it out.
- **Nothing unproven is written.** A cue sheet feature no oracle check covers is refused before anything is written,
  and the Build item fails saying why: cooked sectors (`MODE1/2048`, `MODE2/2336`, `MODE2/2048`), subchannel data,
  `MOTOROLA` and `WAVE` files, several tracks in one file, a command written in lower case, index orders chdman lays
  out in its own way, and a GD-ROM with `PREGAP` or `POSTGAP` lines or a pregap on track 1. Most of these a Build
  could not keep before either: one track a file was already required, and the others failed the check against the
  DAT. Covering one later means adding it to the oracle checks first.
- **Threads come from the hash workers.** A CHD is compressed on permits of the Host's hash worker pool every Job
  shares: one waited for, and as many more as nobody is using, up to the Pace's share of the Ceiling, as each CHD
  begins. So the Ceiling caps every CHD and every Job's hashing together, never one thread a core. A Build makes one
  CHD at a time.
- **Memory is measured and pinned.** Making a CHD holds about 2.5 MiB a thread and, in chd-rs's writer, its map and
  its index of stored hunks, at most 115 bytes a hunk while that index grows (`docs/memory.md`, and the chd crate's
  `memory` test). Only a DVD makes the hunk term large: up to 229 MiB for a dual-layer one. Shrinking it would take a
  change to chd-rs's writer.
- **A cancel stops before the next hunk**, and the partial CHD goes with the Build's scratch folder, as every other
  failure's does. A CHD a Build makes never has a parent.

## Amendment (2026-12-27): no CHD of an image over 9 GiB (#565)

The maker refuses a DVD image over 9 GiB (`DVD_IMAGE_LIMIT`), and any disc of more hunks than such an image's, before
it holds anything for it. A plan keeps such an image TorrentZip, saying why, by the path a disc whose cue sheet the
maker refuses takes: its whole release stays TorrentZip, and a CHD of it a Build made, still in place and as built,
stays. Unlike a refused cue sheet's, a CHD of such an image that no Build made stays too: the DAT's image fixes what
its CHD holds, its logical size, metadata and data, whatever its size, so while a file no Build recorded sits at its
CHD target, and no other file of the game is recorded in the folder, the plan, the check and a cleanup lay it out as
CHD; a plan leaves the file as it is and writes no TorrentZip, and a cleanup adopts it on the proof any DVD's CHD
takes. One that doesn't give back the DAT's image isn't adopted; once it is set aside, by a cleanup or by the plan
itself, the image is built as TorrentZip. A plan that sets it aside reads it before it writes the TorrentZip and sets it
aside once that is written, as a Conversion does its original, and never deletes it, whatever the policy says of
originals: it sets aside a file even one the Operator acknowledged as drift before the game was selected, which a
check no longer shows. A Build of a plan that chooses to set a file aside withdraws the Operator's acknowledgement of
it as it begins, so that should it not set the file aside, as when it stops before it gets there or adopts the game's
TorrentZip instead, which its plan notes, a check shows the file again, for a cleanup to set aside or adopt. The limit bounds making a CHD, not reading one: adopting it reads it as an Audit does, a few MiB however
many its hunks. The memory a large CHD is counted at is then the peak measured making one of 9 GiB, 199 MiB, which a
dual-layer DVD's matches, in place of the 229 MiB that 115 bytes a hunk gives a dual-layer DVD.
