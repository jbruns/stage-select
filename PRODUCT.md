# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

The Operator: one person who runs Stage Select on their own machine or server and approves its Change Plans. They are
fluent in the domain (DATs, No-Intro, Redump, MAME, 1G1R) and in tools of this category.

Confirmed by the Operator: a typical visit **works one system end to end**: one system, such as Game Boy, taken
through Audit, Repair, Selection and Build in one sitting. Short check-ins to clear waiting work, long curation
sessions and watching long Jobs happen, but none of them is the main job.

## Product Purpose

Stage Select audits Source Sets against DAT Revisions, repairs them through approved Change Plans, and builds explained
Selections from them into Play Library folders for a device, purpose or preference. It exists so that a curated
collection is preserved exactly and a play library is derived from it deliberately. Success is an Operator who can see,
for one system, what they hold, what needs a decision, and what the next step is, without hunting for it.

## Positioning

The choice of game titles and releases is at the heart of the collection. Every change to a file is a Change Plan the
Operator approves, item by item, with the reason for each; every verdict names its Evidence. Neighbouring ROM managers
either scan and rebuild in modes that can disagree silently, or centre on metadata Stage Select doesn't keep.

## Operating Context

- A self-hosted Service with a browser workbench and a versioned JSON API (`/api/v1`); the workbench is a Leptos
  client-side app that uses only that API (ADR 0005). Desktop browser first; screens must still work below 1100px.
- The work follows one system through a pipeline: DAT Revision → Source Set → Audit → Repair → Selection Profile and
  Selection → Change Plan → Build → Library Folder, with Ingest Folders feeding Repairs and Additions.
- Collections are large: one system's Audit can list 100,000 Entries, filtered as the Operator types.
- Jobs are durable and long-running; their progress reaches the workbench live.

## Capabilities and Constraints

- Domain terms come from `GLOSSARY.md`; decisions from `docs/adr/`. User-facing text follows the rules in `AGENTS.md`
  (address the reader as "you", glossary terms lowercase, no ADR citations, never "Retool" outside About).
- An Audit never writes. Only an approved Change Plan changes a Source Set or a Library. Approve binds the plan as
  displayed.
- No status is told apart by colour alone. Red means failure and nothing else.
- Claims the product must not make: verified is not playable; unmatched is not damaged; unselected is not unwanted;
  1G1R is not one file; a clone is not a duplicate; bigger is not better (no completion pressure).
- Fonts and icons are served by the Service; nothing loads from another origin.

### What the Operator says is wrong with the current workbench (confirmed)

- A Source Set's settings sit in folds that must be opened: Coverage, Follow, "may change this source set", the
  Single Copy holder, exporting what's missing.
- A Library Folder is spread over tabs: what it builds, its plan and Approve, its check and Drift, its Builds.
- The same facts appear in several tabs: Overview, Games and Entries repeat the Audit; a Source Set's Library
  folders, Additions and Kept files tabs repeat top-level pages.
- Settings are scattered: Storage Policy, operations, Roots, Permission Policy and per-system tabs, with no one place
  to see what applies to one system.

### Decided (2026-11-30)

- ADR 0034 supersedes ADR 0011's navigation: a system (a view over one Source Set and what is built from it) is the
  hub, shown as a five-stage pipeline with its settings in view; six pages; each fact once.
