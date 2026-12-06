# MAME readiness: import a DAT, register a set on disk, audit, select, build

Findings for the Operator's readiness question, filed under #233 (the closed M6 MAME map), because it audits what
M6 delivered. Researched 2026-12-04 against this repo at `557d6b54` (release 0.16.1), its ADRs, README, tests and
GitHub issues, and MAME's source at the `mame0289` tag. Read-only: nothing was built or run, and no Source Set, Host
or Operator data was read. **Inference** marks conclusions that the sources do not state directly. It builds on
`docs/research/0105-mame-selection.md` and `docs/research/0235-mame-chd-sets-and-verify.md` and doesn't repeat them.

## Verdict

**Yes, for MAME's own ListXML. Partially for anything else.** Every step works today, through the workbench, CLI
and API, and has synthetic tests:

1. Import a MAME ListXML.
2. Register an existing on-disk ROM set (non-merged, split or merged) with a merged CHD set beside it.
3. Audit it, CHDs included.
4. Make an arcade Selection.
5. Build a self-contained play library.

M6 closed with all 20 sub-issues of #233 done. Three things keep this from "just works" on live data:

- **The DAT must be MAME's ListXML** (`<mame>`), at the MAME version your set was built for. Logiqx-format MAME DATs
  can be imported and audited, but they carry no Disks, no Set Layout, no arcade Selection and no MAME Build, so the
  arcade pipeline doesn't run for them. These are the `<datafile>` DATs from Pleasuredome, Progetto and similar
  sources, and clrmamepro or RomVault exports.
- **The CHDs must be inside the source set's own folder**, as `<parent>/<disk>.chd`, as self-contained CHD v5 files.
  A separate CHD tree, a symlinked one, delta CHDs or pre-v5 CHDs won't count.
- **Defaults are tuned for a set Stage Select manages**, not one you want left alone:
  - Registration defaults to "repairs may change it".
  - Set Layout defaults to non-merged.
  - Repairs store MAME ZIPs as TorrentZip and set aside files that hold only unmatched entries.

  Register read-only, or set the layout to match your set, before approving any repair.

M6 had no acceptance slice on the Host: no MAME acceptance appears among #233's sub-issues. Scale behaviour is
untested: a 327 MB ListXML with 50,368 machines (research 0105 §3), and a multi-TiB CHD set under `chdman verify`.

## Step by step

### 1. Import a MAME DAT

| DAT form | Imports? | What Stage Select makes of it |
|---|---|---|
| MAME ListXML (`mame -listxml`, or the `mameNNNNlx.zip` release asset unzipped) | **Yes** | Root `<mame>` → `DatFormat::Listxml` (`crates/engine/src/dat.rs:351-357`). Provider `MAME`, DAT `MAME/MAME`, version = `build` (`crates/api/src/dat.rs:80-82`; README "dat import"). Every MAME version is a revision of one DAT. This is the only Arcade DAT today (`crates/selection/src/lib.rs:330-341`). |
| ListXML as `mameNNNNlx.zip` | **Only by fetch** | Manual import reads the file's bytes as XML (`crates/store/src/dats.rs:443-464`), with no unzip. Only the MAME fetcher extracts the ZIP's `.xml` (`crates/store/src/fetch.rs:839`). Unzip it yourself first. |
| MAME software list (`hash/<list>.xml`, root `<softwarelist>`) | Yes | Audited only. Selection and Build refuse it (ADR 0027 amendment; `crates/store/src/dats.rs:295-304`). Its `<disk>` entries are ignored (`dat.rs:652`). |
| `mame -listsoftware` output | **No** | Its root is `<softwarelists>` (MAME `src/frontend/mame/clifront.cpp`, `listsoftware`, at `mame0289`), which `root_format` doesn't know, so it is refused as "not a Logiqx XML DAT, MAME ListXML or MAME software list" (`dat.rs:410-414`). |
| Logiqx MAME DATs (Pleasuredome, Progetto, clrmamepro or RomVault exports: `<datafile>`) | Yes, as `unknown-logiqx/<header name>` | The header names no No-Intro or Redump host, so the provider is unknown (`crates/api/src/dat.rs:80-100`). `cloneof`, `romof`, `merge=`, `isbios`, `isdevice` and `device_ref` are read (`dat.rs:602-705`). **`<disk>` is not**: test `a_logiqx_dat_fills_the_machine_fields_it_carries_but_lists_no_disks` (`crates/engine/tests/it/dat.rs:912`). Its Selection goes to the Retool port, not the arcade selector (`crates/selection/src/lib.rs:336-341, 355-361`; `crates/api/src/arcade.rs:226-238`). |
| ClrMamePro text DATs (`clrmamepro (`) | No | Not XML, so refused (`dat.rs:343-348`). |
| The curated list (`tools/curated-list/fetch`) | n/a | **Not a DAT.** It is a list of machine names that an arcade Selection can optionally keep to: `zr00da/curated-mame-arcade-romset`, Unlicense, pinned at `e44ec73d` (`third_party/curated-list/pins.toml`). It ships in the image at `/opt/curated-list` (`Dockerfile:100-103`). It is off by default (ADR 0027). |

