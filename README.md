# Stage Select

**ROM organizer**

Stage Select puts the choice of game titles and releases at the heart of your collection. Arcade, console, handheld
and other game systems are all in scope, including MAME collections. It preserves the source sets you've curated, and
builds play libraries from them for a device, a purpose or a preference.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/system-dark.png">
  <img alt="A system's page: the systems panel of 40 systems beside Nintendo - Game Boy, its five stages from source to build, the Audit stage's counts and games, and its settings in a column beside them" src="docs/images/system-light.png">
</picture>

What it does, in the order you'll meet it:

- **Audit.** An audit reads every file of a source set and checks it against a DAT, recording what matched, by which
  check, against which DAT revision. It never changes your files. Verified means matched to that DAT by a stated
  check, not that a game plays; an unmatched file is unresolved, not damaged.
- **Select.** A selection profile says which release of each game you want: your regions and languages, and what to
  leave out. A selection picks one release of each game group, with every file that release needs, and tells you why.
  What it leaves out stays in your source set.
- **Build.** A build writes a selection into a library folder for your front end, once you approve its change plan.
  Your source set stays as it is.
- **Repair and ingest.** A repair proposes how to fix a source set from files you drop into an ingest folder, and
  changes nothing until you approve it.

Stage Select runs as a service on your own machine or server, with a browser interface, the workbench, and a JSON API.
It reads only the folders you register, and writes only where you let it. The words used here are defined in
[GLOSSARY.md](GLOSSARY.md).

## Quick start

You need a container runtime such as Docker or Podman on a linux/amd64 machine, a folder of game files, and a DAT
file that describes them. No-Intro DATs you download yourself; Redump and MAME DATs Stage Select can also fetch for
you once you turn fetching on.

The image is `ghcr.io/jbruns/stage-select`, tagged with each release, such as `0.13.0`, and with `0.13` for the latest
`0.13` release. This runs it on the machine you're sitting at, with a store for its records, your games mounted
read-only, and a folder for the play libraries it builds:

```sh
docker volume create stage-select-store
docker run -d --name stage-select --restart unless-stopped \
  --network host --read-only \
  -e STAGE_SELECT_LISTEN=127.0.0.1:8080 \
  -e STAGE_SELECT_DEV_IDENTITY=me \
  -v stage-select-store:/store \
  -v /path/to/your/games:/data/games:ro \
  -v /path/to/your/libraries:/data/libraries \
  ghcr.io/jbruns/stage-select:0.13.0
```

Then open `http://127.0.0.1:8080/`.

- **The store** (`/store`) keeps everything Stage Select records and every setting you make. Back up this volume.
- **Your games** go under `/data`, read-only. The workbench suggests the folders it finds under `/data`, `/mnt`,
  `/media` and `/srv`, and **Browse…** opens any folder it can see. It can only see what you mount, so mount
  read-only what it must never write.
- **Your libraries** go under `/data` too, writable. The container runs as user and group 65532, so that user must
  be able to write to the folder: for example, `chown 65532:65532 /path/to/your/libraries`.
- **`STAGE_SELECT_LISTEN=127.0.0.1:8080`** with `--network host` keeps the service on this machine's loopback
  address, where nothing else on your network can reach it. Docker Desktop may need host networking turned on in its
  settings first.
- **`STAGE_SELECT_DEV_IDENTITY=me`** signs in every request from this machine as `me`, so the browser needs no
  credential. The service refuses it on any address but loopback. On a server, reach it through an SSH tunnel
  (`ssh -L 8080:127.0.0.1:8080 <server>`), or sign in through an authenticating reverse proxy instead; see "Image".

If the service doesn't start, `docker logs stage-select` says which setting to fix. Every setting the service
starts with is in "Starting the service"; everything else you set in the workbench.

### First run

While you have no roots, the workbench opens **Set up Stage Select**, five steps from an empty store to your first
audit. You can skip any of them and come back later.

1. **Register a root.** A root is a folder Stage Select may work in. Register `/data/games` as a root of kind
   source sets, and `/data/libraries` as one of kind play library. Stage Select reads nothing until you do.
2. **Import a DAT.** Choose your DAT file. Stage Select keeps each import as a DAT revision.
3. **Register a source set:** the folder in your source sets root that holds the games of that DAT. Registering it
   reads no file yet.
4. **Audit it.** The audit reads each file and checks it against the DAT. When it finishes, open it to see what it
   found: games complete, incomplete or missing, and every file matched, mismatched or unmatched, with the evidence
   for each.
5. **Make a library folder** in your play library root, for the games you select to be built into.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/audit-dark.png">
  <img alt="An audit: counts of complete, incomplete and missing games, of matched, mismatched and unmatched files, and the entries with the evidence for each" src="docs/images/audit-light.png">
</picture>

### The workbench

The top bar takes you to each part of your collection:

- **Systems:** each source set as a system in a panel beside it, with what waits on you first: a status that needs
  review or failed, or a repair or build plan open. Open a system to audit, check for changes, propose a repair,
  preview a selection or make a library folder. `[` hides the panel to a rail of short codes, and Alt with Up or Down
  steps from one system to the next.
- **Ingest:** the files arriving in your ingest folders, each assessed against your DATs, waiting on your decision,
  and your additions.
- **Activity:** every job, live, with what failed and why. Its count is the failures you haven't opened yet.
- **Profiles:** your selection profiles.
- **DATs:** every DAT revision you've imported or fetched.
- **Settings:** every default in one page of groups (storage, source sets, jobs, fetching DATs, ingest folders,
  RomM, notifications and roots), with what changing the setting in hand does and which systems differ from it.

A system's page holds everything of its source set in five stages, **Source**, **Audit**, **Repair**, **Select** and
**Build**, with every setting that applies to it in a column beside the open stage. Library folders are its **Build**
stage: a link to a library folder (`/libraries/<id>`) opens it there.

Most lists have a strip of counts that filter them, and a row opens with its reasons beside it. Nothing that changes a
file happens until you approve a change plan that lists every change. The workbench follows your system's light or
dark setting, and the theme button at the top right overrides it. "Workbench" below describes every screen.

### Reference

The rest of this README is the reference:

- the commands: "Audit", "Selection", "Store", "Configuration" and "Commands";
- the service, its API and its image: "Service", with "Auth", "HTTP API", "Image", "Health" and "Notifications and
  metrics";
- the workbench screen by screen: "Workbench", and "Using with RomM";
- how to build and develop Stage Select: "Development".

## Audit

```sh
stage-select audit --dat <DAT file> <source set directory> [--evidence <quick|full>] [--output <report file>]
```

This audit is stateless: it needs no store or configuration. `audit --set` (below) audits a registered source set
and records the audit in the store; its report has the same shape.

Audits every file under the source set directory against a Logiqx XML DAT (for example a No-Intro DAT) and
writes a JSON report to stdout, or to `--output`. It only reads: your source set is never changed.

- Every payload is read and checksummed (size, CRC32, MD5, SHA-1, SHA-256). Each member of a `.zip` archive is
  an entry; any other file, including other archive formats, is one entry. Nested archives are not opened.
- `--evidence quick` is a quick inventory: each ZIP member's size and CRC32 are taken from the archive's directory
  as claim evidence, without reading its payload. Claim evidence never makes an entry verified. Other files are
  still read. A stateless audit has nothing earlier to reuse, so it is otherwise a full audit, and an incremental
  request says so on stderr and reports `full`.
- A finding is decided by payload before name: a file whose name is wrong but whose payload matches a ROM is
  misnamed, not unmatched. A payload matches a ROM when every checksum the DAT supplies for it agrees.
- Some dumps start with a header: NES (iNES, 16 bytes), Famicom Disk System (16 bytes), Atari 7800 (128 bytes) and
  Atari Lynx (64 bytes). When the DAT names a header rule in its `<clrmamepro header="…"/>` line, as No-Intro's DATs
  for these systems do, an entry that starts with that header is matched by what follows it, so headered and
  headerless dumps both match. Each entry is still read once. A ZIP member that might start with the header is always
  read, even in a quick inventory, because the CRC32 its archive records includes the header. A DAT that names no rule
  never has a header left out, and a rule Stage Select doesn't know is reported and has no effect. The header is never
  stripped: repairs and builds copy the file as it is, header and all, and check what they wrote against the DAT
  without the header.
- Most NES and Atari 7800 emulators need the header. A game matched by a dump without it gets the warning
  `header_missing`: it may not play. A warning is not a game status and never stops a build.
- A disc set is audited the same way. A game with many ROMs, such as a `.cue` sheet and its `.bin` tracks, a `.gdi`
  and its tracks, or an `.iso`, may be stored as a ZIP or as a loose folder, `<game>/` holding its ROMs, and both may
  sit side by side in one source set. Every file is streamed while it is hashed, so a file of several gigabytes is
  never held in memory whole.
- An unreadable file, directory, archive or member becomes an unreadable entry and the audit continues.
- A symlink inside the source set directory, to a file or a folder, is never followed, wherever it leads: it is an
  unreadable entry that names the symlink, and counts toward no game. The source set directory itself may be one.
- Exits 0 when the audit completes, whatever it found. Exits non-zero with a message on stderr when the DAT
  cannot be read or the source set directory does not exist.

### Report

```jsonc
{
  "schema": "stage-select.audit/2",  // this report's shape and its version; see "API"
  "dat_revision": {                  // the DAT revision the audit is pinned to
    "sha256": "254e…",               // SHA-256 of the unmodified DAT file: its identity
    "name": "Atari - Atari 2600",    // from the DAT header
    "version": "20261027-195049",
    "file": "Atari - Atari 2600 (20261027-195049).dat"
  },
  "source_set": "/path/to/set",
  "started_at": "2026-10-28T22:45:46.539Z",
  "finished_at": "2026-10-28T22:45:46.942Z",
  "evidence": "incremental",         // quick, incremental or full: how the audit got its checksums
  "summary": {
    "findings": { "matched": 786, "misnamed": 19, "conflicting": 3, "mismatched": 0, "unmatched": 41, "unreadable": 0 },
    // nothing_to_check: games that list no ROM that must be present and can match, such as a ROM-less device or
    // a machine of nodump ROMs. They're in no other count and no fixdat.
    "games": { "complete": 802, "incomplete": 0, "missing": 70, "nothing_to_check": 0 }
  },
  "entries": [
    {
      "path": "Breakout (Europe).zip",           // relative to the source set
      "member": "Breakout (Europe).a26",         // present for a ZIP member
      "finding": "conflicting",
      "roms": [{ "game": "Breakout (Europe) (Rev 1)", "name": "Breakout (Europe) (Rev 1).a26" }],
      "named_rom": { "game": "Breakout (Europe)", "name": "Breakout (Europe).a26" },
      "evidence": {
        "level": "payload",                      // or "claim"
        "algorithms": ["size", "crc32", "md5", "sha1", "sha256"],
        "read_at": "2026-10-21T08:12:03.117Z",   // when the payload was read
        "reused": "unchanged_file_heuristic"     // present when this audit reused that read
      }
    }
  ],
  "games": [
    { "name": "Breakout (Europe)", "status": "missing", "missing_roms": ["Breakout (Europe).a26"] }
  ]
}
```

A game whose ROM is inside other games' ZIPs, here a track three discs share, adds this:

```jsonc
{
  "games": [
    {
      "name": "Game B (Europe)",
      "status": "missing",
      "missing_roms": ["Game B (Europe) (Track 1).bin", "Game B (Europe) (Track 2).bin"],
      "available_elsewhere": [{ "rom": "Game B (Europe) (Track 2).bin", "game": "Game A (USA)", "other_games": 1 }]
    }
  ]
}
```

A MAME machine, here one whose sound device is missing, names its dependencies, each with its own status:

```jsonc
{
  "games": [
    {
      "name": "blaster",
      "status": "complete",
      "dependencies": [
        { "game": "acmebios", "status": "complete" },
        { "game": "acmesnd", "status": "missing" },
        { "game": "z80", "status": "nothing_to_check" }
      ]
    }
  ]
}
```

An audit against a DAT that names a header rule, here an Atari 7800 DAT, adds these:

```jsonc
{
  "dat_revision": { "header_rule": { "name": "No-Intro_A7800.xml", "rule": "atari7800" }, … },
  "summary": { "warnings": { "header_missing": 1 }, … },  // games with each warning
  "entries": [
    { "path": "Asteroids (USA).a78", "finding": "matched", "evidence": { "header": { "bytes": 128 }, … }, … },
    { "path": "Centipede (USA).a78", "finding": "matched", "evidence": { … }, … }
  ],
  "games": [
    { "name": "Asteroids (USA)", "status": "complete" },
    { "name": "Centipede (USA)", "status": "complete", "warnings": ["header_missing"] }
  ]
}
```

- `finding` is one of `matched`, `misnamed`, `conflicting`, `mismatched`, `unmatched` or `unreadable` (see the
  glossary).
- `roms` lists the ROMs the entry counts towards, in DAT order: only those of the games whose files it is (see a game's
  own files, below). A matched entry lists the ROMs with its name and payload there, so an identical ROM that several
  games list is listed once for each of those games only where its file counts for them. A misnamed or conflicting
  entry lists the ROMs its payload matches there, so it completes the game its payload belongs to. An entry inside
  another game's ZIP or folder that matches none of that game's ROMs, nor its ancestors', lists none, though its
  finding still says what its payload matched. How many other games list a ROM identical to an entry's isn't in the
  report: the workbench's entry detail looks it up in the DAT revision as you open it
  (`GET /api/v1/audits/{id}/entries/{seq}/identical-roms`).
- `named_rom` is the ROM the entry's name gives, present when it differs from the payload's (conflicting, mismatched).
  When several games list a mismatched entry's name, it is the ROM of the game whose ZIP or folder holds the entry, or
  else a clone's of that game, or else one of a game further down its family, such as a game on that BIOS; of several
  of these, a nodump ROM comes first.
- `evidence.algorithms` lists what the finding rests on. For a payload match, it is size plus each checksum that
  every ROM in `roms` supplies; all of them were compared and agreed. A mismatched or unmatched entry has only size and
  CRC32, the lookup that found no matching ROM; a CHD matched as a disk has only `sha1`. An unreadable entry, or an
  unmatched CHD that can match no disk, has no evidence and a `reason` instead. A
  mismatched entry named for a ROM the DAT marks `nodump` has the `reason` `no good dump known`: no file can match that
  ROM, so a repair leaves the file where it is unless you choose otherwise.
- `evidence.level` is `payload` when the checksums were computed by reading the payload, and `claim` when a quick
  inventory took them from a ZIP archive's directory; a claim's `algorithms` are always size and CRC32, and it has
  no `read_at`. `read_at` is when the payload was read. `reused` is `unchanged_file_heuristic` when the audit reused
  an earlier read because the file looked unchanged; see `audit --set`.
- `dat_revision.header_rule` names the header rule the DAT gives: `name` as the DAT spells it, and `rule` one of `nes`,
  `fds`, `atari7800` or `lynx`, or `null` when the name isn't one Stage Select knows, so no header was left out.
  `evidence.header.bytes` is the size of the header an entry starts with, which matching left out.
- `warnings` on a game lists its warnings, and `summary.warnings` counts the games with each. The only warning is
  `header_missing`: an NES or Atari 7800 game matched by a dump without its header, which may not play.
- A game is `complete`, `incomplete`, `missing` or `nothing_to_check`, counting only its own files; `missing_roms`
  lists its ROMs no entry of its own matched. A ROM the DAT marks `nodump` matches no file, and one it marks optional
  need not be present: neither keeps a game from `complete`, though both are in `missing_roms` while absent. A game
  lists them in `not_dumped` and `optional_roms`, and its ROMs the DAT marks `baddump` in `bad_dumps`: those match the
  checksums the DAT gives, like any other ROM. `claimed_roms`, present only after a quick inventory, lists its ROMs that
  only a claim matched: its status rests on claims for them, and a build never uses a claim as a source.
- A game's own files are every entry except those inside another game's ZIP or folder. An entry's ZIP or folder is
  the nearest of its ZIP and the folders above it that is named for a game, so `<game>/tracks/Track 02.bin` is in
  `<game>/`. An entry in `<other game>.zip` or `<other game>/` doesn't count towards this game, even when its `roms`
  name one of this game's ROMs, as a track two discs share often does when it is stored under an old title. A loose
  file, or a member of a ZIP, in nothing named for a game still counts, misnamed or not. In a ZIP or folder named for
  no game, such as a duplicate of a game under an older name, when the entries whose checksums match one game's ROMs
  alone all match the same game, every entry of it counts towards that game alone: a track many discs share counts
  only for the game the rest of the ZIP is. A name never decides this, only checksums. Such a folder includes the
  folders in it, and its entries' `roms` name only that game's ROMs. A loose file in the source set's own folder counts
  towards every ROM it matches, and lists each.
- A game's ancestors' ZIPs and folders count as its own: its parent's (`cloneof`), and each one up its `romof` chain
  to its BIOS, because merged and split sets keep a family's shared files there. In its own and its ancestors' ZIPs
  and folders, an entry counts towards a ROM by its name or, failing that, by its checksums under another name, as
  MAME looks for it: a clone's ROM that its parent lists under another name counts from the parent's ZIP. Such an
  entry's `roms` still names only the ROMs its finding gives. A nodump ROM matches no file there either. An entry under
  the name of a nodump ROM of the game whose ZIP or folder holds it, or of a game in that game's family, ranked as
  for `named_rom`, never counts by its checksums for another ROM.
- `dependencies` lists the BIOSes and devices a game reaches through `romof` and `device_ref`, transitively, in DAT
  order, each with the status the same audit found for it. A dependency that is `complete` or `nothing_to_check` is
  satisfied. A dependency's status never changes the game's: a machine whose own files are all present is `complete`
  even when a device it needs is `missing`.
- A MAME ListXML's disks are kept as CHDs in the family's folder, `<parent>/<disk>.chd`, as a merged CHD set keeps them;
  a clone's disk counts from its parent's folder, by its name or by its SHA-1 under another name. A quick inventory
  claims a disk by the SHA-1 in its CHD's header. A full audit proves it by reading the whole CHD itself: it expands
  every hunk and checks its CRC, checks the CRC of the CHD's hunk map, and hashes the data, and the data with its
  metadata, which must give back both SHA-1s its header records. An incremental audit reuses that while the CHD is
  unchanged. A CHD is read like any other file, by a reader and a hash worker, under the same ceilings and byte caps;
  the audit's progress counts the bytes its hunks hold. A damaged CHD, one whose data doesn't
  give back its SHA-1s, or an uncompressed CHD, which holds no SHA-1 of its data to verify, is unreadable, with what
  the read found. So is a delta CHD, which can't be read without its parent CHD: its `reason` names that parent's
  disk, and you replace it with a self-contained CHD. A CHD of version 4 or 5 can match a disk; one of an earlier
  version is unmatched, with no evidence and a `reason`: update it outside Stage Select, with MAME's `chdman copy`, and audit again. A disk the DAT
  marks `nodump` is never matched. A `.chd` beside a DAT that lists no disks is read as any other file.
- A game's `disks` names its disks, `<disk>.chd`, in DAT order, nodump and optional ones included. A CHD's entry lists
  in `disks` each disk it counts for, `{"game", "name"}`: a disk counts by one CHD, the first with the strongest
  evidence, which may be its parent's under another name, so a CHD's `disks` can name more than its `roms`, or fewer. A
  delta CHD's entry gives its parent's SHA-1 in `parent_sha1`.
- An entry that counts towards one game alone, when another file named for that game makes it complete by its matched
  entries alone, gives that game and file in `complete_in`, `{"game", "path"}`: the entry is a duplicate. The file is
  a ZIP, a folder of loose files with the folders in it, or a loose file, its path relative to the source set's root
  as an entry's `path`.
- `available_elsewhere` lists a game's missing ROMs whose checksums an entry in another game's ZIP or folder has,
  whatever that entry's name: `game` names the first game, in DAT order, whose ZIP or folder holds one, and
  `other_games`, present when more than one does, counts the others. They are still in `missing_roms`. A repair can
  fill the game from such an entry, such as a track stored under an old title, unless the entry is named for the other
  game. Such an entry's `roms` doesn't name the missing ROM, since it doesn't count towards it.
- An audit made by a version of Stage Select before `stage-select.audit/2`, whose entries listed every ROM their
  payload matched, is kept with its counts and game statuses, but its report and entries aren't given: asking for
  them is refused, saying to audit again. Its summary has `"earlier_report": true`. Nothing is repaired or built
  from it: its source set is stale until you audit it again (see "Stale source sets").

## Selection

```sh
stage-select select --dat <DAT file> --profile <selection profile file> [--output <file>] [--timeout <seconds>]
  [--clone-lists <dir>] [--support-file <catver.ini, languages.ini or bestgames.ini>]...
```

Chooses games from a DAT with your selection profile and prints the explained selection as JSON on stdout, or to
`--output`. Selection runs inside Stage Select, offline, and stops after `--timeout` seconds (600 by default). It reads
a pinned copy of the clone lists and metadata: `--clone-lists`, else `STAGE_SELECT_CLONE_LISTS`, else
`/opt/clone-lists`, where the image has them. Clone lists fetched at another commit than this binary's pins are
refused. The selection is derived from a trace of every decision selection made. `stage-select --version` prints the
clone-list commit, and the workbench's About page says where selection comes from.

An arcade DAT, MAME's ListXML or FinalBurn Neo's arcade DAT, gets an arcade selection instead: filters drop what isn't
an arcade game, and one machine is chosen in each family, a parent and its clones. It reads the MAME support files you
give with `--support-file`, one of each kind; the service reads, of each kind it keeps, the one for the newest MAME
version. With `catver.ini`, a machine's category comes from it, matched by short name, and for a machine it doesn't
list, or without it, from the DAT alone. `languages.ini` gives the languages of each machine it lists; for any other
machine, its description does. `bestgames.ini` gives a family a rating, its parent's, for an optional minimum rating; a
family it doesn't rate is kept unless you drop unrated families. The selection records each file's SHA-256 and MAME
version and how many machines `catver.ini` matched, and says when a file is for an older MAME than the ListXML: machines
added since aren't in it, so they're read as they would be without it. An arcade selection can also keep to the pinned
curated list of arcade games, `curated-mame-arcade-romset`: it keeps only the families the list names and prefers the
machine it names, and lists the names that match no machine of the DAT. The list is at `STAGE_SELECT_CURATED_LIST`, else
`/opt/curated-list`, where the image has it; a list fetched at another commit than this binary's pin is refused.

Your selection profile is JSON; every field is optional, and an unknown field, region, language or video standard is
refused:

```jsonc
{
  "region_order": ["USA", "World", "Europe"],  // a region left out is filtered out; empty: the default order
  "language_order": ["En"],                    // empty: the languages implied by the region order
  "localization_order": [],                    // local names only: no effect on what is chosen
  "video_order": [],                           // empty: the default order
  "exclude": ["demos", "bad_dumps"],           // add_ons, aftermarket, applications, audio, bad_dumps, bios,
                                               // bonus_discs, coverdiscs, demos, educational, games, manuals, mia,
                                               // multimedia, pirate, preproduction, promotional, unlicensed, video
  "options": {
    "prefer_retroachievements": false, "prefer_oldest": false, "prefer_regions": false,
    "prefer_licensed": false, "prefer_modern_rips": false, "filter_languages": false,
    "disable_1g1r": false,
    "compilations": "default"                  // default, individual, keep or optimize
  },
  "overrides": { "exclude": ["/^Pong"], "include": ["|Pong (USA)"] },  // text, |full name, or /regex
  "post_filters": [],
  "systems": {                                 // keyed by the system name derived from the DAT header
    "Atari - Atari 2600 (No-Intro)": { "region_order": ["Europe", "USA"], "replace_post_filters": false }
  },
  "choices": {                                 // your choices, by system and then game group: the games you checked
    "Atari - Atari 2600 (No-Intro)": { "pong": ["Pong (Europe)"], "parachute": [] }
  }
}
```

A per-system order, `exclude` or `options` replaces the global one; its overrides are added to the global ones, and
its post filters too unless `replace_post_filters` is set. An empty region or video order, global or per-system, is the
default order, which suits English speakers: [docs/default-orders.md](docs/default-orders.md) lists it and says where
it comes from.

A MAME ListXML is an arcade DAT, and so is FinalBurn Neo's arcade DAT. Its selection keeps one machine per family, a
parent and its clones, and reads your `arcade` settings instead of the ones above. Put an `arcade` block at the top
level, for every arcade DAT, or in a system's settings (`"systems": { "MAME": { "arcade": { … } } }`, or `"FinalBurn
Neo - Arcade Games"`), where it replaces the top-level block whole. An
`arcade` block in another system's settings never applies, so you can't save it. Nor can you save one in MAME's while
every MAME DAT you registered is a Logiqx DAT: those take the settings above. Every field is optional, and one you leave out takes the default shown:

```jsonc
"arcade": {
  "drop_mechanical": true, "drop_screenless": true,
  "drop_software_lists": true,                 // computers and consoles
  "drop_categories": ["non_arcade", "gambling", "tabletop", "board_game", "quiz", "mature"],
  "minimum_driver_status": "imperfect",        // good, imperfect, or null for any
  "drop_variants": [],                         // bootleg, hack, prototype
  "years": {}, "players": {},                  // such as { "min": 1980, "max": 1999 }
  "require_controls": [], "forbid_controls": [],  // ListXML control types, such as "lightgun"
  "orientation": null,                         // horizontal, vertical, or null for both
  "drop_disks": false, "drop_samples": false,
  "election": ["status", "region", "language", "parent", "revision", "variant"],
  "region_order": ["World", "USA", "Europe", "Japan", "…"],  // empty: region doesn't decide
  "language_order": ["English", "Japanese", "…"],            // empty: language doesn't decide
  "include": [], "exclude": [],                // text, |full shortname or description, or /regex
  "curated": false,                            // keep only the families the curated list names
  "minimum_rating": null,                      // a bestgames.ini tier's lower bound, such as 70, or null for any
  "drop_unrated": false                        // drop families bestgames.ini doesn't rate
}
```

BIOSes, devices and machines MAME can't run on their own are always left out, and `include` wins over `exclude` and
every other filter. The election decides each family in the order you list its steps; a step you leave out doesn't
decide, and a tie left goes to the shortname that sorts first. A machine whose DAT entry doesn't say what a filter
reads is kept. Categories come from `catver.ini`, and from what the ListXML says about a machine it doesn't list or
without it; the selection says which. With `curated` on, the curated list decides first in each family, before the
steps you list. `minimum_rating` and `drop_unrated` read `bestgames.ini`: without it, they drop nothing, and the
selection lists the rating filter as unavailable.

In overrides and post filters, plain text matches part of a game's name, `|` the full name and `/` a regular
expression (Python syntax, ignoring case). A profile with a regular expression that doesn't compile is refused, so it
can't silently match nothing; so is one that nests groups more than 60 deep. Anything else the engine warns about on a run that succeeds goes to the server's log, or
to standard error for `stage-select select`.

A choice replaces the games the selection kept in one game group with the games you checked, zero or more, after
the engine has run. It is kept only where it differs from what the engine picks, or where you confirmed an unresolved
game group's pick. A choice is not applied, and is flagged, when a checked game is now left out by your settings
(conflicting) or gone from the game group (stale); a choice for a game group that is gone is kept and listed until you
drop it. A choice that
the engine now makes anyway is flagged as matching the default, so you can drop it.

```jsonc
{
  "schema": "stage-select.selection/1", // this output's shape and its version; see "API"
  "pins": {                          // what the selection was made with
    "stage_select_version": "0.7.0", "clone_list_commit": "cdeb391e…", "trace_schema": 1
  },
  "dat_sha256": "254e…",             // the DAT revision
  "system": "Atari - Atari 2600 (No-Intro)",
  "system_settings": false,          // whether the profile has settings for this system
  "summary": { "groups": 601, "kept": 602, "clones": 270, "left_out": 0, "unresolved": 2 },
  "coverage_drift": {                // where the clone list and metadata no longer match the DAT
    "clone_list": true, "metadata": true,
    "unmatched_clone_list_terms": ["…"], "titles_without_metadata": ["…"]
  },
  "groups": [
    {
      "group": "parachute",
      "unresolved": true,            // decided by a tie-breaker: the kept game is provisional
      "kept": [
        { "title": "…", "unresolved": true,
          "rule": { "stage": "Parent selection", "ref": "REF0059", "message": "…" } }
      ],
      "clones": [
        { "title": "…", "clone_of": "…", "rule": { "stage": "…", "ref": "…", "message": "…" } }
      ],
      "left_out": [ { "title": "…", "reason": "Demos, kiosks, and samples", "rule": { "…": "…" } } ]
    }
  ]
}
```

- `pins` names the Stage Select version that made the selection and the clone-list commit it read. A selection made
  by Stage Select 0.6.0 or earlier has no `stage_select_version`: it has `retool_commit` and `patch_set_sha256` instead,
  naming the selection engine it was made with then. An arcade selection reads no clone lists, so its `pins` has no
  `clone_list_commit` or `trace_schema`. It has `arcade` instead: the MAME `build`, what decided each machine's
  `category` (`catver` or `listxml_heuristic`, absent when your category filter is off), and the filters you turned on
  that were `unavailable` because the DAT had nothing for them to read, or, for `rating`, because no `bestgames.ini`
  was read.
- Each game in `kept`, `clones` and `left_out` carries the rule that decided it: the stage, the engine's trace
  reference and its message. `ref` is absent when no trace record names the game, for example a game filtered out by region.
- A compilation, a release that holds several games, is shown in a game group of its own, and a release of one of its
  games that it replaced is shown there as its clone. A game the compilation didn't replace stays in its own game
  group. Their rules still say how the compilations stage decided them.
- A game group is `unresolved` when its deciding rule is the engine's fail-safe (choosing the highest string) or a
  compilation tie-breaker. It is also unresolved when it holds a multi-disc game whose selected discs come from
  different versions, or whose selected version lacks a disc: one of its own, even one your settings exclude, or one
  another version in the game group has that your settings don't exclude. A game is selected whole, never half. The engine's pick stays kept, provisionally: review it. Confirming it, or choosing other
  games, resolves it. A choice of discs resolves it only while its discs cover the game, even mixed from several
  versions: a saved choice is flagged again, and kept, when a newer DAT revision adds a disc it doesn't cover.
- A game group with your choice carries `choice`: the games you checked, its `status` (`applied`, `matches_default`,
  `conflicting` or `stale`), the engine's `picks` and whether the engine left it unresolved. Games it moved carry
  a rule whose stage is `choice`. The selection's `stale_choices` lists your choices for game groups that are gone.
- A game group has `drift` when a game in it has no metadata, or the clone list names it but no longer matches the DAT.
- A selection the service makes from a source set with a coverage (see "Coverage") chooses only among the games in
  it. `pins.coverage` lists the regions it chose among, and each game outside them is left out, and its rule's
  stage is `coverage`, with the message "outside its source set's coverage". Without a coverage, `pins` has no
  `coverage`.

## Store

The store is one directory: a SQLite database (`stage-select.sqlite`), the unmodified DAT files under `dats/<sha256>`,
the cue packs you import or fetch under `cue_packs/<sha256>`, the SBI packs you fetch under `sbi_packs/<sha256>`, the
MAME support files you import or fetch under `support_files/<sha256>`, `backups/`, and `tmp/`, where selections and previews run. Pass it with `--store <dir>` or `STAGE_SELECT_STORE`; it is created on
first use. Only one Stage Select process may have a store open at a time: it holds an exclusive lock on
`<store>/lock`, and another process fails at once with "the store is in use by another Stage Select process".

- The database runs in WAL mode. Every connection uses `synchronous=FULL`, `foreign_keys=ON`, a busy timeout and
  `temp_store=MEMORY`, so SQLite never writes temporary files outside the store.
- A DAT file is written to a temp file, fsynced and renamed into place before its row is inserted. Files under
  `dats/` that no DAT revision holds, under `cue_packs/` that no cue pack holds, under `sbi_packs/` that no SBI
  pack holds, and under `support_files/` that no support file holds, are deleted each time the store
  opens.
- Migrations are embedded and forward-only, starting from one baseline that marks the database as Stage Select's.
  Before one runs on a store that already has a schema, the database is copied with `VACUUM INTO` to
  `backups/schema-<version>-<time>.sqlite`. A store from a newer Stage Select is refused. Stage Select doesn't open a
  store made by a release before 0.13.0: give `--store` a new, empty directory, never an earlier release's store
  directory or volume.
- A DAT revision's file is kept while a retained or running audit refers to it or while it is the newest revision
  of its DAT. Otherwise the file is deleted after the next import or audit; the DAT revision's row stays, so
  history still names it. Importing the same file again restores it and keeps it until an audit using it finishes or a
  newer revision of its DAT is imported. Only `dat delete` (or deleting it on the DATs screen) removes a DAT revision from the
  list, and only while nothing depends on it; history that still names it keeps its row, hidden.
