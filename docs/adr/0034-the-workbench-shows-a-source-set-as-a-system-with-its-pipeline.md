# 34. The workbench shows a Source Set as a system, with its pipeline and its settings in view

Date: 2026-11-30

## Status

Accepted. Supersedes ADR 0011's navigation and page structure. Its one list pattern, icon-first status, bulk-first
plans and use of Leptos stand.

## Context

ADR 0011 made the Source Set the hub, with seven peer pages in the top navigation and tabs under each object. In use
it underperformed. A Source Set's page grew nine tabs, and its settings (Coverage, Follow, whether Repairs may change
it, the Single Copy holder, exporting what is missing) sat in folds that had to be opened. A Library Folder's
Selection, plan, Builds and Drift were on separate tabs. The same facts appeared in several places: Overview, Games
and Entries repeated the Audit, and a Source Set's Library folders, Additions and Kept files tabs repeated top-level
pages. Storage Policy, operations and Roots were on separate settings screens, with no one place to see what applied
to one Source Set.

The Operator's work follows one Source Set from Audit to Repair to Selection to Build in one sitting. The structure
should follow that order, not the nouns.

## Decision

- **A system is a view, not a noun.** The workbench's first screen lists Source Sets as "systems". A system's page is
  one Source Set and everything built from it, titled by the Source Set's name. Nothing is added to the store, the
  API or the CLI for it. Two Source Sets of one DAT are two systems. In `GLOSSARY.md` "System" stays the platform a
  DAT describes; the workbench's text says "system" for the page, and other prose says "system page".
- **A system's status is the most urgent of its Source Set's status and its Library Folders' statuses.** A system
  waits on the Operator when a status is failed or needs review, or a Repair or Build plan is open. Source waits on
  an unusable folder; Audit when never audited, failed, stale, on claims or needing review; Repair on an open plan;
  Select on unresolved Game Groups; Build on an open plan, Drift, Incomplete or stale.
- **One page per system, in pipeline order.** The page shows five stages, each with its state and count: Source (the
  Source Set), Audit, Repair, Select (its Selection), Build (its Library Folders). One stage is open at a time, and
  the page opens on the first stage that waits on the Operator, else Audit. A stage is not a tab of the old kind: no
  two stages show the same list.
- **Each fact once.** One games list replaces Overview, Games and Entries. Library Folders are the Build stage, not
  a top-level page. An Additions Set and a Source Set's Kept Files show under Source.
- **Settings stay in view.** A column beside the open stage holds every setting that applies to this system, never
  folded: Coverage, Follow, whether Stage Select may change the Source Set, exports, the Storage Policy as it applies
  here, and each Library Folder's Selection Profile. Only the Storage Policy has a default: the column edits the
  override and shows the default where there is none. That override is per System, so it says that it applies to
  every Source Set of this DAT. Coverage, Follow and the rest are settings of this Source Set alone. A Selection
  Profile is bound to a Library Folder, so a system may show several, and a setting inside a profile is edited in
  the profile. Rare and destructive actions are last, labelled, and still in view.
- **Six pages.** Top navigation is Systems · Ingest · Activity · Profiles · DATs · Settings. Activity holds the one
  list of Kept Files across every folder. Settings is one page in three parts: groups of settings
  (Storage, Source sets, Jobs, Fetching DATs, Ingest folders, RomM, Notifications, Roots, About), the open
  group's settings each with its help,
  and a pane for the setting in hand: a fixed sentence on what changing it does and when, and, where a setting has
  overrides, the systems that differ from the default, which can be reset there. It projects nothing: no count of
  what the next Repair or Build would propose. Selection has no group, because no default Selection Profile exists;
  Profiles owns it. A setting is stored once. Settings edits the default and a system's page edits that system's
  override; each shows the other's state, and neither is a second copy.
  DATs is one list whose columns carry what the Revisions, Cue packs and Fetching tabs carried.
- **Every asset is managed where it is listed.** A list of things the Operator owns (Kept Files, DAT Revisions,
  cue packs, Additions, Library Folders) carries that thing's whole lifecycle: import or create, download, restore,
  retire, delete. No list is view-only with its actions on another page. Each such list is a managed list: a
  checkbox per row, and one bar that names what the checked rows can do and says why an action is refused. It is the
  one list part used this way, not a second part. An action that changes or deletes something opens a plan to
  review, never a bare confirm dialog: what goes, what is refused and why, then an outcome per row. Where the
  Service has a plan for the action (a Change Plan, a kept deletion) that plan is reviewed, one per place; where the
  action is direct, the workbench shows the same review and then calls it. No plan kind is added for this.
  Activity's Kept files list is the first: it filters and deletes across every place, and restores across them once
  #395 adds the restores.
- **Lists of games are built as managed lists from the start.** The games list and a Selection's Game Groups take the
  same checkbox column and bar, offering only exports at first. Acting on an arbitrary selection of games (plan a
  Repair for these, always include or exclude these) is later work that then adds actions, not a new pattern. The
  games list has one row per Game, with its Entries in the open row and the Entries of no Game under their own
  count.
- **The systems panel scales and gets out of the way.** It has three views (cells, tiles, a list grouped by status),
  a filter and counts by status, and orders what waits on the Operator first. It collapses to a rail that keeps the
  cursor on the open system.

## Considered options

- **Keep ADR 0011 and unfold the folds.** Rejected: it fixes one of the four problems and leaves the repeated tabs.
- **Make system a domain term and an API resource.** Rejected for now: it would touch the store, the API and the CLI
  to rename what a Source Set already is. A view costs only the workbench, and can become a noun later if a system
  ever needs to hold more than one Source Set.
- **A matrix of every system by stage as the first screen.** Rejected: it leads with every system when the Operator
  works one at a time.

## Consequences

- `docs/agents/ui.md`'s "Page shape" is rewritten for the system page; its "Plan shape", "One of each" and shared
  parts stand. The departures it lists are reviewed against the new pages.
- Routes change: `/source-sets/:name` and `/libraries/:id` become one system route with the stage in the URL, and
  old links redirect. The URL still carries the open stage, filter, sort and open row.
- The Library folders list as a page of its own is gone. Its statuses still count toward the system's status, and
  the systems panel's counts filter on them. An open Repair or Build plan now reads as waiting on the Operator, not
  as activity.
- The route is `/systems/:name/:stage`, with filter, sort, open row and the open Library Folder in the query.
- A system's short code is authored per System in the platform table, never derived from a name and never stored
  per Source Set. A DAT outside the table has none.
- The identity is kept and taken further (a grid of cells, corner brackets as the one cursor). `DESIGN.md` is the
  one record of how the workbench looks, written from the prototype at `docs/design/workbench-prototype/`, and
  `PRODUCT.md` the one record of the name, the voice and what the product must not claim. The brand kit's style
  guide, README and website copy are folded into those two and removed. `docs/brand-kit/` keeps only what the
  workbench compiles and serves (the tokens, the artwork and the script that draws it) until the migration moves
  them beside the workbench and writes the tokens from `DESIGN.md`.
- The READY lettering beside a finished Build is retired when the Build stage is migrated. Yellow then marks only
  the chosen cell and the emblem.