- Every asset is managed where it is listed, through managed lists and plans; Activity's Kept files list is the
  first (#395). Acting on an arbitrary selection of games is later work the games list is already shaped for.
- The settings column edits the system's overrides; defaults live under Settings.

### Open decisions

- Assumed, not confirmed: the product keeps the name Stage Select (ADR 0030), ships light and dark themes, and keeps
  the list's keyboard model and URL state.

## Brand Commitments

This section and `DESIGN.md` replace the former brand kit's style guide. `GLOSSARY.md` is the source of every product term.

- The name is Stage Select, two words, both capitalized; the descriptor is "ROM organizer".
- The name is the screen where a player picks what to play next: a grid of choices and a cursor on one of them. The
  identity takes that convention, not any game that used it.
  - **Ours to use:** a grid of cells, one chosen; corner brackets as a cursor; a blue family; a segmented meter;
    square-cornered lettering.
  - **Not ours:** any character, portrait, sprite, logo, screen layout or lettering from a published game; any
    publisher's exact palette; any platform's hardware silhouette, seal or logo.
- All artwork is drawn from scratch by `crates/ui/assets/make-artwork.py`. Keep it that way.
- The product carries no slogan and has no landing screen. The brand shows as a working tool that is recognisably
  itself, not as copy.

### Voice

Name the action, explain the result and make uncertainty visible. The product is exact; it doesn't cheer.

| Situation | Example |
| --- | --- |
| Empty state | Start with a source set. Choose a folder to scan and verify. |
| Review | 3 files need review. No reference match found. Inspect the details before selecting. |
| Selection | English preferred. Revision 2 selected. Other versions remain in your source set. |
| Completion | Your library is built. 620 games ready. Source files unchanged. |
| Failure | The build stopped at 412 of 620 files. Nothing was removed. Open the job to see why. |

Prefer **organizer**, **collection**, **source set**, **verify**, **select**, **build** and **play library**. Don't
call a Source Set a "stage" or a finished Audit "cleared": the name is a metaphor for the product, not a second
vocabulary inside it.

### Claims the product must not make

- **Verified is not playable.** It means matched to a named reference by a stated check.
- **Unmatched is not damaged.** It is an unresolved result.
- **Unselected is not unwanted.** Files outside a Selection can still have preservation value, and they stay in
  the Source Set.
- **1G1R is not one file.** One game, one selected release, and every file that release needs: discs, tracks, BIOS,
  parent and device sets, CHDs. Count selected games separately from their files.
- **A clone is not a duplicate.**
- **Bigger is not better.** No collection-size bragging and no completion pressure.

### Website copy

For a future website and anything else that introduces Stage Select to someone who doesn't run it yet. None of it
goes into the product: not the workbench, not CLI help or output, not error messages.

- Descriptor: **ROM organizer**. Longer, where the context needs it: **ROM curation utility**.
- Signature: **Well kept. Ready to play.**
- Headline: **Great collections. Ready to play.**
- Supporting line: **Preserve source sets. Build the library you want to play.**
- Rhythm: **Keep. Select. Play.**
- Short description: **Stage Select organizes and verifies ROM collections across video game systems, preserving
  source sets and deriving carefully selected libraries for play.**
- Three principles:
  1. **Keep.** Preserve source files, variants, provenance and integrity records.
  2. **Select.** Choose releases through explicit region, language and revision rules, with an inspectable reason
     for every decision.
  3. **Play.** Derive a useful library with the files and dependencies each selected release needs.
- Personality: confident in presentation, meticulous in operation, enthusiastic about games and respectful of the
  collection.
- The website can be enthusiastic where the product is exact. It still makes no claim the product can't keep. Say
  plainly what Stage Select does to files: it reads source sets, and changes them only through a plan the reader
  approves. Don't present MAME as a separate product.
- Website graphics, none used by the workbench: alternating 30px bands of the two navies behind the lockup or a
  headline; a selector rhythm of three numbered cells (01 Keep, 02 Select, 03 Play) with the middle one yellow
  inside sky brackets; the display face in uppercase for short headlines. One treatment per composition, all flat.

## Evidence on Hand

- The workbench itself, `crates/ui`, and its rules, `docs/agents/ui.md`.
- Screenshots over a synthetic store: `tools/screenshots/shoot.py` (invented game titles; never a real DAT or ROM).
- `crates/ui/assets/`: the emblem and lockups drawn by `make-artwork.py`, and the tokens the workbench serves,
  written from `DESIGN.md`.
- No customers, testimonials or benchmarks exist to cite, and none may be invented.

## Product Principles

1. **One system, one place.** What the Operator holds of a system, what it builds, and what waits on them read
   together, in pipeline order.
2. **Decisions before facts, and each fact once.** What needs a decision leads; nothing is repeated on a second tab.
3. **Controls in view.** A setting that changes what a plan does is visible where its effect shows, never folded away.
4. **Nothing changes unapproved.** Every change is a reviewed plan; the interface never makes approval feel routine.
5. **Exact, never triumphant.** Evidence and uncertainty are shown as they are, without completion pressure.

## Accessibility & Inclusion

Text, status tones and action colours meet 4.5:1 on every list surface, and state marks 3:1, in both themes. Every
status pairs colour with a glyph and a label. Lists are operable from the keyboard as one tab stop; every tooltip is
reachable from the keyboard; reduced motion is respected.
