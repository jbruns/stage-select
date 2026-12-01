---
name: Stage Select
description: ROM organizer workbench. A grid of systems, a bracket cursor on one, and its five-stage pipeline.
colors:
  # Shell: the top bar and the systems panel. The same in both themes, except night.
  night: "#0b1026"
  night-dark: "#070b1c"
  deck: "#141b3d"
  deck-raised: "#1c2550"
  cell-line: "#2a3f8f"
  cobalt: "#2f62f0"
  sky: "#3cc8f0"
  yellow: "#f8d038"
  shell-text: "#e8ecfa"
  shell-dim: "#a4aed0"
  shell-line: "#2b376b"
  on-fill: "#ffffff"
  # Status tones on the shell.
  shell-good: "#6fcf97"
  shell-review: "#e3b341"
  shell-failed: "#ff8f85"
  shell-active: "#3cc8f0"
  shell-neutral: "#a4aed0"
  # Work area, light theme.
  canvas: "#eef2fa"
  surface: "#ffffff"
  subtle: "#e3e9f5"
  text: "#0b1026"
  dim: "#4a5578"
  line: "#c5cde2"
  control: "#5c6788"
  action: "#1847d1"
  action-fill: "#1847d1"
  action-hover: "#1238a8"
  hover: "#e9eef8"
  checked: "#dce6ff"
  cursor: "#1847d1"
  good: "#237047"
  review: "#805800"
  failed: "#a42826"
  active: "#1847d1"
  neutral: "#4a5578"
  # Work area, dark theme.
  canvas-dark: "#0b1026"
  surface-dark: "#141b3d"
  subtle-dark: "#1c2550"
  text-dark: "#e8ecfa"
  dim-dark: "#a4aed0"
  line-dark: "#2b376b"
  control-dark: "#8089b0"
  action-dark: "#8fb0ff"
  action-fill-dark: "#2f62f0"
  action-hover-dark: "#2452d6"
  hover-dark: "#1c2550"
  checked-dark: "#1b2f78"
  cursor-dark: "#3cc8f0"
  good-dark: "#6fcf97"
  review-dark: "#e3b341"
  failed-dark: "#ff8f85"
  active-dark: "#3cc8f0"
  neutral-dark: "#a4aed0"
typography:
  display:
    fontFamily: "Chakra Petch, Arial Narrow, Arial, sans-serif"
    fontSize: "28px"
    fontWeight: 700
    lineHeight: "34px"
  headline:
    fontFamily: "Chakra Petch, Arial Narrow, Arial, sans-serif"
    fontSize: "17px"
    fontWeight: 700
    lineHeight: "24px"
  title:
    fontFamily: "Chakra Petch, Arial Narrow, Arial, sans-serif"
    fontSize: "16px"
    fontWeight: 700
    lineHeight: "20px"
  body:
    fontFamily: "Stage Sans, IBM Plex Sans, Arial, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: "20px"
  body-strong:
    fontFamily: "Stage Sans, IBM Plex Sans, Arial, sans-serif"
    fontSize: "14px"
    fontWeight: 600
    lineHeight: "20px"
  secondary:
    fontFamily: "Stage Sans, IBM Plex Sans, Arial, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "18px"
  label:
    fontFamily: "Stage Sans, IBM Plex Sans, Arial, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    lineHeight: "16px"
  figure:
    fontFamily: "Stage Mono, IBM Plex Mono, Courier New, monospace"
    fontSize: "22px"
    fontWeight: 400
    lineHeight: "28px"
    letterSpacing: "-0.02em"
  data:
    fontFamily: "Stage Mono, IBM Plex Mono, Courier New, monospace"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "18px"
    fontFeature: "tnum"
  data-small:
    fontFamily: "Stage Mono, IBM Plex Mono, Courier New, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "16px"
    fontFeature: "tnum"
rounded:
  none: "0px"
  control: "2px"