Surfaces:
- **Workbench:** DATs screen, **Import a DAT** (`crates/ui/src/screens/dats.rs:473,580`). Uploads are capped at
  512 MiB (`crates/server/src/routes.rs:70,118`), above 0.289's 327 MB.
- **CLI:** `dat import`.
- **API:** `POST /api/v1/dat-revisions`.
- **Ingest folder:** drop the DAT in.
- **Fetch:** with **Fetching DATs → MAME** on, the service fetches the latest release's ListXML once a source set
  follows it (ADR 0012; README "Fetching DATs").

Fetch always takes the newest release. For an older set, import the matching ListXML by hand.

Support files (`catver.ini`, `languages.ini`, `bestgames.ini`) are optional:
- They are fetched under the same MAME switch (ADR 0012 amendment).
- You can import them on the DATs screen, with `support-file import`, or by dropping them into an ingest folder.
- Without them, category comes from a ListXML heuristic (ADR 0027).

### 2. Register the existing set

- **Surfaces:**
  - Workbench: the registration form (`crates/ui/src/screens/source_sets.rs:216`).
  - CLI: `set add <root> <path> --dat MAME/MAME [--read-only]`.
  - API: `POST /api/v1/source-sets`.
- **Read-only:** registering doesn't write to the folder. A marker is written only by the first repair (README
  "Repairs", around line 2025).
  - Repairs-may-change is **on by default**: the workbench toggle starts `true` (`source_sets.rs:233`), and the
    glossary says so under Root.
  - Choose read-only for a first look at a live set.
- **No Coverage** for a ListXML source set. It is refused, and the form explains why (ADR 0027;
  `crates/store/src/dats.rs:306-314`; `crates/ui/src/registration.rs` test at line 145).
