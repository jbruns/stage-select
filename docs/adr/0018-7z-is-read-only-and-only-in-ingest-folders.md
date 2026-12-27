# 18. 7z is read only in Ingest Folders, within a bounded dictionary

Date: 2026-11-11

## Status

Accepted

## Context

Arrivals in Ingest Folders are often 7z, which Stage Select treats as one opaque file. Torrent7z was considered as a
Storage Policy format, but archives other managers accept as torrent7z are byte-identical only when written by 7-Zip's
own C encoder at old pinned versions. RomVault's own variant disagrees with its companion tool on dictionary size,
and no Rust crate binds that encoder. Decoding a solid 7z needs memory about the size of its dictionary, up to 4 GB for
some RomVault archives, and the service runs in a fixed memory limit.

## Decision

- Stage Select reads 7z, LZMA, LZMA2 and zstd, only in Ingest Folders, using the pure-Rust `sevenz-rust2`. Its members
  are assessed and moved by approved Change Plans like those of a ZIP. Source Sets and Library Folders never hold 7z.
- Stage Select never writes 7z or torrent7z, and doesn't read RAR.
- At most `archive_workers` archives (default 2) are decoded at once. An archive with a dictionary larger than
  `max_dictionary_mib` (default 128) is refused with a message, before any memory is allocated for it. Members are
  decoded one at a time and never cached; applying a plan decodes again.
- The memory limit to set is about twice the measured peak without 7z, plus `archive_workers` × `max_dictionary_mib`.

## Considered Options

- A deterministic RomVault-style 7z written in Rust: recognised by RomVault, but not byte-identical to anyone else's,
  so it lacks the point of torrent7z.
- Binding 7-Zip's C encoder for byte-identical torrent7z: a large, fragile dependency for a format with no settled
  definition.

## Amendment (2026-12-07): chdman runs share the archive gate (#501)

The gate is the bound on the memory of any work held whole in memory, not of 7z alone. At the M9 acceptance an
incremental Audit of the MAME Source Set ran one `chdman verify` for each of its 48 readers, at up to 145 MiB each,
and the Service died under its 1G limit within 20 seconds (`docs/memory.md`). Nothing but the reader pool bounded
chdman, and readers are sized for throughput, not memory.

- Every chdman run takes a permit of the same gate before it starts and holds it until chdman exits: an Audit's
  `chdman verify` of a Disk and its extraction of a placed CHD, an Ingest scan's verification, and a Build's or a
  cleanup's create, extract and verify. `archive_workers` now bounds 7z decodes and chdman runs together: at most
  that many, of either kind, at once. One pool rather than a second gate, so that one term in the memory rule covers
  both and no new setting is needed.
- The permit is taken where chdman is run, so no caller can run it outside the gate. A thread holds at most one
  permit: one asked for while it holds another shares it, so a 7z decode leading into a chdman run, or a reader that
  took its permit early, never waits on the gate for a second.
- The gate is waited for before a reader permit is taken, never after, as a 7z decoder holding a gate permit may
  wait for a reader permit. An Audit's reader holding a reader permit, once it finds chdman must read a CHD (an
  unchanged one's earlier read is reused without it), takes a gate permit only if one is free; when none is, it puts
  the CHD off and reads the files behind it, and reads the CHDs put off once no other file is left,
  waiting for the gate before its reader permit.
- The memory limit to set is about twice the measured peak without 7z or chdman, plus `archive_workers` × the larger
  of a 7z's cost (`max_dictionary_mib` + 24 MiB for its header) and a chdman run's (145 MiB, the largest measured).
  With the defaults the 7z's 152 MiB is the larger, so the term stays about 304 MiB.
- A full or incremental Audit of many CHDs is slower: at most the Pace's share of `archive_workers` CHDs are verified
  at once, one under the default Pace with the default of 2.

## Amendment (2026-12-08): CHD reads leave the gate as chdman stops reading them

The 145 MiB above was wrong: chdman holds a CHD's whole hunk map, about 13 bytes a hunk, and single `chdman verify`
runs reached 282 MiB at the M9 acceptance, with about 480 MiB expected for the largest CHDs (#514). ADR 0035 has
Stage Select read CHDs itself in a few MiB each, as ordinary payload reads under the reader and hash-worker Ceilings.

As each kind of read moves in process (a Disk's verification with #515, a placed CHD's extraction with #516) it stops
taking a permit, and once no Audit waits at the gate the put-off pass goes. Until then, and for `createcd` and
`createdvd` until ADR 0035's second stage, a chdman run takes its permit as the amendment above says, and the memory
rule's chdman term is `archive_workers` × what the largest such run holds, not 145 MiB.


## Amendment (2026-12-26): one decode of a 7z for every Fill step that reads it (#531)

"Never cached; applying a plan decodes again" made a Game filled loose from one solid 7z cost a whole-archive hash and
a decode of its block from the start up to its member for each of its ROMs, one move each: N ROMs cost N hashes and
(N+1)/2 times the unpacked size decoded, several times one pass from about five ROMs and tens of times for a disc of
many tracks (measured on #531).

- Applying a plan still decodes again: nothing decoded at the scan is reused. Within one repair, the first move from a
  7z that later Fill steps also read decodes each of its blocks once, in the same read that hashes the archive whole,
  and writes every member into the store's tmp. Each later move from the same original, while it is still the file
  the plan was made for, writes its member from there. The first move's hash is checked against the plan's as each
  move's was, so every byte written still comes from a pass whose hash matched the plan.
- Nothing decoded is held in memory: the members wait on disk, as a repack's already did, and are removed by the
  last move from the archive, at the end of the repair, or by recovery after a kill. The store's tmp then needs room
  for the archive's unpacked size while its moves run.
- A move recovery resumes, or any move outside a repair, decodes the archive as before.

## Amendment (2026-12-26): chdman leaves the gate (#520)

No chdman runs any more: a Build makes its CHDs in process (ADR 0013's amendment of 2026-12-26), on permits of the hash
workers rather than the archive gate. The gate is 7z's alone again, and `archive_workers` bounds 7z decodes alone. The
memory rule's chdman term gives way to a term for making CHDs (`docs/memory.md`).