- A cue pack's file is kept while it is the newest imported for its DAT or while a repair plan refers to it. A
  fetched cue pack is kept instead while it is the one the latest successful fetch of its system brought.
  Otherwise the file is deleted after the next import or audit; its row stays, and so does the index of its cue
  sheets, so the cue pack still lists, without its file. Importing the same file again restores it and keeps it until
  a newer cue pack for its DAT is imported.
- You can remove a cue pack, even the newest for its DAT or a fetched one, while no repair plan refers to it and no
  fetch is bringing it: its row, the index of its cue sheets and its file go, and the packs before it are its DAT's.
  The next fetch of its system may bring a fetched one back, and importing the same file again adds it back as the
  newest.
- An SBI pack's file is kept the same way: while it is the one the latest successful fetch of its system brought,
  or while a repair plan refers to it.
- A MAME support file is never deleted: a selection records the ones it read.
- A DAT's revisions are ordered by their headers, not by when they were imported: first by when each was made, the
  date its version writes (as No-Intro and Redump versions do) or else its header's date, then by its version's
  numbers. An undated revision counts as older than a dated one, and a version without digits as older than one with.
  Of revisions whose headers don't tell them apart, the one imported last counts as newest.

## Configuration

You set up Stage Select in the workbench, under Settings, or with the commands below, and everything you set is kept
in the store, so a backup of the store keeps it too. Each change applies at once, without a restart. The few things
the service needs before it starts are flags and environment variables instead; see "Starting the service".

### Roots

A root is a folder Stage Select may read: the source sets in it, the play library folders it builds into, an ingest
folder, or the additions sets. Stage Select reads none of your folders until you register a root for them. You
register, edit and unregister roots under Settings, then Roots, in the workbench; with `stage-select root`; or with
the API (see "HTTP API"). To help you find the path, the workbench suggests the folders the service can see
directly under `/data`, `/mnt`, `/media` and `/srv`, and those mount points themselves, and says whether it can
write to each. It lists at most 50 folders under each, follows no symbolic link, and leaves out the roots you've
registered. **Browse…** beside the path opens a folder browser instead, from `/` through every folder the service
can see; see "Browsing for a folder". Each root has:

- **A name**, fixed once registered: everything you register in the root refers to it by name. It can't be empty,
  hold a `/` or a control character, or begin or end with a space.
- **A path**, the absolute path of a folder. If the folder doesn't exist yet, tick **Create this folder** when you
  register the root (`root register --create`, or `"create": true` in the API), whatever its kind: Stage Select
  creates it, and any missing folders above it, as the service's user, then registers the root. If it can't, such as
  when the service's user may not write to the folder above, the file system is read-only, or a file is in the way,
  it registers nothing and says why. The root's registration records the folder it created, and the service's log
  says so. Without the choice, a missing folder is refused.
- **A kind**, which says what the root holds and whether Stage Select may write to it:
  - `sources` (**Source sets** in the workbench), for your source sets. Always read-only: Stage Select changes only
    the source sets you let it change. Each source set has the switch **Stage Select may change this source set**,
    on by default, which lets repairs fix its files and lets single copy place its games into your play library
    folders (see "Source sets"). The root keeps the paths of those source sets as its **writable paths**; the
    workbench shows them, and you switch each on its source set. A new root is `sources` unless you say otherwise.
  - `library` (**Play library**), for your play library folders. Always writable.
  - `ingest` (**Ingest folder**), an ingest folder, where new files arrive (see "Ingest folders"). Always writable.
  - `additions` (**Additions sets**), where your additions sets live, one folder per system (see "Additions").
    Always writable, and there is at most one.

  You don't choose whether a root is writable: its kind does. Stage Select checks it can write to the folder when you
  register a root of a writable kind, or change a root's kind or path. A source set goes only in a `sources` root,
  and a play library folder only in a `library` root.
- **Its ceilings**, the most every job together may do in it; see "Jobs". You set them with the root, or under
  Settings, then Jobs, then Ceilings.

No part of a path inside a root may be a symlink: not a source set's, a play library folder's, or where you move a
play library folder. The root's own path may be one. Registering a path through a symlink, or moving a folder to one,
is refused, naming the symlink, wherever it leads. An audit and a build or repair then always agree on what a source
set's folder is. If a folder you registered has since become a symlink, it is never read through it. A source set's
audits and checks for changes are refused, naming the symlink. A play library folder's check records that it can't be
used, naming the symlink, and reads nothing in it. The workbench shows either as "Folder unusable" with those words,
and a source set whose folder is gone shows the same way. Put the real folder back at its path, or register the
folder the symlink leads to.

Each change records who made it and when: the workbench shows the latest, and `GET /api/v1/roots/{name}/changes`
lists them all.

What you can't change, and what a change does:

- A root's name can't change. To use another name, register a new root.
- You can't unregister a root while anything is registered in it, such as a source set, a library folder, an ingest
  folder or an additions set; while it holds kept files you can still delete, even of something you've unregistered;
  or while work that hasn't finished reads or writes in it. You're told what holds it. Unregister or finish those
  first. Unregistering a root touches no file.
- You can't change its kind while anything holds it from being unregistered. Changing an empty root between
  `sources` and `library` makes it read-only or writable with it.
- You can't change its path to where a source set in it would sit inside, or hold, a source set in another root:
  source sets never nest.
- You can't change its path or its kind while a job runs on it. A plan counts wherever it reads or
  writes: a repair writes to its source set, to each play library folder holding placed games it changes, and to
  each ingest folder it fills a game from.
- You can't change its path while an approved plan that hasn't finished writes to it. Letting Stage Select change
  one source set waits only for unfinished work writing to that source set.
- Stopping Stage Select changing a source set voids each approved plan not yet started that would write to that
  source set: its job fails, having changed nothing, and you're told which plans. A plan already under way there must
  finish first. Plan again once the source set is as you want it.
- Unregistering a source set takes its path out of its root's writable paths once no kept files of it are left to
  delete. The change is recorded as made by "Stage Select, unregistering a source set".
- A plan you approve while a root it uses is being changed is refused, changing nothing: review it again.

```sh
stage-select root list
stage-select root register <name> <path> [--create] [--kind sources|library|ingest|additions] [--readers N]
    [--read-mib-per-s N] [--write-mib-per-s N]
stage-select root edit <name> [--path <path>] [--kind …] [--readers N|default] [--read-mib-per-s N|default]
    [--write-mib-per-s N|default]
stage-select root unregister <name>
stage-select root holds <name>
```

`root list` prints each root's name, path, kind, where Stage Select may write to it, and your ceilings for it.
`root register --create` creates the root's folder first if it is missing, and says so. `root edit` changes only
what you give, and `default` clears your value of a ceiling. To switch one source set, use `set edit` (see "Source sets"). The commands work on the store directly, so stop the service first, or use the workbench or
the API while it runs.

### Permission policy

