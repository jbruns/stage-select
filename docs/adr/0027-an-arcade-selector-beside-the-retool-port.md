# 27. An arcade selector beside the Retool port, chosen by DAT kind

Date: 2026-11-20

## Status

Accepted. Amends ADR 0015 and ADR 0021.

## Context

ADR 0015 made the Retool port the only Selection engine. Retool declines MAME, and its model, release names tagged
by region in No-Intro's style, doesn't fit arcade machines, whose region is free text in a description, if anywhere.
Research 0105 found that the criteria arcade tools converge on are cheap to express: drop non-games and broken
drivers, then elect one member per family by an ordered chain. On MAME 0.289 that takes 50,368 machines to about 3,200
games, 97% of whose families match the curated "Working Arcade Clean" list. Category data (catver) makes the
difference between a usable default and a noisy one; its files carry no licence.

## Decision

- **Two selectors, chosen by DAT kind.** An Arcade DAT, a MAME ListXML or later a FinalBurn Neo arcade DAT, goes to
  the arcade selector; every other DAT to the Retool port. The XML root doesn't decide: FinalBurn Neo's DATs are
  Logiqx. The arcade selector's output is the existing Selection, its groups and Rules, with stages named for its
  steps, plus the Dependency role (ADR 0025).
- **Every signal is optional.** The selector works on a machine model whose fields a DAT may lack. A filter whose
  signal a DAT lacks is shown as unavailable and drops nothing.
- **Default filters**, each overridable in the Profile: drop BIOS, devices and non-runnable machines (always);
  mechanical, screenless and software-list machines; catver's non-arcade, gambling, redemption, electromechanical,
  Tabletop, Board Game and Quiz categories, and Mature; and drivers below imperfect. Machines that need Disks or
  samples stay in. Variants (bootlegs, hacks, prototypes), year, players, controls and orientation are offered, off.
- **Election order**: the Operator's choice; driver status, good over imperfect; region; language; parent over clone;
  revision; not a bootleg or hack; shortname. Driver status first lets a working clone win a broken parent's family;
  region before parent makes the region order mean something, and since most parents are World releases the parent
  still wins most families. Each step is one Rule.
- **Support files are optional.** catver, languages and bestgames are fetched at run time (ADR 0012's amendment). A
  Selection records the revision of each that it used. Without catver, or for a machine catver lacks, a ListXML-only
  heuristic decides category, and the Selection says so; Selection is never refused for want of them.
- **Lists.** A Profile's arcade settings take include and exclude lists with the existing matchers. The pinned
  `curated-mame-arcade-romset` (Unlicense) is an optional list, off by default: on, it keeps only the families it
  names and prefers the Game it names, with the rule "named by" the list, linked. bestgames gives an optional minimum
  rating, off by default, applied to a whole family through its parent; an unrated family is kept unless the Operator
  drops unrated ones.
- **The Profile carries an optional `arcade` block**, globally and per system, beside the Retool settings.
- **Software lists aren't selected in M6.** A software-list Library Folder's Selection is everything its Source Set
  holds, with one Rule saying so.
- **MAME Source Sets have no Coverage.** Regions don't describe arcade machines; trimming what a Play Library holds is
  the selector's job. A MAME Source Set covers every Game, and the workbench says why it offers no Coverage.
- **A newer MAME** changes nothing here: a Selection pins its ListXML and support-file revisions, and an Operator choice
  whose shortname is gone becomes Needs Review, never dropped or moved.

## Considered Options

- **Extending the Retool port**: rejected; its naming, region and clone models are No-Intro's, and #3 forbids inventing
  an arcade 1G1R policy inside it.
- **Choosing by system name**: rejected; DAT kind is what the selector depends on.
- **Pinning catver in the image**: rejected without a licence; it is fetched, and attributed, instead.

## Consequences

- The About page credits progetto-SNAPS and the curated list's author, as it credits Retool.
- FinalBurn Neo is a follow-up: its DAT Provider, telling its devices from BIOSes, and how far its shortnames match
  catver's.

## Amendment (2026-11-20): software lists are out of M6

MAME's software lists are console and computer media. For consoles, No-Intro and Redump already cover what the
Operator keeps; computers aren't a use case yet. So M6 adds nothing for software lists: no Selection, no Build, no
Library Folder layout. A software list stays importable and auditable as it was before M6. Selection and Build refuse a
software-list Source Set, saying why and pointing to No-Intro or Redump DATs, rather than sending it to the Retool
port, which can't read its names. The "everything present" Selection above is withdrawn.

## Amendment (2026-12-05): FinalBurn Neo's arcade DAT, the first arcade Logiqx DAT (#488)

Which DAT it is makes a DAT an Arcade DAT, never its DAT Format. The first Arcade DAT in Logiqx is FinalBurn Neo's
arcade DAT, recognised by DAT Provider and name: author `FinalBurn Neo` with a `neo-source.com` homepage or URL, and
the name `FinalBurn Neo - Arcade Games`. FinalBurn Neo is its DAT Provider wherever the file came from; a republisher
such as Pleasuredome is not. FinalBurn Neo's console DATs are not Arcade DATs and stay ordinary Logiqx DATs, since
No-Intro already covers those systems.

An Arcade DAT in Logiqx gets what a ListXML gets: Disks (ADR 0026), a Set Layout read from `merge=` and `romof`, the
arcade selector, and the MAME Build's layout. The selector reads the newest MAME Support Files by short name, falls
back to the heuristic for machines they don't list, and says how many matched. FinalBurn Neo marks BIOSes and no
devices, and a Game leaves its BIOS's ROMs out of its own list; the non-merged layout adds a Game's Dependencies' ROMs,
so it stays self-contained. Samples stay out, as for MAME.

FinalBurn Neo DATs are not fetched. libretro's copies change almost daily under a version string that hasn't moved
since 2021, so a fetch would queue Audits against DATs that drift from the Operator's set. Revisions are ordered as any
other: on a tied version and date, the later import is newer.

Other arcade Logiqx DATs aren't Arcade DATs until each is recognised in its own issue. Pleasuredome's MAME DATs carry
no `cloneof`, `romof` or `merge=`, leave out ROM-less machines and keep CHDs in a separate DAT, so they can't drive
the arcade pipeline; MAME's own ListXML of the same version can. HBMAME's ListXML shares MAME's `<mame>` root, so it
is identified and refused at import until HBMAME is supported, never taken for a revision of MAME's DAT.
