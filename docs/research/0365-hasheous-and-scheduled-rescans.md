# Hasheous and scheduled rescans

Findings for #365, following research 0136 (#136) and ADR 0020. Researched 2026-11-30 from RomM's source at the
pinned release, RomM's docs, Hasheous's source, Hasheous's public API (one lookup of a hash from its own API docs),
RomM's issue tracker and Stage Select's RomM client. This was read-only: no container was run, no local file was
hashed or sent, and no Host data was touched.

Pinned: **RomM 5.4.1** ([release](https://github.com/rommapp/romm/releases/tag/5.4.1)). It is still the latest stable
release; the newest is the pre-release 5.5.0-beta.1 (2026-11-22). Below, `R` is
`https://github.com/rommapp/romm/blob/5.4.1/backend/`. `D` is
`https://github.com/rommapp/docs/blob/0333d84e593a6274e4ba9f7d886ccc2d9ce43d98/docs/` (main on 2026-11-30; that repo has
no tags). `H` is `https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/` (main
on 2026-11-23; the latest release is v1.7.0). The public instance may run a different build than `H`.

## Recommendation

**Hasheous: lift the instruction.** No recorded reason holds up, and the plausible ones are weak:

- **Privacy.** Hasheous receives less than ScreenScraper, which the README already recommends: hashes only, against
  ScreenScraper's hashes, file name, size and system (§1).
- **Identity conflicts.** These are bounded. With `ss` first in `scan.priority.metadata`, ScreenScraper's name and
  summary win wherever it matched. Hasheous fills the gaps and adds RomM's `verified` badges (§2).

It changes no hash Stage Select compares. It turns some **Unidentified** flags into matches, a few of which may show as
**Title differs** (§5). It also covers the 5.4.1 libretro-only `KeyError` bug that research 0005 §4 found.

The real costs belong in the README as caveats, not as a ban:

- **Wrong IGDB ids.** Hasheous's IGDB ids are its own automatic name matches, so some are wrong and can change
  (rommapp/romm#4222).
- **Arcade misidentification.** Arcade ZIPs are looked up by their largest member alone, which misidentifies some
  games (rommapp/romm#2888).
- **Slow scans when Hasheous hangs.** A hanging Hasheous adds up to 120 s per new ROM, with no breaker. That can push
  a platform scan past Stage Select's 10-minute window (§4).
- **Additions stay unverified.** Additions, which are in no DAT, never get the badge.

Text to change:

- **README "Metadata".** Replace "Turn Hasheous off…" with: Hasheous is optional, needs no account, and sends only
  file hashes to `hasheous.org` unless you point `HASHEOUS_API_URL` at your own instance. It marks games RomM finds in
  No-Intro, Redump, TOSEC or MAME as verified. Add `hasheous` after `ss` in both priority lists of the sample, so the
  order is explicit (RomM appends unlisted sources last anyway, §2).
- **README CHD paragraph.** Soften it: Hasheous can match a CHD by its header SHA-1 where MAME's software lists hold it
  (§3).
- **ADR 0020 "Identity".** Change it to "ScreenScraper first in priority, libretro for artwork; Hasheous optional,
  after ScreenScraper". The rejection of impersonating Hasheous stands unchanged (§6).

**Scheduled rescan: lift the advice against it, and keep the advice against the watcher.**

- **The README gives no reason against it.** Every reason it gives concerns the watcher.
- **It doesn't interfere.**
  - **Scans queue in turn.** A scheduled rescan is a whole-library **quick** scan on RomM's single scan worker,
    queued behind any scan already there (§7).
  - **Known ROMs keep their identity.** A quick scan only refreshes the files of ROMs RomM already knows (§7).
  - **Reconciliation and the Additions collection are unaffected (§8).**
- **The one interaction is a refused scan.**
  - **What happens.** A Build that ends while the nightly scan is queued or running gets HTTP 409. Stage Select backs
    off inside a 10-minute window that also covers its own scan. If the window runs out, the Job gets a
    "Scan timed out" warning, and that Job's Additions sync and reconciliation are skipped.
  - **How it recovers.** Nothing retries the scan. The next Build's sync and **Compare again** catch up (§8).
- **It is a useful safety net.** It covers scans Stage Select never requested or lost. These are Jobs that don't
  request one, a Service restart, RomM unavailable, or a timeout.

Suggested README text:

- **Watcher.** "Leave `ENABLE_RESCAN_ON_FILESYSTEM_CHANGE` off", with the existing reasons.
- **Scheduled rescan.** "A scheduled rescan (`ENABLE_SCHEDULED_RESCAN`, `SCHEDULED_RESCAN_CRON`) is optional. It
  catches anything a build's own scan missed. Schedule it when you don't run builds. A build that ends while it runs
  waits up to 10 minutes for RomM, then warns."

## 1. What RomM sends to Hasheous

- **Off unless enabled.** `HASHEOUS_API_ENABLED` defaults to off. `HASHEOUS_API_URL` defaults to
  `https://hasheous.org/api/v1` and can point at a self-hosted instance
  ([R config/\_\_init\_\_.py L157-163](https://github.com/rommapp/romm/blob/5.4.1/backend/config/__init__.py#L157-L163),
  [D getting-started/metadata-providers.md L102-108](https://github.com/rommapp/docs/blob/0333d84e593a6274e4ba9f7d886ccc2d9ce43d98/docs/getting-started/metadata-providers.md#L102-L108)).
- **Hashes only.** `POST /Lookup/ByHash` carries a JSON list of `{mD5, shA1, crc}`, one per top-level file. It sends no
  file name, size or platform. `.m3u` files and empty files are dropped
  ([R handler/metadata/hasheous_handler.py L342-395](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L342-L395)).
- **Headers.**
  - Every request sends `User-Agent: RomM/<version>` and a client API key that RomM hard-codes for all installs
    ([L251-292](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L251-L292)).
  - A matched game's IGDB data comes through Hasheous's `MetadataProxy/IGDB/Game`
    ([L482-524](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L482-L524)).
- **Which hash.**
  - **Archive:** its largest member's hashes.
  - **CHD:** only the SHA-1 its v5 header embeds (raw plus metadata).
  - **Other files:** the file's own CRC, MD5 and SHA-1.
  - Sources:
    [R models/rom.py L455-475](https://github.com/rommapp/romm/blob/5.4.1/backend/models/rom.py#L455-L475),
    [R utils/archives.py L60-62](https://github.com/rommapp/romm/blob/5.4.1/backend/utils/archives.py#L60-L62).
- **What Hasheous keeps.**
  - Each API request is logged with a SHA-1 of the caller's IP, the user agent, the country header and the client key
    id, but not the payload
    ([H hasheous-lib/Classes/Insights.cs L700-747, L806-835](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/Insights.cs#L700-L747)).
  - Lookup results, keyed by the hashes sent, are cached in Redis for an hour
    ([H hasheous/Controllers/V1.0/LookupController.cs L183-202](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous/Controllers/V1.0/LookupController.cs#L183-L202)).
  - A lookup can also create a game record in Hasheous's own database
    ([H hasheous-lib/Classes/HashLookup2.cs L245-299](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/HashLookup2.cs#L245-L299)).
- **ScreenScraper already gets more.** Its `jeuInfos` call sends CRC, MD5 and SHA-1 with the file name, size and system
  id ([R handler/metadata/ss_handler.py L1007-1015](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/ss_handler.py#L1007-L1015),
  [R adapters/services/screenscraper.py L840-872](https://github.com/rommapp/romm/blob/5.4.1/backend/adapters/services/screenscraper.py#L840-L872)).
- **Self-hosting** needs MySQL and an IGDB API key, and you supply its DATs yourself
  ([H README.MD L20-30, L144-152](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/README.MD#L144-L152)).

*Inference:* every hash of a DAT-verified Play Library is already in a public DAT. Sending them reveals which games
the library holds and when it changes, tied to a hashed IP, but no file content. It is a smaller disclosure than the
one ScreenScraper already gets.

## 2. What a Hasheous match writes into RomM

- **Fields.**
  - **Identity:** `hasheous_id`, a name, regions and languages from the matched dump, and `igdb_id` and `tgdb_id`
    from Hasheous's metadata map.
  - **Badges:** `hasheous_metadata`, which holds one flag per signature source: TOSEC, MAME Arcade, MAME MESS,
    No-Intro, Redump, MAME Redump, WHDLoad, RA, FBNeo, PureDOS.
  - Sources:
    [R hasheous_handler.py L33-47, L432-480](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L432-L480).
  - Then the IGDB proxy adds `slug`, `name`, `summary`, a cover, screenshots and `igdb_metadata`
    ([L505-524](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L505-L524)).
- **`verified` is derived, not stored.**
  - It is true when any of those flags is true, or when RA's own hash matched
    ([R handler/database/roms_handler.py L1417-1444](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/database/roms_handler.py#L1417-L1444)).
  - The UI shows one chip per database ([frontend romVerification.ts L1-40](https://github.com/rommapp/romm/blob/5.4.1/frontend/src/v2/utils/romVerification.ts#L1-L40)).
  - A hash that later stops matching clears the flags only on a conclusive `hashes` scan
    ([R handler/scan_handler.py L1464-1474](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L1464-L1474)).
- **IGDB.**
  - With IGDB itself enabled, Hasheous's `igdb_id` drives the IGDB fetch ahead of RomM's own name search
    ([R scan_handler.py L791-845](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L791-L845)).
  - Without IGDB, as deployed, the proxy still supplies IGDB's data under the Hasheous source
    ([L1173-1195](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L1173-L1195)).
  - Hasheous's game-level RA id no longer overrides RA's hash match. That changed in rommapp/romm#4962, which 5.4.1
    contains (rommapp/romm#4959).
- **Priority.**
  - **Metadata.** Sources are applied lowest first, so the highest wins every field it fills
    ([L1497-1520](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L1497-L1520)).
  - **Unlisted sources.** A source left out of `scan.priority.metadata` or `artwork` is appended after the listed
    ones ([L273-314](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L273-L314)). The
    default lists place `hasheous` after `ss`
    ([R config/config_manager.py L830-871](https://github.com/rommapp/romm/blob/5.4.1/backend/config/config_manager.py#L830-L871)).
  - **Under the README's `[ss]` list.** ScreenScraper's name and summary win where it matched. Hasheous's apply only
    where it didn't, and Hasheous's cover comes after `ss` and `libretro`.
- **No cross-check.** RomM stores each provider's id side by side and never compares them. A ROM can carry ScreenScraper's
  name with `igdb_id` and `igdb_metadata` from a different game. rommapp/romm#4222 shows Hasheous mapping four
  Ratchet & Clank sequels to the first game's IGDB id. Hasheous fixed that data upstream, not RomM.
- **Hasheous's IGDB links are its own name matches.**
  - It searches IGDB by name candidates
    ([H hasheous-lib/Classes/DataObjects.cs L2445-2448](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/DataObjects.cs#L2445-L2448)).
  - Its source says "Automatic matches are subject to change - depending on IGDB"
    ([H …/Metadata/BackgroundMetadataMatcher.cs L34-37](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/Metadata/BackgroundMetadataMatcher.cs#L34-L37)).
  - The one live lookup made for this research showed `"matchMethod": "Automatic"` on its IGDB mapping (§9).

## 3. How Hasheous matches

- **Sources.** Hasheous imports TOSEC, MAME Arcade and MESS, Redump and No-Intro DATs
  ([H README.MD L8, L144-148](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/README.MD#L144-L148)).
  RomM also reads WHDLoad, RA, FBNeo, PureDOS and MAME Redump sources from it (§2).
- **Matching.**
  - **Each file.** All the hashes given for one file must match one DAT ROM, though a hash blank in the DAT is allowed.
  - **Several files.** Every file must belong to the same DAT game
    ([H hasheous-lib/Classes/SignatureManagement.cs L74-230](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/SignatureManagement.cs#L74-L230)).
  - **Several candidate games.** The highest-scoring one wins, and more than 30 is a miss
    ([H HashLookup2.cs L141-198](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/HashLookup2.cs#L141-L198)).
- **Multi-file ROMs in RomM.**
  - RomM first asks with every top-level file at once.
  - If that misses, it asks file by file, and keeps the result only if every file that matches points to the same
    Hasheous game
    ([R hasheous_handler.py L374-423](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L374-L423)).
  - This shipped in rommapp/romm#4846, which 5.4.1 contains (rommapp/romm#4150).
- **By Stage Select layout.**
  - **Single-file No-Intro ROM, loose or in a one-member ZIP:** RomM sends the payload hashes, which are No-Intro's,
    so it should match.
  - **`<game>.cue/` folder (ADR 0014):** the cue and its bins all belong to one Redump game, so the combined lookup
    should match.
  - **`<release>.m3u/` folder (ADR 0019):**
    - The `.m3u` is skipped.
    - Redump lists each disc as its own game, so the combined lookup misses and RomM falls back to file-by-file
      lookups.
    - *Inference:* these agree only if Hasheous groups the discs under one game. Its record-making strips everything
      from the first `(`, so "Disc 1" and "Disc 2" usually share one
      ([H HashLookup2.cs L245-299](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/HashLookup2.cs#L245-L299)).
      Not tested.
  - **CHD:**
    - RomM sends only the header SHA-1, which is in no Redump DAT. It can match a MAME software list's CHD entry,
      reported as `mame_redump_match`. RomM reads that flag since rommapp/romm#4060 (rommapp/romm#4030, a Dreamcast
      CHD).
    - *Inference:* coverage is limited to discs MAME's software lists carry, and only where the CHD's raw data and
      metadata are the same as MAME's.
  - **Arcade:**
    - A non-merged ZIP is looked up by its largest member, which parents, clones and other games can share.
      rommapp/romm#2888 shows PlayChoice-10 games matched as 1942 this way, and 5.4.1 still looks up the largest
      member alone.
    - In 5.4.1, `neogeomvs` has no Hasheous platform, so Hasheous skips it. rommapp/romm#5614 is fixed after 5.4.1,
      in 5.5.0-beta.1.
  - **Additions:** a patch-derived Addition (research 0106) is in no DAT, so it never matches and never shows as verified.

*Inference:* for a DAT-verified No-Intro or Redump Play Library, Hasheous should match well on cartridge systems and
on cue/bin discs. Multi-disc folders depend on Hasheous's grouping. CHDs match only where MAME carries them, and
arcade matching is the least reliable.

## 4. Cost and failure

- **Calls per ROM.**
  - Hasheous runs only for new ROMs on a `quick` scan, and also on `complete`, `hashes`, `update` and `unmatched`
    scans ([R scan_handler.py L743-773](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L743-L773)).
  - Each new ROM costs one lookup, plus one per file if a multi-file lookup misses, plus one IGDB proxy call on a
    match.
  - The lookup runs before the other providers
    ([L782-789](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_handler.py#L782-L789)), with up to
    `SCAN_WORKERS` (4) ROMs at once
    ([R config/\_\_init\_\_.py L276-277](https://github.com/rommapp/romm/blob/5.4.1/backend/config/__init__.py#L276-L277)).
- **Rate limits.**
  - Hasheous limits by configurable rules. The shipped example rule, 60 lookups a minute per client key and IP, is
    disabled
    ([H hasheous-lib/Classes/RateLimiting/RequestRateLimiting.cs L478-500](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous-lib/Classes/RateLimiting/RequestRateLimiting.cs#L478-L500)).
  - The public instance's rules aren't published.
  - Hasheous takes at most 40 hashes and 256 KiB per lookup
    ([H LookupController.cs L25-26](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous/Controllers/V1.0/LookupController.cs#L25-L26)).
- **Outage.** The scan degrades; it doesn't fail.
  - **A 404 is a miss.** Any other error status, a timeout or a transport error raises "unavailable", which RomM catches.
  - **What the ROM gets.** It keeps an empty match marked inconclusive, which an `unmatched` scan retries
    ([R hasheous_handler.py L293-314, L397-411](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L293-L314)).
  - **Since rommapp/romm#4398.** An error no longer de-verifies a ROM.
  - **No retry or breaker.**
    - The request timeout is 120 s
      ([L284](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/metadata/hasheous_handler.py#L284)).
    - Unlike ScreenScraper, Hasheous has no breaker in `scan_handler.py`.
    - *Inference:* a Hasheous that accepts connections and never answers costs up to 120 s per new ROM, four at a time.
      A Build that adds a few dozen games could then push its platform scan past Stage Select's 10-minute window (§8).
      A refused connection fails fast.
- **Known issues, all fixed in or before 5.4.1 except #5614:**
  - rommapp/romm#2888: arcade ZIP misidentification.
  - rommapp/romm#3742: archives were looked up by a composite hash.
  - rommapp/romm#4030: CHD matches not marked verified.
  - rommapp/romm#4150: `.m3u` folders.
  - rommapp/romm#4398: errors treated as misses.
  - rommapp/romm#4959: Hasheous's RA id.
  - rommapp/romm#5614: `neogeomvs`.
  - rommapp/romm#4222: Hasheous's IGDB mapping, closed as not planned in RomM. It is a Hasheous data problem.

## 5. What Stage Select reads back

Reconciliation compares three things per built file
([crates/store/src/romm/reconcile.rs L238-313](../../crates/store/src/romm/reconcile.rs)):

- **Unidentified.** The flag is `is_unidentified`, true when no provider id is set. `hasheous_id` counts as one
  ([R models/rom.py L1235-1242, L1477-1493](https://github.com/rommapp/romm/blob/5.4.1/backend/models/rom.py#L1477-L1493)).
- **Title.** RomM's `name` is compared with the DAT Game's, with tags, case, punctuation and a trailing article set
  aside.
- **Hash.** RomM's SHA-1, the SHA-1 of each archive member, or a CHD's header SHA-1 is compared with what the Build
  wrote.

It reads no `verified`, `hasheous_metadata` or provider id.

*Inference:* with Hasheous on, these change:

- **Hash:** never. Hasheous only reads hashes RomM already computed.
- **Unidentified:** falls wherever Hasheous matches and ScreenScraper doesn't.
- **Title:**
  - **More flags.** These ROMs then take IGDB's name through the proxy. That name can differ from the DAT's beyond
    what `title_key` sets aside, for example a subtitle or "Pokémon Red" against "Pokemon - Red Version". So a few
    may move from **Unidentified** to **Title differs**.
  - **Fewer flags from wrong ScreenScraper matches.** A wrong Hasheous match would show as **Title differs** only
    where ScreenScraper didn't match. Where ScreenScraper matched, its name wins, so the wrong Hasheous match is hidden
    from reconciliation.
- **Verified:** not read, so it adds and removes nothing in Stage Select.

## 6. ADR 0020's rejected option

ADR 0020 rejected pointing `HASHEOUS_API_URL` at Stage Select, so that Stage Select would answer RomM's lookups
itself. It gave two reasons:

- It binds Stage Select to an undocumented API.
- It still supplies no provider ids.

Enabling the real Hasheous involves no Stage Select code, so neither reason applies. The two are alternatives for one
setting: with the real Hasheous on, the impersonation option stays closed. *Inference:* turning Hasheous on gives the
Operator RomM's `verified` badge, the thing that option wanted, from Hasheous's own copies of the DATs. On a
DAT-verified library it confirms Stage Select's Audits rather than adding authority.

## 7. What a scheduled rescan does

- **Config.**
  - `ENABLE_SCHEDULED_RESCAN` is off by default, and `SCHEDULED_RESCAN_CRON` defaults to `0 3 * * *`
    ([R config/\_\_init\_\_.py L291-297](https://github.com/rommapp/romm/blob/5.4.1/backend/config/__init__.py#L291-L297)).
  - The task "Rescans the entire library", with the 4-hour `SCAN_TIMEOUT`
    ([R tasks/registry.py L53-63](https://github.com/rommapp/romm/blob/5.4.1/backend/tasks/registry.py#L53-L63)).
  - RomM's docs say scheduled scans run nightly by default
    ([D administration/scanning-and-watcher.md L11](https://github.com/rommapp/docs/blob/0333d84e593a6274e4ba9f7d886ccc2d9ce43d98/docs/administration/scanning-and-watcher.md#L11)).
    The 5.4.1 code leaves them off.
- **Type and scope.** It is a `quick` scan of every platform with every enabled metadata source
  ([R tasks/scheduled/scan_library.py L19-29](https://github.com/rommapp/romm/blob/5.4.1/backend/tasks/scheduled/scan_library.py#L19-L29)).
- **Queue.**
  - Cron puts it on the `scans` queue
    ([R tasks/registry.py L366-380](https://github.com/rommapp/romm/blob/5.4.1/backend/tasks/registry.py#L366-L380)).
  - That queue has one worker, separate from the other tasks
    ([docker/init_scripts/init L271-277](https://github.com/rommapp/romm/blob/5.4.1/docker/init_scripts/init#L271-L277)).
  - So it never runs at the same time as Stage Select's scans. It queues behind them, and the enqueue path makes no
    in-flight check.
- **Existing ROMs.**
  - A quick scan only refreshes the files of a ROM RomM already knows, rehashing a file whose size or mtime changed.
  - It never runs the metadata providers or changes identity for such a ROM
    ([R endpoints/sockets/scan.py L612-631](https://github.com/rommapp/romm/blob/5.4.1/backend/endpoints/sockets/scan.py#L612-L631)).
  - New files get full identification, Hasheous included.
- **Docs.** RomM recommends scheduled scans over the watcher on SMB/NFS and as a safety net
  ([D scanning-and-watcher.md L69-84](https://github.com/rommapp/docs/blob/0333d84e593a6274e4ba9f7d886ccc2d9ce43d98/docs/administration/scanning-and-watcher.md#L69-L84)).
  The README's stated reasons, flaky over network mounts and noisy while another tool writes, are the docs' reasons
  against the watcher only.

## 8. Scheduled rescans and Stage Select's scan requests

- **When RomM answers 409.**
  - RomM refuses a scan request that names no `roms_ids` while any scan job without `roms_ids` is running or queued
    ([R scan.py L1557-1571](https://github.com/rommapp/romm/blob/5.4.1/backend/endpoints/sockets/scan.py#L1557-L1571),
    [R handler/scan_jobs.py L36-55, L126-143](https://github.com/rommapp/romm/blob/5.4.1/backend/handler/scan_jobs.py#L126-L143)).
    The scheduled scan counts, by its `task_type` meta.
  - **So 409 isn't only for library-wide scans.** Stage Select's own platform-scoped scans block each other. A
    request also gets 409 when the 5-second lock on queueing a library scan is held
    ([R scan.py L1588-1609](https://github.com/rommapp/romm/blob/5.4.1/backend/endpoints/sockets/scan.py#L1588-L1609)).
  - **Per-game rescans never get 409.** **Ask RomM to scan again** sends `roms_ids`, which skips the check and jumps
    the queue.
- **Stage Select's back-off.**
  - `ScanTiming::default()` gives one 10-minute window. In it, Stage Select backs off 5, 10, 20, 40 s, then every
    60 s, and polls every 5 s ([crates/store/src/romm.rs L475-486](../../crates/store/src/romm.rs)).
  - **The window covers both phases.** It is the 409 wait plus RomM's scan of the platform.
  - **Giving up.**
    - It gives up before a wait would pass the deadline.
    - The Job records `timed_out` with "RomM was busy with another scan for 10 minutes, so `<platform>` wasn't
      scanned. Scan it in RomM." (L628-653).
    - If RomM accepted the scan but is still scanning, the Job records "It may yet finish; check it in RomM."
      (L721-730).
  - **A warning only.** Either way the Job keeps its own state.
- **What is lost.**
  - **Additions sync.** Runs only when the scan `finished`
    ([crates/store/src/romm_additions.rs L565-578](../../crates/store/src/romm_additions.rs)).
  - **Reconciliation.** Runs only when the scan `finished`
    ([crates/store/src/romm/reconcile.rs L432-447](../../crates/store/src/romm/reconcile.rs),
    [crates/server/src/jobs.rs L121-143](../../crates/server/src/jobs.rs)).
  - **No retry.** Nothing retries the scan.
  - **Recovery.**
    - The Additions collection is rebuilt from every built Addition at the next Build's sync.
    - **Compare again** reconciles on demand.
    - *Inference:* the scheduled scan picks up the Build's files if it reaches that platform after the Build changed
      it.
- **Reconciliation and Additions are not disturbed.** *Inference:* the scheduled quick scan leaves known ROMs'
  identity alone (§7), and RomM runs scans one at a time. So a reconciliation that reads RomM while it runs sees the
  same identity, plus any file changes it has already refreshed. It doesn't touch collections.
- **How likely the conflict is.** *Inference:*
  - A Build ending during the nightly scan gets its platform scanned if the rest of the nightly scan plus its own
    scan fit in 10 minutes. Otherwise it gets the warning above.
  - The full-library quick scan's duration wasn't measured. It depends on library size and the mount, and RomM's task
    log shows it.
  - Builds follow an approved Change Plan, so the Operator can keep them away from 04:30.

## 9. Live lookup

One `POST /api/v1/Lookup/ByHash?returnAllSources=true&returnFields=Signatures,Metadata,Attributes` was sent to
`hasheous.org`, with RomM's body shape. The hash pair was MD5 `5d7550788a4d1b47ad81fbbbf5c615a9` and SHA-1
`274ed5c2ea2ddc855f67d4c4e61c9d9b7eb68403`, the example in Hasheous's own API docs
([H LookupController.cs L52-58](https://github.com/gaseous-project/hasheous/blob/3231ec09669d3ea04fbde27bd5c42be1b368faed/hasheous/Controllers/V1.0/LookupController.cs#L52-L58)).
It was sent with a generic user agent and no client key.

- **Answer:** HTTP 200, game 13633 "Jumpman Junior", with a `TOSEC` signature only.
- **Metadata:** IGDB 12296 and TheGamesDb 24326, both `"matchMethod": "Automatic"`. RetroAchievements and
  ScreenScraper were `NoMatch`.

## Gaps

- **Never run against a live RomM.** Nothing here was tested with Hasheous on or with a scheduled rescan, and no real
  Play Library was scanned. Match rates per system, per-ROM latency and the full-library quick scan's duration are
  unmeasured.
- **Multi-disc folders** depend on Hasheous grouping each disc's Redump entry under one game (§3). This was inferred
  from Hasheous's source, not observed.
- **CHD coverage** through MAME's software lists wasn't sampled.
- **The public instance's** rate-limit rules, data retention and deployed version aren't published. The privacy
  findings come from the source at `H`.
- **Title differs.** How often IGDB's names fail `title_key` against DAT names wasn't measured.
- **RomM 5.5.0-beta.1** wasn't reviewed in full. Its Hasheous changes are platform-list additions, `neogeomvs`
  included. `lookup_hashes` and the scheduled scan task are unchanged; the scan module was refactored.
- **No-Intro's headered DATs.** Whether Hasheous holds the variant matching how Stage Select writes headered ROMs
  wasn't checked.