Your permission policy is the mode and group you want your files and folders to have: a file mode such as `0660`, a
folder mode such as `2770` (setgid included, so new files take the folder's group), and, if you like, a group by its
number, as `id -g` shows it. You set one for every root, and any root's own in its place, under Settings, then Roots,
in the workbench, or with `PATCH /api/v1/settings` (`"permissions": {"global": {"file_mode": "0660", "folder_mode":
"2770", "group": 1000}, "roots": {"NAME": {…}}}`). Without one, files keep the host's defaults and nothing is compared.
A policy that wouldn't let a file's owner read and write it, or a folder's owner read, write and open it, is refused,
as is a group Stage Select isn't in.

- **What Stage Select writes gets it.** Every file and folder a build, a repair, an ingest move, a placement or an
  addition writes, and each folder it creates for a source set or a library folder, is given your policy as it is
  written. It changes a mode only of what it owns, and a group only to one it is in. What comes out otherwise, as an
  access control list's mask may make it, is what the next check reports. Its own `.stage-select` folders keep their
  own rule (see "Library folders and builds").
- **Each check compares it.** A check for changes of a source set, and a library folder's check, compare the
  permissions of what they already look at with your policy: no other pass is made. The **Permissions** list of a source
  set's **Source** stage, or of an open library folder, shows what differs, from its latest check since the service started. A difference
  never makes a source set stale or a library folder drift, and never stops an audit or a build.
- **What Stage Select owns, it restores through a plan.** In a library folder, and a source set Stage Select may
  change, the Permissions list offers to restore what differs. It restores only what you reviewed: once your policy
  or the folder changed since the check, it changes nothing and asks you to check again.
- **What it can't restore, it explains.** A file another user owns, a group Stage Select isn't in, and every file of
  a source set it may not change come with what is wrong, what you chose, and one command to run on the host, such
  as `find '/data/games/nes' -name .stage-select -prune -o \( -type d -o -type f \) -exec chown -h 4015 {} +` as root,
  then check again. The command leaves every `.stage-select` folder as it is, since those keep their own permissions.
  The path is as Stage Select sees it: if it runs in a container, use the host folder mounted there. Stage Select never
  re-creates a file to change its owner.

### Starting the service

A few things come from `serve`'s flags, or the environment variables that match them, because the service needs them
before it opens the store, or because the workbench mustn't be able to change them: who can reach the workbench, for
one. There is no configuration file. A change takes effect when you restart the service.

| Flag | Environment variable | What it does | Default |
| --- | --- | --- | --- |
| `--store` | `STAGE_SELECT_STORE` | the store directory; see "Store" | none; the image's is `/store` |
| `--listen` | `STAGE_SELECT_LISTEN` | the address the service listens on | `127.0.0.1:8080`; the image's is `0.0.0.0:8080` |
| `--ui` | `STAGE_SELECT_UI` | the workbench's built bundle, served at `/`; see "Workbench" | none; the image's is `/ui` |
| `--clone-lists` | `STAGE_SELECT_CLONE_LISTS` | the clone lists selection reads | `/opt/clone-lists` |
| none | `STAGE_SELECT_CURATED_LIST` | the curated list an arcade selection can keep to; see "Selection" | `/opt/curated-list` |
| `--token-file` | `STAGE_SELECT_OPERATOR_TOKEN_FILE` | the file holding your operator token; see "Auth" | none |
| `--identity-header` | `STAGE_SELECT_IDENTITY_HEADER` | the header your authenticating reverse proxy names you in; see "Auth" | none |
| `--trusted-proxies` | `STAGE_SELECT_TRUSTED_PROXIES` | the proxies that header is trusted from, as comma-separated CIDRs; see "Auth" | none |
| `--dev-identity` | `STAGE_SELECT_DEV_IDENTITY` | for local development, the identity of a request with no credential; see "Auth" | none |

A flag you give wins over its environment variable. The service refuses to start, saying which flag and environment
variable to fix, when it has no way to authenticate you, or when the auth settings don't fit together; see "Auth".

### Operations settings

The workbench's Settings page holds every other setting, each in its group: Source sets, Jobs, Fetching DATs, Ingest
folders, RomM and Notifications, and Storage. Each applies as soon as you save it, without a restart, and is kept in the store, so
a backup of the store keeps it too.

| Setting | What it does | Default |
| --- | --- | --- |
| Job pace | the share of each ceiling jobs use: gentle, default or unthrottled; see "Jobs" | default |
| Ceilings | under "Adjust ceilings", your own value for each ceiling of the host and of each root, each a whole number of at least 1: jobs at once, hash workers and readers at most 1,024, archive workers (7z) at most 64, large CHDs at once at most 16, and read and write rates at most 1,048,576 MiB/s; see "Jobs" | none: calibration, then the CPU count; 2 archive workers; 1 large CHD at once |
| 7z archives | the largest dictionary a 7z in an ingest folder may need, from 1 to 4,096 MiB, shown with the memory it may cost; see "Ingest folders" and "Memory" | 128 MiB |
| Retention | full audits and full selections each source set keeps, from 1 to 10,000 | 20 each |
| Path templates | the paths registration proposes for a source set and a library folder; see "Path templates" | `{provider}/{dat}`, `{platform}` |
| Checking source sets | how often each audited source set is checked for changed files, at most every 525,600 minutes (a year); 0 checks only when you ask | every 360 minutes |
| Fetching DAT revisions | whether newer DAT revisions are fetched from Redump and from MAME, and with MAME its support files; see "Fetching DATs" | off |
| Ingest folders | for each ingest folder, how long an item stays unchanged before it is assessed, up to 86,400 seconds (a day), and how often it is scanned on its own, every 1 to 10,080 minutes (a week) | 60 seconds; only when you ask, and once arriving items could settle |
| Webhook | the URL events are posted to, the secret they are signed with, which events, and your workbench's address for their links; see "Notifications and metrics" | off |
| RomM | whether to use RomM, its address, a RomM token, and the root RomM's library is in; see "RomM" | off |

Calibration, under Jobs, starts a calibration and shows its results; see "Calibration".

The webhook's URL and secret are write-only: once saved, the workbench and the API say only whether each is set, and
you can replace or clear it, but not read it.

The API reads them with `GET /api/v1/settings` and changes them with `PATCH /api/v1/settings`; see "HTTP API". When
they change, every open workbench hears of it and shows them as they are now.

### RomM

Stage Select can work alongside a [RomM](https://github.com/rommapp/romm) that serves your play library. It is off
until you turn it on, and a RomM that is down or refuses a request never stops an audit, a selection or a build.
Stage Select is tested with RomM 5.4; another release may work, and testing the connection says
when yours is untested. To set RomM up beside Stage Select, see "Using with RomM".

Under Settings, then RomM, you set:

- **Address.** RomM's address, such as `http://<domain>:8080`, with no path after it. Use `https` unless RomM is on
  your own network: the token is sent with every request.
- **Token.** In RomM, create a client token for a user that isn't an admin, with the scopes `roms.read`,
  `platforms.read`, `collections.read`, `collections.write` and `tasks.run`. Add `me.read` to see which user it
  signs in as. The token is write-only, like the webhook's secret. Your saved token is sent only to the address you
  saved it with: to change the address, enter the token again.
- **Root.** The root that is RomM's library folder, the folder whose subfolders RomM reads as platforms. Each library
  folder directly in it is the RomM platform its folder name gives, such as `gba`; the table under the section shows
  each library folder's platform, or why it has none: it is outside that root, nested deeper than RomM reads, or missing from disk. Folders are compared
  where they really are, so a root reached through a symlink still matches.

Turning RomM on needs all three. **Test the connection** checks the address and token without saving them: it shows
RomM's version, the user the token signs in as, warns when that user is an admin, and names each scope the token
lacks.

**The store holds the token.** Like the webhook's secret, the RomM token is kept in the store, so every backup of the
store holds it too. Keep backups where only you can read them, and if one leaks, delete the token in RomM and create
another.

#### The scan after a build

When a build, a library cleanup or a restore of a kept file changes files in a library folder, Stage Select asks RomM
to scan that folder's platform once the job ends, with a quick scan of that platform alone. A job that changed
nothing, or only forgot files already gone, asks for no scan, and neither do repairs, additions or unregistering. The scan needs the token's `tasks.run`
scope.

Stage Select follows the scan for up to 10 minutes after the job ends; the library folder is free meanwhile. While
RomM is busy with another scan, it asks again, waiting longer each time. Each request uses your RomM settings as they
are then, so a token you replace meanwhile is used from the next request. If you turn RomM off or change its address
or root meanwhile, or Stage Select stops, it stops following the scan and doesn't follow it again. The job's detail
shows how the scan went under **RomM scan**:

- **Scanning**: RomM is scanning now.
- **Scanned**: RomM finished scanning.
- **Scan failed**, **Scan timed out**, **Scan not followed**, **RomM unavailable** (RomM has no scan worker running)
  or **Scan error**: RomM didn't scan, or Stage Select can't tell whether it did. The detail says why; scan the platform in RomM.
- **No platform**: the folder isn't one RomM platform, being nested deeper than RomM reads or missing from disk, so
  RomM wasn't asked.

Each of these is a warning: the job keeps the state it ended in. A library folder outside RomM's root shows nothing.
In the API, the job's `romm_scan` holds `{"platform", "outcome", "task_id"?, "detail"?, "requested_at", "ended_at"?}`,
`outcome` being `requested`, `finished`, `stopped`, `failed`, `timed_out`, `unavailable`, `error` or `unmapped`.

#### The Additions collection

Once RomM finishes a scan a build asked for, Stage Select updates a public collection in RomM named **Additions**. It
holds every addition built into a library folder that is a RomM platform: each is found in RomM by its SHA-1, then
added, and anything else in the collection is removed. Stage Select makes the collection the first time, and again
if you delete it in RomM. If your token's user already has a collection named **Additions** that Stage Select doesn't
know, it uses that one. It knows the collection by RomM's id, not its name, so renaming it in RomM is fine, but
other changes you make to it are undone at the next build, and a collection you make private is shared again.

An addition RomM hasn't indexed can't be added. The job lists it as unresolved, which is a warning: RomM may not
have scanned it yet, or may not hash files on that platform. Updating the collection needs the token's `roms.read`,
`collections.read` and `collections.write` scopes. Without `collections.write`, Stage Select doesn't touch any
collection, and the warning names the missing scope. If you turn RomM off or change its address meanwhile, or Stage
Select stops, the update stops, and the next build RomM scans brings the collection up to date.

Turning RomM off, or changing its address, deletes the collection. Stage Select uses the address and token you had
saved before, in the background: saving your settings never waits for RomM. If RomM can't delete it then, Stage
Select keeps that address and token in the store, like your saved token, and tries again each time the service
starts and before the next update, until RomM deletes it or says it is already gone.

The job's detail shows how the update went under **RomM collection**: **Collection updated**, **Update stopped** or
**Collection error**, with the detail for a warning. In the API, the job's `romm_scan.additions` holds
`{"outcome", "collection_id"?, "members", "added", "removed", "unresolved"?, "detail"?, "synced_at"}`, `outcome`
being `synced`, `stopped` or `error`, and `unresolved` the names of the additions RomM hasn't indexed.

#### Comparing RomM's view with your library folder

Once the scan a build asked for finishes, Stage Select reads every ROM RomM lists for that folder's platform, with
their files, and compares them with the files your builds made there. It needs the token's `roms.read` and
`platforms.read` scopes. An open library folder's **RomM** part shows the latest comparison: how many files agree, and each
file RomM sees otherwise, flagged as one or more of:

- **Unidentified**: RomM matched the file's game to no game.
- **Title differs**: RomM's name for it isn't the DAT's, once tags such as `(USA)`, case, punctuation and an article
  moved to the end (`Legend of Zelda, The`) are set aside.
- **Hash differs**: RomM's SHA-1 for the file isn't what the build wrote, or RomM doesn't list the file. A ZIP is
  compared by the files inside it, a CHD by the SHA-1 in its header, and each file of a game of several files, such
  as a disc's tracks or an `.m3u` folder's discs, on its own. A hash RomM didn't compute isn't a difference.

Stage Select never changes what RomM matched: fix a match in RomM, or use a file's **Ask RomM to scan again**, which
scans an unidentified ROM for a match and any other ROM again whole. It needs the `tasks.run` scope, and RomM turned
on; if RomM refuses, the part says why. Once you change RomM's address, or the folder's RomM platform, a comparison's
ROMs may not be the ones RomM lists now, so a rescan from it is refused until you compare again. **Compare again**
compares now, without waiting for a build. Files your builds didn't make aren't compared: checking the folder covers
them. Only the latest comparison of each folder is kept; one that couldn't read RomM says why, as does one that ran
out of time because RomM took more than 10 minutes to list the platform's ROMs. One read while you turned RomM off or
changed its address or root is discarded. The part shows a new comparison as soon as it is kept. In the API,
`GET /api/v1/libraries/{id}/romm` returns it.

### Browsing for a folder

Every path you register has a **Browse…** button beside it: a root's path, a source set's path in its root, and a
library folder's path in its root. It opens a folder browser at the folder the field names, or, when the service
can't list that folder, at the top, saying so. When that folder doesn't exist yet, the browser says **This folder
doesn't exist yet** and offers to create it: **Create this folder** for a root, **Create an empty source set** for a
source set. That puts the path in the field and ticks the same choice in the form; the folder is created when you
register. For a root, the top is `/`, so you can browse every folder the
service can see. For a source set or a library folder, the top is the root you chose, and you choose a folder in it.

The browser shows the trail of folders from the top, each a link back to it, then the folders in this one, sorted by
name. Each says whether it is a symbolic link, whether the service can't write to it, and the root it is in,
unless you're browsing in that root. Open a folder by clicking it or pressing Enter, go up with **Up a folder**, and put the folder in the field with
**Choose this folder**. Arrow keys, Home, End, Page Up and Page Down move through the folders, and Escape closes the
browser without choosing. It leaves out hidden folders (their names start with a dot) and `lost+found` unless you
tick **Show hidden folders**, and lists at most 500 folders, saying when it left some out. It reads only the folders'
names and whether it can write to each, and changes nothing: you still register the path as before, and the service
checks it then.

In the API, `GET /api/v1/folders?path=` lists a folder's folders, and answers `404` for a folder that doesn't exist.

### Path templates

When you register a folder, a path template proposes its path in the root from the DAT, so you don't type it in full.
Its tokens are:

- `{provider}`: the DAT's provider, such as `No-Intro` or `Redump`; a DAT whose provider is unknown has none, so you
  type the path;
- `{dat}`: the DAT's header name, such as `Atari - Atari 2600`;
- `{platform}`: the front end's folder name for the system, such as `atari2600`.

A source set's path is proposed from its path template, by default `{provider}/{dat}`: the Atari 2600 DAT gives
`No-Intro/Atari - Atari 2600`. The library folder template, by default `{platform}`, proposes the library folder a play
library build writes to, in a writable root pointing at the front end's `roms/` folder: `atari2600`. You can change
either default under Settings, then Source sets, use another template when you register, or type the path yourself.

The proposed path keeps every character of the provider and DAT name as it is. It must be relative to the root, not
empty and without `..`, and registration refuses a path through a symlink (see "Roots"). Folders are separated with
`/`: a path with a `\` or a drive such as `C:` is refused. A template that could never give a valid path, such as an
empty one or one starting with `/` or `../`, is refused when you save it. A template only proposes: when
you change it, source sets you already registered keep their paths.

`{platform}` comes from a table in this repository, `crates/api/data/platforms.tsv`, of No-Intro and Redump DATs and
the system folder names ES-DE uses that RomM also reads as the same system, and of MAME's ListXML, whose folder is
`arcade`. A system they name differently, such as
the Commodore Plus/4, isn't listed. A dump-format qualifier at the end of a DAT's name, such as `(Headered)` or
`(Decrypted)`, doesn't change its system. A DAT the table doesn't list has no `{platform}`: the workbench says so, and
you type the path.

## Commands

```sh
stage-select dat import <DAT file> [--source-url <url>]
```

Imports an unmodified DAT file as a DAT revision, recording its SHA-256, original filename, import time and source
URL, and what the DAT says about itself: its format (Logiqx XML, MAME ListXML or a MAME software list), name,
description, author, homepage, URL, version and date. You don't say who publishes it; the DAT does:

- a Logiqx DAT whose header gives its homepage as `No-Intro`, or a URL on `no-intro.org`, is from No-Intro;
- a Logiqx DAT whose homepage, URL or author names `redump.org` is from Redump;
- a Logiqx DAT whose author is `FinalBurn Neo` and whose homepage or URL is on `neo-source.com` is from FinalBurn Neo,
  wherever you got the file; a site's own DAT of FinalBurn Neo's sets, without that author and site, is not;
- a MAME ListXML or software list is from MAME, the ListXML named `MAME` with its build as its version, and a
  software list named as its list, such as `nes`;
- a DAT the service fetches is from the provider it fetched it from.

A Logiqx DAT whose header names no provider, or more than one, has an unknown provider. A DAT is identified by its
provider and name, written `<provider>/<name>`, such as `No-Intro/Atari - Atari 2600`; a DAT of unknown provider is
identified by its format instead, such as `unknown-logiqx/<name>`, so a Logiqx DAT named `nes` is never mistaken for
MAME's `nes` software list. Each import of new bytes adds a DAT revision of it. A DAT with no name to know it by is
refused, saying what is missing.

The store keeps one spelling of each provider: registering a source set, importing a cue pack or setting a storage
policy for `redump/<name>` means `Redump/<name>`. If your store holds one DAT under two spellings of its provider, upgrading
it merges them into the first spelling, with every revision and source set; if each spelling had an additions set,
the earlier stays registered and the other is unregistered, its folder left as it is. Importing the same bytes again changes
nothing and prints the existing DAT revision, restoring its file if the store had dropped it.

```sh
stage-select dat delete <SHA-256>
```

Deletes a DAT revision nothing depends on, even the newest, last or a restored one: it leaves the list of DAT
revisions and the store deletes its copy of the DAT file. No game file is touched. While anything depends on it, the
delete is refused, saying what, and changes nothing: a registered source set or additions set for its DAT (which
blocks every revision of the DAT), an audit or selection not yet pruned, a plan not yet built or finished, a build
that is running, needs recovery or is a folder's current build, a file built from it in your play library or kept
aside from it, a queued or running job, or an ingest folder's DAT import still owed an audit. Nothing is pruned,
forgotten or unregistered to make it deletable. Past audits that are history still name it. A DAT whose last
revision you delete leaves the list; importing the same file again adds it back as a new import.

```sh
stage-select cue-pack import <ZIP file> --dat <provider>/<name> [--source-url <url>]
stage-select cue-pack list
```

`cue-pack import` stores a cue pack, a ZIP of a disc system's `.cue` sheets such as Redump publishes for each system,
for an imported DAT, recording its SHA-256, original filename, source URL, import time and how many cue sheets it
holds. A ZIP with no `.cue` sheet is refused, and so is one listing more than 32,768 entries, holding a cue sheet
larger than 1 MiB, or whose cue sheets expand to more than 64 MiB together. Each cue sheet's checksums are recorded
as it is imported, so planning a repair reads none of the cue pack, and a build reads only the sheets it writes,
within the same limits. Importing the same bytes again changes nothing; a cue pack already
imported for another DAT is refused. A repair of a source set bound to that DAT can then fill a missing cue sheet, or
replace one that doesn't match, from it (see "Repairs"). Stage Select never downloads a cue pack itself. `cue-pack
list` prints each cue pack with its DAT, file, cue sheets, import time and SHA-256.

```sh
stage-select support-file import <file> [--source-url <url>]
stage-select support-file list
```

`support-file import` keeps a MAME support file, `catver.ini`, `languages.ini` or `bestgames.ini` from progetto-SNAPS,
unmodified, by its SHA-256. Its `;; … MAME 0.NNN ;;` header says which file it is and the MAME version it is for,
whatever the file is called; a file whose header names neither is refused. Importing the same bytes again changes
nothing. With fetching from MAME on, the service fetches them for you (see "Fetching DATs"). `support-file list`
prints each support file, imported or fetched, with its MAME version, file, where it came from, import time and
SHA-256.

```sh
stage-select set add <root> [<relative path>] --dat <provider>/<name> [--template <path template>]
  [--coverage-preset <preset>]... [--coverage-region <region>]... [--clone-lists <dir>] [--read-only] [--create]
stage-select set edit <source set> [--may-change | --read-only | --dat <provider>/<name>]
stage-select set coverage <source set> [--preset <preset>]... [--region <region>]... [--clone-lists <dir>]
stage-select set coverage <source set> --clear
stage-select set list
stage-select set history <source set>
```

`set add` registers a folder in a root, such as `sets "No-Intro/Atari - 2600"`, as a source set bound to an imported
DAT. The source set is named by its folder (`Atari - 2600`). Without a path, it registers the path the path template
proposes for the DAT: `--template`, else your source set path template, by default `{provider}/{dat}` (see "Path
templates"). An absolute path, `..`, or a path through a symlink is refused (see "Roots"). Source sets never nest:
a folder inside another source set's folder, or holding one, is refused, naming that source set, in any root. Moving a
root is refused for the same reason when a source set in it would come to sit inside, or hold, one in another root. `--coverage-preset` and
`--coverage-region` give it a coverage, the regions of its DAT's games you keep (see "Coverage"); repeat either and
combine them. Leave both out to cover every game. By default Stage Select may change the source set: repairs may fix
its files, and single copy may place its games into your play library folders; `--read-only` registers it read-only
instead, so repairs are refused and single copy copies each game. The folder must exist, unless you give `--create`
(in the workbench, **Create an empty source set**; in the API, `"create": true`): Stage Select then creates it, and
any missing folders above it in the root, for ingest to fill. It creates only folders that resolve inside the root,
and only for a source set it may change, as creating it writes to a read-only `sources` root: `--create` and `--read-only`
can't go together. The new source set is empty, so its first audit counts every game missing; a repair then fills
it from your ingest folders. The source set records who had its folder created and when, and the service's log says
so. `set edit` prints whether Stage Select may change a
source set; `--may-change` or `--read-only` switches it, as its system's settings column does in the workbench, and lists each approved
plan the switch voided (see "Roots"). `set edit --dat` binds the source set to another imported DAT of the same
DAT format, in place, as **Change DAT…** does in the workbench (see "Changing a source set's DAT"). `set coverage` prints a source set's coverage. With `--preset` or
`--region`, both repeatable, it sets the coverage to those regions instead, and `--clear` covers every game again; it
moves no file and needs no new audit. Region and preset names are checked against the clone lists, `--clone-lists`
or as for `select`, so setting a coverage needs them; clearing one doesn't. `set list` prints each source set with the DAT revision it was last verified against:
its latest audit's, the latest being the last to finish. `set history` lists a source set's audits, latest first, with
the time, DAT revision, counts (with the games carrying each warning, such as `header_missing=2`, when any do),
evidence, and whether the full audit is kept or only its summary.

```sh
stage-select audit --set <source set> [--revision <sha256 prefix>] [--evidence <quick|incremental|full>]
  [--output <report file>]
```

Audits a registered source set, read-only, and records it. Like the stateless audit, it never follows a symlink in
the source set: a symlinked file or folder is an unreadable entry that names the link. Without `--revision`,
the DAT revision is the latest audit's, else the newest revision of the bound DAT (also when the latest audit was
against a DAT the source set is no longer bound to), so a newer DAT revision is
adopted only when you name it. The entries and game statuses are written in one transaction when the audit finishes,
and the report below is generated from them. Afterwards, audits beyond the number your retention setting keeps are pruned to a
one-row summary; the latest audit, and any audit cited as provenance, are never pruned.

An audit is incremental unless you choose otherwise. The store records, for each file whose payloads were all read,
the checksums and the file's device, inode, size, modification time and status change time. An incremental audit
reuses that read when all five are unchanged, and reads the file again otherwise, or where it is a placed file that
matches your DAT and has no SHA-256 recorded yet. This change test is a heuristic: a
file rewritten in place with its times put back would pass it, so its entries keep the time their payload was read
and say the read was reused. `--evidence full` reads every payload again. `--evidence quick` reuses every
unchanged read, those placed files' included, and takes the remaining ZIP members as claims, as for the stateless audit. Each entry is
matched against the DAT revision afresh, so an audit against a newer DAT revision reuses the checksums and compares
them with the new ROMs. The read, reused and claimed counts go to stderr, and `set history` shows each audit's
evidence.

```sh
stage-select fixdat <source set> [--scope coverage|dat | --selection <id>] [--output <file or folder>]
stage-select have-miss <source set> [--selection <id>] [--output <file or folder>]
```

Both export what a source set lacks by its latest audit, against that audit's DAT revision, and read nothing else: they
never fetch or acquire a game. `fixdat` writes a fixdat, a Logiqx XML DAT another tool can use to find what you lack. It
lists each missing game with all its ROMs, and each incomplete game with only its missing ROMs, in the DAT's order, with
each ROM's size and exactly the hashes the DAT gives. A missing MAME disk is listed as a `<disk>` by its name and SHA-1,
which other tools read; Stage Select reads disks only from MAME's ListXML, so a fixdat imported as a DAT lists no disks,
and a game that lacks only disks is complete against it. Its header is named `fixdat_<DAT name>`, and its description
names the source set, the DAT, the DAT revision's SHA-256 and the audit with the date it finished. When the DAT names a
header rule, so does the fixdat, since its ROM sizes and hashes leave out the header as the DAT's do.
`have-miss` writes a CSV with one row per game:

| Column                     | What it holds                                                                    |
|----------------------------|----------------------------------------------------------------------------------|
| `game`                     | the game's name in the DAT                                                       |
| `status`                   | `complete`, `incomplete` or `missing`                                            |
| `present_roms`             | the ROMs you have                                                                |
| `missing_roms`             | the ROMs you lack                                                                |
| `available_elsewhere_roms` | the ROMs you lack that are inside another game's ZIP or folder in the source set |

ROM names in a cell are separated by `|`, which no file name holds. With `--selection`, either export covers only
the games that selection kept, which must be a selection of the same source set against the latest audit's DAT
revision. When the source set has a coverage, `fixdat` lists only the games in it by default, and its description
names the coverage; `--scope dat` lists every game of the DAT instead, and `--scope coverage` on a source set without
a coverage is refused. `have-miss` lists every game of the DAT, whatever the coverage. Both write to stdout; `--output` writes to a file, or into a folder under the export's own name, such as
`fixdat_<DAT name> (<date>).dat` or `have-miss_<DAT name> (<date>).csv`, the date being the audit's. A source set with
no audit yet is refused: audit it first.

```sh
stage-select ingest register <ingest root>
stage-select ingest scan <ingest root>
stage-select ingest items <ingest root>
```

`ingest register` registers a root of kind `ingest` as an ingest folder, writing its marker; see "Ingest folders".
`ingest scan` scans it now, and `ingest items` lists each item with its state and what is proposed for it.

```sh
stage-select set holds|unregister <source set>
stage-select library holds|unregister <library folder id>
stage-select additions holds|unregister <system>
stage-select ingest holds|unregister <ingest root>
stage-select library remove <library folder id> <game>... [--action send-back|set-aside|delete]
stage-select library restore <library folder id> <game>...
stage-select library delete <library folder id>
stage-select library recreate <library folder id>
stage-select root holds <root>
stage-select profile retire|restore <selection profile>
stage-select unregistered list
stage-select unregistered history <source-set|library-folder|additions-set|ingest-folder> <id>
stage-select unregistered forget <source-set|library-folder|additions-set|ingest-folder> <id>
```

`holds` prints what holds a registration: each reason it can't be unregistered yet, such as a library folder built
from a source set or a job working on it. `unregister` unregisters it when nothing does; see "Unregistering". `root
holds` lists what is registered in a root, which you unregister before you unregister the root; see "Roots".
`profile retire` hides a selection profile from new choices, and `profile restore` offers it again. `unregistered
list` lists what you unregistered with the history the store still holds for it, `unregistered history` shows that
history (its audits, selections, builds and jobs) by the id `list` prints, and `unregistered forget` removes it.
`library remove` plans removing games from a library folder, set aside unless you choose another action, for you to
review and approve in the workbench; `library restore` restores them, so the folder's next build puts them back. See
"Library folders and builds". `library delete` plans deleting a library folder, for you to review and approve in the
workbench, and lists anything it would leave in the folder; see "Unregistering". `library recreate` plans
recreating a library folder whose folder or marker you deleted, for you to review and approve on the open folder in the
workbench: it lists the folders it creates and each placed game whose only copy was lost there, which recreating the
folder gives up. To keep such a game, add it to an ingest folder and plan a repair first. Planning is refused while
the folder's root is missing, or when the folder would be made on another disk than its files were on, as when its
share isn't mounted.

## Service

```sh
stage-select serve [--listen <address:port>] [--ui <dir>] [--clone-lists <dir>] [--identity-header <name>
  --trusted-proxies <cidr>,…] [--dev-identity <name>]
```

Runs the Service: the `/api/v1` JSON API, and the jobs that run audits and selections. It listens on `--listen` or
`STAGE_SELECT_LISTEN`, by default `127.0.0.1:8080`, and holds the store, and its lock, until it stops on SIGTERM or
Ctrl-C. While it runs, the store commands above fail with "the store is in use"; use the API, or the headless audit
below, instead. This is the supported way to run Stage Select on your server. With `--ui` or `STAGE_SELECT_UI` naming
the workbench's built bundle, it also serves the workbench at `/`; see "Workbench". Selections and previews read the
clone lists named by `--clone-lists` or `STAGE_SELECT_CLONE_LISTS`, else `/opt/clone-lists`, as for `select`. Without
them the Service still starts and runs audits, and refuses selections and previews, saying why. Every flag has an
environment variable; see "Starting the service".

### Auth

Every API path but `/api/v1/health` needs you to authenticate. Outside the API, the workbench's assets and `/metrics`
(see "Notifications and metrics") need no authentication. The Service refuses to start without a way to
authenticate you:

- `--identity-header` (`STAGE_SELECT_IDENTITY_HEADER`) with `--trusted-proxies` (`STAGE_SELECT_TRUSTED_PROXIES`):
  your authenticating reverse proxy sets the header, such as `Remote-User`, to your identity. The header is trusted
  only from a peer inside one of the CIDRs, given comma-separated, such as `10.89.0.2/32, ::1/128`, and a request
  carrying it from any other peer is rejected. Any peer inside them can claim any identity, so list your proxy's own
  address alone; see "Image". Each needs the other, and the header must be a valid header name. The
  identity is recorded as the actor of each job the request starts.
- The operator token: a file named by `STAGE_SELECT_OPERATOR_TOKEN_FILE` (or `--token-file`) holds a secret, sent as
  `Authorization: Bearer <token>`. The Service keeps only its SHA-256 and compares in constant time. Jobs it starts
  record the actor `Operator token`.
- `--dev-identity` (`STAGE_SELECT_DEV_IDENTITY`), for local development: a request with no credential is you, under
  that identity. The Service refuses to start with it unless it listens on a loopback address, and refuses an empty
  one.

Any other request, or a wrong token, gets `401`.

### Jobs

An audit started through the API is a job: `queued`, `running`, then `succeeded` or `failed`. Each change of state is
one transaction, and a job runs to the end whether or not its client stays connected. The DAT revision is chosen when
the job is queued, as for `audit --set`, and its file is kept until the job ends. A source set has at most one queued
or running job; starting another is refused with `409`, naming the job.

A job found running when the service starts was cut off by a stop: its unfinished audit is discarded and the job
becomes `interrupted`. What happens next depends on how the service stopped, which its log says as it starts:

- **You stopped it**, as a deploy or a reboot does with SIGTERM: a fresh job (attempt 2) is queued for it. If that job
  is cut off too, it becomes `failed`.
- **It stopped unexpectedly**: it was killed, as at its memory limit, or it crashed. The job isn't queued again, as it
  may be what stopped the service; its `error` says the stop was unexpected, and the most memory the service was seen
  to hold against its limit. No other job starts either, whether it waited or a schedule queues it, and scheduled
  fetches wait. Open the job in Activity and choose **Queue again**, which lets the other jobs run too, or choose
  **Let jobs run** at the top of any page. Through the API, `POST /jobs/{id}/requeue` and `POST /held-jobs/release` do
  the same. A build or a kept files job needs a new plan instead. Restarting the service lets no job run. An ingest
  plan the stop cut off while it moved its items gets an ingest plan job to queue again too, and holds the other jobs
  the same way.

An audit records each file's read as soon as the file is finished, so the fresh job resumes after the last finished
file: it reuses the reads the interrupted job made, and for an incremental audit or quick inventory any earlier ones too, but
only for files that pass the change test above. Claims are not
recorded; a resumed quick inventory takes them again.

Ceilings are the most work the service does at once, shared by every job running at the same time, not given to each:

- **The host's:** `concurrent`, the most jobs that run at once; `hashers`, one pool of hash workers every job's
  checksums share; `readers`, the payload readers of each root that has none of its own; `archive_workers`, the
  most 7z archives decoded at once; and `large_chds`, the most large CHDs, of DVD images over 1 GiB, made at once
  across every build (see "Memory").
- **Each root's:** `readers`, the payload readers, which also decompress ZIP members, shared by every job reading that
  root; `read_mib_per_s` and `write_mib_per_s`, the most it reads and writes each second, in MiB. Roots on one
  storage pool, such as folders of one disk or one ZFS pool, add up: their ceilings together are what the pool sees.

Each ceiling's value comes from the first of these that has one:

1. **Yours:** the value you set under Settings, then Jobs, then Ceilings; for a root's, also with
   `stage-select root edit` or with the root in the API.
2. **The calibration:** the host's knee for `hashers`, each root's knee for its `readers`, and the throughput at that
   knee for its `read_mib_per_s`; see "Calibration".
3. **The CPU count** the service can use, for `concurrent`, `hashers` and `readers`. `archive_workers` defaults to 2,
   `large_chds` to 1, and the byte rates have no limit until something sets them.

"Adjust ceilings" lists each one with what the pace makes of it, the ceiling, where it comes from, and what the
calibration measured and whether that is stale. "Use measured values" clears yours where the calibration measured
one; "reset to defaults" clears all of yours. A root with no write ceiling offers the write throughput its past jobs
reached as a starting value. A ceiling you save applies at once, as a new pace does.

The pace, which you choose under Settings, then Jobs, uses a share of each ceiling, rounded down and never less
than 1:

| Pace          | share of each ceiling | for                                                     |
|---------------|-----------------------|---------------------------------------------------------|
| `gentle`      | a quarter             | leaving disks and CPUs to other services                |
| `default`     | half                  | the default                                             |
| `unthrottled` | all of it, and no limit on reads or writes | an otherwise idle server; the workbench's header says so while it is on |

A build making a CHD compresses it on hash workers: it waits for one, then takes as many more as no job is using, up
to the pace's share, as each CHD begins. So every CHD being made and every job's checksums together stay within the
hash workers, under every pace.

The pace's share of a root's `read_mib_per_s` and `write_mib_per_s` is its byte-rate cap: the most every job together
reads from that root, and writes into it, each second. Under `default`, a `read_mib_per_s` of 400 caps reads at
200 MiB/s, and under `gentle` at 100 MiB/s; `unthrottled` caps nothing. A root has a write cap only once something
sets its `write_mib_per_s`. What caps limit:

- **Each root on its own.** Caps are per root, and roots on one storage pool add up: two roots of one disk, each capped
  at 200 MiB/s, may read 400 MiB/s from it together. Set each root's ceilings so that their sum is what you want
  the pool to see.
- **Only the service's own reads and writes.** A cap holds back what jobs read and write, not other software, so it
  can't promise jobs any bandwidth on a pool other software shares, nor keep that software's load off the pool.
- **Copies, even cloned ones.** Under `gentle` and `default`, a copy counts against its source root's read cap and its
  destination root's write cap even when the filesystem clones the copy rather than moving its bytes, since the
  service can't tell a clone from a copy. A capped copy moves in smaller pieces, at most a quarter second's worth,
  each aligned so that a filesystem that clones blocks still can. Below 64 MiB/s a piece is smaller than 16 MiB, so
  a filesystem that clones only whole records of that size may copy the bytes instead: under a cap that low, that's
  the price of holding to it. Under `unthrottled`, copies move as fast as the filesystem allows.
- **Not the store's own folder.** A build making a CHD writes the disc's tracks into the store's `tmp/` folder, which
  is on no root, and makes the CHD there from them: those bytes count in the job's throughput, but no root's cap holds
  them. Reading the tracks from the source set, and copying the CHD into the play library, count against those roots'
  caps.
- **Not a calibration**, which measures what each root gives.

A cap lets a short burst through after a pause, a tenth of a second's worth, so over a few seconds a root's rate stays
within about a tenth of its cap. Each read, write or copy is let through before it moves, a quarter second's worth at
most and never less than 64 KiB, so even a cap of 1 MiB/s holds. Reads, writes and copies take their turns under a cap
in the order they ask, so jobs that read without pause can't hold a copy back: it takes its turn under both its caps
at once, and moves when that turn comes. While a copy goes from a fast root to a slow one, it holds the fast root's
cap to the slow one's pace for its own chunks, so other jobs reading the fast root may see less than its cap.

A new pace or ceiling applies without a restart, whether you raise it or lower it: to jobs not yet started, to every
running job at its next file, and to the next 7z archive or CHD made. A lower one never stops a running job or a file being read;
it only holds back the next until fewer are at work. A byte-rate cap is quicker: a new one reaches a file being read or
copied within about a second.

When you cancel a job, the work it can drop stops within a tenth of a second, even while it waits on a cap: a build's
staging of a file and its reading of an original it then leaves as it was, and a repair's build of a game it hasn't yet
changed anything for. What a cancelled job still does to finish or roll back what it began waits for its caps as
before: a file a build already put in place, a repair's steps for a game it already changed, and an addition it
started. A cancel never lets bytes past a cap, nor leaves the next jobs to wait for them.

A 7z waiting its turn among the `archive_workers`, or a large CHD among the `large_chds`, stops waiting as soon as you
cancel its job, so the job ends without waiting for another to finish. For a repair, the file it was for isn't written and the 7z stays where
it was; the repair leaves the rest of that game alone too, unless it had already changed something for it, when it
finishes the rest of that game as planned. For an
additions job, the addition fails and the 7z stays where it was. Either job then ends as cancelled. For a build, the
CHD is never begun: nothing is written for the disc, and it stays to be built.

Every job that reads a root shares that root's readers, whatever the job: an audit, a build, an ingest, a repair or a
check each takes one reader for each file it reads, and a copy takes one of the root it reads from.

A selection is a job too, of kind `selection`. It runs one version of a selection profile against the source set's
DAT revision, chosen as for an audit, and records the selection in the transaction that ends the job. A source set
may have one audit job and one selection job queued or running at once. Afterwards, selections beyond the newest
number of selections your retention setting keeps are pruned to their summary; the latest is never pruned.

### Calibration

A calibration measures what this computer and your roots can do, so you can see how many workers are worth running.
It is a job of kind `calibration`, started from the workbench (Settings, then Jobs, then Calibration), through
the API, or with:

```sh
stage-select calibrate --server <url>
```

It measures:

- **The host.** It hashes data it makes up in memory with 1, 2, 4… hash workers, up to the CPUs the service can use,
  through the same hashing audits use.
- **Each root**, ingest roots included. It reads files with 1, 2, 4… payload readers, up to 32, as audits read them.
  It reads the payloads of source sets you audited, those never read first, then those read longest ago; a root with
  no audits is walked instead. Each file is read at most once in a calibration, and on Linux it asks the kernel to
  drop each file from its page cache before and after reading it. It opens each file inside the root without
  following a symlink, so it never reads outside the root. A root that holds less than about 1 GiB is too small to
  measure: when its sweep reads less than that, it adds up the sizes of the root's other files, without reading them,
  to check. A root none of whose files it could open or read is reported unreadable, with why.

A step finds and opens files in batches, then reads each batch, so its time counts only reading. Each step stops after
10 seconds or 2 GiB of reading, or when the root has nothing left to read. A step that spends a minute finding files
without reaching either limit, for example passing over files with nothing in them, ends the sweep there; if that
happens before the first step finishes, or it can't check the root holds about 1 GiB within a minute, the root is
reported timed out. A sweep's knee is the fewest workers within
10% of the fastest step, never past a step that was slower than the one before; a root's sweep stops at that slower
step. The results keep each sweep's steps, its knee and the throughput at the knee, with the CPU count and each root's
path at the time.

A calibration only reads: it never writes to a root. A filesystem that caches what it reads, such as ZFS with its ARC,
can make a root look faster than it is, so calibrate after a quiet period, when little has been read lately.

A calibration goes ahead of every queued job and starts once the running jobs finish; while it runs, no other job
starts, scheduled checks included. The workbench shows how many running jobs it waits for. Only one is queued or
running at a time: starting another is refused with `409`. You can cancel it; it keeps the results of each root it
finished. A calibration found running when the service starts is interrupted, keeping what it finished, and isn't
run again.

A calibration never runs again by itself. Its results are stale when the CPUs the service can use changed since the
host was measured, a configured root was never measured, or a root's path changed since it was measured. The service
says so in its log when it starts, and the workbench marks those rows stale. Stale results keep applying until you
calibrate again. Each row shows the latest calibration that measured it, so a cancelled calibration leaves the earlier
results of the roots it didn't reach.

`calibrate --server` sends your operator token as `audit --server` does, shows progress on stderr and prints a table
of the host's and each root's knee and steps on stdout. It exits non-zero when the calibration is cancelled or fails,
the token is refused or the service cannot be reached.

### Stale source sets

A source set is stale when its latest audit may no longer describe it. These make it stale, and its next audit
clears each:

- **Files changed.** A check for changes, a job of kind `stat_walk`, walks the source set and compares each file's
  size and times with its latest audit, by the change test an incremental audit uses. It reads no payload and writes
  nothing, so it is cheap. A changed, added or removed file makes the source set stale, as does a file the audit
  stamped that can no longer be reached, such as one that is now a symlink. Its history records the check with how
  many files changed, were added and were removed. The Service checks each audited source set once its last check,
  or else its latest audit, is older than your checking setting (360 minutes by default; 0 checks only when you ask),
  so a restart doesn't check everything again, and you can check one or more at any time. A check runs after every
  other queued job, never starts while a repair or build of its source set is queued or running, and stops,
  recording nothing, as soon as a repair or build is queued, or one of its source set starts, so it never holds a
  source set against one. A stopped check ends `interrupted`; the next one starts afresh.
- **A newer DAT revision.** A source set you follow becomes stale when a newer revision of its DAT is imported.
  Following never starts an audit; you choose when to audit against the new revision. A source set you don't follow
  never goes stale on a newer revision. Its history keeps each revision that made it stale, after an audit clears it
  or you stop following.
- **DAT changed.** You bound it to another DAT since its latest audit (see "Changing a source set's DAT"). Its next
  audit, against the new DAT, clears it.
- **Audited by an earlier version.** Its latest audit was made before this version's report, `stage-select.audit/2`,
  whose entries list only the ROMs they count towards. A repair or a build from it is refused, and each library
  folder built from it is stale too. Its next audit clears both. An incremental audit of an unchanged source set
  reuses every read, and a library folder built from a full or incremental audit is current again when it finds
  what that build's audit did. One built from a quick audit can read "source set changed" afterwards, as an entry
  read only by its claim and counting towards no game no longer counts the same way: build it again.

### Changing a source set's DAT

A source set registered against the wrong DAT, such as an Atari 7800 set of headerless `.bin` files registered against
the headered (A78) DAT, can be bound to the right one in place: `set edit <source set> --dat <provider>/<name>`, or
**Change DAT…** under **Rarely needed** in its system's **Settings for this system** column, which shows what the
change does before you confirm it (`GET /api/v1/source-sets/{name}/dat-change?dat=`). Its name, root, path, history, kept files and marker stay, and every
earlier audit, selection and build keeps the DAT revision it used. Then audit it, a full audit is best, and a repair
against the new DAT can fix its files, such as repacking loose files to your storage policy.

- **What's refused.** Only a DAT of the same DAT format: a MAME ListXML's source set can't take a Logiqx DAT, or the
  other way round. It's refused, saying why and changing nothing, while a job of the source set or its library folders
  is queued or running, a repair of it has started, an ingest plan is still moving files into it, or any of its games
  is placed in a library folder under single copy: send them back first, or turn single copy off.
- **What it voids.** Each approved plan not yet started that was made from the old DAT: queued builds of its library
  folders and approved repairs of it. Each fails, having changed nothing, as when you stop Stage Select changing a source set.
- **Coverage.** It keeps its coverage when it still covers any game of the new DAT's newest revision, a World game
  included, and otherwise clears it, so it covers every game. Checking needs the clone lists when it has a coverage.
- **Staleness.** It is stale, as "DAT changed", until its next audit. A repair waits for that audit: one planned
  from an audit against the old DAT is refused. Each library folder built from it is stale, as "DAT changed", until it
  builds a selection of the new DAT; a plan built from a selection of the old DAT can't be approved. The games you
  removed from those folders stay removed, by name, as the names of a set's games usually carry across its DATs.

### Coverage

A source set's coverage is the regions of its DAT's games you mean to keep, such as only the Europe discs of a large
Redump set. It is optional: a source set without one covers every game, and nothing below applies to it. A MAME
ListXML's source sets have no coverage: regions don't describe arcade machines, and the arcade selection's filters
decide which machines your play library keeps. Setting one is refused, and the workbench offers no coverage control
for them, saying why.

A game is covered when any of its regions is, so a Europe coverage covers `Game (USA, Europe)`. A game's regions come
from the tags in its name, read as selection reads them; a `(United Kingdom)` tag counts as `UK`. A World game is
covered by every coverage. A game whose name tags no region has the region `Unknown`: it is covered only when your
coverage names `Unknown`, which no preset includes.

You build a coverage from presets, from single regions, or both. It is saved as the list of regions, so a preset's
name is only a label, and the presets combine:

| Preset               | Regions                                                                                    |
|----------------------|--------------------------------------------------------------------------------------------|
| `USA + Canada`       | USA, Canada                                                                                |
| `Latin America`      | Mexico, Brazil, Argentina, Peru, Latin America                                             |
| `Europe + Australia` | Europe, UK, Ireland, Australia, New Zealand, France, Germany, Spain, Italy, Netherlands, Belgium, Austria, Switzerland, Portugal, Russia, Ukraine, Poland, Scandinavia, Sweden, Norway, Denmark, Finland, Iceland, Greece, Hungary, Czech, Slovakia, Turkey, Croatia, Slovenia, Bulgaria, Romania, Serbia, Estonia, Latvia, Lithuania, Macedonia, Albania, Israel, South Africa |
| `Asia`               | Japan, Asia, Korea, Taiwan, Hong Kong, China, Thailand, Singapore, Indonesia, India, United Arab Emirates |

A region is named as selection names it (the `regions` of `GET /api/v1/vocabulary`). An unknown name is refused, and
so is a coverage of no region at all: clear the coverage to cover every game instead.

Coverage changes how an audit is read, not the audit: every entry is still read, and every game still gets its status
against the whole DAT revision. Changing a coverage moves no file, needs no new audit and doesn't make the source set
stale. What it changes:

- **Counts and status.** The source set's game counts, and the status it shows, count only the games in its
  coverage. A game outside it never counts as missing. The ones you have are counted apart, as outside your coverage,
  and kept: a repair still renames and repacks them like any other game. An entry that belongs only to games outside
  your coverage doesn't make the source set need review; an entry of no game still does.
- **Fixdats.** A fixdat lists only the missing games in your coverage by default, and its description names the
  coverage; you can still export one of the whole DAT. The have/miss CSV lists every game of the DAT, unless you limit
  it to a selection.
- **Repairs and ingest.** A repair never fills a game outside your coverage, and a plan made under one coverage
  can't be approved under another (see "Repairs"). An ingest item that matches only games outside your coverage
  shows as outside your coverage, and isn't proposed to fill them.
- **Selections.** A selection from the source set chooses only among the games in its coverage, and records the
  coverage it was made under. A game outside it is left out, as "outside its source set's coverage". A disc
  outside your coverage still counts towards whether a chosen multi-disc game is whole. Changing the coverage makes
  stale each library folder built from the source set whose current build was selected under another coverage, as
  "coverage changed", until it is built from a selection made under the new one.

A game's regions are read with the clone lists selection uses. Without them, a source set with a coverage shows its
counts for the whole DAT and says its coverage couldn't be applied; setting a coverage, counting games by region,
previewing a change, exporting a fixdat of your coverage and planning its repair are refused; and an ingest item that
matches a game can't tell whether your coverage includes it, so it isn't proposed to fill it until they are. Clearing
a coverage works without them.

You set a coverage when you register a source set, or later: in the workbench, where a preview says how many missing
games your coverage counts now and after saving, and which library folders would become stale (see "Workbench"); with
`set add` and `set coverage` (see "Commands"); or through the API (see "API").

### MAME source sets

A source set bound to MAME's ListXML (the DAT named `MAME`) holds arcade machines. It works as any other source set,
with these differences, each described where it applies:

- **Set layout.** Its ZIPs are kept non-merged (the default), split or merged, as the storage policy's set layout
  says; an audit accepts any of them, and a repair repacks towards yours (see "Storage policy").
- **Disks.** A machine's disks are CHDs, kept as a merged CHD set, in a folder named for the family's parent,
  `<parent>/<disk>.chd`, whatever the set layout. A full audit proves each by reading it whole (see "Report"). A delta CHD,
  which needs its parent CHD to be read, is unreadable: replace it with a self-contained CHD.
- **Dependencies.** A machine's BIOS and devices are games of their own, each with its game status. A machine's own
  status never depends on them; its audit names them, and a play library lacking one is incomplete (see "Report" and
  "MAME library folders").
- **Not dumped, bad dumps and optional ROMs.** A ROM with no good dump known matches no file and doesn't count; a
  known bad dump counts like any other; an optional ROM need not be present. A machine with nothing a file can match,
  such as a device with no ROMs, is **nothing to check**, counted apart from complete, incomplete and missing games.
- **No coverage**, as above.
- **Selection.** Its selection is an arcade selection, which reads the MAME support files `catver.ini`,
  `languages.ini` and `bestgames.ini` when you have them (see "Selection"). With fetching from MAME on, under
  Settings, then Fetching DATs, the service fetches them for you (see "Fetching DATs").
- **Play libraries.** A library folder of it holds each selected machine ready to play, for one MAME version (see
  "MAME library folders"). RomM needs its disk folders left out (see "Using with RomM").

A MAME software list is a source set you can audit, but not select from or build.

### FinalBurn Neo's arcade DAT

FinalBurn Neo's arcade DAT, the Logiqx DAT named `FinalBurn Neo - Arcade Games` from FinalBurn Neo (see `dat import`
under "Commands"), is an arcade DAT too, so its source sets work as MAME source sets do: a set layout read from its
`merge=` and `romof`, its disks, its BIOSes as dependencies, no coverage, an arcade selection and play libraries of
self-contained games. Which DAT it is decides this, not its format: FinalBurn Neo's console DATs, such as `FinalBurn
Neo - NES Games`, are ordinary Logiqx DATs, and so is any other arcade Logiqx DAT.

- **Set layout.** A game lists only its own ROMs and names its BIOS with `romof`, so a non-merged ZIP, the default,
  holds the BIOS's ROMs too, and a split or merged set keeps them in the BIOS's own ZIP.
- **Selection.** Its arcade selection reads the same MAME support files, matching machines by short name, which
  FinalBurn Neo shares with MAME for most games; the selection says how many machines `catver.ini` matched, and reads
  the category of the rest from the DAT. Its drivers are `good` or `preliminary`, and a good clone wins its family over
  a preliminary parent. The orientation filter reads each game's `<video orientation>`. Your `arcade` settings for it go
  under its system, `FinalBurn Neo - Arcade Games`. The selection doesn't name a MAME version, and a support file is
  never behind it.
- **Samples** aren't kept, as for MAME.
- **Earlier imports.** If you imported FinalBurn Neo's arcade DAT before Stage Select recognized it, it was kept under
  `unknown-logiqx`. It moves to `FinalBurn Neo/FinalBurn Neo - Arcade Games` the next time the store opens, with its
  revisions, its source sets and their storage settings. As Stage Select now reads its disks, each of those source sets
  loses its coverage and is stale, its DAT changed, until you audit it again; until then a repair isn't planned from
  its earlier audit. A source set you bind to it with a DAT change loses its coverage too, and the change says so.
- **Fetching.** Stage Select doesn't fetch FinalBurn Neo's DATs: import each revision yourself. Two revisions of one
  version and date are ordered by when you imported them.

### Fetching DATs

A newer DAT revision reaches the store in one of two ways: you drop it in, or the service fetches it.

**Dropping in.** Put a DAT file into an ingest folder, or import it on the DATs screen or with `dat import`. It is
recognized from its header, whatever its file name: a DAT whose header names a DAT you already have is assessed as a
DAT you may import, and once you approve the import, the source sets that follow that DAT become stale. A DAT older than the newest
revision you have is recorded, but it doesn't become the newest revision and makes nothing stale. This is the
only way to bring in No-Intro DATs. Stage Select never contacts No-Intro, not even to check for a newer version, and
refuses any address there: download its DATs yourself and drop them in.

**Fetching.** The service can fetch newer DAT revisions from Redump and from MAME's releases. Each provider is off
until you turn it on under Settings, then Fetching DATs; it starts fetching within the hour. Then it fetches only
for the systems a registered source set follows, and only those DATs:

- **Redump**: the system's DAT, and its cue pack and SBI pack where Redump publishes them; nothing Redump doesn't
  publish for a system is asked for. A source set follows a
  Redump DAT when it is bound to a DAT from Redump, under the DAT's own header name (such as
  `Sony - PlayStation`).
- **MAME**: it checks for MAME's latest release, then fetches the ListXML (the DAT named `MAME`) and the software
  lists your source sets follow (each named as its list, such as `MAME/nes`) from that
  release. A software list takes the release's version, such as `mame0270`. A system already fetched from the latest release is not fetched again.

Each system's DAT, cue pack and SBI pack is fetched at most once a day, counting every attempt, whether scheduled or
yours, and each request is sent once, even when two fetches start together. The service checks every hour for
anything due. Requests to a provider are made one at a time, at least a second apart, even across a restart of the
service, and say what Stage Select is and why it asks. **Fetch now** fetches what is due at once; with nothing
due it says when the next fetch may run. A fetch stops at its first error and keeps the last good DAT revision; the
error shows on the DATs screen until a later fetch succeeds. Nothing is fetched from anywhere but the provider itself:
requests, and any redirect, go only to that provider's own hosts, and a redirect anywhere else fails the fetch. While
a fetch runs, the DATs screen updates as each request finishes.

Fetching never starts an audit. A newer DAT revision it brings makes the source sets that follow its DAT stale, as an
imported one does, and you choose when to audit against it. Fetched cue packs join the cue packs you import, and SBI packs
are kept beside them; each is tied to the fetch that brought it.

**MAME support files.** Selecting arcade machines reads `catver.ini`, `languages.ini` and `bestgames.ini` from
[progetto-SNAPS](https://www.progettosnaps.net/support/): each machine's category, its languages and its rating (see
"Selection"). Without `catver.ini`, it reads each machine's category from the ListXML, and the selection says
so. Stage Select doesn't ship
them, as they carry no licence. With fetching from MAME on, the service fetches them from progetto-SNAPS's own GitHub
mirror: it asks the GitHub API which commit the mirror is at,
then fetches each file from that commit. It does so when a source set you register, following or not, is first bound
to a MAME ListXML DAT revision, and again whenever a newer ListXML revision arrives, imported or fetched; a ListXML the
same fetch brings is followed by its support files. They are fetched at most once a day, under the same rules as DATs:
a second between requests, and a stop at the first error, which keeps the last good files and shows on the DATs
screen. A fetch that fails is tried again the next day, until all three have been fetched for the newest ListXML.

Each file is kept unmodified, by its SHA-256, with the commit it was fetched at and the MAME version its header names
(`;; catver.ini 0.289 / 21-Aug-26 / MAME 0.289 ;;` is for MAME 0.289). A file whose header doesn't name the file asked
for, or names no MAME version, fails the fetch. You can also bring them in yourself: drop them into an ingest folder as
`.ini` files, as you would a DAT (see "Ingest folders"), or import them on the DATs screen, with `support-file import`
or with `POST /api/v1/support-files`. The header says which file it is, whatever its name. Files you bring in don't
stop the fetch: with fetching from MAME on, a newer ListXML still brings the mirror's files.

### Selection profiles

A selection profile is named, and every save is a new version, numbered from 1, that is never changed or deleted.
A version is stored as canonical JSON with its SHA-256, so saving a profile with nothing changed creates no version.
A save names the version it started from, and is refused with `409` if a newer version was saved since. A save may
queue a selection for one or more source sets with the new version.

Each system's settings in a profile can opt in to its additions set, which is off by default. When it is on, a build
of that system reads the source set and the system's active additions, each built as a selected title under
its own name. An addition whose file name is taken by a selected game or by another addition blocks only itself,
saying why.

### Storage policy

The storage policy says how each folder stores a game: as one TorrentZip per game, `<game>.zip`; loose, as its
ROM itself under the name the DAT gives it; or as a loose folder, `<game>/` holding the game's ROMs under the names
the DAT gives them. It has two scopes, source sets and play libraries (library folders), each with a global setting
and settings for each system, a DAT as `<provider>/<name>`, as a selection profile has. The default is TorrentZip
everywhere, except for disc systems' source sets, which default to loose folders: a disc system is one whose DAT's
provider is Redump. A system's own setting overrides that default. A system's setting follows the
spelling the store keeps of its provider: one you save for `redump/<name>` before importing any Redump DAT becomes
`Redump/<name>` when you import under `Redump`. If two settings become one system that way, the more cautious wins:
keeping originals wins over following the default, and that wins over deleting them. Only a game with one ROM can be stored loose: a
game with more stays TorrentZip, and so does a game whose ROM's name isn't a plain file name; a plan says which games
and why. Any game can be stored as a loose folder, a single `.iso` as well as a `.cue` sheet and its tracks, unless
its name or a ROM's name isn't a plain file name, is the name of the folder Stage Select keeps its own work in
(`.stage-select`), or two ROMs share a name: then it stays TorrentZip. The same holds for a game
stored loose. Play libraries store loose folders only for disc systems, chosen for each system, laid out as their
disc layout says; any other system's play libraries store TorrentZip or loose. A MAME ListXML's source sets keep every
game as a TorrentZip, whatever format you give source sets, as MAME reads each game from a ZIP: a repair never stores
one loose, and its plan says how many stay TorrentZip.

A disc system's play libraries lay out its discs as their disc layout says, set globally for play libraries and for
each system. The default is the ES-DE layout:

- A disc stored as one file, a CHD or an `.iso`, goes directly in the system folder: `<game>.chd`, `<game>.iso`.
- A single disc stored as a `.cue` sheet and its tracks, as a loose folder, goes in a folder named exactly for its
  `.cue`, the file you point an emulator at: `<game>.cue/` holding `<game>.cue` and its `.bin` tracks.
- A game released on several discs goes in a folder named for its `.m3u`, `<game>.m3u/`, where `<game>` is the
  game's name without its `(Disc …)` tag. The folder holds `<game>.m3u`, listing each disc's `.cue`, `.chd` or `.iso`
  by its bare file name, one per line in disc order, and every file of every disc flat beside it: each disc's CHD,
  `.iso`, or `.cue` and tracks, and any SBI file. A name starting with `#` is listed as `./<file>`, so that no
  emulator reads its line as a comment. Front ends and RomM each see the folder as one game.

The flat layout puts every file of every disc directly in the system folder, and writes no `.m3u`. A disc stored as
TorrentZip is `<game>.zip` in the system folder in either layout. Under the ES-DE layout, a disc of several files that
isn't one `.cue` with its tracks stays TorrentZip, with every other disc of its game, and the plan says why. A game's
name must be one plain name, not a path and not a name Stage Select keeps its own work under: the plan refuses any
other, so the only folders a layout makes are `<game>.cue/` and `<game>.m3u/`. Names that differ only in case or
Unicode form are the same name, so a plan refuses two files, or a file and a folder, that would share one.

The `<game>.cue/` and `<game>.m3u/` folders and each `.m3u` belong to the library folder: a check reads every file in
them, an `.m3u` that changed since it was built is drift and is never written over, and a file a build no longer needs
there, an `.m3u` or SBI file too, goes to your kept files like any other. A build removes a layout folder it left
empty only if a build made it and it is still that folder: one you made stays.

Every file of a game, across all its discs, goes in place together: each disc, each track, its `.m3u` and its SBI
files. If any of them can't be built, the plan builds none of them and names the one in the way; if one fails or you
cancel before they go in place, none does, and the files they replace stay where they are. The files they replace go
to your kept files only once every new file is in place, and while any of them can't be built, its `.m3u` and SBI
files stay too. Changing a game from one layout to the other rebuilds it from its source set the same way, and keeps
its old files aside. A `<game>.cue/` folder you made yourself is never replaced by a file: the plan builds none of that
game's files and names the folder, so you can move it.

A disc system's own setting can also put each disc's SBI file beside it: with "Put SBI files beside discs" on, a build
writes each disc's `.sbi` from the system's latest fetched SBI pack, named for and beside its `.cue` or `.chd`. A disc
the pack has no SBI file for gets none. Turning it off sets the SBI files aside in your kept files. A plan records
the SBI pack it uses: if a newer pack arrives before you run it, the plan is out of date and you review a new one.

A disc system's play libraries can also store each disc as CHD, `<game>.chd`. Only a system's own setting can say CHD,
not the global one, and source sets never can: a source set keeps each file exactly as the DAT lists it. A disc is
stored as CHD when it is one `.cue` sheet and its `.bin` tracks, each whole 2352-byte sectors, or one `.iso` of whole
2048-byte sectors; any other disc stays TorrentZip, with every other disc of its game, and the plan says why. A CD's cue
sheet must name each of its `.bin` tracks once, and no other file. A build makes the CHD itself, laid out as MAME's
`chdman createcd` lays out a CD's or a GD-ROM's and `chdman createdvd` an `.iso`'s, then reads the new CHD back once
and checks every track, or the image, against the DAT's hashes. A CHD that doesn't give back the DAT's files is never put in place: its item fails and says
why. The
checked CHD's SHA-1, which its header holds and which covers its data and its track list, is recorded, and a check of
the folder afterwards reads only that header, never the compressed data: a CHD recompressed by chdman is the
same CHD and isn't drift, but one whose data or track list changed is, and the check says which. A build works in the
store's `tmp/` folder, which needs free space for about the disc's raw size plus
its CHD's size while it runs: it writes the tracks, makes the CHD, reads it back without writing it, and copies it
into place. It removes that work when the item ends or you cancel; a cancel stops the CHD being made before its next
hunk. A build makes a CD's CHD only from a cue sheet whose layout has been checked against chdman's, so that the CHD
is the one chdman would make: tracks of `MODE1/2352`, `MODE1_RAW`, `MODE2/2352`, `MODE2_RAW`, `CDI/2352` and `AUDIO`,
each in a `BINARY` file of its own, with their `INDEX`, `PREGAP` and `POSTGAP` lines in any order, CD-Extra sessions, and a GD-ROM's
single- and high-density areas as Redump writes them. Like chdman, it passes over a line whose command isn't in upper
case, so a sheet whose `FILE` or `TRACK` lines are in lower case can't be made and stays TorrentZip. A disc whose cue sheet uses anything else (cooked sectors such
as `MODE1/2048` or `MODE2/2336`, subchannel data, a `MOTOROLA` or `WAVE` file, several tracks in one file, or a GD-ROM
with a `POSTGAP` line, with a `PREGAP` line other than `PREGAP 00:00:00` before its indexes, with its indexes out of order, with one track in its single-density area, or with a pregap other than Redump's
before each track but the first of each area: two seconds, or three before a last data track) stays TorrentZip, with
every other disc of its game, and the plan says what its cue sheet uses. A plan judges
the cue sheet of each disc its play library selects, and no other: a disc another play library selects has no say in
this one's layout. It reads the sheet from your source set, or, for a disc of it placed in a play library as CHD,
from the copy of the cue sheet the store keeps, and remembers what it found by the sheet's own bytes: a later plan
reads a file again only once it changes. A CHD already in place that a build made, still the file it checked and matching the DAT,
stays CHD even when its cue sheet is one a build can't make again, such as a CHD made by chdman itself: the plan says
the disc stays CHD and couldn't be made again as one. If that CHD changes or is lost, the disc is built again as
TorrentZip, with every other disc of its game; a changed CHD is left where it is, as any file a build didn't make. The discs of one game are put in place together: every disc is made and checked first, and if one
fails, or you cancel before the last is checked, none is, and the game stays as it was. Once any file is set aside or
put in place for them, the rest follow, even if you cancel or the service stops. If one disc can't be put in place, its
checked file and anything set aside are held, the folder takes no new build, and the build says why; it finishes the
game when the service next starts, once that disc can go in place. When the new CHDs replace a game's earlier files, an
earlier file is deleted, if you chose that, only while its CHD is still the file that was checked: the same size and
modification time, and, read whole again just before, the same SHA-256. Otherwise it stays in your kept files. A plan
never adopts a CHD a build didn't write, or one put back from kept files: it sets it aside and builds the disc again,
unless a cleanup adopts it first (see below).

A game's ROMs are never split between formats, and every disc of a game released on several discs, named alike but
for its `(Disc …)` tag, is stored the same way: if one disc has to stay TorrentZip, so do the others, and the plan
says why. This holds whatever the format: a repair proposes, and you choose, alike for every disc of a game. Leaving
one disc as it is leaves every disc, and a plan made with choices that would store the discs differently is refused.
A disc that can't be repaired now stays stored as it is, so no other disc of its game is converted until it can be;
so does a disc whose file can't be read. If you cancel a repair after one disc of a game has been converted, the
repair still converts the game's other discs. If one of them can't be converted, the repair says the game's discs are
stored apart, and the next plan proposes converting it too.

Every write of a game into a folder follows it: a build writes each system's play library in that system's format,
and a repair, including a fill from an ingest folder, writes a source set in its system's format. Saving the policy
(`PUT /api/v1/storage-policy`) changes no file. The next plan for a folder whose format changed proposes converting
each game stored the other way, and a plan made under the old policy is refused at approval. A conversion is a
repair of a source set, or part of a build of a play library: it writes the game in the new format, from what an
audit verified, and moves the original into the folder's kept files.

"Delete originals after conversion", set globally and for each system in each scope, is off by default. When it's on,
a conversion deletes each original only once its converted file is verified: a TorrentZip is opened as canonical and
its members' hashes and sizes match the ROMs exactly; a loose file's hashes match its ROM exactly. The original is
set aside first, then moved into `.stage-select/retained/.deleting` and read back through the same open file, and
deleted only when it still matches what the conversion read and recorded, before it put the converted file in place:
its hash, size, modification time and change time. A check of the folder never changes that record. An original
that changed in any way, even repacked with the same ROMs, or whose converted file doesn't verify, stays in the kept
files, and the plan's outcome says why. Only a game whose ROMs are the same, by name, size and every hash, is
converted; a game whose ROMs changed is replaced, and its old file is kept, never deleted. A conversion the service stopped during ends, when it next starts, with the original either deleted, when
that was proven before the stop, or kept; a file found by its path alone is never deleted.

An arcade system's source sets have a set layout too, which says where a family's shared ROMs live, set globally for
source sets and for each system whose DAT is an arcade DAT, MAME's ListXML or FinalBurn Neo's arcade DAT. Software
lists don't take it.

- **Non-merged**, the default: each game's ZIP holds everything it needs to run, its own ROMs, the ROMs it shares with
  its parent and BIOS, and the ROMs of every device it names through `device_ref`. It takes the most space, and every
  ZIP can be copied alone. A BIOS's or device's own ZIP holds its own ROMs.
- **Split**: a game's ZIP holds only the ROMs it shares with no ancestor, those the DAT lists without a `merge=` that
  names a ROM of its `romof` game. A clone's shared ROMs stay in its parent's ZIP, and BIOS and device ROMs in theirs.
- **Merged**: a parent's ZIP holds what split gives it and each of its clones' own ROMs, and a clone has no ZIP of its
  own.

An audit accepts any layout and counts a game's files as above, so a family audits to the same statuses whichever way it
is stored, and a layout other than yours is no discrepancy. The next repair proposes repacking each family into your
layout, every item on by default: it writes each ZIP from the family's ZIPs, filling a ROM a ZIP lacks from a sibling
ZIP that holds it, and a ZIP another game is written into is read but never set aside by this game's item. A ZIP the
layout no longer wants, such as a clone's under merged, is set aside only once every ZIP written from it is written and
verified; if one of them fails, it stays. By default a repack only builds, renames, fills and converts: a file left
holding only copies of ROMs that another file holds, or that the repair writes, stays where it is unless you choose to
set it aside, and the item says so; one whose every ROM a correctly named file that stays as it is already holds is set
aside by default (see "Repairs"). A family is repacked whole: leaving one game of it as it is leaves the family's
other games too. A ZIP never holds two different ROMs under one name: the first the DAT lists for it wins, a game's own
before its dependencies' and a parent's before its clones', the plan's notes say which ROM was left out, and the file
that holds it stays where it is. Disks are never moved by the set layout: they stay in a folder named for the family's
parent.

### Library folders and builds

A library folder is a folder in a `library` root that Stage Select builds selections into, for your front end to play
from. It is bound to a source set and a selection profile, and so to a system; a system may have several, each with
its own profile. A source set cannot be registered in a `library` root, and nothing else is ever written to one.

Registering a library folder needs a folder that is empty or missing; registration creates it and writes a
marker, `.stage-select/marker`, holding the store's id, the folder's id and its build generation. Everything Stage
Select keeps in a folder it manages is inside `.stage-select/`: the marker, the folder a build stages files in, and
the kept files under `retained/`. It is made private to the service's user. Whoever owns it, Stage Select uses it,
and each folder in it, while the service can read and write it and its permissions give others, beyond its owner and
group, no access: a `.stage-select` at `2770` or `2700`, or one another user owns that the service's group can read and
write, is fine. Stage Select asks the system whether the service can read and write it, so an access control list or a
mount that keeps the service out counts. Whether others have access is read from the permissions alone: an
access control list entry that gives another user access is not looked for, so if you add one, keeping that user out
is up to you.
Where Stage Select owns one of these folders and others have access to it, it removes that access itself once the
folder's marker shows it is this store's, keeping the owner's and group's, and the next plan's notes say so, with the
permissions as they are after. Until then it reads the folder but writes nothing in it, so a backup of another
store's folder is left as it is. One it can't fix blocks the folder with a message that says what is wrong, what is
expected and the command to run on the host, such as `chmod o-rwx '<path>'` as its owner or root. The path in it is
the one Stage Select sees: if it runs in a container, use the host folder you mounted there. Once you run it, the next
plan goes ahead, with nothing left to clear. The exception is a folder on a read-only mount: no `chmod` changes that,
so the message says the mount is read-only and gives no command, and you mount it read-write instead. A folder Stage
Select has just made, and can't open or use as it came out, blocks the folder with the same kind of message. Once you
fix it, Stage Select
records it as its own the next time it cleans up the folder, which, after a build that failed, is when the service
next starts. A `.stage-select` that is a symlink or a file blocks the folder until you
move it out. Nothing else in the folder is Stage Select's. Audits never read `.stage-select/`,
and a check never reports what is in it as a change to the folder. A plan refuses a folder whose
marker is missing, names another store or folder, or has another generation, as after restoring a backup or mounting
the wrong share.

A plan lists, for each selected game, what a build would do, from the selection and the source set's latest audit
against the selection's DAT revision:

- **copy** a source that is already the game's TorrentZip, holding exactly its ROMs, where the storage policy says
  TorrentZip;
- **repack** the game's ROMs into a new TorrentZip, or, where the storage policy says loose, write its one ROM as a
  loose file. A game built the other way is converted: the new file is written and put in place, then the old one
  is set aside, or deleted once the new one verifies when delete originals after conversion is on, before the next
  game is written, so a conversion never needs room for a second copy of the folder. An old file left in place by a
  stop is set aside, or deleted under the same rule, by the next build, before it writes anything else: the plan
  lists it with the file that replaced it;
- **unchanged**: the folder already holds the file, as built;
- **no source**: no audited file holds every ROM, by payload. Claims are never sources: a ROM only a quick
  inventory claimed has no source until you audit the source set incrementally or in full;
- **conflict**: a file the store did not build, or one changed since it was built, is at the target. It is never
  overwritten;
- **blocked**: the game's name is not a valid file name on every filesystem, two names differ only in case, or the
  game is not in the DAT;
- **adopt**: you chose to adopt a conflict whose file, at exactly the game's name, holds exactly the ROMs the DAT
  expects, or, for an `.m3u` or an SBI file, is exactly the file a build writes there. Nothing is written; the build checks the file
  again and records it as built. A disc file adopted inside a `<game>.cue/` or `<game>.m3u/` folder records that
  folder as made by a build, so it is removed once empty;
- **unresolved**: you chose to build resolved game groups only, and the game's game group is unresolved. Whatever is at its
  target is left untouched.

Each ROM's source is ranked: matched before misnamed or conflicting, payload evidence before metadata, a copyable
archive before another, then by path. No source, conflict and blocked items are skipped and shown. A plan cannot be
approved while the source set has no audit against the selection's DAT revision, a game group is unresolved and you have
neither confirmed a choice nor chosen to build resolved game groups only, the root is not writable, or the folder, its
marker or its retention area is wrong. It shows what changed since the current build, and whether your settings,
your choices or the DAT revision caused it.

A plan never deletes a file. A built file whose game is no longer selected is a removal: the plan sets it aside when
a check finds it as built, forgets its record when it is gone already, and leaves it when it changed since it was
built. A built file the plan writes again from other ROMs, as when a newer DAT revision changes the game, is a
replacement: the old file is set aside and the new one written in the same build. Setting a file aside moves it, by
one rename that never replaces anything, into `.stage-select/retained/<generation>/<name>.kept` in the same folder,
only while it is still the file the plan found. The retention area and each generation's folder are created under a
temporary name the store records, made durable, renamed into place without replacing anything, and used only while
they are the folder made, closed to others as `.stage-select` is. One never renamed into place is left,
recorded; none of these folders is ever removed, even once empty. The store records each kept file with its original name, the build
that kept it and its provenance, and holds that provenance's selection and audit from pruning. A plan never removes a
file Stage Select did not build.

Your choices are part of the plan, and of its digest: building resolved game groups only, and, for each conflict, leaving
it (the default), adopting it when it holds the ROMs the DAT expects, or setting it aside and building the game in its
place. To change one, plan again with it. The removals are part of the digest too.

You can also take chosen games out of a folder and keep them out. Check their files under the folder's built files
and choose how (`POST /libraries/{id}/game-removals`, `{"games": [game], "action"}`): **Send back to source**, only
for a game placed there under single copy, returns it to your source set as a build returns a placed game; **Set
aside** makes its files kept files; **Delete** makes them kept files, then deletes them once the build has set them
aside, as deleting kept files does. A game placed there that you delete is lost: it isn't returned to your source set,
and the workbench says so before you plan it. Deleting a placed game is refused when other games in its DAT need ROMs
its file holds, its BIOS's and devices' included, as its file is their only copy too; the refusal names them, and
sending it back still works. Disks don't count: they're copied, never placed.
Setting a placed game aside is refused, as its file is your source set's only copy, and so is sending back a game that
isn't placed, or removing one with no file built there or that its selection doesn't build. A multi-disc game's name,
or its `.m3u` file, stands for each of its discs. If the service stops before a build deletes the files it set aside,
it deletes them when it next starts. Each removal is
a build plan, made from the folder's current build's selection, that you review and approve; approving it adds the
games to the folder's removed games, and a plan you don't approve adds nothing. Every later build leaves a removed
game out, as if its selection didn't select it, and its plan says you removed it. Restore a game from the open
library folder (`POST /libraries/{id}/game-restorations`, `{"games": [game]}`) and the next build puts it back; a deleted
game is built again from your source set. Removing every built file ignores the removed games.

Kept files stay until you delete them: list them (`GET /libraries/{id}/kept-files`), plan deleting some or all
(`POST /libraries/{id}/kept-deletions`), review the plan's digest, and approve it with the digest and the id of
the folder you reviewed it under; a plan of another folder's kept files is refused. Planning reads no kept file:
it looks at each through an open file, and the digest binds its change time and the SHA-256 it was kept with. A kept
file with no SHA-256 recorded can't be deleted. Approving opens each kept file once and deletes it only while it is
still the file that was kept, with the size, modification time and change time you reviewed: it is moved, without
replacing anything, into the private folder `.stage-select/retained/.deleting`, and deleted there through the same
open file once what was moved is found to be that file, unchanged; neither planning nor approving reads a kept
file's contents. A file that changed since you reviewed it is never deleted, and its outcome says so; plan again to
delete it. Anything
else, a symlink or a directory included, is left or moved back, and reported. Until it is moved back, it stays
recorded where it is, and the deletion stays unfinished and blocks plans for the folder; when its name is taken, you
move what is there out of the way, and the service moves it back when it next starts. A kept file found already gone, with the
folder's marker checked, is reported gone and no longer listed. A deletion the service stopped during is finished
when it next starts, once the folder's root is writable and its marker shows it is this store's folder: a kept file
it had moved aside is deleted then only once it is read whole and hashes as it was kept, and is moved back otherwise.
Until then its kept files stay recorded and plans for the folder are blocked. Checks and drift never report the retention area.

Planning also checks the folder, as a check job does. A check job (`POST /libraries/{id}/checks`) reads the
folder and writes only to the store. It reads a built file only when its device, inode, size, modification time or
change time differs from the store's record: a file with the same content refreshes the record, so a change of
permissions alone costs one read; one holding the same ROMs in another ZIP is
recorded as built and flagged not TorrentZip; anything else is a conflict. Every other entry is drift, reported as a
known title that is not selected, a selected title the store did not build, a known title under another name, an
unknown file, or a directory, which is never opened. Symlinks and special files are unknown and never opened. Stage
Select's own entries are never drift. Drift is a warning: only a conflict at a selected game's file makes the folder
incomplete.

A cleanup acts on what a check found, only as you choose, entry by entry (`POST /libraries/{id}/cleanups`):
set an entry aside, a file or a whole folder, into the retention area as a kept file; adopt a file that holds exactly
a selected game's ROMs under the current DAT revision, renamed to that game's file name when it is not already, and
recorded as built; or acknowledge an entry, which writes nothing to the folder and stops reporting it until its
identity, size or modification time changes; or add a file that holds one ROM no DAT knows as an addition,
which sets it aside and copies it into its system's additions set. A cleanup also puts kept files back, under their own name when it is
free and, for a file holding a selected game, that game's file name; a kept file holding a selected game under
another name is adopted under that game's file name instead, and one whose name is taken is refused. It repacks a
built file flagged not TorrentZip from its own contents, in one read, setting the file as it was aside; if the
service stops after the old file is set aside and before the new one is in place, a selected game is reported failed, so
the folder shows as incomplete until you put the kept copy back or build again. A kept folder is put back
as it was, never adopted or deleted by Stage Select. A disc layout you laid out yourself, the way a build lays out
the play library, can be adopted file by file where it is, with nothing rebuilt: each disc's `.cue` and tracks in
a `<game>.cue/` or `<game>.m3u/` folder, checked by size and hash against the DAT's ROM for that exact name; each CHD,
read once where it is, writing nothing, to check every track, or the image, against the DAT, then recorded by the SHA-1
its header holds, as a
build records the CHDs it writes; each `.m3u`, only when its text is exactly what a build writes for that game; and
each SBI file, only when it is exactly the one a build places beside that disc from the system's latest SBI pack. A
CHD must also be the CHD a build makes of the DAT's files, in everything but its compression: the same data size, the
same track list a build writes, CD or GD-ROM, track by track with its mode, pregap and padding, and zeros wherever no
track's bytes are, as a build writes them. A CD's is compared with what a build makes of the cue sheet your source set
holds for that disc, which must match the DAT. With no such cue sheet in the latest audit, or one a build can't make a
CHD of, the CHD isn't adopted. A CHD whose header, or a CD's track list, says it holds more than
the disc is refused before the rest of it is read; a GD-ROM's padding up to its high-density area is allowed for. An
`.m3u` you edited, or any other SBI file, stays drift and is never overwritten: plans leave it as a
conflict. The `<game>.cue/` and `<game>.m3u/` folders a cleanup adopts files in are recorded as made by a build, so
they are removed once empty. Once
you adopt the whole layout, the next plan has nothing to change. Every entry the cleanup found is part of its digest, chosen or
not, along with the built files, acknowledged entries and kept files as they were: if anything in the folder changes
before you approve, or before the cleanup starts, it is refused and you review the new plan.
Every move is one rename that never replaces anything, made only while the entry is still the one the plan found,
and recorded before it is made, so that a cleanup the service stopped during is settled when it next starts. A
cleanup needs a current build, whose selection and DAT revision it uses; only one that moves or writes something
advances the folder's generation. A cleanup never counts as a build: a build that stopped stays reported until a
build finishes.

A folder is incomplete when its current build lacks some of its selection: unresolved game groups left out, files that
failed, conflicts and blocked games, built files a check found missing, or a disc of a selected multi-disc game that no
selected version has. A selected game your source set has no file for doesn't make the folder incomplete: your source
set's audit shows it as missing, and the open folder lists it under **Not in your source set**, naming any game in
the same game group your source set has a file for, so you can choose it in the selection. The store records this
for each build, with counts and items by reason; it is never written to the marker. A build cut off by a stop or a
failure shows as an interrupted or failed build, with how many files were applied and how many are uncertain, from
the store's record, straight after a restart. Planning again finishes it: the files already built are unchanged.

A plan is stored with the SHA-256 of its content, its digest, and you approve it by sending that digest. The approval
queues a job of kind `build`, which plans again and refuses, writing nothing, when the plan changed since you
approved it, storing the new plan for you to review. Otherwise it writes each file into a staging folder inside the
library folder, re-hashes its ROMs against the DAT, checks the TorrentZip's structure, and renames it into place
without replacing anything; a source that fails its re-hash fails only its own file. Files get your umask's
permissions and the build's time as their modification time. The marker's generation goes up last, when the build
succeeds. Every write goes through the library folder as it was opened, never a symlink, and the build checks the
marker again before each file and before the marker; if the marker changed, or the folder itself fails a write, the
build fails and the marker stays where it was. You can cancel a build while it runs: the file it is writing, and
the original it converts, finish; files already in place stay, the rest are left out, and the build shows as
interrupted until a new plan finishes the folder. Renaming without replacing needs a filesystem that supports it; when
yours does not, the build fails rather than risk overwriting a file. A ROM name with a path separator, a `..`
part, a drive or a device name such as `CON` is a blocked item.

The staging folder is made private to the server's user, and used while it is closed to others as `.stage-select`
is. Each file is renamed into place only while the staged file is
still the one verified, and recorded only if the file then in place is that one; otherwise it is left and the build
fails. The store records the next generation before the marker follows it, and a marker is never moved back.
While a build is queued or running, its selection and audit are kept from being pruned.

A build cut off by a stop or a failure is not run again. When the server starts, it cleans up after such a build only
if the library folder's root is still writable and the folder's marker is still this store's and matches what the
store recorded. It removes only what the build recorded creating, by device and inode: the staging folder, the files
in it, and a marker temporary file. It records each file already put in place whose content it re-hashes and finds
as planned, and marks any other file at that target uncertain, leaving it as it is. A marker that did not follow the
generation the store recorded is moved forward to it. Otherwise it changes nothing, and planning for that folder is
blocked until you resolve it and restart the server; this includes a marker newer than the store, as after you
restore the store from a backup. Anything else in the staging folder, or at the marker's temporary name, also blocks
planning until you remove it.

The current build of each library folder keeps its selection and its audit from being pruned.

#### MAME library folders

A library folder of a MAME ListXML holds each selected game ready to play, as MAME, RetroArch's `mame` core and ES-DE's
`arcade` and `mame` systems read it, whatever format the storage policy gives your play libraries:

- `<game>.zip`, non-merged: the game's own ROMs and every ROM of its dependencies, its BIOS and devices, in one
  TorrentZip. No BIOS or device ZIP is built. From a non-merged source set the ZIP is copied as it is; from a split or
  merged one it is repacked from the family's ZIPs and its dependencies' ZIPs, and checked against the DAT, as any
  repack is. Both give the same bytes.
- `<game>/<disk>.chd` for each of its disks, copied from where your source set keeps them, normally the family's
  folder, `<parent>/`, and checked: the copy is read whole, every hunk expanded and checked, and must give back the
  SHA-1s its header records, and that SHA-1 must be the disk's. A CHD damaged since the latest
  audit fails its build item, and nothing of its game is put in place. A clone's disks go in the clone's own folder.
  A disk can be copied from any CHD the latest audit counts for it, under whatever name: a clone's disk your source set
  holds under a sibling's name, or two disks of one SHA-1 a game lists under two names, are copied from that one CHD,
  and nothing in your source set is renamed or copied again.

A game whose own ROMs are all there, but not every ROM of a dependency, such as a device's, isn't built: its plan item
has no source and names the dependency, and the folder is incomplete as **missing dependency**. A disk your source set
has no file for is listed with the games not in your source set: its disk's item has no source. The open folder shows the MAME version its selection was made for, from the
ListXML's build: only that version of MAME runs what it holds. Choose which MAME you keep and play by which ListXML
your source set follows.

### Single copy

A build copies each selected game from its source set into a library folder, so every game you play is kept twice:
once in your source set and once in the library folder. Block cloning makes the second copy free only when both use
the same format on a filesystem that clones. Single copy keeps each game once instead.

Single copy is a storage policy setting for play libraries, set globally and for each system, and off by default.
With it on, a build of the library folder that holds your source set's placed games places each selected game there
instead of copying it: the game leaves your source set and lives in your library folder. A placed game is still your
source set's: its audits, coverage, game status, fixdats and repairs follow it to where it is. Its system's settings
column says how many of its games are placed, as "N of the M games in your source set are placed in *folder*",
linking to the folder, where M is the games its latest audit found present; the audit's game statuses show each
game's placement; and the library folder's built files mark each file placed there now **Only copy**, whichever
way its build wrote it.

What it trades: your source set no longer holds a copy of what you play. A placed file is the game's only copy, so
deleting or changing it by hand loses the game. Stage Select keeps no other copy of it: your own backups are the only
other copy. Keep single copy off for any system you want kept twice.

Single copy moves a game out of your source set, so it places games only from a source set Stage Select may change:
its switch **Stage Select may change this source set**, on by default (see "Roots"). With the switch off, nothing is
placed, each game is copied, and the plan says where to turn it on, beside Approve.

How a game moves depends on where the folders are:

- **Rename**, when your source set and the library folder are on one mount. Nothing is copied or read again, and the
  audit's evidence moves with the file.
- **Copy**, when they are on different mounts. The file is copied into the library folder and read back, then the
  original is deleted, but only while it is still the file the plan found. An original that changed goes to your
  source set's kept files instead.
- **Conversion**, when the library folder stores the game in another format, such as loose where your source set
  keeps TorrentZip. The new file is written and checked, then the originals are deleted.

For a MAME ListXML or FinalBurn Neo's arcade DAT, single copy places a game only from a non-merged source set, where
its ZIP is the game's own: a split or merged ZIP holds more than one game's ROMs, so under those set layouts nothing is
placed, each game is copied, and the plan says why beside Approve, before you approve it; the storage policy says
single copy has no effect for the system. A game whose ZIP doesn't yet hold every ROM it needs, before a repair has
repacked it, is copied too, and so is one whose ZIP another game in the plan is written from, such as the only ZIP holding a device's ROM: the ZIP stays in the source set for that game. A
game's disks are always copied, never placed, as one family's disk folder may serve several games. A placed game goes
back to your source set as the ZIP it is, its BIOS's and devices' ROMs inside, with the audit's evidence for each of
them carried over.

Renames need one mount. A deployment that binds the source set and the library folder as two separate mounts, such
as two volumes of one container, sees two filesystems even when they share a disk, so its games are copied, read
back and deleted, not renamed. Bind one folder that holds both to get renames. A plan counts a rename only where it
can prove the folder each file is in and the folder it goes into are on one mount. A folder mounted below your source
set or library folder is a mount of its own. Anywhere else the plan counts a copy, and the space the copy needs. A
rename that still fails across mounts as the build runs is copied instead only while there is room for the copy;
otherwise the game stays where it was, and the build says why.

Games are placed in one library folder: the one that holds the source set's placed games. When one library folder is
built from the source set, that one holds them. When several are, choose one in its system's settings column (or with
`PUT /api/v1/source-sets/{name}/holding-folder`); until you do, builds place nothing and copy each game, and the plan
says why beside Approve. The other library folders build their copies from the placed files. Choosing another folder
moves nothing at once: the next build of the old folder returns its placed games to your source set, then the next
build of the new folder places them there. Games never move directly between library folders.

