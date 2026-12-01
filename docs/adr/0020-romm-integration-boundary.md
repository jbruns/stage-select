# 20. RomM integration: scan requests and one collection, never identity

Date: 2026-11-14

## Status

Accepted. Amended by #365: Hasheous is optional, after ScreenScraper (see "Amendment (2026-11-30): Hasheous
optional").

## Context

Research 0005 kept artwork and metadata in RomM, which reads the Play Library mounted `:ro`. The Operator wants
tighter coordination: prompt rescans after a Build, and RomM's identification agreeing with the DAT. RomM identifies a
game by provider ids (IGDB, ScreenScraper and others) that Stage Select doesn't know. Its `verified` flag is set only by
Hasheous or RetroAchievements, and it imports no DATs (research 0136).

## Decision

- **Optional.** RomM is an optional integration, off by default. Stage Select works fully without it, and a RomM
  failure is a warning on a Job, never a failure.
- **What Stage Select sends.** It requests platform-scoped scans after a Build or cleanup that changed a Library
  Folder, and maintains one "Additions" collection. It never writes provider ids, names or other identity into RomM.
- **Identity.** Stage Select's authority reaches RomM through DAT names and payload hashes in the files it builds.
  RomM is deployed with ScreenScraper first and libretro for artwork; Hasheous is optional, after ScreenScraper (see
  the amendment). Stage Select reads RomM back only
  to show disagreements, and offers per-game rescans for them.
- **Credentials.** A RomM Client API Token belonging to a dedicated non-admin user is entered in the workbench and kept
  in the store. It is write-only through the API and plain text at rest, like the API keys that \*arr-style
  applications keep.

## Considered Options

- **Impersonating Hasheous**: pointing RomM's `HASHEOUS_API_URL` at Stage Select so our Audits set RomM's `verified`
  flag. Rejected: it binds us to an undocumented API that can change in any RomM release, and it still supplies no
  provider ids.
- **One collection per Selection Profile.** Rejected: RomM sees only Library Folders, so such a collection would repeat
  the whole library.
- **Token in the config file.** Rejected in favour of the workbench, where the other integration settings live. An
  encryption key stored beside the store would protect little.

## Amendment (2026-11-30): Hasheous optional

The decision said to deploy RomM with Hasheous off but gave no reason, and research 0365 found none that holds:

- **Privacy.** RomM sends Hasheous a file's CRC, MD5 and SHA-1 only. ScreenScraper, already recommended, gets the same
  hashes plus the file name, size and system.
- **Identity.** RomM applies metadata sources lowest priority first, so with ScreenScraper first its name wins wherever
  it matched. Hasheous fills only the gaps.
- **Reconciliation.** It reads names, SHA-1s and whether a ROM is unidentified, never `verified` or provider ids.
  Hasheous changes no hash it compares; it can turn an Unidentified row into a match or, through IGDB's name, a Title
  differs.

So Hasheous is optional, listed after ScreenScraper in `scan.priority`. The README states its costs instead of
forbidding it: its IGDB links are its own automatic name matches and are sometimes wrong, arcade ZIPs are looked up by
their largest member only, a hanging Hasheous can stretch a platform scan past Stage Select's 10-minute wait, and
patch-derived Additions are in no DAT, so RomM never marks them verified.

The rejection of impersonating Hasheous stands: enabling the real one involves no Stage Select code.

RomM's scheduled rescan is likewise allowed (research 0365 §7–8). It is a quick scan that leaves known ROMs' identity
alone, and it runs on RomM's one scan worker, so it never runs alongside Stage Select's scans. Its one cost is that a
scan request Stage Select makes while it is queued or running gets HTTP 409, and a Build that waits out the whole window
gets a warning, with that Job's Additions sync and reconciliation skipped. RomM's file watcher stays advised against.
