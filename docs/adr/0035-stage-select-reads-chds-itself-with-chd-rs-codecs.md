# 35. Stage Select reads CHDs itself, with chd-rs's codecs; chdman becomes the oracle

Date: 2026-12-08

## Status

Accepted. Amends ADR 0026 (what proves a Disk, and which CHD versions) and ADR 0018's amendment of 2026-12-07 (reads
leave the archive gate). ADR 0013's pinned chdman in the image stands until the second stage below lands.

## Context

Every CHD was read by chdman, as a child process: `verify` for a Disk, `extractcd` and `extractdvd` for a placed CHD,
`createcd` and `createdvd` in a Build (ADR 0013, ADR 0023, ADR 0026). At the M9 acceptance (#491) the MAME 0.289
Source Set's incremental Audit could not finish under a 1G limit, with only two chdman runs at once (#501):

- chdman holds a CHD's whole hunk map, about 13 bytes a hunk, whatever the file's size on disk. A sparse 80 GB hard
  disk of 19.5 million 4,096-byte hunks is 91.5 MB on disk and cost 257 MiB; single runs were seen at 201 to 282 MiB.
  Of the set's 1,042 CHDs, 78 have maps of 100 MiB or more and three have about 480 MiB.
- chdman decompresses a self-referenced hunk's target again each time, so that disk took over six minutes. Two at a
  time, the set was estimated at 5 to 10 hours.
- chd-rs, a pure-Rust CHD library under BSD-3-Clause, holds the map the same way: 244 MiB and 10 min 53 s for the same
  disk.

A prototype that keeps a v5 compressed map on disk and decodes it in step with the pass verified that disk in 53 s at
3.4 MiB, and all 1,042 CHDs against their stored SHA-1s, twelve at once, in 86 min 37 s at a 55 MiB peak for its
container (#514).

## Decision

- **The reader is ours; the codecs are chd-rs's.** Stage Select parses the header and the map, checks the CRCs,
  computes the SHA-1s and lays out the tracks. A v5 compressed map is never expanded: it stays on disk and is decoded
  as the pass reaches each hunk, with a checkpoint of the decoder's state every few thousand hunks and a small cache
  of decoded hunks for self references, so memory does not grow with the hunk count. Decompression comes from the
  published `chd` crate, pinned to an exact version, with default features off and an explicit list, which keeps the
  dependency tree free of C code and of any toolchain but Rust's; CI fails if a `-sys` crate enters the lock through
  it. Our exposure to that crate is a handful of decompress calls, each checked against chdman in tests.
- **What proves a Disk.** Payload Evidence for a Disk is: every hunk decompressed and its CRC checked, the map's CRC
  checked, and the raw SHA-1 and the overall SHA-1 (the raw SHA-1 with the checksummed metadata) computed, both equal
  to the header's. This is what `chdman verify` computes, and replaces its `Overall SHA1 verification successful!`
  line in ADR 0026. The header's SHA-1 equal to the DAT's remains Claim Evidence.
- **Versions 4 and 5 are Disks.** Both carry the combined SHA-1 a MAME DAT lists, and MAME compares the same header
  field for both. Version 3 and older stay as ADR 0026 has them, to be updated outside Stage Select: a version 3
  header's SHA-1 covers the raw data only, so it can never be a current DAT's, and MAME itself stopped reading
  versions 1 and 2 in 0.145u1. A delta CHD stays Unreadable (#518).
- **A CHD read is an ordinary payload read.** It takes a reader and a hash worker, is bounded by the Ceilings and the
  Pace's byte cap on the compressed bytes read, reports progress in logical bytes hashed, and can be cancelled. It
  has no child process, no time limit, no scratch folder and no place at the archive gate. The first release reads
  one CHD on one thread; splitting a decompression-bound CHD across workers is #517.
- **A placed CHD's tracks are read through the descriptor already held**, with no private copy in the Store's `tmp/`
  folder: chdman needed the copy because it opens files by path. An Audit hashes the tracks as they stream and writes
  nothing; a Build, a Return and a cleanup write them where they need them. The size checks that bound what a
  damaged CHD may produce stay. The track layer is ours because chd-rs's own extraction refuses GD-ROM.
- **Two stages.** The first is every read, released slice by slice (#515 unblocks #491; #516 is extraction). The
  second is writing: a Build makes CD, GD-ROM and DVD CHDs with chd-rs's writer under our own layout, and chdman
  leaves the image (#519, #520). It ships only if a prototype shows that each CHD it makes has the header SHA-1
  chdman produces from the same input, is verified by real chdman, and gives back the original tracks byte for byte
  when chdman extracts it. A CHD need not be byte-identical to chdman's: a DAT knows a Disk by its SHA-1, which does
  not cover how hunks were compressed, and chdman versions already differ. Until the second stage lands, `createcd`
  and `createdvd` run chdman at the archive gate as ADR 0018's amendment has it.
- **chdman is the oracle.** Tests and CI keep real chdman at a pinned MAME release: synthetic CHDs are made by chdman
  and read by us, and CHDs made by us are verified and extracted by chdman. A Build checks each CHD it makes by
  extracting it, and once that check uses our own reader a mistake shared by an encoder and its decoder could cancel
  out; chdman as the judge in CI is what rules that out.
- **chd-rs and its authors are acknowledged** on the workbench's About page and in the README's licences, and its
  licence text ships in the image.

## Considered Options

- **A larger memory limit and more archive workers**: rejected. The set needs about 13 bytes a hunk for each run
  whatever the limit, and hours whatever the workers.
- **chd-rs as it is**: rejected for reading, as it holds the same map and was slower on the disk measured. Its
  codecs, the part that is hard to write and easy to test, are what is taken.
- **A fork of chd-rs with a compact map**: rejected for now. The map is small enough to own, and a pinned published
  crate with a narrow use can be vendored later under its licence if the project goes quiet.
- **Our own codecs**: rejected. They are the large, subtle part, and nothing measured asks for them.
- **Keeping chdman for Builds for good**: left open by the second stage's test, not chosen. The writer in chd-rs is
  weeks old and untested against chdman, so it has to earn its place.

## Consequences

- A full Audit of the Host's MAME Source Set is bound by CPU, not memory: about 16 core-hours, 87 minutes on 12
  cores. A sparse hard disk costs one core for as long as SHA-1 takes over its logical size, about 1 to 1.5 GB a
  second; 39 CHDs, laserdiscs and dense hard disks, take over ten minutes each on one thread.
- The memory rule loses chdman's term for reads. What remains covers a Build that makes a CHD, and is measured anew.
- An Audit of a placed CHD no longer needs room in `tmp/` for the CHD and its tracks.
- Version 4 Disks an Audit called Unmatched become Matched when their SHA-1 is the DAT's.
- Stage Select now owns a file-format reader. A CHD feature it does not read (a delta, a future version or codec) is
  refused as Unreadable or not a Disk, never guessed at.

## Amendment (2026-12-26): the second stage landed (#520)

A Build makes CD, GD-ROM and DVD CHDs with chd-rs's writer, and chdman left the image: ADR 0013's amendment of
2026-12-26 records how. The prototype's three checks are CI's, on every layout the writer makes, and what no check
covers is refused rather than written.