A placed game goes back to your source set, never to kept files, when its library folder's selection no longer
selects it, when you turn single copy off for its system, when you choose another holding folder, when you send it
back to source from the folder, or when you remove the folder's built files. Returns run first in a build, by a rename on one mount and otherwise by a copy or
conversion verified against the DAT. A game that is still selected leaves an ordinary built copy behind in the
library folder. A return that needs more space than your source set's root has free is refused before anything
moves.

Each placed file is recorded with its SHA-256 where Stage Select knows it: read back after a copy or conversion, or,
after a rename, the one your source set's audit verified when it read the whole file, as it does for a loose file. A
check of the library folder trusts a placed file unread while it is the same file, unchanged since it was recorded.
One whose permissions or owner changed, which moves its change time but no byte, is read again, and stays the game's
only copy if it still holds what it was placed as: its recorded SHA-256, or, with none recorded, exactly the ROMs it
was placed with, where your DAT lists a SHA-1 or SHA-256 for each of them. A ZIP must be valid TorrentZip holding
those ROMs and nothing else, however it was compressed, so one another TorrentZip tool wrote counts; a loose file
must be the one ROM whole. A header your DAT's header rule leaves out is accepted as an audit accepts it in your
source set, so an edit to a header alone isn't detected. The ROMs are the ones the build that placed it used, from
that build's DAT revision, including any optional or dependency ROMs it held. The check then records its SHA-256 and
the file as it is now, and so does an audit that reads it and finds the same. A full or incremental audit also
reads each matched placed file with no SHA-256 recorded, even if it's unchanged, and records one, so the first audit
after a build that placed games by a rename takes longer. A file that fails its check is a conflict, left as it is.

If you move a placed game's files back into your source set's folder by hand, a check of the library folder reports
each one missing and says where it may be. Where your source set's latest audit found the same file there, by its
device and inode, it says "the same file is in your source set, as <path>; audit it to see whether it still holds
this game". Otherwise, where a file of the same name is in your source set, it says "a file of the same name is in
your source set; audit it to see whether it holds this game". A plan says so too. The next audit of your source set
records the game home if it read, in your source set's folder, each of its placed files: a loose file with the
SHA-256 recorded for it, or a copy of its own of every ROM it held. It must also have found nothing of the game where
it was placed, before and as it records it. That changes what Stage Select records, not your
files. The library folder's next build then places it again. A game found in both places stays placed.

