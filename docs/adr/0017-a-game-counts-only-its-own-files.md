# 17. A Game's status counts only its own files

Date: 2026-11-11

## Status

Accepted

## Context

Redump DATs list many byte-identical tracks under different Games. At the PlayStation acceptance, 62 Games audited as
Incomplete because one track matched a file inside another Game's ZIP: per ROM it was accurate, but nothing about the
Game itself was present or playable. Game Status is meant to tell the Operator what they can play.

## Decision

- An Entry inside a container named for another Game (that Game's ZIP or folder) does not make a ROM present for this
  Game. It makes the ROM Available Elsewhere.
- Game Status counts only present ROMs. A Game whose ROMs are all absent or Available Elsewhere is Missing. The Audit
  reports Available Elsewhere ROMs with the Game, and a Repair can still fill the Game from them.
- Per-Entry Findings and Evidence are unchanged: this is about how Entries count towards Games.

A clone's parent's container counts as the clone's own. Merged sets keep a clone's files in its parent's ZIP, and
split sets keep the files a clone shares with its parent there, so treating that container as another Game's would
make every complete clone in such a set Missing. The DAT's `cloneof` names the parent.

## Amendment (2026-11-25): a file named for no Game counts for the one Game it singles out

At the PlayStation acceptance, a Source Set held a duplicate of a Game under an older Redump name, a ZIP named for no
Game. Each of its Entries counted towards every ROM its payload matched, so its common audio track made about 90 other
Games Incomplete, though nothing of those Games was there.

- An Entry inside a ZIP or folder named for no Game counts towards the ROMs its Finding gives, of one Game alone, when
  that file's Entries single out one Game: the Games of the Entries whose checksums match ROMs of one Game alone are
  that one Game. Checksums decide, never a name: an Entry named for one Game's ROM whose payload another Game's ROM
  has too singles out neither. A folder named for no Game is the outermost such folder under the Source Set's own,
  with every folder in it, as a Game's folder holds its subfolders' files. In the example, Track 1 matches only the
  renamed Game, so Track 2 counts only for it.
- When they single out no Game, or more than one, each Entry counts towards every ROM its Finding gives, as before.
- A loose file in the Source Set's own folder keeps counting towards every ROM its Finding gives: it has no other
  Entries to tell its Game by.
- Per-Entry Findings and Evidence are unchanged: an Entry's ROMs still list every ROM its payload matches. Available
  Elsewhere is unchanged too: it is only for an Entry inside another Game's ZIP or folder.

The Audit settles this once every Entry is in, as it settles an unnamed Entry in a Game's own ZIP: one pass over such
Entries, no read more.

A Repair sets such a duplicate aside by default when every ROM it holds is also in a Game's own file that stays as it
is, and nothing in the Repair reads it; see ADR 0026's amendment of the same date.

An Entry that counts towards one Game alone names, in `complete_in`, the Game and the other file named for it whose
Matched Entries alone make it Complete: the ZIP, the folder of loose files with every folder in it, or the loose file
in the Source Set's own folder. Of several such files, it names the first counted. Its Finding stays as it is (Misnamed, for the duplicate in
the example); `complete_in` is extra evidence that the Entry is a duplicate. An Entry that counts towards several Games,
or towards a Game no other such file makes Complete, names none.

## Amendment (2026-12-07): an Entry's ROMs list what it Counts Towards

At the M9 acceptance (#491), a quick Audit of a non-merged MAME 0.289 Source Set ran the Service out of memory under a
1G limit (#499). Each Entry listed every ROM in the DAT that its payload matched, as the amendment above left it. In a
non-merged set a ROM shared by K Games is in K ZIPs, so K Entries each listed K ROMs: about 29 million references for
about 362,000 Entries, 6.9 million of them in one BIOS's family. The list was held in memory, written to the store,
and read whole by Repairs, Builds and the workbench.

- An Entry's ROMs list only the ROMs it Counts Towards (`GLOSSARY.md`). This replaces "an Entry's ROMs still list
  every ROM its payload matches" above. What an Entry Counts Towards is unchanged, and so are Findings, Evidence, Game
  Status and Available Elsewhere.
- Which other Games list an identical ROM is not recorded with the Entry. Whatever needs it, such as a Repair looking
  for a file to fill a Game from, or one deciding that a file is a spare, looks it up in the DAT Revision by size and
  checksums.
- The workbench shows, on an Entry, how many other Games list an identical ROM, looked up when the Operator opens the
  Entry. It finds an Entry by the Games it Counts Towards.
- The report is `stage-select.audit/2`, as an Entry's ROMs now mean something narrower. `stage-select.audit/1` stops
  in the same release, with no deprecation release between: an exception to ADR 0028, taken because a
  `stage-select.audit/1` report of such a Source Set can't be built at all, and nothing is known to read it.
- An Audit recorded before this keeps its Entries as they were, and is marked as recorded under the earlier report.
  Its Source Set is Stale until audited again, and no Repair or Build is planned from it. Rewriting stored Entries
  would mean working out again, for each, what it Counts Towards; an incremental Audit does that with no read more.

Considered and rejected: storing each distinct payload's list once and pointing Entries at it, which only moves the
same growth to wherever the report is written out or shown; and capping the list, which makes Repair planning wrong
for exactly the families large enough to reach the cap.
