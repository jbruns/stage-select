# Workbench UI

The workbench (`crates/ui`) is icon-first: lists of rows, a detail pane, one legend per list. This page holds the
copy rules, the shape of a page and of a plan, and the shared parts in `crates/ui/src/parts/` that every screen builds on. The User-facing text rules in
`AGENTS.md` apply to every string below.

## Copy rules

- **A table cell is terse.** It holds an icon, a number, a name, or a status of three words or fewer. Never a reason,
  except in a plan's Why column, where the reason is cut to one line (`Clip`) and the detail says it in full.
- **Reasons live in the detail pane.** Why a row has its status, what a plan item will do, what went wrong.
- **Prose is the last resort.** Write it only where no icon, status or number conveys the meaning clearly. Longer
  help goes in `Help`, a collapsible `<details>` whose one-line summary stays in view.
- **Every icon is named.** It has a tooltip and an `aria-label`: use `Icon`, `IconButton`, `StatusIcon` or
  `StatusBadge`, which require the label. `LabelledIcon` is the one exception: its visible label names it.
- **Every tooltip is reachable from the keyboard.** A standalone `Icon` is a tab stop. Inside a link or button, draw
  the glyph with `Svg`, name the control, and wrap it in `Tooltip` so there is one tab stop, not two.
- **Destructive actions are labelled and confirmed.** A visible verb ("Set aside", "Delete plan"), never an icon
  alone, and a confirmation step before anything is moved or removed.
- **One legend strip per list.** It shows only the statuses present in that list.
- **Status labels** are sentence case, glossary terms lowercase ("Repair open", "Matches source set"). Hints are one
  sentence addressed to "you".

## Page shape

The workbench has six pages: Systems, Ingest, Activity, Profiles, DATs and Settings (ADR 0034). The system page is
the main one, and every other screen reads in the list shape below it. A reviewer checks a screen against them.

### The system page

`/systems/:name/:stage`, beside the systems panel, reads in this order:

1. **The system's name, its status badge, and at most one primary action.** The action is the usual next step
   ("Audit", "Review repair #12"); everything else is a plain button or a menu item.
2. **The pipeline**: the five stages, Source, Audit, Repair, Select and Build, in that order, each with its state,
   one figure and two facts. One stage is open, and the page opens on the first that waits on you.
3. **The open stage beside the settings column.** The stage reads in the list shape. The column holds every setting
   of the system, never folded, with rare and destructive actions last.

A fact is shown once on the page: a stage never repeats another stage's list, and no stage repeats a page of its
own.

### The list shape

Every other screen, and each stage of the system page, reads in this order:

1. **Title, status badge, and at most one primary action.** On a stage, the page's head holds them.
2. **A strip of counts** by status or kind. Each count filters the list below.
3. **The list**, with reasons in the detail pane.
4. **Explanations in `Help`.** One line stays in view. No paragraph sits above the list.
5. **Rare and destructive actions last**, collapsed.

A screen leads with what needs a decision: integrity, unresolved review items and failures come before facts. Whatever starts a Job shows its state where it was started, and becomes a link to the result
when the Job ends; a failure shows first, with its count.

### Departures

These screens depart from the shape by decision. A reviewer accepts the departure named here and checks the rest of
the shape; a departure not named here is a defect.

- **Forms and steps**, because the Operator edits or follows them rather than scans rows: the Selection Profile
  editor (see "Profiles" below), the Settings page's setting rows (the plain tables among them and in its setting
  pane included, see "Settings page" below), the system page's settings column, and First run ("Set up Stage
  Select", `/welcome`). None has the shared list or a strip of counts.
- **Prose**: Settings › About is prose by design, with no list.
- **A list with no strip of counts**, because every row is one kind: Settings › Roots › Unregistered folders.
  Activity › Kept files has a strip of the space kept per kind of place and in all, which doesn't filter: its filters
  are the "Kept in", "Set aside by" and "Older than" selects beside the filter text.
- **A table inside a stage**: the Audit stage's "By region" stays a plain table of counts by region, not rows with a
  detail.
- **A notice above every page**: after an unexpected stop of the service, "Let jobs run" (`app::JobsHeld`) shows above
  whatever page is open, as no job started on any of them would start.
- **A count that doesn't filter**: the Audit stage's "Repairs" strip has one count, of the games no repair can fill,
  and the list it counts follows it whole, so the count has nothing to narrow.
- **A stage with no list**: a stage that is empty or blocked shows `NextAction` (what comes next, and the action that
  takes it) in place of its list.

## Plan shape

Every plan (repair, build, cleanup, ingest, deleting or restoring kept files, setting aside) is a `PlanReview` in this order:

1. **One line saying what the plan will do**, in numbers ("Renames 12 entries, fills 3 games, sets aside 2 files"),
   from `plan_model::plan_line`.
2. **Counts by kind**, each a filter, with "apply to all" where the plan offers choices.
3. **Approve, above the list**, labelled with what it does ("Approve and make 17 changes"), with "Plan again" beside
   it once you change a choice or while the plan may be stale: an `ApproveBar`. What blocks it is listed just above it, each blocker with its item
   and what to do. Once approved, the plan's job takes its place.
4. **After it applies, counts by outcome** (`ItemOutcome`), failures first, each a filter, with the line from
   `plan_model::outcome_line` ("4 of 6 done: 1 failed, 1 not done.").
5. **The list**: kind, your choice, current → proposed, why, and last the Outcome column, empty until the plan is
   applied. A plan without a choice or a reason keeps the rest in that order; its other facts (a size, a place) go
   after what changes and before why.
6. What the plan binds, and how the storage policy shaped it, go in `Help`. A build plan says why single copy places
   nothing (`places_nothing`) beside Approve instead, in its Single copy section, as the Operator decides there; once
   approved, under `Help` (`build_model::places_nothing_said`).

Approve is never below the list, and no paragraph sits above it.

## One of each

- **One list.** Every list of rows is a `List`: no other table component, and no bulleted list of rows with inline
  actions. A small table of settings (the permission policy, ceilings) may be a plain `<table>`.