A build plan lists each placement and return, says whether it renames, copies or converts, and why a game is copied
rather than placed. Its single copy section totals the bytes placing frees in your source set and writes in the
library folder, and the space returns need in your source set's root. The freed and written figures are estimates,
since block cloning, compression and archive headers change them; the space a return needs is an upper bound.
Approving the plan approves the changes to your source set. Saving the setting moves no file: the next plan proposes
placing or returning, a plan made under the old storage policy is refused at approval, and nothing moves until you
approve.

**Place converted games**, set globally and for each system, off by default and only where single copy is on,
extends placing to games a play library stores as CHD, a format no source set holds. The disc's CHD is then its only
copy. A full audit reads each track inside the CHD where it is and hashes it, writing nothing, which takes longer
than reading a file, as every hunk is decompressed; an incremental audit reuses that read while the CHD is unchanged;
and a quick inventory only takes claims from its header, so it never
verifies the game. Stage Select keeps the disc's `.cue` sheet in the store, exactly as the DAT lists it, checks it on
every audit, and writes it back when the game returns to your source set: back up the store along with your library
folders. If a build finds a placed CHD doesn't hold its disc as the DAT lists it, it leaves the CHD in place, deletes
nothing, and flags the game **Needs review** with the reason: on its system's Audit stage, beside its game status in
every audit's game statuses and entries, and beside its availability in the source set's selections. A past audit
shows the flag as the game's now, not as part of that audit. A full audit that verifies the file, returning the
game, or a repair that sets the file aside clears the flag.

Because a placed CHD is the game's only copy, a damaged one can't be fixed where it is. Once a full audit finds a placed
CHD doesn't hold its disc as the DAT lists it, or that its file is gone while another disc's CHD or a file laid out
beside it, such as its `.m3u` or an SBI file, is still there, a repair of your source set offers to take the game out of
your play library, and does so by default: the CHD is set aside in your source set's kept files, where you can delete it
like any kept file, its placement is forgotten and its flag cleared, and the game is missing. A game whose every CHD is
gone, with nothing laid out beside them, is simply missing, and a repair fills it as any missing game. A repair that
takes a game out only sets files aside; it never fills the game. To get it back, bring a good copy through an ingest
folder: with one there, the next repair after the audit that repair queues rebuilds the game in your source set, as for
any missing game, and the next build places it again. A copy of a healthy disc already in an ingest folder was assessed
as already held while its CHD was placed, so scan that folder again after the audit. A game of several discs is taken
out whole, never one disc alone: every disc's CHD is set aside, the healthy ones too, with the `.m3u` and any SBI files,
as a game missing a disc isn't fully playable. Nothing is extracted, put back in your source set or deleted, so bring
the whole game back through an ingest folder, and delete the kept CHDs once you no longer need them. Until the next
build places the game again, checking your play library folder reports each disc it took out as missing. The repair plan
states the space it needs in your source set's root, counting each CHD copied there from a folder it can't prove is on
the same mount, and can't be approved without it. If a CHD it planned to rename has to be copied after all, the repair
copies it only when it fits, and otherwise leaves it placed. If the service stops while a repair copies a CHD across
mounts, after the copy and before it can prove the original safe to delete, you may find the copy in your kept files and
the CHD still placed: nothing is lost, the copy is never deleted to leave one, and the next repair after an audit sets
the placed CHD aside again. Don't change a play library folder by hand while a repair is queued or running: a CHD you
put back then can leave a game with one disc placed and another in your source set, which the next full audit shows. No
repair writes to that game while the CHD is placed. To put it right, move that CHD out of the play library folder while
no repair is queued, run a full audit, scan the ingest folder that holds a good copy of its disc, and then repair. A CHD the last audit didn't read as it is now, such as one a quick inventory read only the header
of, is never taken out: the plan leaves it placed and asks you to run a full audit first. One the audit read but
couldn't read every track of may be damaged, but a file it couldn't read for another reason does the same, so the plan
offers to take it out and leaves it placed unless you choose to.

### Ingest folders

An ingest folder is a root of kind `ingest`, always writable, where new files arrive, such as a downloader's completed folder
or a folder you drop files into. There may be several. Registering one writes a marker naming this store; without it,
scans and every write fail.

A scan reads the folder and changes nothing in it. It is a job you start, or that the folder's scan every setting queues; the
folder is not watched. When a scan leaves items arriving, the service scans that folder again once the earliest of them
could have settled, its settle time after it last changed, so you don't have to start another scan. An item that changed
again by then gets a further follow-up scan. A folder has at most one follow-up scan pending, and the ingest folder
screen says when it is due. A scan that leaves items settling says so as it ends, in the workbench and in Activity:
how many items, and the soonest the first could be assessed. `stage-select ingest scan` says when to scan again. If a scan of the folder fails, the service tries again while items are arriving, waiting
its settle time at first and twice as long after each failure, up to 15 minutes. Follow-up scans are ordinary jobs,
started by `follow-up`. When the service restarts, it works out again which follow-ups your arriving items need. Dotfiles and partial downloads (`.part`, `.!qB`, `.crdownload`, `.tmp`) are ignored. A new or
changed item is arriving until its size, modification time and change time stay the same for its settle time, 60 seconds unless you set the folder's under Settings, then
Ingest folders; then it
is assessed: hashed once, and matched against the current DAT revision of every source set. Its hashes are reused
while its device, inode, size, modification time and change time are unchanged, as an incremental audit reuses an
entry's. A ZIP is opened, here and in audits, only in the canonical layout TorrentZip and mainstream ZIP writers
produce. Its last end record is the real one, and its comment runs exactly to the end of the file with no other end
record in it. Its directory ends exactly where that record (or its ZIP64 record, which ends at the locator just
before it) begins, and starts with a directory header. Its directory declares at most 65535 entries and 64 MiB, and a
ZIP64 end record carries at most 64 KiB of extensible data. Any other ZIP is refused unread: as unsupported here, as
unreadable in an audit. Whether a file is a ZIP is decided by how it begins: one that does not begin as a ZIP is a
loose file, hashed whole, whatever bytes its tail holds, and is never opened as an archive. A ZIP is judged from its
directory before any member is read. Its members are read only up to the limits of one game's ZIP: 4096 members, 16 GiB each and 32 GiB in all.

A 7z is read only here, in an ingest folder: in a source set or a library folder it stays one file, hashed whole and
never opened, and Stage Select never writes one. A file is a 7z when it begins as one. Its members are read when it is
compressed with LZMA, LZMA2 or zstd, with or without the usual executable filters, solid or not, within the same
limits as a game's ZIP. Before any member is decoded, Stage Select reads from its header the dictionary it needs. One
that needs more than the largest dictionary you allow (`max_dictionary_mib`, under Settings, then Jobs, then
Largest 7z dictionary) is unsupported, with "this 7z needs a <N> MiB dictionary, more than
max_dictionary_mib (<M>); unpack it yourself or raise the limit"; it is read again on the next scan, so raising the
limit takes effect without touching the file. Every zstd frame in a 7z is held to the same limit, counted with the
other dictionaries decoding beside it, and to 128 MiB whatever the limit, as it streams. A block decoded by several
LZMA coders in a row also counts their decoder tables past the first 6 MiB against the limit, and one that needs more
is unsupported with "this 7z needs <D> MiB of dictionary and <T> MiB more of decoder tables, <N> MiB in all, more than
max_dictionary_mib (<M>); unpack it yourself or raise the limit". A header larger than 8 MiB, or one that lists more than 4096 entries, is
unsupported without being read further; a compressed header is decoded within the same dictionary limit. At most
`archive_workers` (a host ceiling; see "Jobs") 7z archives are read at once, from their header to their last member, across every scan
and plan; others wait their turn, until you cancel their job. Members are decoded in order and hashed as they stream, never kept, so a solid
archive is decoded once per scan. An encrypted 7z, a damaged one, or one compressed another way (PPMd, BZip2, Deflate) is unreadable, with
the reason, and so is one naming a member longer than 4,096 bytes, counting
the folders it lies in, more than a path can hold. When a plan moves a 7z's members into a source set or an additions set, they are decoded again and
written as a TorrentZip, or a loose file, and each is checked against its hashes before it is put in place; the 7z
itself is kept, as a ZIP is. Each solid block is decoded once: a member needed later in the new ZIP waits in the
store's `tmp` folder, which needs room for at most the members being moved, and is removed when the move ends, or,
if the service stopped during it, when the service next starts.

Each item is one of:

- assessed, with what it is: a game a source set is missing, or a better copy of a mismatched or unreadable entry;
  a candidate addition, with the system its extension suggests when exactly one registered system uses it;
  a DAT you may import; or a MAME support file you may import, an `.ini` file whose header names `catver.ini`,
  `languages.ini` or `bestgames.ini` and a MAME version, whatever the file is called. A game outside its source set's
  coverage is shown as outside your coverage, and the item isn't proposed to fill it (see "Coverage");
- already held, when every source set it matches holds it with a verified payload, or it is a DAT revision already
  imported, or a support file already imported. A game held only by a quick audit's claim is not already held: the
  item would replace an unverified copy;
- unsupported: RAR, an archive holding archives (by name or by content), a ZIP or 7z of several games that no one
  game accounts for, a ZIP or 7z past the limits, a 7z that needs a larger dictionary than you allow, or a folder,
  never read further, unless it is a folder of disks (below); a delta CHD, which needs its parent CHD; a CHD whose
  SHA-1 is that of no disk of its folder's family; a DAT with no name to know it by, which can't be imported and is
  never a candidate addition; or an `.ini` file that matches no game and isn't a MAME support file, which is never a
  candidate addition;
- unreadable, failed, stale (changed since it was assessed), gone, dismissed (until it changes), or moved.

A folder named for a MAME game that holds nothing but CHDs, hidden files and partial downloads aside, is a folder of
disks: each CHD in it is an item of its own, read as a disk of that game, of its parent or BIOS, or of a game it is the
parent or BIOS of, and verified when it is assessed, by reading every hunk of it as an audit does. A CHD that doesn't
verify is unreadable, with what its read found. A folder named for a MAME game that holds anything else is unsupported, and says which file in it
isn't a CHD.

Items leave the folder only through a plan you approve. Only an item that has settled and been read can be in a
plan, whatever state it shows; an unsupported or dismissed item can still be discarded unread once settled, and
dismissing an item never makes it movable. An item with other hard links to it cannot be in a plan. A plan lists each item, where it goes and why, and binds every
entry of the folder by device, inode, size, modification time, change time and link count. Approving it is refused if
anything changed.
Discarding an item moves it into the folder's kept files, `.stage-select/retained/<generation>/<name>.kept`. Importing
a DAT imports it as an upload would, then keeps the file the same way. When it is a newer revision, it queues an
incremental audit of each source set bound to its DAT. If another job of that source set is queued or running, the
audit is queued once that job ends; until then it keeps the DAT's file from being cleaned up. Importing a MAME support
file keeps it as `support-file import` would, then sets the file aside the same way. Where both folders are proven to
be on one mount, a move is a rename that never replaces anything. What arrives is then read back and hashed; anything
other than the file planned is put back, or kept if its name was taken meanwhile, and the move fails. Otherwise the
file is copied, the copy checked by hash and renamed into place. A rename that fails across mounts is copied instead
only while the destination has room for the copy.
The original is deleted only when the copy exactly matches a ROM of the DAT the plan names; any other original is
kept, never deleted except by a cleanup you approve. Before deleting, the original is set aside and read back again,
and deleted only if it is still exactly what was copied. An original that changed meanwhile is left in the folder, or
kept, and never deleted; the plan's outcome says which. Moves into kept files are always renames.
A move cut off by a stop is finished by an ingest plan job, never before the service serves. After a stop you asked
for, the job is queued as the service starts and runs as other jobs do. After an unexpected stop it waits, as other
jobs do: the plan says it's unfinished, and choosing **Queue again**, on the plan or on its job in Activity, finishes
the move. The job finishes it once the folder's root and marker check out. If it can't, as while the folder's root
isn't mounted, it fails and says why; once you've fixed that, choose **Queue again** the same way, or the service
tries again when it next starts. If you cancel it, a move it began still finishes, and a move it hadn't begun is left
as it is, even if a stop you asked for cuts the job off and the service queues another. An item the plan hadn't reached when the service stopped stays where it is, its outcome says so, and you
plan it again. Until the plan finishes, no other plan of the folder can be approved and no repair fills a game from
the folder.

You can put a kept item back into the ingest folder by restoring it: pick it among the folder's kept files, review the
plan and approve it. It goes back to where it was, by a rename that never replaces anything, and only while that name
is free: an item whose name is taken is refused in the plan, its row saying why, while the rest of the plan stands,
and a name taken after you planned leaves that item kept, its outcome saying why. A disk goes back into its game's
folder only while that folder holds nothing but CHDs, since a scan skips a folder holding anything else and would
never see it there; otherwise it is refused, or left kept, the same way. Neither planning nor approving reads the files: an item that changed
since you planned stays kept. A restore waits while a plan of the folder is still moving items, and a plan or deletion
of the folder waits while a restore is unfinished. Your next scan sees each item that came back as a new arrival and
assesses it again.

### Repairs

A repair changes a source set, and only through a plan you approve, separately from any build. Stage Select must be
allowed to change the source set (its switch **Stage Select may change this source set**, on by default; see "Roots"),
which keeps the source set registered where it is, with its history; and its folder must be writable when the repair
runs. With the switch off, a repair is refused and says where to turn it on. The first repair of a source set writes a marker, `.stage-select/marker`,
holding the store's id and the source set's id, and says so in its plan; every later repair, and every move into the
source set, is refused while the marker is missing or names another store or source set.

A repair is proposed from the source set's latest audit and from items assessed in ingest folders. It acts only on
what the audit read from payloads, as a full audit, or an incremental audit reading a file, does; a file the audit
judged by name and size alone, or that changed since that audit read it, is left as it is and listed with why,
even when a later audit that didn't finish read it again. A rename checks again that the file holds exactly the
game's ROMs before it renames it. Each item has a choice you can change, then plan again with it before approving;
approving approves the plan as it was made, so it waits while you have changes you haven't planned with:

- a game whose files are named otherwise than the DAT says is renamed, or written under its name: on by default;
- a game not stored as the storage policy says, `<game>.zip`, its one ROM loose, or a `<game>/` loose folder, or,
  for a MAME source set, whose ZIP doesn't hold what your set layout says, is repacked or converted to it, a loose game's tracks moved into its folder by a rename, the tracks a ZIP holds
  written out together in one read of it:
  always proposed for now. A conversion writes the converted file and puts it in place first, then keeps the
  original, or deletes it once the converted file verifies when delete originals after conversion is on. If the
  converted file's name is taken, the original stays where it is, unless you chose to set what is there aside: it
  is set aside before the converted file is put in place;
- a missing game is filled from an ingest folder item whose payload matches it: on by default when there is one;
- a game with a mismatched or unreadable entry is replaced from an ingest folder item that matches it, keeping the
  original: on by default when there is one;
- a mismatched entry nothing replaces, a file under a ROM's name whose bytes match no ROM, is set aside by default,
  as unmatched entries are: the item shows its size, CRC32 and SHA-1 beside the DAT's, so you can spot a header
  difference or a dump from another DAT revision before you approve. Its game then counts as missing, or incomplete,
  and a later ingest fills it. It is left by default when it has the name of a ROM with no good dump known, or of a
  game outside your coverage. A loose folder's mismatched track is set aside alone; a ZIP that also holds ROMs the
  audit matched is only left, as setting it aside would set them aside too. A game placed in a library folder is left
  as it is;
- a missing `.cue` sheet of a disc game is filled, and a mismatched one replaced, keeping the original, from a cue
  pack imported for the source set's DAT whose sheet matches every checksum the DAT gives: on by default when there
  is one;
- a game stored as a loose folder is filled file by file: each ROM it lacks, or holds mismatched, is written into
  `<game>/` from an ingest folder item holding it, whether that item is the one track or a ZIP of the whole disc, each track read from the ZIP once. A
  loose track is moved, or copied while another file it fills is still to be written, and deleted from the ingest folder only once what was written is exactly its ROM; a ZIP is
  kept in the ingest folder's kept files once every file it fills is written. What no file holds yet stays missing,
  and the plan says which ROMs;
- a MAME game's missing disk is filed from an ingest folder's CHD that its read proved, into its family's folder,
  `<parent>/<disk>.chd`, as a merged CHD set keeps it: the folder of the furthest of its parent and BIOS that lists it
  too, under that one's name for it, replacing a CHD there that can match no disk and setting that one aside. A disk the
  audit matched stays where it is: a repair never sets it aside, and never packs a CHD into a game's ZIP;
- an entry whose payload is one ROM while its name gives another is a conflict: nothing is proposed, and you choose
  to take it as the ROM its payload matches, set it aside or leave it;
- unmatched entries and extra members of a game's ZIP are set aside by default;
- a file holding only copies of ROMs that another file holds, or that the repair writes, is left where it is by
  default. You can choose to set it aside: it's set aside only once every file the repair reads from it, or writes
  with a copy of what it holds, is written and verified, and if one of them fails, it stays. When correctly named
  files that the repair leaves as they are already hold every ROM it holds, and nothing in the repair reads it, such as
  a duplicate of a game under an older name, it's set aside by default.

When the source set has a coverage, a repair fills only the games in it: a game outside it is renamed, repacked and
converted like any other, but nothing fills it, and the plan's notes say so. The plan records the coverage it was
made under, and approving it is refused if the coverage changed since; while an approved repair hasn't finished, the
coverage can't be changed (see "Coverage").

Setting a file aside that holds the last copy of a ROM no repair writes is never the default. A repair that writes
the same payload for another game counts, such as a track two games share, when the DAT gives that game's ROM every
checksum it gives this one. When you choose to set the last copy aside, the item says so, and you can restore it from the kept files. A conflicting entry you leave is never displaced by
another item, and an unreadable entry is replaced only while it is as the audit found it. The plan lists every
change in order: each file written, renamed, published or set aside. It binds the source set's folder, and every
entry in it, by device, inode, size, modification time, change time and link count, and its audit: approving is
refused if anything changed or a newer audit finished, or while an audit of the source set, or a build reading it,
is queued or running. If something else puts another file in place of one a repair is moving, that file is never
deleted or left untracked: it's put back under its old name, or recorded among the kept files as what it is.

Approving queues the repair as a job, run by the same scheduler as audits, within `jobs.concurrent`; the repair
screen and Activity show its progress, one step at a time. While it is queued or running, and until its
follow-up audit is queued, no audit of the source set starts and no build reading it is approved. You can cancel it:
the step it is on finishes, every change of the item it started finishes, and the rest are skipped.

A repair never deletes. A file it replaces or sets aside is moved, by a rename that never replaces anything, into the
source set's kept files, `.stage-select/retained/<generation>/<name>.kept`; a new file is written under a temporary
name in `.stage-select/`, read back, and put in place by a rename that never replaces anything. A fill moves the ingest folder item as an
approved ingest move does: the item's original is deleted only when what was written is exactly the ROM it names, as
for a loose file holding one ROM, and kept in the ingest folder's kept files otherwise. Once a repair finishes it
queues an incremental audit of the source set, even if the service stops right after. A repair cut off by a stop
resumes as a job when the service next starts, or, if the service stopped unexpectedly, once you queue it again in
Activity: what it started is finished, or rolled back, once the root, the path
and the marker check out. So does a repair whose job failed, for example because a file it staged and won't use
couldn't be deleted; until it finishes, the source set stays reserved for it. A repair that stops before its first
change, for example because the folder can't be written or a marker appeared in it, ends there instead, saying why,
and you plan it again. Something that would stop a resumed repair the same way every time ends that change instead,
saying what was left where: for example, if a file it put in place was replaced before its ingest original was dealt
with, the fill fails and both are left as they are. Audits never read `.stage-select/`. You delete a source set's kept files by picking them and approving the deletion.

To undo a repair, such as a conversion you don't want, you restore its kept files the same way: pick them, review the
plan and approve it. Each goes back to where it was, beside what the repair wrote, by a rename that never replaces
anything, and only while that name is free: a file whose name is taken, or a folder of whose path is a file, is
refused in the plan, its row saying why, while the rest of the plan stands; a name taken after you planned leaves that
file kept, its outcome saying why. Neither planning nor approving reads
the files: a file that changed since you planned stays kept. A restore is refused when Stage Select may not change the
source set, and, like a repair, while an audit, build or repair of it is queued or running, or a repair's audit is
still owed. Once it puts any file back, the source set is stale until your next audit reads what came back.

### Additions

An addition is a file no DAT knows that you chose to keep, such as a ROM hack or a translation. It is known
by its own hashes (CRC32, MD5, SHA-1, SHA-256 and size) and a name you give it, never as a match of any DAT, and may
name a parent game, which is shown and nothing more. Each system has an additions set: the folder named after its DAT
in your root of kind `additions`, created by its first addition with a marker naming this store. Each addition is stored
there in the format the storage policy says for its system's source sets when you approve it: as TorrentZip,
`<name>.zip`, holding its one ROM, or loose, as the ROM itself named `<name>` with the ROM's extension. The plan
shows that file name, and you approve it with the plan: if the storage policy changes before you approve, the
approval is refused and you plan again. A build writes it in its play library's format, under its name, and converts
it between formats as it converts a game, deleting the original only when the policy says to. You choose an addition's system; the system the file's extension
suggests is filled in when there is one.

You add one from three places, each through a plan you approve:

- an ingest folder item that matched nothing and holds one ROM, by planning to add it. It is
  moved as an approved ingest move is: written into the additions set, read back, and the original deleted only when
  what was written is exactly the addition's ROM. A loose file is deleted then; a ZIP original is kept in the ingest
  folder's kept files;
- an entry of a source set that matched nothing and holds one ROM, by choosing "add to additions" for it in
  a repair. The repair sets it aside as it would otherwise, and the addition is copied from that kept file;
- drift in a library folder, by choosing "add to additions" for an entry not built there in a cleanup. The
  cleanup sets it aside, and the addition is copied from that kept file.

The plan records each addition's hashes when it is made, read from the file through a descriptor it holds, and you
approve those hashes with the plan. An additions job, one per additions set and subject to `jobs.concurrent` like any
other job, then publishes what you approved: for an ingest item once you approve the plan, and for a repair or a
cleanup once its job ends. You can follow and cancel it in Activity, and a stop resumes it when the service
next starts, or, after an unexpected stop, once you queue it again in Activity. Cancelling a job fails only the additions it was given to publish; one you approve afterwards goes to a
new job. The file it reads must still hold exactly the hashes approved; otherwise the addition fails, saying
why, and its original is left where it was.

Nothing is ever deleted to publish an addition from a repair or a cleanup: the kept file stays among the kept files,
for you to delete. Until the addition is published, its kept file can be neither deleted nor put back. Once it is,
deleting the kept file leaves the addition as it is. An addition is written under a temporary name, read back,
checked against its hashes and put in place by a rename that never replaces anything. It is pending until its file
is in place, then active; one that fails says why. A temporary folder a stop left while an additions set was being
created is left as it is and listed among the set's found entries, for you to remove.

You can rename an addition, which changes only the name builds write, set or clear its parent, and retire it. The
additions job moves a retired addition's file into the additions set's kept files, and builds no longer read it. You
can restore a retired addition, which moves its file back, or delete its kept file through a plan you approve, as for
a source set's kept files. A name stays taken by its addition, even once it is retired. A check of an additions set,
like that of a library folder, reads the folder and changes nothing: it reports each active addition as intact,
missing or changed, and anything else as an unknown file. A file whose change time moved is re-hashed, and is
intact only if it still holds what was published. It ignores `.stage-select/`, where its marker and kept files are.

### Unregistering

You can unregister a source set, a library folder, an additions set or an ingest folder. Unregistering touches no
game file: the files stay where they are, no longer managed, and only Stage Select's own marker is removed. It is
refused while anything holds the registration, and you are told what: a library folder bound to a source set, a job
queued or running for it, or a move, build or deletion the service hasn't finished. A root has no registration of its
own; remove it from your configuration once nothing is registered in it.

What you unregistered stays readable under unregistered: its audits, selections, builds and jobs. Its kept files
stay too, and you can still delete them; until you do, its marker stays, so the same folder can't be registered
again. An ingest folder's kept files are left as files Stage Select no longer manages. Registering the same path
again is a new registration, with a history of its own. Forgetting an unregistered registration removes its history
from the store and touches no file; DAT revisions nothing else uses are then dropped by the store's usual cleanup.
You forget it once its kept files are deleted, and a source set once every library folder built from it is
unregistered and forgotten.

Instead of unregistering in place, you can:

- **Set aside** a whole source set: a repair plan, which you review and approve like any other, that renames every
  file of the set into its kept files, in place, so it takes no more space, and then unregisters the set. It plans
  from the set's latest audit.
- **Set aside** a whole additions set: you review the additions it retires, then approve, and each one's file
  becomes a kept file before the set is unregistered.
- **Remove the built files** of a library folder: a build plan, which you review and approve, that moves every file
  its builds wrote into its kept files, and returns each game placed there under single copy to its source set.
  Then unregister it, or delete the kept files.
- **Delete** a library folder (`POST /libraries/{id}/folder-deletions`): a build plan, which you review and approve,
  that returns each game placed there under single copy to its source set, never deleting it, and deletes every
  other file Stage Select wrote there: each built file, set aside first, and the folder's kept files, each only while
  it is still the file that was kept, as deleting kept files does. Then it removes the folder itself and its marker,
  but only once nothing else is in it: a file Stage Select didn't write, a built file that changed since it was built,
  or a kept folder (Stage Select never deletes one) leaves the folder where it is, with those files in it. The plan
  lists each of them, and so does its outcome. Empty folders inside it are removed. The library folder is unregistered
  last, either way, and RomM is told of the change as it is after a build. If the service stops part way, it finishes
  when it next starts. A folder nothing was built in has nothing to delete: unregister it instead.
- **Move or rename** a library folder within its root: a plan that renames the folder in place, files and all, never
  copying them. You approve it with its digest; if the service stops part way, it finds where the folder ended up
  when it starts again.
- **Change what a library folder builds**: bind it to another selection profile in the system's settings, or to
  another source set of the same system on the open folder. It is stale until its next build.

A library folder is also stale when you save its selection profile in a way that could change what it builds: its
general settings, or its settings or choices for the folder's system. Saving a choice or settings for another system
leaves it as it was, and so does saving a change you then undo.

You can also retire a selection profile no library folder uses. It is no longer offered for new selections or library
folders, and its versions stay for the selections that used them. Restore it to offer it again.

### API

Every body is JSON, and every error is `{"error": "...", "job": <id, when one is named>}`.

Every API path is under `/api/v1`, `/api/v1/health` included. Only `/metrics` sits outside it, where scrapers expect
it. Any other path under `/api` answers `404`.

Every JSON output of the command line carries a top-level `schema`, `"stage-select.<name>/<version>"`, that names its
shape and the version of it:

| Output                                             | `schema`                   |
|----------------------------------------------------|----------------------------|
| `stage-select audit`, in every form, and `GET /api/v1/audits/{id}/report` | `stage-select.audit/2`     |
| `stage-select select`                              | `stage-select.selection/1` |

The other commands print text, or a DAT or CSV export, not JSON.

What these versions promise you:

- A path, field, flag or environment variable is deprecated, with a warning, for at least one minor release before
  it is removed. Each release's notes list what it deprecates and what it removes.
- A change that would break what you read or send gets a new version instead: a new path prefix, such as `/api/v2`,
  or a new `schema`, such as `stage-select.audit/2`. Adding a field isn't such a change, so read what you need and
  ignore fields you don't know.