spacing:
  hair: "2px"
  xs: "4px"
  sm: "6px"
  md: "8px"
  row: "10px"
  lg: "12px"
  xl: "16px"
  2xl: "20px"
  3xl: "24px"
  pipeline-gap: "28px"
components:
  top-bar:
    backgroundColor: "{colors.night}"
    textColor: "{colors.shell-text}"
    height: "48px"
    padding: "0 16px"
  nav-link:
    textColor: "{colors.shell-dim}"
    typography: "{typography.body-strong}"
    padding: "0 12px"
  nav-link-current:
    textColor: "{colors.on-fill}"
  badge:
    textColor: "{colors.sky}"
    typography: "{typography.data-small}"
    rounded: "{rounded.control}"
    padding: "0 5px"
  button:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    typography: "{typography.body-strong}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  button-hover:
    backgroundColor: "{colors.hover}"
  button-primary:
    backgroundColor: "{colors.action-fill}"
    textColor: "{colors.on-fill}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 12px"
  button-primary-hover:
    backgroundColor: "{colors.action-hover}"
  button-small:
    typography: "{typography.secondary}"
    height: "28px"
    padding: "0 10px"
  button-quiet:
    textColor: "{colors.action}"
    rounded: "{rounded.control}"
  icon-button-shell:
    textColor: "{colors.shell-dim}"
    rounded: "{rounded.control}"
    size: "32px"
  icon-button-shell-hover:
    backgroundColor: "{colors.deck-raised}"
    textColor: "{colors.on-fill}"
  input:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    typography: "{typography.body}"
    rounded: "{rounded.control}"
    height: "32px"
    padding: "0 8px"
  input-shell:
    backgroundColor: "{colors.deck}"
    textColor: "{colors.shell-text}"
    rounded: "{rounded.control}"
    height: "32px"
  systems-panel:
    backgroundColor: "{colors.night}"
    textColor: "{colors.shell-text}"
    width: "400px"
    padding: "16px"
  systems-panel-list:
    width: "320px"
  systems-panel-rail:
    width: "56px"
    padding: "8px 9px"
  chip:
    textColor: "{colors.shell-text}"
    typography: "{typography.secondary}"
    rounded: "{rounded.control}"
    height: "26px"
    padding: "0 8px"
  chip-pressed:
    backgroundColor: "{colors.deck}"
  system-cell:
    backgroundColor: "{colors.deck}"
    textColor: "{colors.shell-text}"
    typography: "{typography.title}"
    rounded: "{rounded.none}"
    padding: "12px"
    height: "148px"
  system-cell-hover:
    backgroundColor: "{colors.deck-raised}"
  system-tile:
    backgroundColor: "{colors.deck}"
    textColor: "{colors.shell-text}"
    rounded: "{rounded.none}"
    padding: "6px 6px 7px"
    height: "68px"
  system-list-row:
    textColor: "{colors.shell-text}"
    typography: "{typography.secondary}"
    height: "34px"
    padding: "0 6px"
  system-list-row-current:
    backgroundColor: "{colors.deck}"
  system-rail-mark:
    backgroundColor: "{colors.deck}"
    textColor: "{colors.shell-text}"
    rounded: "{rounded.none}"
    height: "38px"
  stage:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    rounded: "{rounded.none}"
    padding: "10px 12px 12px"
    height: "112px"
  stage-hover:
    backgroundColor: "{colors.hover}"
  stage-open:
    backgroundColor: "{colors.surface}"
  pane:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    rounded: "{rounded.none}"
  settings-column:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    rounded: "{rounded.none}"
    width: "348px"
  settings-row:
    typography: "{typography.body}"
    padding: "7px 12px"
    height: "44px"
  status-mark:
    textColor: "{colors.text}"
    typography: "{typography.secondary}"
    rounded: "{rounded.control}"
    padding: "2px 8px"
  count:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    rounded: "{rounded.control}"
    height: "30px"
    padding: "0 10px"
  count-hover:
    backgroundColor: "{colors.hover}"
  count-pressed:
    backgroundColor: "{colors.checked}"
  table-header:
    backgroundColor: "{colors.subtle}"
    textColor: "{colors.text}"
    typography: "{typography.secondary}"
    padding: "7px 12px"
  table-row:
    textColor: "{colors.text}"
    height: "38px"
    padding: "0 12px"
  table-row-hover:
    backgroundColor: "{colors.hover}"
  table-row-checked:
    backgroundColor: "{colors.checked}"
  selection-bar:
    textColor: "{colors.dim}"
    typography: "{typography.secondary}"
    height: "44px"
    padding: "6px 12px"
  selection-bar-on:
    backgroundColor: "{colors.checked}"
    textColor: "{colors.text}"
  approve-bar:
    backgroundColor: "{colors.subtle}"
    textColor: "{colors.dim}"
    typography: "{typography.secondary}"
    padding: "10px 12px"
