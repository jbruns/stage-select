# 32. A Conversion compares a Game's ROMs, whatever files hold them

Date: 2026-11-28

## Status

Accepted. Amends ADR 0010 and ADR 0024.

## Context

ADR 0010 makes a Conversion only when "the old and new files list the same ROM names, sizes and every hash", one file
against one file. That predates the loose folder: a disc Game's TorrentZip and its loose folder hold exactly the same
ROMs, but in one file and in several. Planned item by item, no loose file matches the ZIP, so the change is an
ordinary replacement: the ZIP is only ever kept aside, Delete Originals After Conversion never applies to it, and a
Placed Game, whose only copy the ZIP is, is never converted at all and stays blocked in place for good. The glossary
already defines a Conversion by the Game ("with exactly the same ROMs"), so the code and ADR 0010 disagree with it.

## Decision

- **The Game is the unit.** A change of format is a Conversion when the Game's ROMs, as the old files hold them and as
  the new files will, are the same names, sizes and hashes, however many files hold them on either side. A Game whose
  ROMs differ is still a replacement, and Delete Originals After Conversion still never applies to it.
- **One read of each original, for every file it becomes.** ADR 0024's held descriptor reads the original once; that
  read proves every converted file of the Game.
- **The original is disposed of last.** It is kept aside, or deleted under ADR 0010's rule, only once every converted
  file of the Game is published and verified. A stop before that leaves the original in place and the next plan
  finishes the Game.
- **A Placed Game converts where it is placed**, its Placement following its new files, since its original is its
  Source Set's only copy and a return and a second placement would hold it in two places at once.
- **Correcting names alone is a Conversion too.** A Game rewritten only so that its ROMs carry the names its DAT
  gives, such as a TorrentZip whose members are misnamed, holds the same ROMs before and after, so its original is
  disposed of under the same rules. A file that a rename alone corrects is renamed, not rewritten.
- ADR 0010's "Multi-ROM Games stay TorrentZip even in a loose folder" holds only for the loose (one-file) format.

## Consequences

- Until its last converted file is in place, a Game's original and some of its new files coexist in the folder; a
  Conversion therefore needs room for one Game's second copy, as ADR 0010 already allows.