| Method and path                                    | What                                                         |
|----------------------------------------------------|--------------------------------------------------------------|
| `GET /api/v1/health`                               | `{"status": "ok"}`, unauthenticated                          |
| `GET /api/v1/roots`                                | your roots, by name: each `{"name", "path", "kind", "writable", "writable_paths"?, "readers"?, "read_mib_per_s"?, "write_mib_per_s"?, "updated_by", "updated_at"}`, `kind` being `sources`, `library`, `ingest` or `additions`, and `writable` and `writable_paths` following from it and from each source set's switch |
| `POST /api/v1/roots`                               | register a root: `{"name", "path", "kind"?, "readers"?, "read_mib_per_s"?, "write_mib_per_s"?, "create"?}`; `create`, by default `false`, creates the folder and its missing parents first when it is missing (`PUT` ignores it); `201` with the root; `400` when the folder doesn't exist and `create` isn't `true`, can't be created, saying why, can't be written though its kind is a writable one, the kind or another field is unknown, the name is taken, there is already an additions root, or another rule in "Roots" refuses it |
| `PUT /api/v1/roots/{name}`                         | replace a root with the same body; its `name` must stay. Returns `{"root", "voided"?}`, `voided` listing each approved plan the edit voided, `{"kind": "build" \| "repair", "plan", "job", "writes_to"}`; `409` while a job runs on it, a plan under way writes to it, or, for a change of kind, anything is registered in it, naming them |
| `POST /api/v1/roots/{name}/unregistration`         | unregister a root, touching no file; `204`, or `409` naming what is registered in it |
| `GET /api/v1/roots/{name}/changes`                 | every change to a root, oldest first: `{"action", "after"?, "changed_by", "changed_at", "created_folder"?}`, `action` being `registered`, `edited` or `unregistered`, `after` the root as it left it, and `created_folder` the folder its registration created |
| `GET /api/v1/folders?path=&hidden=`                | the folders in a folder, for browsing: `{"path", "parent"?, "folders": [{"name", "path", "writable", "root"?, "link"?}], "more"?}`, `path` being the absolute path tidied, `parent` the folder above it (none at `/`), `root` the root a folder is in once links are followed, `link` `true` for a symbolic link to a folder, listed at its own path; sorted by name, leaving out files and, unless `hidden=true`, folders whose name starts with a dot and `lost+found`; at most 500, `more` being `true` when it left some out; `400` when the path isn't absolute, steps up with `..`, or isn't a folder the service can list; `404` when there is no folder there |
| `GET /api/v1/folder-suggestions`                   | the folders you could register as roots: `{"folders": [{"path", "writable"}], "more"?}`, each of `/data`, `/mnt`, `/media` and `/srv` that exists and the folders directly in it, sorted, leaving out hidden folders, symbolic links and your roots; at most 50 under each, `more` being `true` when it left some out |
| `GET /api/v1/dats`                                 | each DAT with its DAT revisions; a revision's `cue_sheets` is how many `.cue` sheets it lists, absent when it was never counted |
| `GET /api/v1/dat-revisions`                        | every DAT revision, each with `blockers`: what stops you deleting it, empty when nothing does |
| `POST /api/v1/dat-revisions`                       | import a DAT: multipart `source_url`?, `file`; its provider, name and metadata come from the DAT |
| `GET /api/v1/dat-revisions/{sha256}/file`          | the DAT revision's kept file, byte for byte, as an attachment under its recorded filename; `410` once its file is no longer kept |
| `DELETE /api/v1/dat-revisions/{sha256}`            | delete a DAT revision nothing depends on: `{"sha256", "dat", "blob_deleted", "dat_removed"}`; `409` while anything does, changing nothing, with `blockers`, each `{"kind", "count", "names"}` (`kind` one of `source_set`, `additions_set`, `audit`, `selection`, `change_plan`, `build`, `built_file`, `kept_file`, `job`, `ingest_reaudit`); `404` for none catalogued |
| `GET /api/v1/cue-packs`                            | every cue pack: `{"sha256", "dat", "file", "source_url", "origin", "cues", "imported_at", "blob_present"}` |
| `POST /api/v1/cue-packs`                           | import a cue pack: multipart `dat`, `source_url`?, `file`; 201 when it's new |
| `DELETE /api/v1/cue-packs/{sha256}`                | remove a cue pack: `{"pack", "kept"}`, `kept` being how many cue packs for its DAT still keep their files; `409`, changing nothing, while a repair plan refers to it, naming the plans, or a fetch is bringing it; `404` for none |
| `GET /api/v1/cue-packs/{sha256}/file`              | the cue pack's kept file, byte for byte, as an attachment under its recorded filename; `410` once its file is no longer kept; `404` for a SHA-256 no cue pack has; `400` for anything that isn't a SHA-256 |
| `GET /api/v1/support-files`                        | every MAME support file: `{"sha256", "kind", "file", "mame_version", "commit", "origin", "source_url", "imported_at"}`, `kind` one of `catver`, `languages` or `bestgames` |
| `POST /api/v1/support-files`                       | import a MAME support file: multipart `source_url`?, `file`; 201 when it's new, 400 when its header names no support file or MAME version |
| `GET /api/v1/fetch`                                | each provider fetching knows (`redump`, `mame`): `enabled`, `running`, its latest `release` check, and each system a source set follows with its `dat`, `source_sets` and `artifacts` (`dat`, `cues`, `sbi`), each with its `last_attempt`, `last_success` and `next_at`; for `mame`, `support` too, while a source set is bound to a ListXML DAT: its `source_sets`, the `listxml` revision they are fetched for, `fetched_for_listxml`, `artifacts` (`support_commit`, `catver`, `languages`, `bestgames`), and `next_at`, when they are next fetched if they are owed but must wait |
| `POST /api/v1/fetch/{provider}`                    | fetch what is due now from `redump` or `mame`: the status above, `200` when the fetch ended within 2 seconds and `202` while it runs on; `400` when it is off, follows nothing or nothing is due, `409` while it is already fetching |
| `GET /api/v1/source-sets`                          | the source sets, with the DAT revision last verified against, `follow`, and `stale`: why each is stale, each `{"kind": "files_changed", "walk", "found_at", "changed", "added", "removed"}` or `{"kind": "newer_revision", "sha256", "version", "imported_at"}` or `{"kind": "dat_changed", "from", "changed_at"}` or `{"kind": "kept_files_restored", "restore", "restored_at", "files"}` or `{"kind": "earlier_report", "audit"}`, its latest audit made by an earlier version, `coverage`: the regions it covers, absent when it covers every game, `repairs_may_change`: whether Stage Select may change it (repairs, and single copy placing its games), as its root's `writable_paths` list its path, and `folder_created`: `{"by", "at"}`, when Stage Select created its folder |
| `GET /api/v1/path-templates`                       | the default path templates: `{"source_set", "library_folder"}` |
| `POST /api/v1/source-sets`                         | register one: `{"root", "path"?, "template"?, "dat", "coverage"?, "repairs_may_change"?}`; with no `path`, the path `template`, else the default, proposes; `coverage` is a list of region names, by default every game; `repairs_may_change`, by default `true`, adds its path to its root's `writable_paths` in the same transaction; `"create": true` creates its folder, and the missing folders above it in the root, when it is missing, refused unless `repairs_may_change` is `true` and the folder resolves inside the root |
| `GET /api/v1/source-set-summaries`                 | each source set with its latest audit (with `claimed`, its entries on claim evidence) and its open repair, if any: what the list of source sets shows. With a coverage, the latest audit's `games` counts only the games it covers, `outside_coverage` (`{"games", "unknown_region"}`) counts the rest by game status and how many of them have the region `Unknown`, and `covered_entries` (`{"findings", "claimed"}`) counts the entries its status ranks on, those of covered games and of no game, while `latest.findings` and `latest.claimed` still count every entry; `coverage_unavailable` is `true` when the coverage couldn't be applied, and its counts are then whole; `library_folders` lists each registered library folder bound to it, by root and path, as `{"id", "root", "path", "profile", "status", "placed"?}`: `status` is the folder's status as the library folders list shows it, one of `running`, `folder_unusable`, `plan_open`, `drift`, `incomplete`, `stale`, `current` and `never_built`, and `placed` how many of the source set's games are placed there under single copy, absent when none |
| `GET /api/v1/source-sets/{name}`                   | one source set                                               |
| `GET /api/v1/source-sets/{name}/history`           | its audits, latest first                                     |
| `GET /api/v1/source-sets/{name}/unfillable`        | the games of its latest audit that a repair planned now would leave incomplete, because nothing you have holds a ROM each lacks, each as a repair plan's `left_incomplete` gives it, with no `item`: worked out as you ask, from what that audit found, your cue packs and the assessed items of your ingest folders, reading no file of the source set; empty before its first audit, while that audit is pruned or was against another DAT, or while it found no game incomplete |
| `GET /api/v1/source-sets/{name}/fixdat`            | a fixdat of what its latest audit found missing; `?scope=coverage` lists only the games in its coverage, the default when it has one, and `?scope=dat` every game of the DAT, the default otherwise; `?selection=<id>` limits it to the games that selection kept instead; `400` for both a scope and a selection, or `scope=coverage` without a coverage |
| `GET /api/v1/source-sets/{name}/have-miss.csv`     | a have/miss CSV of its latest audit, every game of the DAT whatever its coverage; `?selection=<id>` as for the fixdat |
| `POST /api/v1/source-sets/{name}/fixdat`, `POST /api/v1/source-sets/{name}/have-miss.csv` | the same file of only the games a JSON body `{"games": [...]}` names, such as the rows you check in the workbench's games list; `400` when it names none, or a game not in the DAT revision of the latest audit |
| `GET /api/v1/source-sets/{name}/ingests`           | approved ingest plans that changed it, newest first: DAT imports that queued an audit of it, and additions to its DAT's additions set |
| `PUT /api/v1/source-sets/{name}/follow`            | follow its DAT, or stop: `{"follow"}`; returns the source set |
| `PUT /api/v1/source-sets/{name}/repairs-may-change` | let Stage Select change it, or stop: `{"repairs_may_change"}`; adds or removes its path in its root's `writable_paths`. Returns `{"source_set", "voided"?}`, each approved plan, not yet started, that stopping voided, as for `PUT /roots/{name}`; `409` while unfinished work writing to it stands in the way |
| `GET /api/v1/source-sets/{name}/dat-change?dat=<provider>/<name>` | what binding it to that DAT would do, changing nothing: `{"source_set", "from", "to", "cleared_coverage"?, "voided"?, "library_folders"?}`, the coverage it would clear, each approved plan it would void, as for `PUT /roots/{name}`, and each library folder with a current build that would become stale, `{"id", "root", "path"}`; `404` for an unknown DAT, `409` when it would be refused, `503` to check a coverage without the clone lists |
| `PUT /api/v1/source-sets/{name}/dat`               | bind it to another DAT of the same DAT format, in place: `{"dat"}`; returns what it did, as for `GET …/dat-change`. Its history, kept files and marker stay, and it is stale until its next audit; `404`, `409` and `503` as for the preview |
| `PUT /api/v1/source-sets/{name}/coverage`          | set its coverage: `{"coverage": [region]}`, or `{"coverage": null}` to cover every game; returns the source set, its regions in the vocabulary's order. Moves no file and needs no new audit; `400` for an unknown region or an empty list, `409` while an approved repair of it hasn't finished, `503` to set regions without the clone lists |
| `GET /api/v1/source-sets/{name}/placements`        | where it keeps its games under single copy: `{"holding_folder", "placed"?, "review_flags"?}`, the id of the library folder that holds its placed games (`null` when several are bound and you chose none), each library folder its games are placed in now with how many, `{"library_folder", "games"}`, and the games a build found need review, `{"game", "path", "reason", "build", "raised_at"}` |
| `PUT /api/v1/source-sets/{name}/holding-folder`    | choose the library folder that holds its placed games: `{"folder": id}`, or `{"folder": null}` for none; returns its placements. Moves no file: the next builds return and place its games. `400` for a folder bound to another source set, `404` for no such folder, `409` while a build placing or returning its games is queued or running |
| `GET /api/v1/source-sets/{name}/regions`           | its latest audit's games counted by region: `{"audit", "total", "regions"}`, `total` every game once by game status, and each region a game carries, `World` and `Unknown` included, `{"region", "covered", "games"}` in the vocabulary's order; a game counts under each of its regions. `404` before its first audit |
| `POST /api/v1/source-sets/{name}/coverage/preview` | what setting its coverage would change, saving nothing: the body as for `PUT …/coverage`; returns `{"coverage", "audit"?, "missing_before"?, "missing_after"?, "stale_library_folders"}`, the missing games its coverage counts now and would count after, absent before its first audit, and the library folders that would become stale, each `{"id", "root", "path"}` |
| `POST /api/v1/source-sets/{name}/stat-walks`       | queue a check for changes; `202`, or `400` when it has never been audited |
| `GET /api/v1/source-sets/{name}/followed-revisions` | the newer DAT revisions that made it stale while it followed its DAT, newest first: `{"source_set", "sha256", "version", "imported_at", "found_at"}` |
| `GET /api/v1/source-sets/{name}/stat-walks`        | the checks that found changes since an audit, newest first: `{"id", "source_set", "audit", "found_at", "checked_at", "changed", "added", "removed"}` |
| `GET /api/v1/source-sets/{name}/permissions`       | your permission policy for it, `policy`, and its latest check's `report`, if any since the service started: `{"path", "checked_at", "policy", "current", "compared", "differences", "fixes", "plan_digest"}`, each difference `{"path", "folder", "mode", "uid", "gid", "expected_mode", "expected_group", "cause"}`, `cause` one of `restorable`, `other_owner`, `not_in_group` or `read_only`, and each fix `{"cause", "count", "explanation", "command"}` |
| `POST /api/v1/source-sets/{name}/permissions/restore` | restore what its latest check found Stage Select can restore, `{"digest"}` from `plan_digest`; returns `{"restored", "failed"}`, or `409` when the policy or the folder changed since |
| `POST /api/v1/audits`                              | queue an audit job: `{"source_set", "revision"?, "evidence"?}`, `evidence` being `quick`, `incremental` (the default) or `full`; `202` |
| `GET /api/v1/audits/{id}`                          | an audit's summary; `earlier_report` is `true` for an audit made by an earlier version, absent otherwise |
| `GET /api/v1/audits/{id}/report`                   | the full `stage-select.audit/2` report; `400` for an audit made by an earlier version (`earlier_report`) |
| `GET /api/v1/audits/{id}/entries`                  | entries, paged; `?finding=`; `400` for an audit made by an earlier version |
| `GET /api/v1/audits/{id}/entries.ndjson`           | every entry, one JSON object per line; `400` for an audit made by an earlier version |
| `GET /api/v1/audits/{id}/entries/{seq}/identical-roms` | how many games, besides those entry `seq` counts towards, list a ROM identical to its payload, looked up in the audit's DAT revision by size and checksums: `{"other_games"}`, absent when it can't be told (its payload matched no ROM, or the revision's file is no longer kept); `404` for no such entry, `400` for a pruned audit or one made by an earlier version |
| `GET /api/v1/audits/{id}/games`                    | game statuses, paged; `?status=`                             |
| `GET /api/v1/audits/{id}/outside-coverage`         | names of its games outside its source set's coverage         |
| `GET /api/v1/vocabulary`                           | the names, categories and default orders, and `coverage_presets`, each `{"name", "regions"}` |
| `GET /api/v1/systems`                              | each source set's system, as a profile's system settings name it: `[{"source_set", "system", "arcade"}]`, `arcade` present and `true` for an arcade DAT |
| `POST /api/v1/check`                               | check a selection profile: `{"problems": [...]}`             |
| `GET /api/v1/profiles`                             | the selection profiles, each with its newest version         |
| `POST /api/v1/profiles`                            | create one with no versions: `{"name"}`                      |
| `GET /api/v1/profiles/{name}`                      | one selection profile                                        |
| `GET /api/v1/profiles/{name}/versions`             | its versions, newest first                                   |
| `POST /api/v1/profiles/{name}/versions`            | save: `{"profile", "base_version"?, "queue"?}`; creates it   |
| `GET /api/v1/profiles/{name}/versions/{version}`   | one version                                                  |
| `GET /api/v1/storage-policy`                       | the storage policy: `{"source_sets", "play_libraries"}`, each `{"format", "delete_originals", "layout", "systems"}`, `format` being `torrent_zip`, `loose`, `loose_folder` or `chd`, `layout` `es_de` or `flat`, `set_layout` `non_merged` (the default, left out), `split` or `merged`, and `systems` each system's own `{"format"?, "delete_originals"?, "layout"?, "sbi"?, "set_layout"?}`; only a disc system's play libraries take `layout` and `sbi`, and only a MAME system's source sets `set_layout` |
| `PUT /api/v1/storage-policy`                       | replace it; changes no file, and the next plans propose the conversions |
| `GET /api/v1/settings`                             | your operations settings: `jobs` (`pace`; `host`, its `concurrent`, `hashers`, `readers`, `archive_workers` and `large_chds`; and `roots`, each `{"root", "readers", "read_mib_per_s", "write_mib_per_s", "observed_write_mib_per_s"}`; each ceiling `{"ceiling", "in_force", "source", "yours", "measured"}`, its `source` one of `yours`, `calibration`, `cpus` or `default`, and `in_force` what the pace allows now), `archive` (`max_dictionary_mib`), `retention`, `path_templates`, `source_sets`, `fetch`, `chd`, `ingest_folders` (every ingest root's `{"settle_secs", "scan_every_minutes"}`), `notify` (`url_set`, `secret_set`, `events`, `workbench_url`), `romm` (`enabled`, `base_url`, `token_set`, `root`) and `permissions` (see "Permission policy"); never the webhook's URL or secret or the RomM token |
| `PATCH /api/v1/settings`                           | replace each section the body gives, as above without `jobs` but with `pace` and `ceilings`, `{"host": {…}, "roots": {"NAME": {…}}}`, every ceiling of yours at once: one left out or `null` is cleared; `notify` takes `url` and `secret`, and `romm` its `token`, each as `"keep"`, `"clear"` or `{"set": "…"}`; applies at once and returns the settings; `400` when a value is refused, and nothing changes |
| `POST /api/v1/romm/test`                           | test the RomM connection without saving it: `{"base_url"?, "token"?}`, each by default the saved one; returns `{"version", "version_tested", "user" ({"username", "admin"}, with `me.read`), "missing_scopes", "failure"}`; `400` for a new address with the saved token |
| `GET /api/v1/romm/platforms`                       | each library folder's RomM platform: `{"folder_id", "root", "path", "platform"}`, `platform` being `{"mapping": "mapped", "fs_slug"}` or a `mapping` of `no_root`, `outside_root`, `nested`, `is_root` or `unresolved` (the folder or the RomM root can't be found on disk) |
| `POST /api/v1/preview`                             | the selection a profile would make: `{"source_set", "profile", "revision"?}`, with the changes from the latest saved selection |
| `GET /api/v1/selections?source_set=&profile=`      | selections, newest first, of a source set, a profile or both; each names the library folders that use it |
| `POST /api/v1/selections`                          | queue a selection job: `{"source_set", "profile", "version"?, "revision"?}`; `202` |
| `GET /api/v1/selections/{id}`                      | a selection's record and summary                             |
| `GET /api/v1/selections/{id}/selection`            | the explained selection, as `select` prints it               |
| `GET /api/v1/selections/{id}/releases`             | games, paged, with availability; `?outcome=`, `?group=`      |
| `GET /api/v1/selections/{id}/availability`         | game statuses of the latest audit against its DAT revision   |
| `GET /api/v1/selections/{id}/diff`                 | what changed from the previous selection, or `null` for the first; `?against=` |
| `GET /api/v1/libraries`                            | the library folders, each with its current build, `plan_open` while its latest plan awaits approval, for a MAME ListXML's folder `built_for`, the MAME version its build was selected for, and `disk_folders`, the folders it holds disks in, `removed`, the games you removed from it, each `{"name", "removed_at", "action", "plan"}`, and `stale`: why its current build is behind, each `{"kind": "source_set_rebound" \| "profile_rebound", "built"}` or `{"kind": "source_set_changed" \| "profile_saved", "built", "latest"}`, `profile_saved` only when version `latest` of its selection profile could change its selection: its general settings, or its settings or choices for that system, differ (see "Unregistering"), or `{"kind": "coverage_changed", "built", "latest"}`, each a list of regions or `null` for every game, or `{"kind": "dat_changed", "built"}`, the DAT its current build's selection was of, after its source set was bound to another DAT, or `{"kind": "earlier_report", "latest"}`, its source set's latest audit made by an earlier version, in place of comparing what it found |
| `POST /api/v1/libraries`                           | register one: `{"root", "path"?, "template"?, "source_set", "profile"}`; `201` |
| `GET /api/v1/libraries/{id}`                       | one library folder                                           |
| `PATCH /api/v1/libraries/{id}`                     | rebind it: `{"source_set"?, "profile"?}`                     |
| `GET /api/v1/libraries/{id}/builds`                | its builds, newest first                                     |
| `GET /api/v1/libraries/{id}/files`                 | the files built into it, with their provenance               |
| `GET /api/v1/libraries/{id}/placed-files`          | the files of the games placed in it now under single copy, each its game's only copy: `{"game", "library_folder", "path", "file", "dev", "ino", "ctime_ns", "sha256"?, "chd"?}`, `path` relative to the folder; `404` for no such folder |
| `POST /api/v1/libraries/{id}/plans`                | plan building a selection into it: `{"selection", "resolved_only"?, "adopt"?: [target], "keep_aside"?: [target]}`; `201` |
| `POST /api/v1/libraries/{id}/plannings`            | the same plan, made in the background: `202` with the planning, read at `GET /plannings/{id}` |
| `POST /api/v1/libraries/{id}/cleanups`             | plan a cleanup: `{"entries"?: {name: "keep_aside" \| "adopt" \| "acknowledge" \| "add_addition"}, "restore"?: [kept id], "repack"?: [target], "additions"?: {name: {"system", "name", "parent"?}}}`; `201`, approved as a plan |
| `POST /api/v1/libraries/{id}/checks`               | check it; `202` with the check job                           |
| `GET /api/v1/libraries/{id}/permissions`           | as for a source set, from the folder's latest check |
| `POST /api/v1/libraries/{id}/permissions/restore`  | as for a source set |
| `GET /api/v1/libraries/{id}/check`                 | its latest check: each built file, the drift and the acknowledged entries; `404` when never checked |
| `GET /api/v1/libraries/{id}/incomplete`            | what its current build lacks, by reason                      |
| `GET /api/v1/libraries/{id}/kept-files`            | the files builds set aside in it, newest generation first    |
| `POST /api/v1/libraries/{id}/kept-deletions`       | plan deleting kept files: `{"ids"?: [id], "all"?}`; `201`     |
| `POST /api/v1/libraries/{id}/game-removals`        | plan removing games from it: `{"games": [game], "action": "send_back" \| "set_aside" \| "delete"}`; a build plan, `201`, whose approval adds them to its `removed` games |
| `POST /api/v1/libraries/{id}/game-restorations`    | restore removed games: `{"games": [game]}`; the library folder, whose next build puts them back |
| `GET /api/v1/libraries/{id}/romm`                  | its latest comparison with RomM: `{"folder_id", "job_id"?, "fs_slug", "reconciled_at", "error"?, "counts" ({"files", "clean", "unidentified", "title_mismatch", "hash_mismatch"}), "rows"}`, each row `{"target", "game", "flags" (`unidentified`, `title_mismatch`, `hash_mismatch`), "rom_id"?, "romm_name"?, "detail"?}`; `404` when never compared |
| `POST /api/v1/libraries/{id}/romm/reconciliations` | compare it with RomM now and return the comparison; `400` while RomM is off or doesn't scan it |
| `POST /api/v1/libraries/{id}/romm/rescans`         | ask RomM to scan one ROM its latest comparison flagged: `{"rom_id"}`; returns `{"rom_id", "scan_type" (`unmatched` or `update`), "task_id"}`; `400` while RomM is off or when RomM refuses |
| `GET /api/v1/kept-deletions/{id}`                  | a plan to delete kept files, with its digest and outcomes    |
| `POST /api/v1/kept-deletions/{id}/approval`        | approve it: `{"digest", "owner"}`, `owner` the library folder's id; deletes them and answers with each outcome, `409` when they changed or belong to another folder |
| `GET /api/v1/ingest-folders`                       | every ingest root, with its counts of items by state once registered |
| `POST /api/v1/ingest-folders`                      | register one: `{"root"}`; `201`                              |
| `GET /api/v1/ingest-folders/{root}`                | one ingest folder, with `next_check_at` while a follow-up scan is pending |
| `POST /api/v1/ingest-folders/{root}/scans`         | scan it; `202` with the scan job. A scan that succeeded and left items arriving or stale has `settling`: `{"items", "settles_at"}`, how many, and when the earliest could have settled, or the scan's end if later |
| `GET /api/v1/ingest-folders/{root}/items`          | its items, with each one's state, evidence, proposal and `last_move`: the plan or repair that last moved it, its job, and whether it is still under way. Each match's `need` says what the item does for that game; `outside_coverage` and `coverage_unavailable` propose nothing |
| `GET /api/v1/ingest-folders/{root}/plans`          | its plans, newest first                                      |
| `POST /api/v1/ingest-folders/{root}/plans`         | plan moving items: `{"action": "discard" \| "dat_import" \| "addition", "items": [id], "additions"?: {id: {"system", "name", "parent"?}}}`; `201` |
| `GET /api/v1/ingest-folders/{root}/kept-files`     | the files its plans set aside                                |
| `POST /api/v1/ingest-folders/{root}/kept-deletions` | plan deleting kept files: `{"ids"?: [id], "all"?}`; `201`    |
| `GET /api/v1/ingest-kept-deletions/{id}`           | a plan to delete an ingest folder's kept files               |
| `POST /api/v1/ingest-kept-deletions/{id}/approval` | approve it: `{"digest", "owner"}`, `owner` the ingest folder's id; deletes them and answers with each outcome, `409` when they belong to another ingest folder |
| `POST /api/v1/ingest-folders/{root}/kept-restores` | plan restoring kept files, each back into the folder: `{"ids": [id]}`; `201`, its `content.refused` listing each item it won't put back and why, such as a taken name |
| `GET /api/v1/ingest-kept-restores/{id}`            | a plan to restore an ingest folder's kept files              |
| `POST /api/v1/ingest-kept-restores/{id}/approval`  | approve it: `{"digest", "owner"}`, `owner` the ingest folder's id; restores them and answers with each outcome, `409` when they belong to another ingest folder or a plan of it is still moving items |
| `POST /api/v1/ingest-folders/{root}/dismissals`    | dismiss several of its items until they change: `{"items": [id]}`; all of them or none |
| `GET /api/v1/ingest-items/{id}`                    | one item                                                     |
| `POST /api/v1/ingest-items/{id}/dismissal`         | dismiss it until it changes                                  |
| `GET /api/v1/ingest-plans/{id}`                    | an ingest plan, with its digest and outcomes                 |
| `POST /api/v1/ingest-plans/{id}/approval`          | approve it: `{"digest"}`; moves the items and answers with each outcome, `409` when the folder changed |
| `GET /api/v1/source-sets/{name}/repairs`           | its repair plans, newest first                               |
| `POST /api/v1/source-sets/{name}/repairs`          | plan a repair from its latest audit: `{"choices"?: {key: "apply" \| "leave" \| "keep_aside" \| "add_addition"}, "additions"?: {key: {"system", "name", "parent"?}}}`; `201` |
| `POST /api/v1/source-sets/{name}/repair-plannings` | the same plan, made in the background: `202` with the planning, read at `GET /plannings/{id}` |
| `GET /api/v1/plannings/{id}`                       | a plan being made in the background, or made in the last 10 minutes: `{"id", "kind": "repair" \| "build", "source_set"?, "library_folder"?, "progress": {"step": "reading" \| "walking" \| "planning" \| "finishing", "done", "total"}, "plan"?, "error"?}`, `plan` the id of the plan once made and `error` why none was. Starting a plan of the same source set or library folder while one is made joins it when the request is the same, and is `409` when it isn't; `404` for no such planning |
| `GET /api/v1/repairs/{id}`                         | a repair plan, with its items, steps, digest and outcomes, its `content.coverage` being the coverage it was made under, absent for every game, and its `content.needs` the most free space it needs in each root, by name, to set placed CHDs aside, absent when it sets none aside. A game's item gives `path`, the file it is written as; `from`, the files of the source set it is in now, which the repair reads, renames or sets aside, each relative to the source set's folder, or `<folder>/` for the files of one folder; and `from_outside`, what it is read from outside the source set: an ingest item, as `<name> in ingest folder <root>`, or a cue pack, as `cue pack <file>`. Each is absent when empty: for any other item, and in a plan made by a release before they were added |
| `POST /api/v1/repairs/{id}/approval`               | approve it: `{"digest"}`; queues its repair job and answers with the plan naming it, `409` when anything changed, its source set's coverage included |
| `GET /api/v1/source-sets/{name}/kept-files`        | the files its repairs set aside                              |
| `POST /api/v1/source-sets/{name}/kept-deletions`   | plan deleting kept files: `{"ids"?: [id], "all"?}`; `201`     |
| `GET /api/v1/source-kept-deletions/{id}`           | a plan to delete a source set's kept files                   |
| `POST /api/v1/source-kept-deletions/{id}/approval` | approve it: `{"digest", "owner"}`, `owner` the source set's id; deletes them and answers with each outcome, `409` when they belong to another source set |
| `POST /api/v1/source-sets/{name}/kept-restores`    | plan restoring kept files, each back where it was: `{"ids": [id]}`; `201`, its `content.refused` listing each file it won't put back and why, such as a taken name; `400` when Stage Select may not change the source set |
| `GET /api/v1/source-kept-restores/{id}`            | a plan to restore a source set's kept files                  |
| `POST /api/v1/source-kept-restores/{id}/approval`  | approve it: `{"digest", "owner"}`, `owner` the source set's id; restores them and answers with each outcome, `409` when they belong to another source set or anything reads the source set |
| `GET /api/v1/plans/{id}`                           | a plan, with its digest, summary and changes; its `content.places_nothing` says why single copy, on for its system, places nothing in it, absent otherwise |
| `POST /api/v1/plans/{id}/approval`                 | approve it: `{"digest"}`; `202` with the build job, `409` when the plan changed |
| `GET /api/v1/builds/{id}`                          | a build and each file it wrote                               |
| `GET /api/v1/additions-sets`                       | every additions set, with its additions                      |
| `GET /api/v1/additions-set?system=`                | one system's additions set                                   |
| `POST /api/v1/additions-set/checks?system=`        | check it for drift; changes nothing                          |
| `GET /api/v1/additions/{id}`                       | one addition                                                 |
| `PATCH /api/v1/additions/{id}`                     | rename it or set its parent: `{"name"?, "parent"?: name \| null}` |
| `GET /api/v1/additions/{id}/file`                  | its own file, byte for byte, as an attachment under its name in the additions set: the published file, or the kept one once retired; reads only; `409` while its file is written or moved, `410` when it has none or its file is gone or was replaced |
| `POST /api/v1/additions/{id}/retirement`           | retire it: builds no longer read it, and its file is set aside |
| `POST /api/v1/additions/{id}/restoration`          | restore a retired one: its file is moved back                |
| `GET /api/v1/additions-set/kept-files?system=`     | the files of additions retired from it                       |
| `POST /api/v1/additions-set/kept-deletions?system=` | plan deleting some or all of them: `{"ids"?: [id], "all"?: true}`; `201` |
| `GET /api/v1/additions-kept-deletions/{id}`        | a plan to delete an additions set's kept files               |
| `POST /api/v1/additions-kept-deletions/{id}/approval` | approve it: `{"digest", "owner"}`, `owner` the additions set's id; deletes them and answers with each outcome, `409` when they belong to another additions set |
| `GET /api/v1/{source-sets/{name},libraries/{id},ingest-folders/{root}}/holds`, `GET /api/v1/additions-set/holds?system=` | what holds it registered: `{"holds": [reason]}` |
| `GET /api/v1/roots/{name}/holds`                   | what is registered in a root                                 |
| `POST /api/v1/{source-sets/{name},libraries/{id},ingest-folders/{root}}/unregistration`, `POST /api/v1/additions-set/unregistration?system=` | unregister it, touching no game file; `400` with what holds it |
| `POST /api/v1/source-sets/{name}/set-aside`        | plan setting it aside: a repair plan, `201`, approved as a repair |
| `GET /api/v1/additions-set/set-aside?system=`      | the plan to set it aside: `{"system", "set", "additions", "digest"}` |
| `POST /api/v1/additions-set/set-aside?system=`     | approve it: `{"digest"}`; retires every addition and unregisters the set |
| `POST /api/v1/libraries/{id}/removals`             | plan moving every built file into its kept files: a build plan, `201` |
| `POST /api/v1/libraries/{id}/folder-deletions`     | plan deleting the folder: a build plan, `201`, with `folder_deletion` (the kept files it deletes and what it would leave); once approved, the plan's `folder_deleted` says what it did |
| `POST /api/v1/libraries/{id}/moves`                | plan moving or renaming it in its root: `{"path"}`; `201`    |
| `GET /api/v1/library-moves/{id}`                   | a move, with its digest and outcome                          |
| `POST /api/v1/library-moves/{id}/approval`         | approve it: `{"digest"}`; renames the folder in place        |
| `POST /api/v1/profiles/{name}/retirement`          | retire a selection profile no library folder uses            |
| `POST /api/v1/profiles/{name}/restoration`         | restore a retired selection profile                          |
| `GET /api/v1/unregistered`                         | everything unregistered, with the history the store holds for each |
| `GET /api/v1/unregistered/{kind}/{id}/history`     | its audits, selections, builds and jobs, read-only, by its id |
| `DELETE /api/v1/unregistered/{kind}/{id}`          | forget it: `kind` is `source_set`, `library_folder`, `additions_set` or `ingest_folder`; touches no file |
| `GET /api/v1/unregistered/{source_set,additions_set}/{id}/kept-files` | an unregistered set's kept files            |
| `POST /api/v1/unregistered/{source_set,additions_set}/{id}/kept-deletions` | plan deleting them: `{"ids"?, "all"?}`; `201`, approved as the set's kept deletions |
| `GET /api/v1/jobs`                                 | the latest 100 jobs, and any older one to queue again, newest first |
| `GET /api/v1/failed-jobs`                          | every failed job, however old, newest first                  |
| `GET /api/v1/jobs/{id}`                            | one job                                                      |
| `GET /api/v1/jobs/{id}/events`                     | server-sent events for one job, ending at its final state    |
| `POST /api/v1/jobs/{id}/cancellation`              | cancel a repair job at the next step, a build job at the next file, or a calibration at its next step (a queued one ends at once); `409` once it has ended |
| `POST /api/v1/jobs/{id}/requeue`                   | queue a job an unexpected stop cut off (one carrying `queue_again`) again, and let jobs run; `202` with the job that runs in its place, or `409` for any other job |
| `POST /api/v1/held-jobs/release`                   | let jobs start again after an unexpected stop; `204`         |
| `POST /api/v1/calibrations`                        | queue a calibration job; `202`, or `409` while one is queued or running |
| `GET /api/v1/calibration`                          | the calibration results that apply now: `{"host", "roots", "stale"}`. `host` is `{"job", "measured_at", "cpus", "curve", "knee"}` or `null`; each root `{"root", "path", "job", "measured_at", "outcome", "available_bytes", "curve", "knee", "error"?}`, `outcome` being `measured`, `too_small`, `unreadable` or `timed_out` and `available_bytes` the bytes its sweep read; each step of a `curve` `{"workers", "bytes", "duration_ms", "bytes_per_s"}` and a `knee` `{"workers", "bytes_per_s"}` or `null`; each of `stale` `{"reason": "cpus", "measured", "now"}`, `{"reason": "unmeasured", "root"}` or `{"reason": "moved", "root", "measured", "now"}` |
| `GET /api/v1/jobs/{id}/calibration`                | what one calibration job measured, as above with `stale` empty; `404` for another kind of job |
| `GET /api/v1/events`                               | server-sent events for every job, opening with a `resync`    |
| `GET /api/v1/status`                               | how the service stands now: `{"memory"?, "jobs_held_since"?}`, its memory as below, absent where it can't be read, and since when no job starts after an unexpected stop |

A paged list is `{"items": [...], "next_cursor": "..."}`; pass `next_cursor` back as `?cursor=` for the next page, and
`?limit=` (1 to 1000, default 100) for its size. Each item carries its `seq`, its position in the report. A DAT upload
may be up to 512 MiB, and is `201` when it adds a DAT revision, `200` when the bytes were already imported. After a
quick inventory, availability's `claimed` names the games whose status rests on claims, and such a game carries
`"claimed": true`.

A source set's coverage is read with the clone lists, as selection is. Without them, `PUT …/coverage` with regions,
`GET …/regions`, `POST …/coverage/preview`, a fixdat of a coverage and planning a repair of a source set with a
coverage are `503`, saying why; clearing a coverage works, `GET /api/v1/source-set-summaries` marks each audited source set
with a coverage `coverage_unavailable`, and an ingest item's match with such a source set's game has the `need`
`coverage_unavailable`.

Server-sent events carry JSON data, under one of these event names:

| Event             | Data                                            | Sent                                                                      |
| ----------------- | ----------------------------------------------- | ------------------------------------------------------------------------- |
| `state`           | the job                                         | when a job's state changes; first on a job's own stream                   |
| `progress`        | `{"job", "files_done", "files_total", "rates"}` | while a job is running, at most five times a second                       |
| `resync`          | `{"jobs": [...]}`, newest first                 | by `/events` on connecting, and after the client fell behind              |
| `settings`        | `{"pace"}`, never a secret                      | by `/events` when the settings change; fetch them again                   |
| `romm_reconciled` | `{"folder_id"}`                                 | by `/events` when a folder's comparison with RomM is kept; fetch it again |
| `throughput`      | `{"total", "caps", "roots", "jobs", "pace", "cpu", "memory"}` | by `/events` twice a second while bytes move, then once at rest |

Rates are `{"read_bytes_per_s", "write_bytes_per_s", "files_per_s"}`, over the last 3 seconds; `rates` in `progress` is
absent until the job's first sample. Bytes read are the bytes a job reads from its files as they're stored, so a ZIP
member counts what it takes in the ZIP, not what it decompresses to: an audit's payloads, the sources of a build, a
repair or a move, a 7z each time it's read to hash or decode it, and each file read back to verify it. Directories and
headers read to find a payload aren't counted. Bytes written are everything a job writes into a root, copies included.
Caps are `{"read_bytes_per_s", "write_bytes_per_s"}`, the byte-rate caps in force now, each absent where nothing caps
that way, as under `unthrottled`. In `throughput`, `total` and each of `roots` (`{"root", "rates", "caps"}`) cover
every job, and `caps` beside `total` adds up the caps of the roots moving bytes that way now, absent if any of them is
uncapped; each of `jobs` is `{"job", "rates", "caps", "readers", "hashers", "allowance"}`, its `caps` added
up over the roots it moves bytes in that way now, not every root it has touched, the payload readers and hash workers at work against the `allowance`
(`{"readers", "hashers"}`) it may use now, and its own workers capped by what the pace gives the pools it shares. `cpu` is the service's CPU use as a share of the CPUs it may use, from 0 to 1, absent where the
computer has no `/proc`. Once nothing has moved for 3 seconds, one last `throughput` comes with every rate at 0, no
`roots`, no `jobs` and no `cpu`; then none until bytes move again. A finished job carries `throughput`, `{"bytes_read",
"bytes_written", "duration_ms"}`, once it was counted; jobs from before this version have none.

`memory`, in `throughput` and `/status`, is the service's memory now: `{"source", "anon_bytes", "total_bytes",
"peak_bytes"?, "limit"?}`. With `source` `cgroup` it is read from its container's cgroup under `/sys/fs/cgroup`:
`anon_bytes` is the memory the service holds itself (`memory.stat`'s `anon`), `total_bytes` everything charged to the
container, page cache included (`memory.current`), `peak_bytes` the most since the container started (`memory.peak`),
and `limit` its limit from `memory.max`: `{"bytes": n}`, `"max"` for no limit, or `"unread"` where `memory.max`
couldn't be read. With no cgroup to read, `source` is `process` and the figures are the process's own from
`/proc/self/status` (`RssAnon`, `VmRSS`, `VmHWM`), with no `limit`; where neither can be read, `memory` is absent. A job
that ran carries `memory`, `{"source", "anon_peak_bytes", "total_peak_bytes", "limit"?}`: the most the service held
while it ran, other jobs' included, with the limit at the last sample. It is recorded every 2 seconds once a peak has
risen by a mebibyte, and as the job ends, so a job cut off by a stop keeps what it saw up to the last write.

A job's `workers`, `{"readers", "hashers"}`, are the ceilings it was queued with, before the pace. A job that had payload
readers or hash workers at work carries `most_at_work` too, `{"readers", "hashers"}`: the most of each at work at once
while it ran. It is recorded as `memory` is, whenever either rises; jobs from before this version have none.

A `resync` lists every queued or running job, the 50 most recently finished and any older one to queue again; it
replaces what the client knew, since events in between may have been dropped. An idle stream sends a comment every 15
seconds.

Every job carries a `version` that goes up with each change of its state, and `progress` carries the `version` of the
running job it belongs to. The Service drops events that a `resync` or a later `state` already superseded, and a
client should do the same: ignore a `state` whose `version` is at or below the one it holds for that job, and
`progress` whose `version` is below it.

### Headless audit

```sh
stage-select audit --server <url> --set <source set> [--revision <sha256 prefix>]
  [--evidence <quick|incremental|full>] [--output <report file>]