---

# Design System: Stage Select

This file records the system as built in the prototype at `docs/design/workbench-prototype/`. Every token above is
taken from `prototype.css`, with the later rule winning where the stylesheet overrides itself. The structure it
serves is ADR 0034. The workbench's tokens, `crates/ui/assets/stage-select-tokens.css`, are written from these colours
and type steps, and the tests in `crates/ui/src/parts/theme.rs` check that the two agree: change them together.

## Overview

**Creative North Star: "The Grid and the Cursor"**

The workbench is a grid of choices with a cursor on one. The Operator's systems sit in a navy panel as square,
cobalt cells. Corner brackets mark the system that is open. The same brackets mark the open stage of that system's
pipeline. Everything to the right of the panel belongs to the bracketed cell: its name and status, its five stages in
order, the open stage's work, and its settings, which are never folded.

The system is dense and exact. Rows are 34 to 44px high, dividers are 1px, and surfaces are flat. Three typefaces
split the work: a wide display face for names and titles, a plain sans for the interface, and a mono face for every
count, path and revision. Colour is spent on state and on the cursor. Nothing decorates.

The shell is navy in both themes. The light theme puts a frost canvas with white surfaces beside it. The dark theme
continues the navy across the work area, so the panel and the work read as one field.

The identity takes the convention of a selection grid with a cursor. It takes no character, sprite, layout, lettering
or exact palette from a published work.

**Key Characteristics:**

- A navy shell holding square cells, beside a flat work area of white or navy surfaces.
- One cursor shape, the corner bracket, used for the open system and the open stage and nowhere else.
- Five stages in a row, joined by arrows, each with a state, one figure and two facts.
- Settings for the open system always in view, in a column beside the open stage.
- Every status drawn as an icon and a word. Colour only supports them.
- No shadows, no gradients as decoration, 0 or 2px corners only.
- Motion of 120 to 160 ms, ease-out, on the brackets, the panel's width and hover; removed under reduced motion.

## Colors

A navy and cobalt shell, a frost or navy work area, and five status tones that each exist in a shell form and a
work-area form.

### Primary