- **One kept-files list**: Activity › Kept files, `screens::kept::KeptFiles` without `place`, lists every place's kept
  files (library folders, ingest folders, source sets, additions sets), filtered by place (`place`: a kind's slug,
  `source-set`, or one place's, `source-set:<name>`, `library-folder:<id>`), by what set a file aside (`by`) and by
  age (`age`, in days), with the space kept per kind of place and in total. Its bar restores or deletes the checked
  files, and its toolbar deletes every kept file of the one place filtered to. Either plans one plan per place in one
  request (`POST /kept-plannings`, polled until made), reviewed together in the list's place while the URL's
  `deleting` or `restoring` names them (`source-set-5,library-folder-9`), and approved in one action as one Kept files
  job (`POST /kept-approvals`), its id in the URL's `approval`. The checked files no plan covers (refused, of a place
  planning made no plan for, or going back their own way) go in the URL's `files` (`kept_model::files_token`), so
  the review rebuilds them when you come back (`unnamed`); a Kept files job's row in Activity links to `?approval=`
  alone, which rebuilds the review from its report (`kept_model::reviewed`). The job shows where it was started, with
  its meter and cancel, queued or running, named for what it does (`JobOutcome { cancel_label }`), and `GET /kept-approvals/{job}` gives each file its outcome under its place: a place that
  refuses or isn't reached says why and leaves its files kept, without stopping the others. Restore is refused in the
  bar only when no checked file can go back (`kept_model::restore_refusal`); the review lists each file that can't,
  with why, and each place's line says what a restore does there (`KeptPlace::restore_does`). A library folder's
  kept files go back through its cleanup and an additions set's by restoring each addition, so the review lists those
  places apart, with "Plan the cleanup" and a link to each addition, not under the one approval. Its pure parts (rows,
  filters, space, `split`, `made`, `KeptPlans` and the job's report) are in `kept_model`. A place's own kept files view
  (`KeptFiles { place }`: the Source stage's `view=kept`, an additions set's section) is a link into that list filtered to the place (`KeptPlace::kept_href`), an open library
  folder shows how many kept files it has beside the same link (`system_model::build::kept_href`), and an old link to
  a place's own review of a deletion or a restore redirects to that review in Activity.
- **One tab mechanism.** The current tab is always in the URL, so a reload and a shared link keep it. Never hold a
  tab in a signal alone.
- **Drawer or page.** Creating or confirming something from a list opens a `Drawer`. Only the profile editor and
  the Settings page are pages of their own.

## Shared parts

All live under `crate::parts`. Pure logic in each module is host-tested (`cargo test -p stage-select-ui`); keep new
pure logic there too.

| Need                                   | Use                                                    | Module      |
| -------------------------------------- | ------------------------------------------------------ | ----------- |
| An icon that means something           | `Icon { glyph, label }`                                | `icon`      |
| An icon-only button                    | `IconButton { glyph, label, on_click, disabled? }`     | `icon`      |
| An icon beside its visible text        | `LabelledIcon { glyph, label }`                        | `icon`      |
| A row's status in a cell               | `StatusIcon { status, tab_stop? }`                     | `status`    |
| A status with its words (detail pane)  | `StatusBadge { status }`                               | `status`    |
| A count of one status (summary tile)   | `StatusCount { status, what?, children }` in `.counts` | `status`    |
| Counts by status that filter a list    | `KindCounts { counts, active, on_filter, label }` with `use_status_filter(key)` | `plan` |
| The key to a list's statuses           | `Legend { statuses, list }` with `present(rows)`       | `legend`    |
| A key to statuses of two vocabularies  | `LegendStrip { looks, list }`, `present_looks` each    | `legend`    |
| A job's progress, beside its counts    | `ProgressMeter { done, total, unit }`                  | `meter`     |
| A source set's games, beside its counts| `GamesMeter { games }`                                 | `meter`     |
| An outcome, a problem or a notice      | `Message { kind }` around its content (see Messages)   | `message`   |
| A problem from the Service             | `Problem { message }`                                  | `message`   |
| How the last request went              | `Said { said }`, an `Option<Result<String, String>>`   | `message`   |
| A job you started, until it ends       | `JobOutcome { job, seed?, cancel? }` (see Outcomes)    | `outcome`   |
| What starting jobs or a request made   | `ShowReports { reports }` of a `Reports`               | `outcome`   |
| A radio button or checkbox, with a note| `Choice { checked, on_change, radio?, note?, .. }` around its name | `choice` |
| Longer help under a one-line summary   | `Help { summary }` around the explanation              | `help`      |
| A slow request                         | `ActionPending { action, status }` around its content  | `pending`   |
| A slow load or any busy flag           | `Pending { pending, status, problem? }`                | `pending`   |
| A hover/focus hint on arbitrary content| `Tooltip { label, focusable?, clipped?, shown? }`      | `overlay`   |
| A row or toolbar menu                  | `Menu { glyph, label }` holding `MenuItem { disabled? }`| `overlay`  |
| A side panel over the page             | `Drawer { open, title }`                               | `overlay`   |
| A path field's folder browser          | `FolderPicker { field, value, within?, on_choose, disabled?, create? }` in `.path-field` | `folder_picker` |
| Any list of rows                       | `List { id, label, rows, empty, detail, .. }`          | `list`      |
| What checked rows can do (the bar)     | `ToolAction::checked`, with `List { checks?, tally? }` (see Managed lists) | `list` |
| An action refused, saying why          | `ToolAction::refused_when(\|rows\| why)`             | `list`      |
| Review of an action the Service does directly | `review::direct_review(..)` over a `review_model::DirectReview` | `review` |
| Cell text that may not fit             | `Clip { text }`                                        | `list`      |
| A cell that shows less than it says    | `CellTip { label }` around its icon and short text     | `list`      |
| Filter, sort, open/checked rows in URL | `use_list_query()` (`List` uses it already)            | `url_state` |
| Tabs on a page, kept in the URL's `tab`| `Tabs { label, tabs }` of `Tab`s, `use_tab()`          | `tabs`      |
| A link to a tab from another page      | `tab_link(path, tab, state)`                           | `tabs`      |
| Tabs that are child routes             | `RouteTabs { label, tabs: Vec<(path, label)> }`        | `tabs`      |
| The trail to the pages above this one  | `Crumbs { trail: Vec<(href, label)>, here }`           | `layout`    |
| A plan's items, reviewed in bulk       | `PlanReview { id, label, rows, summary, detail, .. }`  | `plan`      |
| Current → proposed in a cell           | `Change { current, proposed }`                         | `plan`      |
| Approve and "Plan again" above a plan  | `ApproveBar { label, approval, on_approve, note?, .. }` (`note`: what can't be undone) | `plan` |
| An item's choice, in its cell and detail | `plan::choice_select(label, offers, planned, now, ..)` | `plan`      |
| Light/dark override                    | `ThemeToggle` (already in the header)                  | `theme`     |

Two screen-level pieces are shared the same way. An audit's Games and Findings counts on the audit page are
`screens::audit::AuditCounts { audit, lists, covered? }` (the audit page passes `ON_AUDIT` and no `covered`), with its pure
logic in `summary_model`; with `covered`, its Games counts open the games with `covered=yes`. Proposing a repair and
opening its plan is `screens::source_sets::propose_repair(name)` then `repair_plan_href(name, id)`; as a button, use
`Proposal` with `RepairNow { proposal, name, title, secondary? }` and `ProposalStatus { proposal }`, which await the
plan before opening it and refuse a second click while it is made.

### Choices

A radio button or checkbox with a note is a `Choice`, its name the children, and so is any choice inside a `.form`,
whose other labels stack: `Choice` keeps the control and name on one line there. `radio` (the group's name) makes it
a radio button, otherwise it is a checkbox, with optional `disabled` and `indeterminate`. A note about one choice is
its `note`, never a loose `.note` beside or after it: the note sits on its own line under the name, lined up with
it, and the control's `aria-describedby` names it. A note about a whole group goes above the group. A list's row
checkbox is the list's own (`List`).

### Icons

`Glyph` (`parts/lucide.rs`) is generated from vendored Lucide icons; never edit it by hand. To add one, append its
Lucide name to `ICONS` in `tools/lucide/vendor.py` and run `python3 tools/lucide/vendor.py`. Icons are inline SVG;
nothing is fetched at runtime. The licence ships at `/licences/lucide.txt` and is listed on the About page.

### Status vocabulary

`parts::status` maps every status to a `Look { glyph, tone, label, hint }`. Colour and shape both differ, so no state
is told apart by colour alone. Vocabularies: `FindingStatus`, `GameStatus`, `SourceSetStatus`, `LibraryStatus`,
`PlanKind` (repair plans, `From<RepairKind>`), `BuildKind` (build plans, builds and cleanups, `From<ItemKind>`),
`IngestStatus`, `KeptDeletionKind` (a kept file in a deletion plan), `KeptRestoreKind` (a kept file in a restore
plan), `KeptFileKind` (either, in Activity's review across places), `DirectKind` (a checked row in the review of a direct action: refused or going ahead), `JobState`, `CuePackStatus` (a
row of the DATs screen's Cue packs view, and a DAT's Cue pack cell), `FetchState` (where fetching a DAT stands, on its Revisions view), `RootKind` (a row of Settings ›
Roots' list, by kind), `SupportFileStatus` (an arcade selection's support files), `StepStatus`
(a first-run step), `Outcome` (a game's selection outcome), `AvailabilityStatus` (what you have of a game, on claims or
verified, `of(status, claimed)`), `ChoiceStatus`, `SelectionFlag` (a group's flags), `Derived` (an audit entry),
`AdditionState`, `CheckFlag` (a folder check older than the build), `FileOutcome` (a folder check's file), build
`ItemState`, `ItemOutcome` (what became of a plan's item once applied), `CleanupKind` (a cleanup's candidates),
`Stream` (the live connection), `PlanState` (where a plan stands, on the Repair stage and an open library folder's plan), `StageState`
(a system page stage's state where no other vocabulary fits) and `GameCount` (the Audit stage's counts: a game status,
or the entries of no game).

- Never colour a status in CSS of its own: every coloured state renders through `StatusIcon`, `StatusBadge` or
  `StatusCount`. `.tag` is for neutral labels that are not a status ("Not in the DAT"). An error's text is a
  `Problem` (see Messages).

- A row with several facts takes the highest-ranked status: build `SourceSetFacts` / `LibraryFacts` and call `of()`,
  or call `highest(iter)` for any vocabulary.
- A status needs a look when its tone is `Review` or `Failed`. An open plan waits on you, so
  `SourceSetStatus::RepairOpen` and `LibraryStatus::PlanOpen` take the review tone, not the active one. The Build
  stage's library folders open in that order, by rank then name (`by_attention`, through `library_model::checked_in`).
  A sort in the URL still wins. Lists fetch again on
  settled Jobs and on `api::writes()`, which every accepted write bumps, since some writes change a status without a
  Job.
- A system's status (`systems_model::SystemStatus`) is the most urgent of its source set's status and its library
  folders' statuses, by tone (failed, review, active, good, neutral), the source set's own winning a tie. The systems
  panel groups systems by that tone (waiting on you, running, not started, verified) and orders them so, then by
  status and name. The top bar counts only Ingest's items waiting on a decision and Activity's failed jobs not yet
  seen; running jobs show in the live indicator.
- `KindCounts` keeps the active kind in its strip at zero (`plan_model::with_active`), so a filter whose rows have all
  gone can still be turned off.
- To add a vocabulary, implement `Status` (`ALL` in precedence order, `look`). The tests in `status.rs` check label
  length, case, unique glyphs and labels; add the new type to them.
- In a cell that isn't a tab stop of its own (the shared list's rows, which the arrow keys move through), pass
  `tab_stop=false` to `StatusIcon` (or `Icon`); its label still names it.
- `Tone` is the colour: `Good`, `Review`, `Failed`, `Active`, `Neutral`, styled by `.tone-*` and `--tone-*`.

### Segmented meter

`parts::meter` draws "how much of a whole" as a row of equal segments, and
in the work area only three things get one (the systems panel's shell meter is described under "Systems panel"): a running job's progress (`ProgressMeter`, done filled in the active tone, the rest
outlined), a plan being made (`PercentMeter`, the same, of 100) and a source set's games by game status
(`GamesMeter`, complete filled in the good tone, incomplete hatched in the review tone, missing outlined; nothing to
check isn't drawn). It always sits beside the exact counts, which stay as text, and is one `role="img"` whose label
carries the numbers: no tab stop, no tooltip. Only a plan being made shows a percentage, as its steps count
different things.
`segments` shares the segments in proportion and gives every count above zero at least one; keep that rule there,
host-tested. Each segment takes its colour from its `Tone` class through `currentColor`, and nothing in it moves.

### Messages

A message is not a status: it has no vocabulary and no legend. `parts::message::Message` draws its kind's tone and
glyph beside its content, which may be text, paragraphs, a link or a list, and names the kind for assistive
technology, so it reads without colour. Use one of three kinds:

- `MessageKind::DONE`, an outcome: "Saved the storage policy."
- `MessageKind::PROBLEM`, something went wrong. `Problem { message }` is the short form, and `Pending` and
  `ActionPending` show their problems with it.
- `MessageKind::NOTICE`, something that needs a look before the Operator goes on.

How a message is announced is its `live` prop, not its kind. The kind gives the default: a problem is `Live::Alert`,
an outcome or a notice `Live::Polite`. Choose by what the message answers:

- `Live::Alert` (the problem default): a request the Operator just made failed. `Pending` and `ActionPending`
  problems, a failed `Said`, a queued selection that turned into a failure.
- `Live::Polite` (the outcome and notice default): the outcome of what the Operator just did, live progress, or a
  notice that appears because of it.
- `Live::Off`: what is stored, shown as the page loads or per row: a job's error, each failed or incomplete item in a
  list, a stored error on a record, a notice about the state of what is shown. Announcing these would read out the
  page's history as if it had just happened.

A part built on `Message` may make its own `MessageKind` (tone, glyph, label, live). A glyph means the same in every
message and every status vocabulary; `message.rs` tests that. Never colour a message in CSS of its own: the part's
own `.message` rules are the only ones that may set colour, border or background on its classes, and a test in
`message.rs` fails on any other rule that does.

### Outcomes

Wherever a job starts, `parts::outcome::JobOutcome` shows it until it ends, then links onward: never "follow it in
Activity" and never a hand-built link. Pass the started `Job` as `seed` so it shows at once; it follows the job
through the live book after that, and `cancel=true` offers cancelling a queued or running build, repair or kept files
job, its button named by `cancel_label` where the kind alone doesn't say what it cancels. Without a seed it
fetches the job, and fetches it again when a resync drops it before its ending arrived (`needs_fetch`); a failed
fetch shows with "Try again". Mount it once, outside closures that read the live book, and keep `Reports` outside a
subtree that reloads when jobs settle, or the outcome is lost, or made again without knowing it watched the ending.

- Queued or running: the job's state, a `ProgressMeter` while it reports progress, and "Open the job", announced
  politely.
- Succeeded: a done message linking to what it made (`Outcome::of`: the audit, selection, build, or the repair on
  the system's Repair stage), or else to what it worked on (`Subject::of`).
- Failed: a problem that says how far it got and what that left ("The build stopped at 412 of 620 files. Nothing was
  removed."), the error's first line, and "Open the job to see why." A build says what it removed only when its items
  account for every deletion: placing and returning delete files no item records, so then it says nothing about
  removal rather than claim none. The count includes files still being written. It is an alert only when the part watched the
  job end; one that had already failed shows with `Live::Off`.
- Interrupted or cancelled: a notice, how far it got, and the job's link.

Where one action starts several jobs, keep a `Reports` and show it with `ShowReports`: `reports.started(result,
doing)` adds a job's outcome or its refusal, and refusals lead. The pure parts (`shown`, `tally`, `Outcome::href`)
are host-tested in `outcome.rs`; add a job kind's wording and link there, never on a screen.

### Pending and problems

Write slow requests as `Action::new_local(|input| async { api::post(..).await })` returning `Result<_, String>`,
dispatch with `dispatch_local`, and wrap the content they refresh in `ActionPending`. While pending it shows a
spinner, the short status ("Making plan…") and the elapsed time, and keeps the previous content dimmed and inert. An
`Err` shows as a problem once the action settles. React to `Ok` with an `Effect` on `action.value()`; disable the
triggering button with `action.pending()`. `screens/repair.rs` (`RepairDesk`, propose and plan again) is the
reference: its action lives with the page, so the pending status outlives a change of tab.

`Pending` is the general form: give it any busy signal and optional problem. It also wraps its children in
`Transition` (busy while a resource reloads) and `ErrorBoundary`.

Repair and build plans are made in the background: `parts::planning::MakingPlan::make` starts one
(`POST …/repair-plannings` or `…/plannings`), reads `GET /plannings/{id}` until it ends, and answers the plan's id.
Pass `making.status(before)` as the status, which names the step under way ("Planning each game…") once the Service
has said, and `making.percent()` as `Pending`'s or `PendingStatus`'s `percent`, which adds the `PercentMeter` and the
percentage. Only the step is announced; the rising percentage is not. Only the latest plan asked for with a
`MakingPlan` shows its progress. A plan that waits on something first, as a build plan waits for its selection, takes
its turn with `take_turn()` when it is asked for and passes it to `make_in`, so it never takes over from a later one. A
plan made under a page stops being read once the page is gone (the Service still makes it), so make the `MakingPlan`
with the page for a page's plans and app-wide for the build `Planner`. A plan made bumps `api::writes()`.

### Overlays

`Tooltip`, `Menu` and `Drawer` render through `Portal`, so they escape table and pane overflow. An overlay opens
above its anchor when only above has room, and lines up with the anchor's edge near the sides (`overlay::place`). Each open overlay is a layer on one stack (`parts::layers`): a
single window listener sends Escape to the topmost layer only. `Menu` supports arrow keys and closes on Tab. `Drawer`
is modal: Tab and Shift+Tab wrap over its tabbable elements only (`trap`, `tabbables`), and while any modal is open
the page's top-level elements are `inert`, except those holding the topmost modal and the layers above it. Each
element gets back its original inert state when the last modal closes; then focus returns to where it was. A new
overlay registers with `layers::layer` (or `open_layer`/`close_layer` when its cleanup order matters). `Tooltip { shown }`
shows it while a signal is true, kept within its anchor's width, for an anchor the keyboard reaches without focus.
A tooltip wraps anywhere, and is placed again for its drawn height, so a tall one that doesn't fit below goes above.

### Folder picker

Every path field the Operator registers sits in a `div.path-field` with a `FolderPicker` after its input: a
**Browse…** button (named "Browse for {field}") that opens a `Drawer` browsing `GET /folders`. Without `within` it
browses from `/` and chooses absolute paths; with `within` (`Within::new(root_path, root_name)`) its top is that
Root, it names folders from the Root's name, and it chooses the path relative to the Root, so it can't choose the
Root's own folder. Disable it while there is no Root to browse. In a `.form`, a `<label>` can't hold the button, so
wrap the label and the `.path-field` in a `div.path-group`. Keep any datalist of suggestions on the input.

The picker opens at the field's path, or at the top with a notice when the Service can't list it (`fell_back` in
`FolderBrowser`, worded by `fell_back_line`). `GET /folders` answers 404 for a missing folder (read through
`api::get_found`), and the notice then says "This folder doesn't exist yet". Given `create` (a `Create { label, run }`,
set only where the form can create the folder: a new Root, a new Source Set), it offers a button, `label`, that runs
`run` with the path as the field holds it and closes the drawer; `run` puts the path in the field and ticks the
form's own create choice, so the folder is created only when the Operator registers. Its folder list is a
`ul.folder-list` of buttons, not a `List`: each row is one action (open the folder), with no detail, checking, sorting
or filtering, so it is navigation, like the crumbs. It still moves with the arrow keys, Home, End, Page Up and Page Down
through `list_model::step`, and when it opens a folder focus goes to the first folder in it, or to "Choose this folder"
when there is none. Its pure logic (`start`, `crumbs`, `up`, `chosen`, `display`) is host-tested.

### Plan review

Every plan is reviewed with `parts::plan::PlanReview`, a `List` with a strip of counts by kind above it. Its rows
implement `PlanRow` (a `ListRow` with `type Kind: Status`, and `part`, what each column holds as a
`plan_model::PlanPart`): `PlanKind` for repairs, `BuildKind` for builds,
`CleanupKind` for cleanups, `IngestPlanKind` for ingests, `KeptDeletionKind` for deleting kept files,
`KeptRestoreKind` for restoring them. A row that also
does something counted on its own, such as a replacement setting the old file aside, returns that kind from `also`, so
the strip agrees with the plan's summary. Each kind's count is a filter (`kind` in the URL; add `kind` to the screen's
list state so leaving the list clears it). Pass the summary line in `summary`, Approve in `approve`, what blocks it in
`blockers` (`plan_model::PlanBlocker`: what, the item, why, what to do and where; `build_model::plan_blockers` for a
build or cleanup, `PlanBlocker::nothing_to_change` for a plan that changes nothing), and the plan's notes in `help`.
Never disable Approve without a blocker saying why. Pass `scope` for a review that shares its page with
another list; its URL keys, `kind` and `outcome` included, then take the scope's prefix.

Columns follow the plan shape's order: kind, your choice (`plan::choice_column`), current → proposed (or the item's
name, place or game), other facts, why (`plan::reason_column`, the reason in a `Clip`) and outcome. Each plan's tests
assert `plan::columns_in_order::<Row>()`, and `PlanReview` checks it in debug builds, so a plan in the old order, the
choice after the change, fails.

The choice control is the same in every plan: `plan::choice_select` in the row's Choice cell and in its detail;
toolbar "Set to …" actions over the checked rows, or every row the filter shows, made with `plan::set_actions`; and
`apply` with `plan::apply_to_all` to put an "apply to all" control beside each count. Choices are staged in a
`plan_model::Picks` until you plan again, since approving approves the plan as shown: `Picks::set` counts what a bulk
choice did (show `BulkOutcome::message` in `message`, so a partial application says how many items don't offer the
choice), `Picks::changed` feeds `Approval`, and `ApproveBar` holds Approve while choices differ and offers "Plan
again". Set `Approval::stale` whenever the plan may no longer be approvable as it is (approving was refused, a blocker
may be fixed elsewhere, or the screen can't tell, as for every open repair), so "Plan again" is always the way out. A plan that offers no choices, such as an ingest plan approved whole, passes neither `apply` nor `actions`.

While a plan is approved or planned again, your choices are held as they are: pass the same `held` signal to
`choice_select`, `set_actions`, `apply_to_all` and `AdditionFields`, which disable their controls and ignore input
while it's true (`ToolAction::held_while` for any other toolbar action). Keep staged choices, addition fields and
the approving state out of the view a reload makes again: a screen whose page is rebuilt as each job settles keeps
them in a stable owner keyed by plan (library folders: `library_plan::provide_staging`, made by the Build stage, a `Stage` per plan or
cleanup draft; repairs: `RepairDesk`), and reconciles reloaded rows with `Picks::reconcile`, which drops only picks
an item no longer offers.

Once the plan is applied, each row's `PlanRow::outcome` fills the Outcome column (`plan::outcome_column`,
`outcome_cell`, `compare_outcome`) and the strip of counts by outcome (`outcome` in the URL). Take it from that row's
own job item (`build_model::built_outcome`, `cleanup_model::item_outcome`), with its error in `detail`: a row with no
item once the job ends is Uncertain, never Done. Rows show
`Change { current, proposed }`; the reason in short in the Why column, and in full with the evidence in
`detail`. Keep the plan's own choice rules pure and tested
(`repair_model`, `build_model::ConflictChoice`, `cleanup_model`). `screens/repair.rs` (`RepairTab`) is the reference;
`screens/library_plan.rs` reviews build and cleanup plans, and `screens/ingest_plan.rs` keeps its rows with
`last_good_rows`. A plan the server can't store until you choose something, such as a cleanup, starts as a draft in
the same shape (`CleanupDraft` in the open library folder's Drift part): every candidate left as it is, and "Plan the cleanup" in Approve's
place until you choose.

### Lists

Every list screen uses `parts::list::List`; its pure logic (windowing, cursor steps, `Selection`, filter and sort,
toolbar fit, column template) is in `parts::list_model`. `screens/dats.rs` is the reference.

1. **A row type.** Implement `ListRow` for the row (`Clone + PartialEq + Send + Sync + 'static`; equality decides whether a
   reload redraws the open row's detail):
   - `type Col` (a `Copy + Eq` enum) and `const COLUMNS: &[Col]`, in display order.
   - `column(col) -> Column`: `Column::new(id, header, width)`, then `.sortable()`, `.numeric()` (right-aligned, data
     font) and `.hint(text)` (the header's tooltip). `id` names the column in the URL's `sort`. `width` is
     `Width::Fixed(rem)` or `Width::Flex { min: rem, share }` (`minmax(min, share fr)`). Give text columns a `Flex`
     with a `min`, and wrap their text in `Clip { text }`: it is cut off with an ellipsis and its tooltip shows the
     whole text only when cut off: on hover, and while the keyboard cursor is on its row (the grid keeps focus, so
     a cell's own focus never fires). The columns' minimums are the grid's minimum width; past it the list scrolls
     sideways, so keep the sum under about 50rem (the list's width at 1400px with a detail pane open). A cell that
     abbreviates, such as an icon and a short label, wraps them in `CellTip { label }` instead: its tooltip always
     shows the whole of it, the same way.
   - `key()`: stable and unique, it names the row in the URL (`row`, `sel`) and keys its element.
   - `title()`: the detail's title and the accessible name of the row's checkbox and actions.
   - `search()`: the text the filter matches; it is lowercased once per change of `rows`.
   - `cell(col) -> AnyView`: terse (copy rules). A status cell is `StatusIcon { status, tab_stop: false }`.
   - `compare(other, col)` for sortable columns, and `href()` when the row has its own page (the detail links to it
     as "Open").
2. **The list.** `<List id label rows empty detail actions? row_actions? quick? placeholder? filters? keep? legend? scope? />`:
   - `id: &'static str` prefixes element IDs; `label` names the grid and toolbar; `empty` shows when there are no
     rows at all.
   - `rows: Signal<Arc<Vec<T>>>`: every row, in their default order. A reload replaces the `Arc`. It must reflect
     successful loads only: rows missing from it are gone, so an empty list from a failed or pending load would
     close the open row. Build it with `last_good_rows(move || resource.get())`, which keeps the last rows loaded,
     and show the error separately (`Problem`).
   - `detail: Callback<T, AnyView>`: the open row's summary, under its actions in the `DetailPane` (or the drawer
     below 1100px). Its title is `title()`. It follows the row's data across reloads, and closes if the row leaves
     `rows`.
   - `actions: Vec<ToolAction<T>>`: buttons, icon and label. `ToolAction::page(glyph, label, || ..)` acts on the
     page, in the toolbar, where buttons that don't fit go under a ⋯ menu;
     `ToolAction::checked(glyph, label, |chosen: Selected<T>| ..)` acts on the checked rows, in the selection bar
     (see Managed lists). `Selected { rows, matching, left_out }`: `rows` are the checked rows in list order; with
     every match checked, `matching` holds the filter and `left_out` the keys unchecked since, so a Service action
     can apply to the filter rather than to a list of keys. `.refused_when(|rows| ..)` refuses either kind with a
     reason, and `.held_while(signal)` holds it while a request is under way.
   - `checks` (what the rows are, lowercase: "kept files") words the selection bar's hint, and `tally`
     (`Callback<Vec<T>, String>`) says what the checked rows add up to ("4.0 MB in 2 places").
   - `row_actions: Callback<T, Vec<RowAction>>` and `quick` (1 or 2, default 1): the first `quick` actions are
     icons at the row's end, shown on hover, on the keyboard cursor and on the open row; the rest are under the
     row's ⋯ menu. The detail shows them all, labelled. `RowAction::go(glyph, label, href)`,
     `RowAction::run(glyph, label, || ..)`, `RowAction::download(glyph, label, api::url(..))` (a plain link the
     browser saves, not a route) or `RowAction::unavailable(glyph, label)` (disabled; its label says why). Labels are full ("Open its latest audit, #12"). A destructive action is
     `RowAction::destructive(glyph, label, || ..)`: never a quick icon (it, and any action after it, stays under ⋯),
     and its `run` only opens a confirmation or a review, never acts at once ("Delete the DAT…" on DATs).
   - `filters: ViewFn` adds controls beside the filter text; `keep: Signal<Keep<T>>` is the matching predicate
     (`Option<Arc<dyn Fn(&T) -> bool>>`), applied with the filter text. Changing it clears an "every match"
     selection.
   - `legend: ViewFn`: the strip under the list, usually `Legend { statuses: present(rows), list: id }`.
   - `opens` (a URL key): for a list whose open row the page shows beneath it rather than in a detail pane, as the
     Build stage shows its open library folder under `folder`. The open row is opened, closed and marked under that
     key, and `detail` shows nowhere. Escape leaves it open, since the page always shows a row. `belongs` names the
     URL keys that go with the open row (the Build stage's `plan` and `part`, `OF_THE_OPEN_FOLDER`), dropped when
     another row opens, so a plan a hand-off named for one folder never shows under another.
   - `scope` (any string): for a second list on one page, the prefix of its URL keys (`changes-q`, `changes-row`,
     …), so each list keeps its own filter, sort, open row and checks. One list per page goes unscoped. Give each
     list on a page its own `id` too: the `id` prefixes its element ids.
   - A filter control beside the text keeps its value in the URL too: build it with `use_query_edit`, as
     `screens::audit::url_select` does, and derive `keep` from the query, so a link can open the list filtered
     (`/audits/7?finding=misnamed`).
3. **What it does for you.** Filter text (`q`), sort (`sort`), the open row (`row`) and the checked rows (`sel`,
   `all`) live in the URL. Rows are keyed and virtualized: only the rows in view plus a few more are in the DOM, all
   40px tall, so a list of 100,000 filters within the ADR 0005 budget (`crates/ui/bench/filter.py`, over the Audit's Entries). The
   header checkbox checks every row matching the filter (stored as `all=1`, not as keys), even when some already
   are, and clears only when all are; changing the
   filter text clears such a selection but keeps rows checked one by one. The toolbar shows "N selected", "Select
   all N" and a clear button. Keyboard: the grid is one tab stop; arrows, Page Up/Down, Home and End move the
   cursor; Space checks (Shift+Space checks the range from the last one); Enter opens; Escape closes the open row.
   Clicking a row opens it, except on its links, buttons and checkbox. `p.shown` reads "N of M" and carries
   `data-query` and `data-shown` for the bench.

### Managed lists

A list of things you own (kept files, DAT revisions, cue packs, additions, library folders, and the games lists'
exports) is a managed list (ADR 0034): the thing's whole lifecycle is acted on where it is listed, never on another
page. It is the one `List`, used this way:

1. **The selection bar.** `List` draws one bar between its toolbar and its rows whenever it has an action on checked
   rows (`ToolAction::checked`), and otherwise only while rows are checked. With nothing checked it says, dimmed,
   what checking allows (`list_model::bar_hint(checks)`). With rows checked it takes the checked wash and shows "N
   selected", the `tally`, "Select all N" while only some are checked, the actions on the checked rows, and Clear.
   Never add a second bar or a toolbar button for checked rows.
2. **Refused, with the reason.** An action that can't apply stays in view, disabled (`aria-disabled`, so the
   keyboard still reaches it), and its tooltip and accessible name say why: nothing checked, a request under way
   (`held_while`), or the screen's own `refused_when` reason, in that order (`list_model::refusal`). Under the
   toolbar's ⋯ a refused action's item is disabled and its label carries the reason. A row action that can't apply
   is `RowAction::unavailable`, its label saying why.
3. **Actions open a review, never a confirm.** A label that ends in "…" opens a review in the plan shape, in the
   list's place, its id in the URL. Where the Service has a plan for the action (a Change Plan, a kept deletion),
   that plan is reviewed, one per place; several places' plans are reviewed together and approved as one job, as
   Activity's kept files do (`kept_model::KeptPlans`). Where the Service acts directly, `parts::review::direct_review` shows the
   same review over a `review_model::DirectReview`: the checked rows, each going ahead or refused with its reason
   (`DirectKind`), Approve counting what goes ahead, then each row's outcome as the Service answers, one row after
   another, a failure keeping its reason and stopping none of the rest. A refused row ends Not done with its reason,
   and so does one the Service refuses as you approve (`409`: `act` answers `DirectError::Refused`, as
   `api::delete_refusable` does); the summary then counts what was done, failed and refused. The review is held in
   the screen, not the URL: it has no id the Service knows, so a reload goes back to the list, where nothing was done.
   No plan kind is added for it. The DATs screen's deletions and cue pack removals are the reference
   (`dats_model::deletion`, `removal`).
4. **State what can't be undone** beside Approve ("A deleted kept file is gone for good."), never only in `Help`.

### URL state

`use_list_query()` returns the current `ListQuery { filter, sort, selected, tab, checked }` and a setter that
replaces the URL without scrolling. Keys: `q`, `sort` (`-name` for descending), `row` (the open row's key), `tab`,
`sel` (checked rows' keys, comma-separated, `\` escapes) and `all=1` (every row matching the filter is checked; `sel`
then lists the rows unchecked since). Defaults are omitted and other query parameters are kept. Use
`ListQuery::sorted_by(column)` for a header click. `checked` is a `list_model::Selection`. `use_list_query_in(Some(scope))`
reads and writes a scoped list's keys (`{scope}-q`, …); `tab` always stays the page's.

### Layout and routes

`List` needs no route for its detail: it renders the open row's `DetailPane` itself, beside the list, and as a
`Drawer` below 1100px (`list::NARROW`). The open row is in the URL's `row`.

Every row of tabs is the one part in `parts::tabs`. Tabs are links in a `nav` with `aria-current="page"` on the open
one, which carries the current edge; the open tab is the row's one tab stop, the arrow keys, Home and End move focus,
and Enter opens. A tab may carry a status icon (`Tab::new(href, label, current).status(..)`) for something waiting on
you there. Two forms:

- **On a page**: `use_tab()` reads the URL's `tab` (`current()`, `None` for the default tab) and builds each tab's
  link (`href(key)`, `None` for the default). A tab's link keeps the page's other query values and drops the list
  state of the tab you leave (`q`, `sort`, `row`, `sel`, `all`, `kind`, a scoped list's `{scope}-q` and the like, and
  the filters in `parts::tabs::TAB_STATE`) and `plan`. A new list filter key goes in `TAB_STATE`. Changing only the query keeps the
  page mounted, so a draft survives a change of tab; don't read the whole query in a closure that renders the page.
- **A second row on a page**: `use_tab_keyed(key)` reads and links its own key, as the profile page's `uses` beside
  the editor's scope (`system`). Its links keep the other row's tab and drop only the scoped lists' state, so opening one leaves
  the other row, and a draft in it, in place.
- **Child routes**: `RouteTabs` over a `ParentRoute`, as on Activity. Settings keeps its group in the path instead
  (`/settings/:group`), with a nav of links, not tabs.

A page below a list starts with `Crumbs`: the list, any page between, then this page's name. A page head with no
trail above it takes the class `top`, and a link that is the page's primary action takes `button primary`.

### Settings page

`screens::settings` is one page at `/settings/:group`, its pure logic `settings_page_model`: the groups' nav, the
group's setting rows, and the setting pane for the setting in hand (`?setting=<key>`, `SETTING`). `Group::entries` is
the one place that says which group holds a setting, tested against the README's "Operations settings" table and
Storage policy section; each `Entry` has its label, help and fixed sentence (`effect`), and `glance` says how a group
stands. `landing` redirects a path without a group and every old path (`storage?tab=`, `operations` with its tab and
hashes, `unregistered` with its list keys moved into the `unregistered-` scope, `roots#permission-policy`); the page
reads the group, query and hash from the router's one URL, as the route's params can lag the hash.

The drafts live in `SettingsDrafts`, provided once in `App`, so a change survives moving between groups and pages;
`beforeunload` asks before a reload loses one. One Save in the head writes the Storage Policy (rebased onto the
policy as the Service has it, through `storage_model::rebase`) and then the settings. The page edits your defaults
and resets overrides; a System's override is set on its page and a Root's ceilings on the ceilings table. The pane
lists the Systems or Roots that set their own (`system_overrides`, `ceiling_overrides`, `permission_overrides`), each
reset staged until Save. A selection profile keys Systems by the DAT header's system name, the Storage Policy by DAT
name: the pane matches source sets by DAT. The RomM token and the webhook URL and secret stay write-only fields.

### System page

`screens::system` is one open system, at `/systems/:name/:stage?`; its pure logic is `system_model`. `SystemPage`
redirects a path without a valid stage, or with an old `?tab=`, through `system_model::landing` (`old_tab` maps each
tab to its stage and, for kept files and additions, a `view`), so old links keep working. The head, the pipeline (a
`role="tablist"` of five links, the arrow keys moving focus) and the open stage share one `SystemContext`: the
name, the loaded `SystemFacts`, the DAT's revisions, the `RepairDesk`, and the page's reports and messages.

Each stage is a seam of two halves: `system_model::<stage>::block(&SystemFacts) -> StageBlock` (state, one figure,
two facts, whether it waits on you, whether it is off) and `screens::system::<stage>::Pane(cx: SystemContext)`. The
page names each stage once, in `system_model::blocks` and in the pane's `match`; to replace a stage, rewrite its two
files and leave the page alone. A stage that is empty or blocked shows `NextAction`: what comes next, and the action
that takes it. `settings::Column` is the settings column beside the stage: every setting of the system, never folded,
in groups (this source set, exports of what is missing, storage, library folders, rarely needed). Its Storage rows
edit the System's Storage Policy override through `storage_model` (which settings apply, the effective default, "Your
default" or "Differs from your default" with a reset), whose pieces Settings can reuse; its other pure logic is
`system_model::settings`. It saves a storage change onto the policy as the Service has it at that moment, so a change
made elsewhere stays. Change DAT, set aside and unregister sit last in it, each reviewed before it happens. Below
1100px, or when the system is narrower than 44rem, the column moves under the stage.

The pipeline's five tabs stay mounted; each reads its block and whether it is open, so opening a stage keeps the
focus on its tab. Enter and Space open a tab. The Source stage's History and Permissions lists are scoped
(`history-…`, `permissions-…`). The Audit stage keys a game by its name (`system_model::audit::game_key`), so a check
or an open row means the same game after another audit. `landing` carries an old link's open row as `entry` or
`game` (by its number), which the Audit stage turns into the game's name, or the entry among the entries of no game,
once the audit loads (`old_row`), and moves History's and Permissions' list keys into their scopes.

The Repair stage shows the open repair, or the plan the URL's `plan` names, through `RepairTab` and the `RepairDesk`.
With no plan open, `system_model::repair::no_plan` says what it shows instead: why none is open, what the latest audit
found that a repair could change (each count a link to the Audit stage's games filtered to it) and "Propose a
repair"; or, when Stage Select may not change the source set, that it may not, with a link to that setting
(`may_change_href`) and no proposal.

The Select stage shows the current selection of each profile the system's library folders use, the latest made
with it, one at a time: `profile` in the URL picks it (`system_model::select::shown`), and the first profile's link
names none. Its game groups are the selection page's `screens::selection::Groups`, keyed by group name, with the
checked groups' kept games exported through the routes the Audit stage uses. Choices are staged per source set and
profile while the workbench is open (`screens::system::select`'s `STAGED`, as the profile editor keeps its drafts), so
opening another profile, stage or system and coming back keeps them, and the picker marks a profile with some
"unsaved". A draft is bound to the selection it was staged on (`DraftOn`: its profile version and DAT revision).
Shown another of a different version or revision, it is held read-only with a notice (`reseed`, `held_notice`), never
dropped or saved there: "Stage them on this selection" applies only what you changed onto the version shown
(`selection_model::restage`), or you discard them. From the first time the stage opens, the browser asks before a
reload drops unsaved choices, wherever you are. The picker's links (`profile_href`) and a change of the selection
shown clear the checked game groups, which belong to the selection they were checked in. Every selection of the
system is listed below, scoped `selections`. A list of game groups (here and on a selection's page) always counts chosen,
unresolved and left out, at zero too (`selection_model::status_counts`), as #451 asks.

The Build stage is the system's library folders, a managed list scoped `folders`, with the open folder beneath it,
named by `folder` (`system_model::build::open_folder`: the first in the list when none is named, and a notice for
one that isn't this system's). There is no library folders page and no folder page: `/libraries/:id` finds the
folder's system and lands there (`old_folder_link`), an old `?tab=` showing its part (`part=plan`, `drift`,
`builds`, …, which the open folder scrolls to, unfolding RomM or Permissions, then drops) and moving that tab's list
keys into the list's scope (`files-…`, `builds-…`, `romm-…`, `folder-permissions-…`); its Kept files tab goes to
Activity. Link a folder with `folder_href(set, id)` where the source set is known, else `folder_link(id)`, the
`/libraries/:id` that finds it. `/libraries/new` lands on the stage's **New library folder** drawer (`new=1`,
`selection=<id>`). The open folder's plan is the stage's one unscoped list. The folder names its selection profile
and links to the Select stage with it chosen (`profile_href`, `?profile=<name>`): the selection itself is shown
there, never here. A plan blocked by an unresolved game group links there too (`build_model::plan_blockers`).

A failed audit is `SourceSetStatus::AuditFailed`, derived in the workbench (`system_model::failed_audit`) from
`/failed-jobs`: the latest final audit job of the source set failed, and no audit has finished since.

A stage block draws its state through `Icon` with its tone, like any status. Its accents are the one exception to
"never colour a status in CSS of its own", taken from the prototype: a stage that waits on you has its first fact in
`--color-review`, and a failed one (`.stage.fails`, set when its state's tone is `Failed`) its border and
first fact in `--color-failed`. Both repeat the state the icon already names, so neither is the only mark.

### Theme and colour

The theme follows `prefers-color-scheme`; `ThemeToggle` cycles system → light → dark and stores the override in
localStorage (`stage-select.theme`), applied before load by `assets/boot.js`. The colours, type and focus come from
`assets/stage-select-tokens.css`, written from `DESIGN.md`'s front matter, which the Service serves and
`style/main.css` imports; `main.css` declares no colours of its own. Change a colour or a type step in `DESIGN.md`
and in the tokens file together, in both themes: `theme.rs` tests that every colour and type step `DESIGN.md` names
is the token's. Keep its contrast tests passing too: every tone, text, secondary text and action colour at least 4.5:1 on canvas, surface,
hover and checked rows, each surface on its own; the state marks (cursor, open and current edges, focus, the
control border) at least 3:1 on the same surfaces; and the primary button's label on its fill and hover fill.

The shell (the top bar and the systems panel) is navy in both themes, from the `--shell-*` tokens. On it a status
takes its light-on-dark `--shell-*` tone, which `.bar .tone-*` and `.systems-panel .tone-*` apply to the same `tone-*`
classes, and the focus ring, brackets and pressed underline are `--shell-cursor`. The shell's contrast tests check its
text, secondary text and tones at 4.5:1, and its cursor at 3:1, on the night, a system at rest and one hovered.

### Profiles

`screens::profiles` is one page in three columns (240px, the editor, 420px): the profiles, the open profile's editor,
and a live preview of its unsaved changes. Its pure logic is `profiles_model`. The profiles column is navigation, like
the crumbs: a `nav` of links, the open one `aria-current="page"`, not a `List`, since each row is one action (open
it) with no detail or checking. It filters by name or who saved it and sorts by name or saved date, in the URL's `q`
and `sort` (`profile_rows`, which still sorts by any column the old list had, so old links keep their order), and its
links keep both; an old `/profiles?row=<name>` opens that profile. Below 1100px the three columns stack.

- **Drafts.** Your unsaved changes are kept per profile (`Drafts`, `None` for a new one) while the workbench is open,
  so opening another profile and coming back keeps them; the list marks a profile with some "Unsaved". Kept changes
  that start from an older version than the newest say a save is refused (`draft_notice`), and Discard changes goes to
  the newest. A reload drops them.

- **Scope.** The editor edits the profile's defaults or one System's settings, chosen by "Settings for" and kept in
  the URL's `system` (absent for the defaults); an old link's `tab` is read as the System. Link to a System's settings
  with `profiles_model::scoped_profile_href(name, Some(system))`, which gives `/profiles/:name?system=<System>`.
  "Reset to defaults" in the editor's head resets the scope open. Whether a system takes arcade settings is
  `system_is_arcade`, unknown until the registered source sets load; until then its form waits and Reset is disabled,
  and both use the same answer.
- **Head.** "Selection profiles", the count of unsaved changes (`unsaved_changes`, each default setting, System
  setting and Game Group choice once), Save (`save_label`), Discard changes and New profile. Save sends the version it
  started from (`save_request`), so the Service refuses it when another was saved meanwhile; the refusal shows as a
  problem and your changes stay.
- **Preview.** `POST /preview` of the draft against the source set in "Against", which never changes a selection. It
  says what changes compared with the latest saved selection for that DAT revision, and which profile made it, since
  it may be another (`comparison_line`). A result is tied to the source set and the settings it was made of
  (`preview_shown`): another source set's is not shown, and one made before your latest change shows dimmed under a
  notice that it is out of date. "When you save, make a selection of …" queues one with the save.
- **Below the columns**: the library folders, previews and versions in tabs (`uses`), then retiring, collapsed. The
  editor's foot links to them, keeping the query as it is now. The foot and the tabs follow the profile as the
  Service has it after every write and settled job, and the versions list reads again after a save.

### Ingest

`screens::ingest` is one page with two lenses in the URL's `tab` (`ingest_model::Lens`; `lens_href` keeps only each
lens's own filter). Its pure logic is `ingest_model` and `additions_model`.

- **Items** fetches every ingest root, then each registered folder's items and plans (no API of its own), and lists
  the items as one list (`ingest_model::merged`), filtered by `folder`. The folder filter carries that folder's own
  actions (register, Scan now, and its kept files, a link into Activity's list filtered to it). A plan is one folder's: every decision, from the strip, the bar, a row or the
  staged **Your choice** column, goes through `ingest_model::asks`, which makes at most one plan per folder per press (approving one makes the
  folder's others stale), holding the folder's other planned decisions staged with a note, plus its dismissals;
  one plan alone opens at `?folder=<root>&view=plan&plan=<id>`, in the list's place, and several are listed with
  what each came to (`ingest_model::Made`); a refused request names its items, which keep the decision staged. **Plan
  N decisions** plans only the picks on rows the folder, status and text filters show, and counts the hidden ones
  apart: never act on rows the Operator didn't see. An old `/ingest/:root` lands here through `folder_redirect`, its Plan tab, or a `plan` alone, becoming
  `view`; its Kept tab, and a saved `kept-deletion` or `kept-restore` review, land in Activity's kept files.
- **Additions** is `screens::additions::AdditionsList` as a managed list: counts by state (`state`), a `system`
  filter, and a bar with Download (one at a time, `GET /additions/{id}/file`), Restore… and Retire…, each a
  `direct_review` over the rows seen checked when it was chosen (`additions_model::Change`), held in a signal: a
  direct review has no id for the URL. An old `/additions` lands here through `additions_redirect`. A system's
  Source stage shows a count and a link here, filtered to its DAT, and its old `?view=additions` redirects here.

### Systems panel

`screens::systems` holds the Systems page: the panel beside the open system, under `/systems` (a `ParentRoute`), and
its pure logic is `systems_model`. The shell holds the systems (`Systems`, a context): the panel draws them, and
`/systems` alone (`SystemsIndex`) shows the loading state until they and the failed jobs have loaded, then replaces
itself with the first system the panel shows (`systems_model::landing`: the first after its filter, else the first of
all). With no system it shows `NextAction` with Register, and doesn't redirect. Register's drawer is the shell's: the
panel's header (**+**, kept on the rail), its empty state and `/systems` open it, and it opens the system it adds.
Old `/source-sets` links land on `/systems` through `OldSourceSetLink`, keeping the query, and go on from there.
The panel's view and whether it is collapsed persist in local storage (`stage-select.systems.view`,
`stage-select.systems.collapsed`); the URL carries only the open system. Each system is one link drawn four ways by
CSS (cells, tiles, list, rail) whose name carries its status and counts. One bracket element per region is moved onto
the open system (`place_cursor`), never drawn per item; opening another system, changing the view, or hiding or
showing the panel scrolls the panel's own scroller until the open system shows (`scroll_to_show`). A short code comes
from `paths::short_code`, never from a name. Page links use `/systems/…`, but the API keeps `/source-sets/…`: build an
API path with `source_set_model::api_path`, never from `set_href`.

The panel's rows are a keyed `For` (`systems_model::rows`, keyed by the source set's name), so a system that moves
keeps its link and the focus on it. Its window shortcuts (`[`, Alt+Up/Down) go through `systems_model::shortcut`: none
fires while a modal is open (`layers::modal_open`), from a form control, or after another handler took the key.

Each system is a link named by its status and counts in words, so it is one tab stop: its status glyph, the chips'
glyphs and the key's are drawn with `Svg` in a `tone-*` span, as "Inside a link or button, draw the glyph with `Svg`"
says, not with `StatusIcon`, whose own tooltip would be a second stop. A system's status is not a `Status`
vocabulary: it is a source set's or a library folder's, and the key lists each label once.

The panel's games meter is the shell's own, not `GamesMeter`: complete filled cobalt, incomplete hatched in the shell's
review tone, missing hollow, and dashed before any counts (DESIGN.md, "Segmented meter"). It shares `meter::segments`
and is hidden from assistive technology, since the system's name carries the counts.

Each interaction state has its own look, so a row can be hovered,
checked, under the cursor and open at once and show all four:

| State | Look | Where |
| --- | --- | --- |
| Hover | `--color-hover` surface; on a checked row, a ring in `--color-control-border` | `:hover` |
| Checked | `--color-checked` wash, and its checkbox | `.list-row.checked` |
| Keyboard cursor | Four corner brackets (`--cursor-brackets-image`, `-position`, `-size`), only while the grid has keyboard focus | `.list-row.cursor::after` |
| Open | `--color-open-edge` inset on the leading side, and weight 600 | `.list-row.open` |
| Current | `--current-edge`, an edge along the bottom | `aria-current`, a selected tab, a pressed filter |
| Focus | A 2 px outline, 3 px off | `:focus-visible` |

The open edge and the hover ring are layers of one `box-shadow` (`--open-mark`, `--hover-mark`), so set those
properties rather than `box-shadow` on a row. Never mark a state with a colour alone.

`button.primary` is the action fill (`--color-action-fill`, hovering `--color-action-fill-hover`), as `DESIGN.md`
says. The fonts are Chakra Petch 700 for `h1` and `h2` (`--font-display`), and Stage Sans 400 and
600 and Stage Mono 400, IBM Plex Sans and IBM Plex Mono renamed because a subset of a font with a reserved name must
not keep it. They are subset WOFF2 files in `assets/fonts/` with their licences beside them, all served by the
Service. Use weight 600, never 700, outside headings: no other weight ships. To change the fonts or their coverage,
edit and rerun `tools/fonts/subset.py`, which also checks that no renamed font still names Plex; never hand-edit the
files.

### Screenshots

A PR that changes a screen shows each affected screen before and after, in both themes, wide and below 1100px.
`tools/screenshots/shoot.py` takes them over a synthetic store (its docstring says what it seeds and what not):

```sh
python3 -m venv .venv && .venv/bin/pip install playwright && .venv/bin/playwright install chromium   # once
.venv/bin/python tools/screenshots/shoot.py --list                                # the screens it knows
.venv/bin/python tools/screenshots/shoot.py --ref main --screens systems,activity   # before
.venv/bin/python tools/screenshots/shoot.py --screens systems,activity              # after
```

Each run writes `target/screenshots/<label>/<screen>-<theme>-<width>.png`, light and dark at 1440 and 1000px; the
label is `after`, or the ref's name with `--ref`. `--route name=/path` adds a screen. `--empty` seeds nothing, to show
a first run (`--screens welcome --empty --label after-empty`), and leaves out the screens that show what the seed made. The `github-pr-media` skill
uploads the files into the PR body; never commit them.