```

Starts an audit job on the Service at `<url>`, sending your operator token from `STAGE_SELECT_OPERATOR_TOKEN_FILE` (or
`--token-file`), and follows it to the end. `--evidence` chooses the audit's evidence as for `audit --set`. Progress
and a summary of the findings, game statuses and the read, reused and claimed counts go to stderr; the
report goes to stdout, or to `--output`. If the job's event stream sends nothing, not even its keep-alive, for 45
seconds, the client polls the job's state instead. Exits 0 when the audit completes, and non-zero when the job fails,
the token is refused or the Service cannot be reached.

### Image

`ghcr.io/jbruns/stage-select` is a static binary, the workbench's bundle (at `/ui`), the pinned clone lists and
metadata selection reads (at `/opt/clone-lists`), the pinned curated list arcade selection reads (at
`/opt/curated-list`) on
`gcr.io/distroless/static-debian12:nonroot`, for linux/amd64. It holds no C library and no shared library: the binary
needs none. Over HTTPS, the service trusts the public certificate authorities built into it (Mozilla's list), never a
CA bundle in the image or one you mount: a DAT provider, RomM or webhook receiver whose certificate your own CA signed
is refused, and the request fails saying its certificate isn't signed by a certificate authority Stage Select
trusts. The licence texts the About page shows are at
`/ui/licences`: Stage Select's, that of the project selection is derived from, the clone lists and metadata's, the
curated list's, chd-rs's, whose writer and codecs make and read CHDs, and the Lucide icons'; the fonts' are beside them in `/ui/fonts`. It runs `serve` on `0.0.0.0:8080` as the nonroot user, with the store at the volume
`/store`, and serves the workbench at `/`. It needs nothing else writable but your writable roots, not even `/tmp`, so you can
run it with a read-only root filesystem. You set it up with environment variables alone (see "Starting the
service"), and register your roots in the workbench once it runs:

```sh
docker run --read-only -p 8080:8080 -v stage-select-store:/store \
  -v /path/to/token:/run/operator-token:ro -e STAGE_SELECT_OPERATOR_TOKEN_FILE=/run/operator-token \
  -v /data/source-sets:/data/source-sets:ro ghcr.io/jbruns/stage-select:0.13.0
```

With Docker Compose:

```yaml
services:
  stage-select:
    image: ghcr.io/jbruns/stage-select:0.13.0
    read_only: true
    ports:
      - "8080:8080"
    environment:
      STAGE_SELECT_OPERATOR_TOKEN_FILE: /run/operator-token
    volumes:
      - stage-select-store:/store
      - /path/to/token:/run/operator-token:ro
      - /data/source-sets:/data/source-sets:ro
volumes:
  stage-select-store:
```

Both accept your operator token alone, which the API and the headless audit send; a browser has no way to send it,
so the workbench's requests get `401`. To use the workbench on the same machine, see "Quick start". To
sign in through an authenticating reverse proxy instead, give the service the header the proxy names you in, and trust it only from the proxy's own address. Every peer inside
`STAGE_SELECT_TRUSTED_PROXIES` can claim any identity, so list the proxy alone, never a whole network such as Docker's
bridge range, and keep the service off networks other containers share. Here the proxy and the service share a
network of their own, the proxy has a fixed address on it, and only the proxy publishes a port:

```yaml
services:
  proxy:
    # your authenticating reverse proxy, forwarding to http://stage-select:8080 with the Remote-User header
    ports:
      - "443:443"
    networks:
      stage-select:
        ipv4_address: 10.89.0.2
  stage-select:
    image: ghcr.io/jbruns/stage-select:0.13.0
    read_only: true
    environment:
      STAGE_SELECT_IDENTITY_HEADER: Remote-User
      STAGE_SELECT_TRUSTED_PROXIES: 10.89.0.2/32     # the proxy alone
    volumes:
      - stage-select-store:/store
      - /data/source-sets:/data/source-sets:ro
    networks:
      - stage-select
networks:
  stage-select:
    ipam:
      config:
        - subnet: 10.89.0.0/24
volumes:
  stage-select-store:
```

Your proxy must also remove any `Remote-User` header a client sends before it sets its own.

The container's mounts bound what Stage Select can reach: the workbench can register any folder the container can
see as a root, so mount read-only what it must never write.

Each release is published as `<version>`, such as `0.13.0`, and `<major>.<minor>`, such as `0.13`, which follows
that minor release's latest. CI also publishes `sha-<commit>` (the full commit SHA) for each push to `main`.

### Memory

Stage Select's memory grows with the DATs you select against and the files in a job, not with the size of the files:
[docs/memory.md](docs/memory.md) has the measurements and how to take them. `archive_workers` bounds the work that
holds the most memory, reading 7z archives: at most that many are read at once, across every job. Reading a 7z holds
its dictionary, up to `max_dictionary_mib`, and up to 24 MiB beside it for its header, its names and its decoder,
measured with the largest header read. Below a `max_dictionary_mib` of 8, reading the header takes more, up to 32 MiB.
That's why a calibration doesn't measure `archive_workers`: what limits it is memory, not the CPUs or the disks.
Reading a CHD, a disk's or the tracks of one placed or made, in an audit, an ingest scan, a build, a return or a
cleanup, is a reader's work, and holds a few MiB however large the CHD.

Making a CHD, as a build does, holds about 2.5 MiB for each hash worker compressing it, and at most 115 bytes for
each hunk of the disc: about 5 MiB for an 80-minute CD, but up to 126 MiB for a single-layer DVD's 4.7 GB. No CHD is
made of a DVD image over 9 GiB: your plan keeps it TorrentZip and says why. A CHD of it already in your folder stays:
one a build made, as built, and one you made yourself, which your plan leaves as it is until a cleanup adopts it, once
it gives back the DAT's image, or you set it aside, and your plan builds the image as TorrentZip. Making one of a 9 GiB image holds 199 MiB, measured, and so does a dual-layer DVD's 8.5 GB. A build makes one
CHD at a time. A CHD of over 262,144 hunks, a DVD image over 1 GiB,
is a large one: across every build, at most `large_chds` of them are made at once, 1 unless you set more, and the rest
wait their turn without holding a hash worker. Each one you add may hold up to 199 MiB more, and compresses on the
same hash workers, so it adds no threads but competes with audits and other builds for them. A CD, a GD-ROM or a DVD
image of 1 GiB or less never waits.

#### Sizing the memory limit

The service's memory doesn't grow without bound or without explanation, so what yours needs is a sum you can read off
for your own deployment: what the service holds for the jobs you run, then what each kind of work above adds, each
bounded by a setting.

Measured on 0.22.0 under a 1G memory limit, one job at a time, against a MAME 0.289 non-merged source set of 44,166
ZIPs and 1,042 CHDs, with 44,093 games complete, the most memory the service held of its own:

| Work | Most held |
| --- | --- |
| At rest | 26 to 51 MiB |
| A full audit | 466 MiB at the default pace, 475 MiB unthrottled; 482 MiB unthrottled under a 2G limit |
| A selection | 220 MiB |
| Planning a build, which Activity doesn't show, measured from outside | 357 MiB |
| A build | 309 MiB |

Each figure counts what the service holds at rest. None includes reading a 7z, which happens only in an ingest folder,
or making a CHD, which a MAME build never does. Activity shows a job's figures as **Memory the service held**, so you
can measure your own sets the same way, and should if your DATs are much larger than MAME's or your source sets hold
many more files.

What adds to it:

- **Reading 7z:** up to `archive_workers` × (`max_dictionary_mib` + 24 MiB), at least 32 MiB a worker. With the
  defaults, 2 workers and 128 MiB, 304 MiB.
- **Making CHDs:** 2.5 MiB for each hash worker in force; for each build making one, 1.5 MiB + 115 bytes for each hunk
  of its largest disc up to 262,144, at most about 30 MiB; and `large_chds` × 199 MiB for the large CHDs in the making,
  1 by default.
- **Jobs at once:** up to `concurrent` jobs run at once, and each adds what it holds. The figures above are for
  one job at a time; nothing was measured with jobs running together.

So size the service's memory limit at about:

> the most a job you run holds alone, or what the jobs that may run at once hold, added together + `archive_workers` ×
> (`max_dictionary_mib` + 24 MiB, at least 32 MiB) + `hashers` in force × 2.5 MiB + for each build that may run at
> once, 1.5 MiB + 115 bytes × the hunks
> of its largest disc up to 262,144 (at most about 30 MiB) + `large_chds` × 199 MiB

The terms add up to an upper estimate: adding jobs counts what the service holds at rest once for each, and no two of
these terms have been measured together on a host.

For example, with the defaults, a MAME source set of that size and the 48 hash workers allowed on the host measured,
all in force at the unthrottled pace: 482 MiB for the full audit, 304 MiB for 7z (2 × (128 + 24)), 120 MiB for the hash workers making
CHDs (48 × 2.5), 31.75 MiB for one build's CHD (1.5 + 30.25) and 199 MiB for one large CHD: 1,136.75 MiB in all. At
the default pace, which uses half of each ceiling, 7z comes to 152 MiB and the hash workers to 60 MiB, 924.75 MiB in
all.

Where 1G sits: every kind of work above ran under a real 1G limit with no swap, and the audits, the largest, used
about half of it. With only a MAME source set, one job at a time, none of the other terms arises. They come with an ingest folder
receiving 7z archives and a source set of discs whose builds make CHDs, and at their defaults they take the sum past
1G at the unthrottled pace. Neither has been measured on a host yet.

If you'd rather not work the sum out, 2G is a reasonable limit to start from. It covers the example above, 1,136.75 MiB
with 7z, CHD making and a large CHD all in use beside an unthrottled full audit of a MAME set this size, with room
left, so turning on the heavier features later doesn't surprise you. 1G is enough for the measured work alone. 2G
isn't a measurement: nothing has run all of those at once.

The service gives memory back when a job ends. After the first full audit its own memory fell from 359 MiB to under
60 MiB within 4 seconds, and after the third from 365 MiB to 58 MiB within 5 seconds. It stayed responsive through
every step: no fetch of `/metrics` failed, and the slowest took 0.16 s, during an unthrottled full audit.

How much room you leave above the sum is your choice. Room protects you against what the sum doesn't hold: larger DATs
or source sets than these, jobs running together, and page cache, which counts against the limit but which the kernel
reclaims under it.

If you unpack many 7z archives, or ones made with large dictionaries, raise both settings and the memory limit with
them. A change to `archive_workers` takes effect at the next archive read, and one to `large_chds` at the next large
CHD begun, a waiting one included, under the pace like the other ceilings; a change to `max_dictionary_mib` takes
effect on the next scan.

### Health

```sh
stage-select health [--url <url>] [--timeout <seconds>]
```

Checks a running Service, for a container healthcheck in an image with no shell or curl. `--url` defaults to
`http://127.0.0.1:8080/api/v1/health` and `--timeout` to 5 seconds (1 to 300). It follows no redirect and ignores
proxy settings. Exits 0, printing nothing, when the Service answers 200 with `{"status": "ok"}`; otherwise exits 1
with one line on stderr saying why: the Service cannot be reached, did not answer in time, answered another status, or
answered another body. In Compose:

```yaml
healthcheck: { test: ["CMD", "/stage-select", "health"] }
```

### Notifications and metrics

So that you don't have to watch the workbench, the Service can post each event to a webhook, and serves metrics for
Prometheus.

**Webhook.** Under Settings, then Notifications, set the webhook URL, an `http` or `https` URL, with a secret each event
is signed with. The secret is trimmed of surrounding whitespace, and a URL without a secret, or an empty secret, is
refused. Once saved, neither is shown again: the workbench says only whether each is set, and you can replace or clear
it. Choose the events to send, all six by default; an event you don't choose is never sent. With your workbench's
address set, each event links to the screen it concerns. A change applies to events from then on, without a restart.

| Event | When | `subject` | `link` |
|---|---|---|---|
| `job.finished` | a job succeeds | `job <id>` | the audit it recorded, else the activity screen |
| `job.failed` | a job fails, or is interrupted | `job <id>` | the failed jobs on the activity screen |
| `source_set.stale` | a source set becomes stale: files changed since its latest audit, or a newer DAT revision of a DAT it follows arrived | the source set's name | the source set |
| `dat_revision.new` | a DAT revision is imported, by upload, drop-in or fetch | `<provider>/<DAT name>` | DATs |
| `fetch.failed` | a request to Redump or MAME fails | `<provider>/<system>` | DATs |
| `drift.found` | a check of a library folder finds more entries Stage Select did not build than the check before | `<root>/<path>` | the library folder |

Follow-up scans of ingest folders are jobs too, so each sends `job.finished` or `job.failed`. If that's too many events
for you, turn off `job.finished`.

Each event is sent once, as it happens: a source set that stays stale isn't reported again until it has been audited
and goes stale anew. Events from before the Service started are never sent.

Each event is one `POST` of a JSON object:

```json
{
  "event": "source_set.stale",
  "at": "2026-02-01T09:30:00Z",
  "subject": "Nintendo - Game Boy",
  "summary": "Source set Nintendo - Game Boy is stale: DAT revision 20260201-000000 is newer than its latest audit's. Audit it again.",
  "link": "https://<domain>/source-sets/Nintendo%20-%20Game%20Boy"
}
```

`at` is when it happened, in RFC 3339. `summary` is a sentence for you to read; don't parse it. `link` is `null`
without your workbench's address. The request carries `Content-Type: application/json`, `X-Stage-Select-Event: <event>`, and
`X-Stage-Select-Signature: sha256=<hex>`: the HMAC-SHA256 of the exact body under your secret. Check it before you trust
the body, comparing in constant time, as in this Python:

```python
import hashlib, hmac

def verified(secret: bytes, body: bytes, header: str) -> bool:
    expected = "sha256=" + hmac.new(secret, body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header)
```

The Service sends each event up to three times, waiting 1 then 4 seconds between attempts, and gives each attempt 10
seconds. Any `2xx` answer delivers it. After the third failure it logs the failure and drops the event: nothing is
kept to send later. Delivery never holds up a job: events wait in a queue of 256, and one that arrives while it is full
is dropped and logged. Redirects aren't followed, and proxy settings are ignored.

**Metrics.** `GET /metrics` serves the Prometheus text format without authentication: its labels name job kinds,
outcomes, source sets, providers, systems, roots and library folder ids, never a path or a game. Each scrape reads the
store.

| Metric | Type | Labels | Value |
|---|---|---|---|
| `stage_select_build_info` | gauge | `version` | 1 |
| `stage_select_jobs_total` | counter | `kind`, `outcome` (`succeeded`, `failed`, `interrupted`) | jobs that ended so |
| `stage_select_jobs_running` | gauge | | jobs running now |
| `stage_select_source_sets_stale` | gauge | | stale source sets |
| `stage_select_source_set_stale` | gauge | `source_set` | 1 if it is stale, else 0 |
| `stage_select_source_set_last_audit_timestamp_seconds` | gauge | `source_set` | when its latest audit finished |
| `stage_select_fetch_last_timestamp_seconds` | gauge | `provider`, `system` | when its latest fetch finished |
| `stage_select_fetch_last_result` | gauge | `provider`, `system`, `outcome` (`added`, `unchanged`, `failed`) | 1, for its latest fetch's outcome |
| `stage_select_library_folder_drift` | gauge | `library_folder` (its id), `root`, `source_set` | entries its latest check found that Stage Select did not build |

A scrape job for Prometheus:

```yaml
scrape_configs:
  - job_name: stage-select
    static_configs:
      - targets: ["<domain>:8080"]
```

And alerts on failed jobs, on a source set left stale for a day, and on drift:

```yaml
groups:
  - name: stage-select
    rules:
      - alert: StageSelectJobFailed
        expr: increase(stage_select_jobs_total{outcome="failed"}[1h]) > 0
        annotations:
          summary: "A {{ $labels.kind }} job failed"
      - alert: StageSelectSourceSetStale
        expr: stage_select_source_set_stale == 1
        for: 1d
        annotations:
          summary: "{{ $labels.source_set }} has been stale for a day: audit it again"
      - alert: StageSelectDrift
        expr: stage_select_library_folder_drift > 0
        annotations:
          summary: "Library folder {{ $labels.library_folder }} holds files Stage Select did not build"
```

## Workbench

The workbench is your browser interface to the Service: a Leptos app compiled to WebAssembly that uses only the
`/api/v1` JSON API, from the same origin.

The top bar holds the navigation: **Systems · Ingest · Activity · Profiles · DATs · Settings**, with the stream's
status and the theme button. Ingest shows a badge counting the items in your ingest folders that wait on your
decision: assessed, already held, unreadable or unsupported, until you plan them out or dismiss them. Activity shows a
badge counting the failed jobs you haven't opened yet, however old; the jobs running show beside the stream's status.
Activity lists every failed job beside the latest jobs; opening a failed job's row marks it seen in that browser, and
**Mark all failures seen** in its toolbar marks every failure seen at once (**Mark seen** marks the failed jobs you
checked). Every badge follows `/api/v1/events`, and the Ingest badge also counts again after each change you make. In
the strip of counts above a list, the status you filter on stays, at zero, even when no rows are left, so you can
always turn the filter off. Library folders are on each system's **Build** stage: an old link to one
(`/libraries/<id>`, with any `?tab=`) opens it there, and `/libraries` opens the systems.

**Systems** (`/systems`) shows each source set as a system in a panel on the left, and the open system beside it.
Each system shows its status as an icon and a word: the most urgent of its source set's status and its library
folders' statuses, failed first, then needs review (a repair or build plan open counts here, as it waits on you),
then running, verified and not started. The panel puts what waits on you first, then what is running, then what isn't
started, then what is verified, and shows them three ways, which you switch at its top: **cells** (status, maker,
name, a meter of complete, incomplete and missing games, and the counts), **tiles** (every system on one screen, the
view it opens in above twelve systems) and a **list** grouped by status. Type in its filter to find a system by name,
status or short code, and choose a status chip to see only that group. `[` hides the panel to a rail of each system's
short code and status icon (a system whose DAT has no short code shows its icon alone, with its name on hover and on
focus); press it again, or the button at the top, to bring it back. The panel is one tab stop: the arrow keys move
through it, Enter opens a system, and Alt with Up or Down steps to the next system from anywhere. Corner brackets
mark the open system. The panel's view and whether it is hidden are remembered in your browser; the address carries
the open system. **+** at the top of the panel, or **Register a source set** when you have none, registers a source
set and opens its system. Choosing **Systems** opens the first system the panel shows, in its order and after its
filter (the first of all when the filter leaves none); with no systems yet, it offers to register a source set. An old
link to `/source-sets` lands there too, and an old link to a source set's page lands on its system, on the stage that
now holds the tab it named.

Once jobs have run, a strip at the top of Activity shows how fast the service reads and writes, against the byte-rate
caps in force ("312 MiB/s of 400 MiB/s cap"; just the rate where nothing caps it), files per second, its CPU use where
the computer reports it, and the pace, linking to the setting. A running job's row shows its bytes per second now; its
detail shows reading and writing apart, each against the caps of the roots it moves bytes in now, files per second and its
workers against what the pace allows. A
finished job shows what it read and wrote and its average; a finished audit also the most readers and hash workers it
had at work at once ("up to 12 of 48 payload readers"), of the ceilings it was queued with, before the pace.

Its screens:

- **Set up**, at `/welcome`, is where the workbench opens while you have no roots; once you have one, it opens on
  Systems. It takes you to your first audit in steps, each saying what it does: register a root, choosing from
  the folders the service can see (see "Roots") or typing a path; import a DAT (fetching only brings newer revisions
  of DATs your source sets follow, so the step links to fetching once there is one to fetch); register a
  source set in a source sets root; audit it; and, once you have a play library root, make a library folder. Each step
  waits for the one it needs, and you can skip any of them and take it later from the screen it names. Settings, then
  About, links back to these steps.
- **Register a source set** (**+** at the top of the systems panel) adds one from a root, a DAT, a path in the root
  and its coverage, every region unless you choose otherwise in the coverage editor described below, and opens its
  system. The path template proposes the path from the DAT, with a live preview of the folder it names; change the
  template, or type over the path and use "Use the proposed path" to go back. When the DAT has no `{platform}`, the
  preview says so and you type the path. **Browse…** beside the path opens the folder browser in the root you chose
  (see "Browsing for a folder").
- **A system** (`/systems/<name>/<stage>`, beside the systems panel) is one page: its name and status, at most one
  primary action (shown only when it leads to a stage other than the one open), **Audit**, **Audit with options** and
  a more actions menu (**Check for changes**, **Preview a selection**, **New library folder**). Under
  the head, a pipeline of five stages, **Source**, **Audit**, **Repair**, **Select** and **Build**, each a block with
  its state, one figure and two facts; a stage waiting on you says so in its first line, and a failed one is drawn in the failed
  tone. Open one by clicking it, or move between them with the arrow keys and open one with Enter or Space. `/systems/<name>` opens the first stage
  that waits on you (Source when its folder can't be used; Audit when it was never audited, its latest audit failed,
  or it is stale, on claims or needs review; Repair while a repair plan is open; Select while a game group waits on
  your choice; Build while a library folder has a plan open, drift, or is incomplete or stale), else Audit. A list's
  filter, sort and open row stay in the query, and an old `?tab=` link opens the stage that now holds it. A system
  whose latest audit failed, with none finished since, shows **Audit failed**.
  - **Source** shows its root and path, DAT, evidence and when it was registered, the DAT revision of its latest
    audit with its warnings, the revision it was last verified against, and its kept files and additions as
    counts that open their lists: its kept files in Activity's **Kept files**, its additions on the Ingest page's
    Additions lens, each filtered to it. When its folder can't be used, it says what is
    wrong and offers **Audit again** and your roots. **Permissions** lists what its latest check for changes found
    differs from your permission policy, as a library folder's does; **History** is one timeline of its
    audits, repairs, ingests into it, builds from it and what made it stale (checks that found changes and newer
    revisions of the DAT it follows), newest first; a past audit opens read-only.
  - **Audit** is one list of the latest audit's games, one row each, and says which audit its counts are from; after
    a failed audit it says what failed and offers **Audit again**. Counts by game status filter the list in place,
    beside its text filter: with a coverage they are headed **In your coverage**, and a line under the list counts
    what is **Outside your coverage**: the games you have, those incomplete and those with an unknown region, which
    you keep and none of which counts as missing. When the clone lists aren't there, it says your coverage couldn't be
    applied and the counts are the whole DAT's. **No game** counts the entries that belong to no game of the DAT and
    lists them, one row each. The entries by finding each show the games with such an entry, as the **Finding** filter
    does; the **State** filter shows the games with an entry verified, or one that needs review. While either narrows the
    games, the entries of no game it matches list under them, and **No game** applies both too. Each game's **Finding** is the worst finding among its entries and how many it has; open a game to see its
    status, placement and ROMs, then each of its entries with its finding, reason, evidence, algorithms and header.
    Check games to export them (a checked game stays checked across audits, by its name): **Export as a fixdat** and
    **Export as CSV**, on the list's selection bar, download a fixdat or have/miss CSV of
    only the games you checked. When the latest audit found games incomplete that no repair can fill, because nothing
    in your source set, your ingest folders or, for a `.cue` sheet, the cue packs you imported for its DAT holds what
    they lack, a **Repairs** strip counts them as **No repair can fill**, and a list of them follows: open one to see
    the ROMs it lacks, where Stage Select looked and what would fill it, as a repair plan says. It counts your source
    set's files as the latest audit found them, and your ingest folders and cue packs as they are now. **By region**
    opens a table of the latest audit's games by region and game status, each region outside your coverage marked so,
    with a row of every game once; a game in several regions counts in each. It lists the regions in your coverage,
    and **All regions** shows the rest. Why it is stale shows above the list.
  - **Repair** shows the repair plan open, or the one a link names, and proposes one when none is.
  - **Select** shows the current selection of each selection profile its library folders use, one at a time: the
    profile picker (`?profile=<name>`) chooses which. Its game groups list as on a selection's page, with counts of
    chosen, unresolved and left out, at zero too. Your choices are kept, unsaved, while you move between profiles,
    stages and systems, and the picker marks a profile that has some; saving makes them the profile's next version.
    Choices you made on an older selection are held, read-only, until you apply them to the one shown or discard them.
    Check game groups to export their kept games. Every selection made of the system is listed below.
  - **Build** is its library folders: see "Library folders" below.

  An empty or blocked stage says what comes next and offers it.

  **Settings for this system**, in a column beside the open stage (under it below 1100px), holds every setting that
  applies to the system, never folded:
  - **This source set:** its **Coverage**, with **Edit coverage** (or `?edit=coverage`), the coverage editor: choose
    **Every region** or **Only some regions**, then check presets, or open **Choose regions** to check single regions,
    grouped by preset, with **Other regions** last. World games are always covered, and a game with no region tag only
    when you choose Unknown. Before you save, a line previews the change, such as "Missing in your coverage: 1204 now,
    312 after saving. 2 library folders will become stale." **Save coverage** saves it; no file changes and no new
    audit is needed. A MAME ListXML's source set takes no coverage, and says in one line why. Then **Follow its DAT**,
    whether **Stage Select may change this source set**, and, once a library folder is built from it, **Library
    folder holding placed games** under single copy: it names the folder that holds its placed games, lets you choose
    it when several are built from it, and lists the games a build flagged as needing review, with why.
  - **Export what's missing** downloads a fixdat or have/miss CSV of what the latest audit found missing, for
    **Missing in your coverage** (the default with a coverage), **The whole DAT** or the games one selection kept;
    the have/miss CSV lists every game of the DAT unless you choose a selection.
  - **Storage** is the storage policy as it applies here: each setting says whether it is your default or differs
    from it, with a reset. A change here applies to every source set of the same DAT; your defaults are in Settings.
  - **Library folders** names each library folder's selection profile, which you change here, and whether it builds
    additions too.
  - **Rarely needed**, last: **Change DAT…** binds the source set to another DAT of the same DAT format, showing what
    that changes first; **Set aside…** and unregistering it (see "Unregister, set aside or move").