- **Cobalt** (#2f62f0, `cobalt`): the shell's working blue. It fills completed meter segments, borders the open
  system's cell, fills the emblem, and is the dark theme's primary button fill.
- **Action Blue** (#1847d1, `action`, `action-fill`, `cursor`, `active`): the light work area's blue. It fills the
  primary button, colours links and quiet buttons, draws the open stage's brackets, underlines pressed counts, and
  carries the "active" status tone. In the dark theme these roles split: fills use cobalt, text uses `action-dark`
  (#8fb0ff), and the cursor and active tone use sky.

### Secondary

- **Sky** (#3cc8f0, `sky`): the cursor colour on the shell. It draws the brackets round the open system, underlines
  the current page, the pressed view button and the pressed chip, borders the navigation badges, and is the focus
  ring on the shell. In the dark theme it is also the work area's cursor and active tone.

### Tertiary

- **Marker Yellow** (#f8d038, `yellow`): one small square at the top right of the open system's cell (8px on a cell,
  6px on a tile), and the centre square of the emblem.

### Neutral

- **Night** (#0b1026, `night`): the top bar and the systems panel. The dark theme deepens it to `night-dark`
  (#070b1c) so the shell still sits behind the work area's `canvas-dark`.
- **Deck** (#141b3d, `deck`) and **Deck Raised** (#1c2550, `deck-raised`): a cell at rest and a cell on hover. In the
  dark theme they are also the work area's surface, and its subtle and hover fills.
- **Cell Line** (#2a3f8f, `cell-line`): the border of a cell at rest, a dimmed cobalt.
- **Shell Text, Shell Dim, Shell Line** (#e8ecfa, #a4aed0, #2b376b): text, secondary text and dividers on the shell.
- **Frost Canvas** (#eef2fa, `canvas`), **Surface** (#ffffff), **Subtle** (#e3e9f5): the light work area's page,
  its panes, and its table heads and approve bar.
- **Text** (#0b1026), **Dim** (#4a5578), **Line** (#c5cde2), **Control** (#5c6788): body text, secondary text, 1px
  dividers, and the border of every control and the pipeline's arrows.
- **Hover** (#e9eef8) and **Checked** (#dce6ff): a row or control under the pointer, and a row, count or lens that
  is checked, pressed or open.

### Status tones

Each tone has a dark-on-light value for the light work area and a light-on-dark value for the shell and the dark
theme: good (`good` / `shell-good`), review (`review` / `shell-review`), failed (`failed` / `shell-failed`), active
(`active` / `shell-active`), neutral (`neutral` / `shell-neutral`). The dark theme's work-area tones equal the shell
tones.

### Named Rules

**The Navy Shell Rule.** The top bar and the systems panel are navy in both themes. Only the work area changes with
the theme.

**The Yellow Once Rule.** Yellow appears on the open system's marker and in the emblem. It never colours text, a
status, a button or a border.

**The Red Means Failure Rule.** The failed tone marks a failure and nothing else. A destructive action is named by
its label and reviewed as a plan, not coloured red.

**The Tone Pair Rule.** A status tone on the shell uses its shell value. The same status in the light work area uses
its dark value. Never place a light-theme tone on navy.

## Typography

**Display Font:** Chakra Petch 700 (with Arial Narrow, Arial)
**Body Font:** Stage Sans 400 and 600 (with IBM Plex Sans, Arial)
**Label/Mono Font:** Stage Mono 400 (with IBM Plex Mono, Courier New)

**Character:** A squared, wide display face names things. A quiet sans runs the interface. A mono face carries
everything the Operator might compare or copy. All three are served from `crates/ui/assets/fonts/`; nothing loads
from another origin.

### Hierarchy

- **Display** (700, 28px, 34px): the system's name and each page's title. One per screen.
- **Headline** (700, 17px, 24px): the title of a pane and of the settings column. The panel's own title is 18px.
- **Title** (700, 16px, 20px): a system's name in a cell. A stage's name uses the same face at 15px.
- **Body** (400, 14px, 20px): the default. Weight 600 for buttons, navigation, and the open row's name.
- **Secondary** (400, 13px, 18px): facts under a title, summaries, table heads at 600, small buttons, status marks
  at 600.
- **Label** (600, 12px, 16px): group heads in the settings column and the list view, and a stage's top line.
- **Figure** (mono 400, 22px, 28px, -0.02em): the one figure in each stage. It drops to 16px for a long figure and
  below 1100px.
- **Data** (mono 400, 13px or 12px, tabular figures): counts, sizes, paths, file names, revisions, plan numbers,
  and the rail's 10px short codes.

### Named Rules

**The Three Voices Rule.** Chakra Petch names, Stage Sans operates, Stage Mono measures. A count, path, revision or
file name is always mono. A name or title is always the display face. Nothing else is.

**The Two Weights Rule.** Stage Sans is 400 or 600. The display face is 700 only. The mono face is 400 only.
Emphasis comes from weight 600 or from the display face, never from size alone.

## Layout

The page is a column: a 48px top bar, then a shell that fills the rest of the viewport. The shell is a two-column
grid, the systems panel and the main area. The body does not scroll at desktop widths; the panel, the open stage's
list and the settings column each scroll on their own.

- **Systems panel width.** 400px for cells and tiles, 320px for the list, 56px for the collapsed rail. The width
  change runs over 160 ms, ease-out.
- **System screen.** Three rows with a 16px gap inside 16px 20px 20px padding: the head (name, status mark, actions,
  a line of facts), the pipeline, and the work area.
- **Pipeline.** Five equal columns with a 28px gap that holds the arrow. The gap is 20px at 1280px and below.
- **Work area.** The open stage's pane beside a 348px settings column, 16px apart. The column is 300px at 1280px and
  below.
- **Other pages.** No panel. A head with a 28px title, then a list beside a 340px detail column for the open row.
  Profiles uses three columns (240px, the list, 420px). A plan under review takes the full width.
- **Below 1100px.** The body scrolls. The pipeline stays five across with a 6px gap; the arrows, each stage's state
  word and its second fact line are hidden, and the figure is 16px. The work area and the settings stack in one
  column. The live indicator leaves the top bar.

Spacing steps are 2, 4, 6, 8, 10, 12, 16, 20, 24 and 28px. Panes pad 10px 12px. The panel pads 16px. Icon and word
sit 6px apart. Controls in a row sit 8px apart.

Density is fixed, not responsive: table rows 38px, list-view rows 34px, settings rows at least 44px, buttons 32px or
28px, counts 30px, chips 26px.

## Elevation & Depth

The system is flat. There is no shadow anywhere in the build. Depth is tonal and linear: the shell is darker than the
work area, a surface is lighter than its canvas, and a 1px line separates neighbours. A sticky table head and the
settings title stay above their scrolling content by fill alone.

State is shown by fill and line, not lift: hover changes the fill, pressed adds a 2px bottom line, checked uses the
checked fill, and the cursor is the bracket.

### Named Rules

**The Flat Rule.** No shadows, no blur, no glow. A surface that needs to stand apart gets a 1px line or a tonal step.

## Shapes

Two corner values. Cells, tiles, stages, panes and the settings column are square (0px). Controls are barely eased
(2px): buttons, inputs, selects, chips, counts, badges, the status mark and key caps. The only round shape is the
8px live dot.

Borders are 1px. A 2px line is reserved for state: the bottom edge of a pressed chip, count, view button or lens, the
underline of the current page, the focus ring, and the strokes of the bracket cursor. A dashed 1px border means
"nothing here yet": a stage that is off, and the meter of a system with no counts.

Icons are 16px line drawings on a 24 unit grid with a 1.75 stroke, round caps and joins, drawn in the current colour
and inlined as SVG.

### Named Rules

**The Square Cell Rule.** Anything the cursor can bracket is square. Only controls take the 2px corner.

**The Pressed Underline Rule.** A pressed or current control shows a 2px bottom line in the cursor colour (sky on
the shell, `cursor` in the work area) together with a fill change. It never relies on the fill alone.

## Components

### Corner-bracket cursor

The one cursor shape. Four L-shaped corners, each two 2px strokes, drawn outside the element's border by a
pseudo-element so the layout never moves. It is not a full outline.

- **On the open system** (sky): arm 10px and offset 6px on a cell, 8px and 5px on a tile, 6px and 4px on a rail mark,
  7px and inset to the row's edge in the list. The cell's own border also turns cobalt.
- **On the open stage** (`cursor`: action blue in the light theme, sky in the dark theme): arm 12px, offset 7px. The
  stage's border takes the same colour.
- **Behaviour.** Choosing a cell moves the brackets and swaps the pipeline. Changing the panel's view or collapsing it
  keeps the brackets on the same system and scrolls it into view. Each region draws one bracket
  element and moves it onto its target over 160ms, ease-out; it follows its target when the layout changes.

Keyboard focus is a separate signal: a 2px outline, offset 3px, in the cursor colour (sky on the shell).

### Systems panel

A navy column listing every system, ordered with what waits on the Operator first. Its head holds the title, a mono
count, a three-button view switch and the collapse button. Under it are a filter field and status chips with counts.
A foot line names the `[` key and opens a key of the statuses shown, the brackets and the meter.

One button per system, drawn four ways from the same content (status mark, maker, name, short code, meter, counts):

- **Cells.** Two columns, 16px gap, at least 148px high, 12px padding. Shows the status mark with its word, the maker
  at 12px, the name in the display face at 16px, a 10-segment meter, and the three counts in mono.
- **Tiles.** Five columns, 8px gap, 68px high. Shows the status icon, the name in Stage Sans 600 at 11px on at most
  two lines, and an 8-segment meter. This is the default view above 12 systems. Five columns at 8px let 40 systems fit
  the panel at 1440 x 900 without scrolling, which four columns at 12px can't; `tools/screenshots/shoot.py` asserts
  it.
- **List.** Rows 34px high under group heads by status (waiting, running, not started, verified), each head with a
  mono count. A row is the status icon, the name at 13px, and a 6-segment meter 64px wide. The open row is weight 600
  on a deck fill.
- **Rail.** The panel collapsed to 56px: marks 38px high, 8px apart, each the status icon over a mono short code of
  up to four characters. The brackets stay on the open system.

A cell is deck at rest with a cell-line border, deck-raised on hover. Each button's label and tooltip state the name,
the status and the counts in words, so the tiles, list and rail lose no information.

Arrow keys move through the panel in its grid order. Alt with Up or Down steps to the next system from anywhere.

### Segmented meter

A row of small boxes showing how a system's games split into complete, incomplete and missing. It is told apart by
fill pattern, not colour alone:

- **Complete:** filled cobalt.
- **Incomplete:** a 135 degree hatch in the shell's review tone, with a border in the same tone.
- **Missing:** hollow, with a shell-dim border.
- **No counts yet:** every segment hollow with a dashed shell-line border.

Segments are 10px high with a 3px gap on cells, and 6px high with a 2px gap on tiles and list rows. Every count above
zero gets at least one segment. The meter is decorative to assistive technology; the counts are in the button's label.

A second meter of ten 6 by 10px segments in the active tone shows a running job's progress, with its percentage as
the label.

### Pipeline of five stages

Five buttons in a row: Source, Audit, Repair, Select, Build. Each is a white, square block with a 1px line, at least
112px high, holding:

- a top line: the stage number in mono, the name in the display face at 15px, and at the right a state as icon plus
  word;
- one figure in mono at 22px;
- a first fact at 13px, weight 600, and a second at 13px in dim.

A 1px line with a small arrowhead in the control colour joins each stage to the next. The open stage carries the
bracket cursor. A stage that waits on the Operator sets its first fact in the review tone. A stage that does not
apply has no fill and a dashed border. Hover changes the fill over 120 ms.

The row is a tab list: one stage is open at a time, arrow keys move between stages, and the page opens on the stage
that waits.

### Settings column

A surface beside the open stage titled "Settings for this system". It is always open and has no folds. Its title
stays at the top while the rows scroll.

- **Groups:** a 12px, weight 600, dim head for each group, in pipeline order, with rare and destructive actions last
  and still in view.
- **Row:** a label at left and its control at right, at least 44px high, 7px 12px padding, a 1px line above. An
  optional 12px note in dim spans the row beneath and says what the setting changes.
- **Controls:** 16px checkboxes, 28px selects up to 190px wide, small buttons. A select names the default in its
  first option.

The same surface, with a definition list in place of rows, is the detail column for the open row on other pages.

### Status mark

A status is always a 16px icon and a word.

- **Inline** (in tables, cells, counts, stage states): the icon in the status tone, then the word 6px after it in the
  text colour, or dim inside a stage.
- **Boxed** (beside the system's name): the same pair inside a 1px border in the tone colour, 2px corners, 2px 8px
  padding, 13px at weight 600. The border and icon take the tone. The word stays in the text colour.

Within one list, two statuses of one tone carry different icons. A system's status is a shield for verified, a
wrench for an open repair, a triangle for needs review, a clock for stale, a question mark for on claims, a crossed
square for a failure, a spinner for running, and a circle with a bar for not started.

### Counts row

A row of counts at the top of a list, each an icon, a word and a mono number in a 30px box with a 1px line and a 2px
bottom line. A count that filters is a button: pressing it fills it with the checked colour and turns its bottom line
to the cursor colour. Filters, selects and the list's text filter (240px, pushed to the right) share the row. In a
plan, each count is followed by a select that applies one choice to every item of that kind.

The panel's status chips are the same idea on the shell: 26px, shell-line border, deck fill and a sky bottom line
when pressed.

### Managed list

A table of things the Operator owns, acted on where it is listed.

- **Table:** a sticky head on the subtle fill at 13px weight 600; rows 38px with a 1px line above; hover fill under
  the pointer; numbers right-aligned in mono; names and paths in mono.
- **Checkbox column:** 36px wide, first. The head's checkbox checks every row. A checked row takes the checked fill.
  The open row, whose detail shows in the side column, also takes the checked fill, with its name at weight 600.
- **Selection bar:** a bar at least 44px high above the table. With nothing checked it says in dim what checking
  rows allows. With rows checked it takes the checked fill and shows the number selected at weight 600, a dim summary
  of what they add up to, the actions those rows can take as small buttons, and a quiet "Clear" at the right. An
  action that cannot apply is disabled and says why in its tooltip.
- **Actions open a plan.** A label that ends in an ellipsis opens a plan to review. Nothing acts at once.

### Plan and approve bar

A plan is a pane: a head with the plan's title and a one-line summary of what it does, an optional counts row, the
approve bar, then the table of items with a choice per row and an outcome column.

The approve bar sits on the subtle fill directly above the items. It holds the one primary button, whose label counts
what it will do ("Approve and make 7 changes"), then a plain button to plan again or cancel, then a 13px dim sentence
stating what happens and what cannot be undone. After approval the bar shows a good-tone check, "All N done." in the
text colour, and what follows. Each row's outcome column then shows a status mark.

### Buttons

- **Shape:** 2px corners, 32px high, 0 12px padding, weight 600. Small: 28px high, 0 10px, 13px.
- **Default:** surface fill, 1px control border, text colour. Hover: the hover fill over 120 ms.
- **Primary:** action fill with white text. Hover: the action hover fill. One per screen or plan.
- **Quiet:** no border or fill, action-coloured text.
- **Disabled:** half opacity with a not-allowed pointer, and a tooltip that says why.
- **Icon button:** 32px square with a 1px border. On the shell its border is shell-line and it fills deck-raised on
  hover.

### Inputs and switches

- **Field and select:** surface fill, 1px control border, 2px corners, 32px high (28px inside a row). On the shell:
  deck fill, shell-line border.
- **View switch and lens:** joined buttons in one 1px border. The pressed one takes a fill and the 2px bottom line.
- **Focus:** the 2px outline described under the cursor.

### Navigation

A 48px navy bar: the emblem and name in the display face at 17px, six page links at weight 600 in shell-dim, a live
indicator and the theme button. The current page is white with a 2px sky line along the bar's bottom edge. A page
with waiting work carries a mono count in a sky-bordered badge.

### Emblem and lockups

The emblem is a 3 x 3 grid of square cells on a rounded plaque. The centre cell is the chosen one: yellow, inside four
sky corner brackets. The other eight are cobalt. The cursor in the workbench is the same shape as the cursor in the
mark.

| File in `crates/ui/assets/` | Use |
| --- | --- |
| `stage-select-emblem.svg` | The emblem, 48px and larger, on a light ground |
| `stage-select-emblem-small.svg` | 16 to 32px: no brackets, larger cells. The favicon and the top bar |
| `stage-select-logo.svg` | Primary lockup: emblem beside STAGE over SELECT |
| `stage-select-logo-line.svg` | One-line lockup, where height is short |
| `...-on-dark.svg` of each | The same on a dark ground: the plaque is deck navy and the lettering white |

- Every file is a vector master written by `make-artwork.py`. Change the script and run it; never edit an SVG by
  hand. Export a PNG at a whole multiple of 48px when a raster is needed.
- The plaque is part of the emblem, so there is no reversed version. On a navy ground use the `-on-dark` files.
- The emblem's colours are fixed. Never recolour a cell to show a status.
- Keep a lockup's emblem and lettering together and in proportion, with one cell's width clear around it. Use the
  primary lockup at 160px wide or more; below that, use the emblem alone with the name in the display face.
- The lettering is artwork: one stroke weight, square corners, leaning 10 degrees forward. Never retype it in a font
  or abbreviate the name into a competing mark.
- No glow, gradient, extrusion, texture or distortion.

## Do's and Don'ts

### Do:

- **Do** use the corner bracket only for the open system and the open stage, in sky on the shell and in the `cursor`
  colour in the work area.
- **Do** keep the top bar and systems panel navy in both themes.
- **Do** pair every status with its icon and its word, and give two statuses of one tone in one list different icons.
- **Do** set every count, size, path, revision and file name in Stage Mono with tabular figures.
- **Do** keep each system's settings in view beside the open stage, one row per setting, with no folds.
- **Do** show a pressed or current control with a 2px bottom line as well as a fill.
- **Do** put the approve bar directly above the items it approves, with a primary label that counts the changes.
- **Do** lay Settings out as groups, the open group's settings, and a pane for the setting in hand that says what
  changing it does and lists the systems that differ. Never add a second page of settings.
- **Do** show, on every setting backed by a default, whether it is the Operator's default or differs from it, with a
  reset beside one that differs.
- **Do** give each system an authored short code for the rail; never derive one from its name.
- **Do** name a destructive action in words and route it through a plan; never colour it red.
- **Do** build a list of owned things as a managed list: a checkbox column and a selection bar that names what the
  checked rows can do.
- **Do** keep corners at 0px for cells, stages and panes and 2px for controls.
- **Do** keep motion to 120 or 160 ms, ease-out, and remove it under reduced motion.

### Don't:

- **Don't** use pixel lettering. The READY lettering of the earlier identity is retired; a finished build says so in
  words.
- **Don't** add shadows, blur, glow or decorative gradients. The hatch in the meter is the only gradient, and it is a
  pattern that carries meaning.
- **Don't** use yellow anywhere but the open system's marker and the emblem.
- **Don't** use the failed tone for anything that is not a failure.
- **Don't** tell two states apart by colour alone, in a status, a meter or a pressed control.
- **Don't** draw a second cursor shape, such as a full outline, a filled highlight or a side bar, for the open system
  or stage.
- **Don't** fold a setting, or repeat a list on a second tab.
- **Don't** use a confirm dialog for an action that changes files. Open a plan to review.
- **Don't** put a light-theme status tone on the navy shell, or a shell tone on a white surface.
- **Don't** load a font, icon or script from another origin.
- **Don't** take a character, sprite, layout, lettering or exact palette from a published work.