- **Layout on disk:**
  - ZIPs sit at the source set's top level, one per machine (or per parent when merged).
  - Disks are loose CHDs in a folder named for the family: `<parent>/<disk>.chd` (ADR 0026; README "MAME source
    sets"). That matches how merged CHD sets are distributed (research 0235 §1).
  - The audit also finds a clone's disk in its own folder, or in any ancestor's, by name or by SHA-1 (ADR 0025;
    `crates/engine/tests/it/disks.rs:239`).
- **CHDs in a separate tree don't work.** Symlinks inside a source set are never followed: they are unreadable
  entries (README lines 160-161, 580-587). Source sets can't nest.
  - Several source sets may bind one DAT: `source_sets.dat_id` has no unique constraint
    (`crates/store/src/migrations/0001_baseline.sql:362-367`).
  - But a library folder builds from one source set. A ROM-only set would build every disk machine as missing a disk
    (README "MAME library folders").
  - **Inference:** a container bind mount that lands a CHD tree inside the source set folder is a directory, not a
    symlink, so it would be read.
- **Change DAT** only moves between DATs of the same format. A source set registered against a Logiqx MAME DAT
  can't later move to the ListXML (README "Changing a source set's DAT", line 1271). It would have to be registered
  again.

### 3. Audit

What works (implemented and tested):
- **Family counting** (ADR 0025): a game's own, its parent's and its `romof` chain's ZIPs and folders count.
  - Non-merged, split and merged all audit to the same statuses (`crates/engine/tests/it/family.rs:224`;
    `crates/store/tests/it/set_layout.rs:440`).
  - BIOS and device ROMs inside a non-merged ZIP are Matched (`family.rs:254`).
- **Dependencies:** BIOS and devices are reported with their own statuses, and never change a machine's status
  (`crates/store/tests/it/arcade.rs:169`).
- **ROM flags:** `nodump` never matches, `baddump` matches its published hashes, `optional` need not be present.
- **Nothing to Check** is a status of its own (ADR 0025; #231, #232).
- **Disks** (ADR 0026, #228):
  - A quick audit claims a disk by its CHD header's SHA-1.
  - A full audit proves it with `chdman verify`, requiring the success line (`crates/engine/src/chd.rs:28-33`). An
    incremental audit reuses that proof (`crates/engine/tests/it/disks.rs:187-584`;
    `crates/store/tests/it/disks.rs:214`).
  - Delta CHDs are Unreadable and name their parent. CHDs before v5 are Unmatched and say to `chdman copy` them.
- **Surfaces:**
  - Workbench: system page → Audit.
  - CLI: `audit --set`, or stateless `audit --dat <listxml> <dir>`.
  - API: `POST /api/v1/audits`.

Caveats:
- **Revision choice.** Before a first audit, the workbench offers only the newest revision as the default, plus
  newer ones: `audit_choices` (`crates/ui/src/model.rs:849-862`).
  - If a newer ListXML is in the store (fetch on, or a later import), auditing an older set at its own version takes
    `audit --set X --revision <sha prefix>`, or `POST /api/v1/audits` with `revision`.
  - Otherwise, import only the matching ListXML.
  - After that, the default follows the latest audit.
- **Cost.** A first audit, incremental or full, reads every payload. That includes running `chdman verify` over
  every CHD at about 170 MiB/s on one core (ADR 0026 consequences; research 0235 §4): hours for a set of hundreds of
  GiB to a few TiB.
  - `chdman` must be reachable: the image ships a pinned copy; elsewhere, use `serve --chdman` or
    `STAGE_SELECT_CHDMAN` (`crates/engine/src/chd.rs:616-633`).
  - Without it, a full audit marks every disk Unreadable.
- **Extra files.** Folders such as `samples/` or `artwork/`, and ZIPs of machines not in this ListXML, are Unmatched
  and show as Needs Review. ListXML gives samples no checksums, so they are out of scope (#233 "Out of scope").
- **Logiqx MAME DATs:**
  - The audit counts families the same way (ADR 0025 consequences).
  - CHDs are read as ordinary files and match nothing.
  - No Set Layout applies (`Dat::laid_out`, `dat.rs:933-936`; `crates/api/src/storage.rs:331-339`).
  - **Inference:** a non-merged Logiqx DAT that lists BIOS and device ROMs per game audits plausibly. This is
    untested on a real DAT of that kind.

### 4. Selection

ListXML → arcade selector (ADR 0027; `crates/selection/src/lib.rs:390-460`; #249, #250, #251):
- **Filters:** drop BIOS, devices and non-runnable machines; mechanical, screenless and software-list machines;
  catver's non-arcade categories; and drivers below imperfect.
- **Election, one machine per family:** your choice, then driver status, region, language, parent, revision, not a
  bootleg, and shortname.
- **Dependencies** are listed in their own role (`crates/store/tests/it/arcade.rs:219`).
- **Optional inputs:** the curated list and a bestgames rating.
- **Goldens:** `crates/selection/tests/goldens/arcade-*.json`.
- **Surfaces:**
  - Workbench: system page → Select, and arcade settings (`crates/ui/src/screens/arcade_settings.rs`,
    `screens/selection.rs`).
  - CLI: `select --dat <listxml> --profile … --support-file …`.
  - API.
- **Refused:** Coverage on an arcade Selection (`lib.rs:400-402`) and software lists (`lib.rs:358-360`).
- **Gap: Logiqx MAME DATs go to the Retool port.** It parses No-Intro-style names (research 0105 §1; ADR 0027
  "Considered Options"). Its output on MAME shortnames isn't tested and isn't meaningful.

### 5. Build a play library

Implemented and tested (ADR 0026; #252; `crates/store/tests/it/arcade_build.rs:390-1060`):
- **Output:** a flat library folder of non-merged `<game>.zip` files with dependency ROMs inside, plus
  `<game>/<disk>.chd`.
- **Sources:** copied from a non-merged source set, repacked from a split or merged one.
- **Disk checks:** each copied disk is re-verified with chdman.
- **Incomplete:**
  - A missing dependency makes the folder Incomplete (`arcade_build.rs:417,584`).
  - So does a missing disk (`arcade_build.rs:717`).
- **Labels:** the folder says which MAME build it is for. It also lists RomM exclusions for its disk folders.
- **Single Copy** places games only from a non-merged source set, and never places disks (`arcade_build.rs:541,564`).

## How this differs from the Redump and No-Intro path

| Aspect | Redump / No-Intro | MAME ListXML |
|---|---|---|
| DAT arrival | Redump: fetched or dropped in. No-Intro: dropped in only | Fetched (latest release only) or imported as unzipped XML |
| One DAT per | system | all of MAME: `MAME/MAME`, versions as revisions |
| Coverage | Yes | No (ADR 0027) |
| Disc and CHD files in the source set | Never: DAT-exact tracks (ADR 0013) | Disks as CHD v5, verified by chdman (ADR 0026) |
| Counting | own container (ADR 0017) | family plus Dependencies (ADR 0025) |
| Storage format | per policy: TorrentZip, loose or loose folder | always TorrentZip, plus a Set Layout |
| Selector | Retool port with clone lists | arcade selector with optional support files and curated list |
| Live-data acceptance | PlayStation acceptance (ADR 0017 amendment) | none recorded |

## Gaps and risks

| # | Gap or risk | Status | Source |
|---|---|---|---|
| 1 | Logiqx-format MAME DATs (Pleasuredome, Progetto, exports) get no Disks, Set Layout, arcade Selection or MAME Build | Not planned. FinalBurn Neo, the one Logiqx Arcade DAT ADR 0027 names, is a follow-up | `dat.rs:652`; `lib.rs:336-341`; ADR 0027 |
| 2 | Manual import of `mameNNNNlx.zip` isn't unzipped | Implemented only for fetch | `store/src/dats.rs:448`; `fetch.rs:839` |
| 3 | `-listsoftware` output (`<softwarelists>`) is refused | Unknown or not planned | `dat.rs:351-357` |
| 4 | Software lists: audit only, no Selection, Build or Disks | Out of M6 by decision | ADR 0026 and ADR 0027 amendments |
| 5 | The workbench can't choose a revision older than its default for an audit | Implemented in CLI and API only | `ui/src/model.rs:849-862`; README line 964 |
| 6 | CHDs must sit inside the source set folder. Symlinks aren't followed | By design | README 160, 580; ADR 0026 |
| 7 | Delta CHDs Unreadable; pre-v5 CHDs Unmatched | By design (#228) | ADR 0026 |
| 8 | Repairs-may-change defaults on. A default repair moves files holding only Unmatched entries aside, writes `.stage-select/marker`, and repacks to TorrentZip and the chosen Set Layout (default non-merged) | Implemented. Any write needs approval | Glossary "Root"; ADR 0026 and its 2026-11-21 amendment; README 1448-1450, 1540-1562; **Inference** that a non-TorrentZip ZIP is rewritten, from `repairs/planning.rs:2371-2398` requiring TorrentZip for "exact" |
| 9 | One ingest item holding two of a game's missing CHDs fills only one | Open bug #442 | `repairs/planning.rs` ~1489 |
| 10 | No full-scale test: fixtures are 78- and 224-line synthetic ListXMLs. No M6 acceptance on the Host | Untested at scale | `crates/engine/tests/data/listxml-family.xml`; `crates/selection/tests/data/arcade.xml`; #233 |
| 11 | First audit runs `chdman verify` over every CHD: hours of CPU | Expected cost | ADR 0026; research 0235 §4 |
| 12 | Support files trail the ListXML by a version until the next one. Fetched once per new ListXML | Accepted, revisit with the drift display | #233 comment on #248 |
| 13 | Samples aren't audited or built | Out of scope | #233 |
| 14 | CLI help still says "The Logiqx XML DAT file" for `audit --dat` and `select --dat`, which also take ListXML | Copy nit | `crates/cli/src/main.rs:47,180` |

## Where the earlier research no longer matches the code

- **Research 0105 §1:** "reads only `name` and `cloneof`" and "no dispatch by DAT kind" are superseded.
  - The reader now builds the full machine model: `Machine`, `dat.rs:97-185`.
  - Selection dispatches by DAT Format (`lib.rs:355`).
  - ADR 0017's own-container rule is generalised by ADR 0025.
- **Research 0105, data policy:** its "Operator drop-in until permission" for catver and languages became a run-time
  fetch under the MAME switch, never shipped (ADR 0012 amendment, #239).
- **Research 0105 §6, item 3:** its inferred "non-merged plus separate BIOS and device sets" for Play Libraries was
  rejected. Play Libraries hold fully self-contained ZIPs (ADR 0026, "Considered Options").
- **Research 0235 §3:** the software-list Disk layout (`<list>/<software>/<disk>.chd`) is recorded but not built.
  Disks come only from ListXML (ADR 0026 amendment; `dat.rs:652`).
- **Research 0235 §4:** its advice is implemented as written: require the success line, treat uncompressed as not
  verified, never pass `-f`, and treat delta CHDs as Unreadable (`crates/engine/src/chd.rs:28-33`).

## Recommendations before touching live data

AGENTS.md allows touching live data only at an agreed milestone acceptance. M6 is closed and had none. Agree a MAME
acceptance slice with the Operator first, for example as a new issue under #233's successor. Then:

1. **Identify the set's MAME version and layout.**
   - Use the version its source names. Get the matching ListXML from MAME's release assets (`mameNNNNlx.zip`, checked
     against the release's `SHA256SUMS`) and unzip it.
   - Pleasuredome-style Logiqx DATs won't drive the arcade pipeline.
2. **Check the CHDs** before registering:
   - They sit under the ROM folder as `<parent>/<disk>.chd`, not in a sibling tree and not through a symlink.
   - They are v5: `chdman info` shows version 5.
   - They are self-contained: no parent SHA-1 in the header.
3. **Keep fetching from MAME off**, or import only the matching ListXML, so the first audit is against the set's own
   version. Otherwise use `--revision`.
4. **Register read-only** (`set add … --read-only`, or untick the workbench toggle). Set the MAME system's Set Layout
   to match the set before any repair is planned.
5. **Audit in stages:**
   - A quick audit first, for claims only: ZIP directories and CHD headers, without decompressing.
   - Then a full audit when the hours of `chdman verify` are acceptable.
   - Read the Unmatched entries (samples, artwork, stray ZIPs) and the Dependencies lines before trusting the counts.
6. **Select and build into an empty library root.**
   - Start with the arcade defaults, curated list off, and compare the family count with research 0105 §4 (about
     3,200 on 0.289).
   - Check "Built for MAME 0.NNN" against the emulator you deploy.
7. **Before allowing repairs,** review a repair plan item by item. Expect TorrentZip rewrites and repacks on a set
   that wasn't produced as TorrentZip in the chosen layout.

## Sources

- This repo at `557d6b54`:
  - ADRs 0012, 0013, 0017, 0025, 0026 and 0027, and `GLOSSARY.md`.
  - README sections "Report", "dat import", "set add", "Changing a source set's DAT", "MAME source sets", "Fetching
    DATs", "Storage policy" and "MAME library folders".
  - Code and tests as cited inline.
- GitHub issues: #233 (M6 map, with its sub-issues and closing comment), #228, #231, #232, #239, #247, #248, #249,
  #252, #254 and #442 (open).
- MAME `mame0289`: `src/frontend/mame/clifront.cpp` (`listsoftware` writes `<softwarelists>`).
  [ROM sets](https://docs.mamedev.org/usingmame/aboutromsets.html) for the merged, split and non-merged definitions.
  Further MAME facts are cited in research 0105 and 0235.