- **DATs** (`/dats`) has two views, **Revisions** and **Cue packs**. Both are managed lists: check rows, and the bar
  above the list names what the checked rows can do, or why it can't.
  **Revisions** lists each DAT with its name, provider ("Unknown" when its header doesn't show one), newest revision
  (its version, or its date), how many revisions the store has, how many source sets use it, whether it needs a cue
  pack, and where fetching it stands; then a row for each other thing a provider fetches: MAME's release check and
  support files, a DAT you follow but haven't imported yet, or one row saying a provider fetches nothing. A strip of
  counts by fetching state filters the list. A DAT's detail adds its source sets and cue packs, linking to them, where
  fetching it stands (why a fetch failed, whether its provider is off and where to turn it on, when it was last fetched
  and may be next), and each revision, newest first: what its header says (description, author, homepage, URL,
  format), where the file came from (file, source URL, import time), whether its file is kept, the audits that use it,
  and what stops you deleting it, linking the source sets that use its DAT. A field the DAT doesn't give shows as "Not
  given". Here and on every other screen, a DAT revision is named by its DAT and version (or its date, when it has no
  version), never by its SHA-256. **Download** saves the exact file kept for a DAT revision under the filename it was
  imported with; once its file is deleted it says so, and importing the same file again restores it. **Import a DAT**
  uploads a DAT file as a new DAT revision, saying the name, provider and version it read from the DAT; **Import a
  support file** imports catver.ini, languages.ini or bestgames.ini. **Fetch from Redump now** and **Fetch from MAME
  now**, in the toolbar and on each row a provider fetches, fetch what is due.
  **Delete older revisions…** keeps each checked DAT's newest revision and deletes the rest; **Delete the DAT…**
  deletes every revision, and the DAT leaves the list; **Delete…** on one revision in a DAT's detail deletes that one.
  Each opens a review first: the revisions that go, the ones refused and why, then, once you approve, each revision's
  outcome. A source set using a DAT refuses every revision of it, naming the source set, and an audit that isn't pruned
  refuses the revision it used; the bar refuses the action before any review opens when it would delete nothing.
  **Cue packs** (`/dats?tab=cue-packs`, and `&dat=<provider>/<name>` for one DAT's) lists every cue pack with its DAT,
  file, cue sheets, origin (imported or fetched) and import time, and whether its file is kept, and, first, each DAT
  whose newest revision lists cue sheets that no kept cue pack holds, matched by the DAT's checksums, with the source
  sets that use it.
  A strip of counts by status filters the list, and the view shows a mark while a DAT needs a cue pack. **Import a cue
  pack** imports one for the DAT you choose; a DAT that needs one offers it already chosen. **Download cue pack** saves
  a cue pack's kept file. **Remove…**, on the checked cue packs or one pack's row, opens a review saying what a repair
  then uses; the service refuses one a repair plan refers to, naming the plan, or a fetch is bringing, and that row
  says why while the rest are removed.
  An old link to the Fetching tab (`/dats?tab=fetching`) opens Revisions.
- **Audit** shows the audit's source set, DAT revision, times and evidence, the DAT's header rule and how many games
  may not play without their header, exports its JSON report and re-audits. Its summary
  counts each finding and game status, and two derived states: an entry is verified when it is matched with payload
  evidence, and needs review when it is misnamed, conflicting, mismatched, unmatched or unreadable. Its entries load in
  one request from the bulk NDJSON endpoint, then filter by name, finding, state, game status and evidence algorithm,
  and sort by any column, in the browser as each key is typed. Selecting an entry shows its evidence level and algorithms,
  when its payload was last read and whether this audit reused that read because the file looked unchanged (a
  heuristic), the size of the header matching left out, and the ROMs it matches. Selecting a game shows its warnings,
  such as "may not play: most NES emulators need the iNES header", and its absent ROMs, each one inside another
  game's ZIP or folder marked "available in <other game>"; one not dumped, optional or a known bad dump is marked so.
  A MAME machine's detail sums up its dependencies in one line, "Needs 2 dependencies: 1 missing, 1 complete", which
  opens to list each with its game status, and lists its disks, each with its CHD, its evidence (proved by reading every
  hunk of it, or claimed by its header's SHA-1), or, when absent, any CHD named for it that matches no disk, such as a delta CHD,
  which needs its parent. Selecting a CHD's entry says the same. A game with nothing to check says what that means,
  and the summary counts such games apart. Each game's placement shows beside its status: in your
  source set, or placed in a library folder as its only copy, which its detail links to. A game a build flagged as
  needing review is marked beside its status, in its game statuses and its entries, and its detail says why, as the
  game's flag now rather than this audit's. While the flags are read, first or again after a job, the tables say so; if they can't be read, the tables say that, and keep marking the games last read as flagged. A
  pruned audit shows only its summary.
- **Profiles** (`/profiles`, and `/profiles/<name>` for one) is one page in three columns: your selection profiles,
  the open profile's editor, and a live preview of your unsaved changes; below 1100px they stack. Filter the profiles
  by name or by who saved them, and sort them by name or by when they were saved. **New profile** starts an unsaved
  draft with the defaults. **Settings for** chooses what the editor edits: the profile's defaults, or one system's
  settings (`?system=<system>`), with every system that has a registered source set, or settings or choices in the
  profile, offered; each system setting says whether it is your default or set for that system, with **Use your
  defaults for this system** to go back. A system's settings can opt in to its additions set. **Reset to defaults**
  resets what is open, and **Reset to default choices** resets the game group choices of a system or of the whole
  profile. An empty region or video order
  shows the default order it stands for, which you can expand, start your own order from, or reset to, with a link to
  how the default orders work. Your unsaved changes are kept for each profile while the workbench is open, and the
  list marks a profile that has some; the head counts them, and **Save** saves them as the next version (refused, with
  your changes kept, when another was saved meanwhile) and **Discard changes** drops them. The preview, against the
  source set you choose in **Against**, follows your edits 500 ms after you stop (once a preview takes more than 2
  seconds, it waits for the **Preview** button instead), shows how long it took, changes no selection, and says what
  changes compared with
  the latest saved selection for that DAT revision and which profile made it; one made before your latest change
  shows dimmed as out of date. **When you save, make a selection of** that source set queues one with the save. Below
  the columns, its library folders, previews (the selections no library folder uses) and versions, then retiring it.
  The arcade settings of an arcade DAT's system, such as MAME, replace its other settings: what to leave out and
  keep, the election order, region and language orders, and your include and exclude lists, the curated list switch,
  the lowest rating to keep and whether to drop unrated families. They say whether they are the defaults, come from
  your arcade defaults or are set for that system; changing one sets them all for that system.
- **Preview a selection** (`/selections/new`) makes a selection without changing any library folder: from a
  profile (`?profile=`) you pick a source set, and from a source set (`?source_set=`) you pick a profile. Until a library folder
  uses it, it is listed among its profile's previews, and under **Every selection of this system** on its system's
  **Select** stage.
- **Selection** lists its game groups on the left, each chosen, unresolved, your choice, a choice to review, or
  left out, with the games kept, the rule that chose them and whether you have them in the latest audit against the
  same DAT revision, marked when a build flagged a kept game as needing review. A strip of counts across the top
  shows how many game groups have each status; select a count to list only those game groups, and "Apply to all"
  confirms every unresolved pick at once. Opening a game group shows, on the right, its versions, each kept, a clone
  (another version of a game you kept) or left out, with the rule that decided each, where you check the games you
  want, confirm an unresolved pick, include a game that was left out, or reset the game group to the default choices;
  your choices are staged until you save them as the next version of the profile, which makes a new selection. A link
  to a game group (`?group=`) opens it. Its facts name the coverage it was made under, and a game outside that
  coverage shows as left out, "Outside its source set's coverage". The selection names the library folders that use
  it; one no library folder uses is a preview. "Create library folder from this" makes a library folder from
  it, and "Plan a build" plans building it into a library folder bound to its source set and selection profile. An
  arcade selection's game groups are families, and its rules' stages read in plain words, such as "Parent over clone". It
  says where categories came from, when your category filter is on, and lists the filters you turned on that had nothing
  to read. Its facts list each support file it read, with its MAME version and SHA-256, marked **Older version** when it
  is for an older MAME than the ListXML, whose newer machines it then lacks, **Newer version** when it is for a newer
  one, **Same version**, or **Not read**; and, with the curated list on, its commit and how many names on it the DAT
  revision lacks, which open to list them. Its dependencies sum up in one line, "Your selected games need 3
  dependencies, all complete", and so does each selected game's in its game group; open the line to list them, each with what
  you have of it and the games that need it.
- **Settings** (`/settings/<group>`) is one page in three columns: its groups, the settings of the group you open,
  and the setting in hand. Each group says how it stands at a glance, such as "TorrentZip; 2 systems differ" or "Off",
  and is marked when it holds an unsaved change. Choosing a setting (`?setting=<key>`) shows in the third column what
  it is, what changing it does, and, for a setting a system or a root can set for itself,
  which ones do, each with its value and a reset. The page edits your defaults; a system's page sets its own. One
  **Save** in the page's head saves every change at once, and **Discard changes** drops them; unsaved changes stay
  while you move between groups and pages, and the browser asks before a reload loses them. A link to one of the
  old Settings tabs lands on the group that now holds it. The groups:
  **Storage** sets how source sets and play libraries store games, TorrentZip, loose or loose folder, and whether a
  conversion deletes each original once its converted file verifies, a disc system's disc layout, a MAME system's set
  layout for its source sets (a line saying what it is, which opens to explain each layout), whether play libraries
  keep each game once under single copy and place games stored as CHD too, which systems put SBI files beside their
  discs. Saving changes no file; each folder's next plan proposes its conversions, and a
  build or repair plan says which format it follows and which games stay TorrentZip, and why. **Source sets**,
  **Jobs** (with the ceilings for the host and each root, and calibration), **Fetching DATs**, **Ingest folders**,
  **RomM** (with a connection test and RomM's platforms) and **Notifications** hold the settings in "Operations
  settings". **Roots** lists your roots, with a strip of counts by kind that filters the list: each one's kind, name, path, whether
  it's writable, which follows from its kind, how many source sets in a source sets root Stage Select may change, and
  when it last changed. Its detail adds those source sets, each linking to its system, its ceilings, and who changed it
  last; editing a source sets root lists them too.
  You switch each on its source set: the **Stage Select may change this source set** choice when you register it, on
  by default, and in its system's settings column, where turning it off lists the approved plans it voided. **Register a root** registers one, with **Browse…** beside its path to
  browse from `/` and **Create this folder** for a folder that doesn't exist yet. Each root's actions edit it, its
  name aside, or, under its ⋯ menu, unregister it after you confirm; a refusal says why, and an edit that voids approved plans lists them. Under them, **Permission policy** sets the file mode, folder mode and group for every root, and any root's own;
  see "Permission policy". Under that, **Unregistered folders** lists what you unregistered (see below). **About**, also linked
  from every screen's footer, says where selection comes from, explains the default orders, and shows the licence
  texts of Stage Select, the selection engine and its clone lists and metadata, and the Lucide icons, served from
  the bundle's `licences/` folder.
- **Library folders** are a system's **Build** stage (`/systems/<name>/build`). It lists the library folders built
  from the system's source set with their status: running, folder unusable, plan open, drift, incomplete, stale, current
  or never built, in that precedence, and in that order and then by root and path unless you sort by a column. A plan
  open, drift, incomplete, stale or an unusable folder makes the stage wait on you. A first build that failed or was
  interrupted reads incomplete. Stale means its source set's latest audit found something other than the audit its
  current build used, its selection profile was saved since, its source set's coverage changed ("Coverage changed"),
  or the folder was rebound to another; the folder says which. Check folders to check them all at once, or plan a
  build from a row, of the newest selection of its source set and profile against the source set's latest verified
  DAT revision, made first when there is none. With none, the stage says so and offers to make one.
  **New library folder** (`?new=1`, and `/libraries/new?source_set=<name>` or `?selection=<id>` from an old link)
  picks a saved selection profile and a play library root, proposes the path from the path template as for a source
  set, with **Browse…** beside it in the root you chose, creates the folder and plans its first build.

  The open folder (`?folder=<id>`, the first in the list when none is named) shows beneath the list, everything of it
  in one place: **Plan build** (or **Review plan** while one waits on you), **Check now** and **Clean up…**; its
  selection profile, linked to the **Select** stage with that profile chosen, the selection its build was made from,
  how many files it holds, its last check, and how many kept files it has, linked to Activity's kept files of the
  folder, where you delete them; its latest plan, shown by kind of item, with what blocks it (an unresolved game group
  says so and links to the **Select** stage, where you resolve it), the games it places and returns under single copy
  with how each moves and the space it frees and needs, its choices, the built files no longer selected, approval and
  the build live, with a way to cancel it; its latest build's outcome, which says when every file is in place; what it
  lacks, naming the dependency a game lacks; its latest check, which you can run again, and a cleanup of what it
  found; its builds; the files built into it, each file placed there now marked **Only copy**, or **Not known** while
  that's being read or can't be; planning a build of another selection, and rebinding it; then, folded, **RomM** and
  **Permissions**, what its check found differs from your permission policy, with a plan to restore it and the
  commands to run on the host for the rest; and last, under help, its facts, with the coverage it has from its source
  set (for a MAME folder, why it has none, the MAME version it was built for and which emulators run it, its disk
  folders, and, under **Using RomM?**, the RomM `exclude` settings ready to copy). An old link's `?tab=` shows its
  part (`&part=plan`, `drift`, `builds`, …), and its Kept files tab opens Activity's kept files of the folder. A plan
  with unresolved game groups offers to build resolved game groups only, each conflict you can adopt has a choice to
  leave or adopt it, and each conflict you can set aside has a choice to set it aside and rebuild. A cleanup offers
  an action for each entry not built here, kept files to put back and built files to repack as TorrentZip, reviewed
  and approved as a plan; an entry added as an addition asks for its system, name and parent game. Each build shows
  every file it wrote or failed to write.
- **Ingest** (`/ingest`) has two lenses, **Items** and **Additions** (`?tab=additions`). **Items** lists the items
  of every ingest folder in one list, each with its folder and a status: arriving (with how often the folder is
  scanned), matches a source set, duplicate, no DAT match, DAT file, unreadable, dismissed, moving or done. The
  **Folder** filter (`?folder=<root>`) shows one folder's items, and beside it that folder's own actions: register
  it, **Scan now**, and its **Kept files**, which open Activity's kept files filtered to it, where you restore or
  delete them. A line under the filter says when the
  folder was last scanned and how often it is. Each item shows its folder and its system: the source set it fills,
  or the system you add it to. An item that matches only games outside their source set's coverage reads "Outside your coverage" where its
  proposal would be, and "Coverage unknown" when the clone lists aren't there to tell; neither fills the game. A strip above the list counts the items of each status and offers what you can decide for all of them at
  once, such as **Add 2 as additions**, **Discard 3** or **Dismiss 3**; clicking a count shows only that status. You
  can also check items and decide for those from the bar above the list, decide for one item from its row, or pick a
  decision in each item's **Your choice** and then **Plan N decisions**, which plans only the items your filters
  show and says how many picked items they hide. An item a decision doesn't apply to is left out, and the page says
  how many. A plan is one folder's, and a folder gets one plan at a time: decisions on items of two folders make a plan
  for each, and the page lists them with what each came to, while a folder's other decisions stay picked, saying
  why, for you to plan once you approve or reject its plan; one plan alone opens. Items the service refuses are named with why, and keep the decision
  for you to try again. Opening an
  item shows the evidence its assessment found, what is proposed, and its last move; for a candidate addition, the
  system, name and parent game to add it as; for a DAT, the DAT it is a revision of, read from its header. A plan shows
  in place of the items (`?folder=<root>&view=plan&plan=<id>`) as a list of each item and where it goes, with its reason and outcome when you open it; you
  approve it before anything moves. Dismissing moves nothing. A plan waiting for your approval, and one you approved
  that is still moving items, show above the list with a link to it, and each item being moved shows as moving, then
  as done or with what went wrong, without reloading. An old link to an ingest folder (`/ingest/<root>`) opens this
  page filtered to it, one naming a plan opens that plan, and one to its kept files, or to a review of
  restoring or deleting them, opens that in Activity.
  **Additions** says how many additions it lists and their size in all, and lists every system's additions, with each one's state, name, system, where it came from and size;
  counts by state filter it, and the **System** filter (`?system=`) shows one system's, as a system's Source stage
  links here. Check additions and choose **Download** (one at a time), **Retire…** or **Restore…**: retiring and
  restoring open a review of the checked additions, each going ahead or refused with why, and once you approve, each
  one's outcome shows as the service answers. You rename an addition or set or clear its parent in its detail. Below
  the list, each additions set can be checked for drift, links to its kept files in Activity, and lists any found
  entries a stop left. An old link to `/additions` opens this lens.
- **Repair**, a system's **Repair** stage (`/systems/<name>/repair`), also opened from an audit, proposes a repair of the source set and says it is
  making the plan while it waits, as a large source set can take a while. The plan's items count by kind (rename,
  repack, fill, set aside, convert), each kind a filter with an "apply to all" choice that starts at "no change";
  set a choice for every item of a kind, for the rows you check, or for every row matching the filter, and the
  screen says how many items changed, how many had it already and how many don't offer it. Each row shows the file
  now and what is proposed, and its choice; opening it shows why, the plan's note and its changes. An unmatched
  entry you add as an addition asks for its system, name and parent game, one item at a time. Plan again with your
  choices to review what they change, and approve with the plan's digest to see what happened to each item. While a
  repair is open or hasn't finished, the stage opens on it, with its job's progress and a way to cancel it, and says
  what stopped it if it was left unfinished; a link to a past repair shows it read-only.
- **Unregister, set aside or move**, last in a system's settings column, an open library folder (where it
  is **Unregister, delete, set aside or move**), an additions set and an ingest folder, says what holds it, or asks
  you to confirm before unregistering it. A source set's "Set aside…" and a library folder's "Remove built files…"
  and "Delete library folder…" make a plan and open it for your review; a plan that deletes the folder says what it
  deletes, returns and leaves, and waits for you to tick "Delete these files for good" before you approve it; an
  additions set's lists the additions it retires before you approve; a library folder's "Move…" shows where it goes
  before you approve. A selection profile's page retires or restores it; a retired profile isn't offered in the
  pickers.
- **Unregistered folders** (`/settings/roots?setting=unregistered`) lists what you unregistered. Opening one shows its history, each audit,
  selection and build linked to its page, plans and approves deleting its kept files, and forgets it after you
  confirm.
- **Activity** (`/activity`) has two tabs. **Jobs** counts the running, queued and failed jobs above a list of the
  latest jobs, each with its state, kind, what it works on, progress and when it was queued. Choosing a counter shows
  only those jobs (`?state=`); choosing it again shows every job. Opening a job (`?row=<job id>`) shows its progress,
  result, attempt, evidence and error, with links to the source set, library folder, ingest folder or additions set it
  works on and to the audit, selection or repair it recorded. The list is live: it follows `/api/v1/events`, applies
  `state` and `progress` events by the job `version` rule above, and replaces what it holds with each `resync`
  snapshot, which also arrives after a reconnect. **Kept files** (`/activity/kept`) lists the kept files of every
  library folder, ingest folder, source set and additions set, most recently kept first, with the space kept in each
  kind of place and in all. Filter them by place (`?place=`), by what set them aside (`?by=`) and by age (`?age=`, in
  days). Check files from any places and choose **Restore…** or **Delete…**, or choose one place and **Delete every
  kept file here…**: you review one plan for each place, then approve them together as one job, which shows its
  progress where you started it and which you can cancel while it waits or runs. Each file's outcome shows under its
  place, and the job's row under **Jobs** opens its results again. A place that
  refuses says why and doesn't stop the others, and a file the job didn't reach stays kept. A deleted kept file is
  gone for good. Restoring puts a file back only while its name is free, and each place's line in the review says
  what it does there: a source set's file goes back in place of what the repair wrote, and the source set is stale
  until your next audit; an ingest folder's goes back to be assessed again at your next scan. A library folder's file
  goes back through its cleanup, and an additions set's by restoring its addition: the review lists those apart, with
  **Plan the cleanup**, which opens the cleanup's plan under the library folder on its system's **Build** stage, and a link to each
  addition. Restore is refused, saying why, when none of the files you
  checked can go back, such as when Stage Select may not change their source set. A system's **Source** stage, an open library
  folder and an ingest folder link here, filtered to them.

Every table is virtualized, sorts by its column headers and works from the keyboard: Tab to the table, then the arrow
keys, Page Up, Page Down, Home and End move the selected row, Enter opens it and Escape clears it. Each screen's
controls are ordinary buttons, links and form fields. The workbench follows your system's light or dark setting; the
header's theme button overrides it in that browser. The workbench needs an evergreen browser; it makes no request
to any other origin and keeps no credential in browser storage. Its fonts, Chakra Petch for titles and Stage Sans
and Stage Mono for text, are served with it under the SIL Open Font License, each licence beside the fonts it covers
in `crates/ui/assets/fonts/` and shown on the About page. Stage Sans and Stage Mono are IBM Plex Sans and IBM Plex
Mono by IBM, renamed because the workbench's subset is a modified version. They cover Latin and Latin Extended; text in other
scripts is shown in your system's font. `tools/fonts/subset.py` writes them from their upstream repositories.

The workbench's own files are served without auth, with a same-origin Content Security Policy; everything it shows
comes from the API, which needs you to authenticate as above. Behind an authenticating reverse proxy, the proxy's
identity header covers the browser's API requests. To run it locally, with a dev identity on a loopback address:

```sh
rustup target add wasm32-unknown-unknown   # rust-toolchain.toml lists it
cargo install cargo-leptos --locked
cargo leptos build --release               # the workbench into target/site, and the binary
tools/clone-lists/fetch                    # the clone lists selection reads, into .clone-lists
tools/curated-list/fetch                   # the curated list arcade selection reads, into .curated-list
mkdir -p target/site/licences && cp LICENSE target/site/licences/stage-select.txt \
  && cp third_party/retool/LICENSE target/site/licences/retool.txt \
  && cp .clone-lists/LICENSE target/site/licences/retool-clonelists-metadata.txt \
  && cp .curated-list/LICENSE target/site/licences/curated-mame-arcade-romset.txt
STAGE_SELECT_CURATED_LIST=.curated-list target/release/stage-select --store dev-store serve \
  --ui target/site --clone-lists .clone-lists --dev-identity Developer
```

Then open `http://127.0.0.1:8080/`, and register a root under Settings, then Roots.

`crates/ui/bench/filter.py` measures the audit screen's filtering over 100,000 synthetic entries in headless Chromium.
It builds the workbench with the `bench` feature, which adds a `/bench` screen of synthetic entries that no release or
image has, serves it on a loopback port with a scratch store under `target/bench`, and reports p50 and p95. It needs
Playwright for Python; from the repository's root:

```sh
python3 -m venv .venv && .venv/bin/pip install playwright && .venv/bin/playwright install chromium
.venv/bin/python crates/ui/bench/filter.py
```

## Using with RomM

[RomM](https://github.com/rommapp/romm) can serve your play library beside Stage Select. Stage Select verifies,
selects and builds your files. RomM finds their metadata and artwork and serves them to your players. This section
sets RomM up so that only Stage Select writes your library. It is written for RomM 5.4. To turn RomM on in Stage
Select and fill in its settings, see "RomM".

**Mount your play library read-only.** Mount the root you named under **Root** in the RomM settings at
`/romm/library/roms`, read-only:

```yaml
services:
  romm:
    volumes:
      - /data/roms:/romm/library/roms:ro   # the host folder you mount as that root
```

Each library folder directly in that root is a RomM platform, named for its folder, such as `gba`. Stage Select keeps
its own state in each folder's `.stage-select/` folder, and RomM skips it. Under the ES-DE disc layout, the default, a
multi-disc game's `<game>.m3u/` folder is one game in RomM, with every disc.

**Give Stage Select its own RomM user.** In RomM, create a user that isn't an admin, in a group that grants Tasks
write, so that it can start scans. Signed in as that user, create a client API token with the scopes "RomM" lists,
and enter it in the RomM settings. If you sign in to RomM with OIDC, create the token while you are signed in: an OIDC
sign-in can't call RomM's API itself.

**Leave RomM's watcher off.** Stage Select asks RomM to scan a platform when a job changes that platform's files,
so RomM needs no watcher. Leave `ENABLE_RESCAN_ON_FILESYSTEM_CHANGE` unset or `false`, as it is by default. RomM's
docs say its watcher can be unreliable over SMB or NFS, and warn against it while another tool writes the library.

**A scheduled rescan is optional.** RomM's scheduled rescan (`ENABLE_SCHEDULED_RESCAN`, with the time in
`SCHEDULED_RESCAN_CRON`) is a quick scan of every platform. It catches anything a job's own scan missed, such as a
scan RomM was down for, and leaves the games RomM already knows as they are. Schedule it for a time you don't run
builds. RomM runs one scan at a time, so a job that ends while the scheduled rescan runs waits up to 10 minutes for
RomM. If it is still busy then, the job warns that its platform wasn't scanned, and its Additions collection update
and comparison are skipped until your next build, or until you choose **Compare again**.

**Metadata.** Stage Select names each file as its DAT names it, so RomM can match a game by its name as well as its
hash. Use ScreenScraper first, which matches by hash and by name: set `SCREENSCRAPER_USER` and
`SCREENSCRAPER_PASSWORD`. For artwork, add libretro's thumbnails, which need no account: RomM looks them up by exact
file name first, then by a close name.

Hasheous is optional and needs no account. Turn it on with `HASHEOUS_API_ENABLED=true` and RomM marks each game it
finds in No-Intro, Redump, TOSEC or MAME as verified, and fills in a title wherever ScreenScraper found none. RomM
sends it only each file's hashes, not its name, to `hasheous.org`, or to your own copy of Hasheous if you set
`HASHEOUS_API_URL`. Before you turn it on, know what it costs:

- the game Hasheous links a file to in IGDB is its own automatic match by name, and is sometimes the wrong game;
- RomM looks an arcade ZIP up by its largest file alone, which some games share, so arcade matches are the least
  reliable;
- if Hasheous stops answering, RomM waits up to two minutes for each new game, so a build's scan can outlast the
  10 minutes Stage Select waits for it;
- additions are in no DAT, so RomM never marks them verified.

Put the providers in this order in RomM's `config.yml`, at `/romm/config/config.yml`, so ScreenScraper's title wins
wherever it found the game:

```yaml
scan:
  priority:
    metadata:   # where RomM takes titles and descriptions from, best first
      - ss      # ScreenScraper
      - hasheous
    artwork:    # where RomM takes covers and screenshots from, best first
      - ss
      - libretro
      - hasheous
```

If you store disc games as CHD, expect them to match mostly by name. A CHD's own hash is in no Redump DAT. Hasheous
matches a CHD only where MAME's software lists hold it, and how well other providers match the hash of the disc inside
a CHD varies.

**Leave RomM's writing features off.** These write into your library, so they fail on a read-only mount and would
change files Stage Select built:

- the `gamelist.xml` and Pegasus exports: leave `scan.gamelist.export` and `scan.pegasus.export` at `false`, the
  default;
- the **Convert library** task: leave `ROM_CONVERTO_ENABLED` unset or `false`;
- uploads: add games through Stage Select, not through RomM.

**Arcade.** RomM 5.5 splits arcade into separate platforms, such as `mame`, `fbneo` and `fba`. When you upgrade RomM,
check that each arcade library folder's name is still the platform you want. RomM takes every folder in a platform for
a game of its own, so without a workaround it shows each MAME game with disks twice: once for its ZIP, and once for its
disk folder, `<game>/`, which doesn't run. The open library folder lists its disk folders, ready to copy into
`exclude.roms.multi_file.names` in RomM's `config.yml`; Stage Select doesn't write RomM's configuration for you. That
setting is one list for every platform, so RomM leaves out a folder of these names on every platform, not only arcade.
A list for each platform is an open request upstream,
[rommapp/romm#5696](https://github.com/rommapp/romm/issues/5696).

```yaml
exclude:
  roms:
    multi_file:
      names:
        - 'blaster'
```

**What Stage Select does in RomM.** With RomM turned on, Stage Select:

- asks RomM for a quick scan of a platform when a build, a library cleanup or a restore of a kept file changes its
  library folder, and shows how the scan went on the job; see "The scan after a build";
- keeps one public collection in RomM, **Additions**, of the additions built into your library folders, updated after
  each of those scans and deleted when you turn RomM off or change its address; see "The Additions collection";
- reads back what RomM matched in each library folder after each of those scans, shows where it disagrees with what
  your builds made, and asks RomM to scan a file again when you choose; see "Comparing RomM's view with your library
  folder".

It changes nothing else in RomM. It never edits a game's name, metadata or match, and never writes into your library
for RomM. A RomM that is down or refuses a request leaves a warning on the job, never a failure.

## Development

Decisions are recorded in [docs/adr/](docs/adr/). A Cargo workspace: `crates/api` (the API's and the report's types), `crates/engine` (the Audit), `crates/store`
(the store and configuration), `crates/server` (the Service), `crates/cli` (the `stage-select` binary) and
`crates/ui` (the workbench). The workbench's filtering, sorting, derived states and Job event handling are plain Rust,
tested on the host with `cargo test`; `cargo clippy --package stage-select-ui --target wasm32-unknown-unknown` checks
it as the browser runs it. `crates/selection` is the Selection engine, a port of
Retool, and derives the Selection from its trace. `crates/test-fixtures` writes the ZIPs, TorrentZips, DATs and
ListXMLs the tests read; the crates take it only as a dev-dependency, and it never ships.

### chdman

Stage Select makes and reads CHDs itself (ADR 0013, ADR 0035), and the image holds no chdman. chdman is the tests'
oracle alone: the CHD tests check that every CHD layout Stage Select makes has chdman's header SHA-1, passes
`chdman verify`, and gives back its tracks byte for byte through `chdman extractcd` or `extractdvd`, and that the
reader agrees with chdman on CHDs chdman makes.

[tools/chdman/Dockerfile](tools/chdman/Dockerfile) builds chdman alone from the MAME release tag its `MAME_VERSION`
pins, which Renovate bumps. It builds MAME's tools with the emulator off (`SUBTARGET=tiny TOOLS=1 EMULATOR=0`) and
makes only the `chdman` target; MAME's tools link SDL, which chdman never calls, so
[tools/chdman/sdl-stub.c](tools/chdman/sdl-stub.c) stands in for SDL's library and the C++ runtime is linked in
statically, leaving a binary that needs only the C library. Its final stage holds that binary alone, so CI's test job
exports it (`docker buildx build --file tools/chdman/Dockerfile --output type=local,dest=<dir> tools/chdman`) and runs
the CHD tests with `CHDMAN` naming it. The tests that need chdman skip when it can't be found, except under CI, where
they fail; none of a build's, a return's or a check's tests needs it. To run them elsewhere, such as on macOS, build
chdman from the same tag following MAME's build instructions, with `SUBTARGET=tiny TOOLS=1 EMULATOR=0`, or install
one, and set `CHDMAN` to it.

### Selection

`crates/selection` is a port of Retool (ADR 0015; ADR 0001 records how it was built beside a pinned, patched Retool,
which it replaced). It reads Retool's clone lists, metadata, MIAs and RetroAchievements data at the commit
`third_party/clone-lists/pins.toml` pins, with the sha256 of that commit's archive.

`tools/clone-lists/fetch [dir]` downloads that archive, checks its sha256 and unpacks it into `.clone-lists/`
(gitignored), which the Selection tests use through `STAGE_SELECT_CLONE_LISTS` (cargo sets it); the image build runs
it too. It needs curl, tar and sha256sum (or shasum), and does nothing when the folder already holds the pinned commit. It
refuses an archive holding anything but regular files and folders, naming a path outside its own folder, or
naming anything that starts with `-`, and unpacks only what selection reads; `crates/selection/tests/it/fetch.rs` checks it against such archives.
The tests fail, rather than skip, without it.

- **Clone-list pin:** Renovate proposes upstream's newest `main` commit in `pins.toml`, and the `clone-list pin`
  workflow writes the new archive's sha256 on its branch and runs CI. It runs the default branch's
  `tools/clone-lists/fetch pin`, never the branch's code, because it holds a write token. By hand: change `commit`,
  run `tools/clone-lists/fetch pin`, then `tools/clone-lists/fetch` and the tests.
- **Curated list:** `third_party/curated-list/pins.toml` pins `curated-mame-arcade-romset` (Unlicense) the same way,
  and `tools/curated-list/fetch [dir]` unpacks its `ROMSET` and `LICENSE` into `.curated-list/` (gitignored), with the
  same checks; the image has it at `/opt/curated-list`. Renovate proposes upstream's newest `master` commit, and the
  `clone-list pin` workflow writes the sha256 of either archive. The arcade tests read it through
  `STAGE_SELECT_CURATED_LIST` (cargo sets it), and fail without it.
- **Retool's fixtures:** `third_party/retool/` keeps Retool's BSD-3-Clause licence and, under `fixtures/`, the test
  inputs of Retool's own suite at the commit the port followed: its fixture DATs, test configs, clone lists, metadata,
  MIAs, RetroAchievements data and internal config. See its [README](third_party/retool/README.md).
- **Fixture goldens:** `crates/selection/tests/fixtures.rs` selects from every one of Retool's fixture DATs with
  sixteen profiles, and compares each with `crates/selection/tests/goldens/fixtures/<DAT>.txt`: every group's
  kept releases, clones and releases left out with their rules, and the warnings. The goldens were made while the patched
  Retool was still the oracle and agreed with the port on every case, so they stand for it now. A debug build checks
  the feature DATs and two system DATs; CI also runs every DAT with
  `cargo test --release -p stage-select-selection --test fixtures`, which takes about a minute.
- **Other goldens:** `crates/selection/tests/goldens/` also holds each synthetic conformance case's Selection and
  trace (`conformance.rs`), and the Selections of 48 seeded synthetic DATs (`synthetic.txt`, `synthetic.rs`). The
  unit tests compare pieces of the port with Python's answers, frozen under `crates/selection/tests/oracle/`.
- **Regenerating:** after a deliberate change to the engine, the derivation or the clone-list pin, regenerate with
  `STAGE_SELECT_REGENERATE_GOLDENS=1 cargo test --release -p stage-select-selection` and review the diff: every
  changed line is a changed selection.
- **A real DAT:** `STAGE_SELECT_ATARI_DAT=<DAT file> cargo test -p stage-select-selection --test it --
  selection::a_real_dat --ignored --nocapture` selects from it, checks every group has a rule and prints the counts.
  Never commit the DAT.

## Licence

MIT. See [LICENSE](LICENSE). The Selection engine is a port of Retool, which is BSD-3-Clause
([third_party/retool/LICENSE](third_party/retool/LICENSE)), as are Retool's test fixtures kept beside it; the image
ships the clone lists and metadata with their BSD-3-Clause licence beside them, and the curated MAME arcade romset
list, Unlicense, with its licence. The workbench's icons are vendored from Lucide, ISC
([crates/ui/assets/licences/lucide.txt](crates/ui/assets/licences/lucide.txt)). Its fonts are Chakra Petch and IBM
Plex Sans and Mono, subset and renamed Stage Sans and Stage Mono, all under the SIL Open Font License, each licence
beside its fonts in [crates/ui/assets/fonts/](crates/ui/assets/fonts/). The Stage Select emblem and artwork are Stage
Select's own, drawn by [crates/ui/assets/make-artwork.py](crates/ui/assets/make-artwork.py), and MIT like the rest. The
CHD reader and maker compress and expand hunks with the writer and codecs of chd-rs, by Ronny Chan, BSD-3-Clause
([third_party/chd-rs/LICENSE.md](third_party/chd-rs/LICENSE.md)). The CI oracle's chdman is built from MAME's source,
GPL-2.0, at the release `tools/chdman/Dockerfile` pins, and never ships. The image ships every licence
text under `/ui/licences` and `/ui/fonts`, and the workbench's About page lists them all.
