"""Screenshots of workbench screens over a synthetic store, in both themes and at two widths, for a PR.

Not a CI gate. Needs cargo-leptos, the wasm32-unknown-unknown target, Playwright for Python, and what
tools/clone-lists/fetch needs (curl, tar, sha256sum). Run it from the repository's root:

    python3 -m venv .venv && .venv/bin/pip install playwright && .venv/bin/playwright install chromium
    .venv/bin/python tools/screenshots/shoot.py                       # this tree, as "after"
    .venv/bin/python tools/screenshots/shoot.py --ref main            # main, as "main"
    .venv/bin/python tools/screenshots/shoot.py --screens systems,activity --label after
    .venv/bin/python tools/screenshots/shoot.py --route 'kept=/activity/kept' --screens kept
    .venv/bin/python tools/screenshots/shoot.py --list                # the screens it knows, and stops

It builds the workbench and the Service with `cargo leptos build --release` (with `--ref`, from that git ref checked
out in a temporary git worktree, which it removes once built), runs the Service on a loopback port with a scratch
store and a dev identity, seeds the store through the Service's API, and captures each screen in the light and dark
themes at 1440px and 1000px wide, full page, to target/screenshots/<label>/<screen>-<theme>-<width>.png. The label is
"after" for this tree and the ref's name for `--ref`, so `--ref main` and a plain run give a before/after pair over
the same seed. It stops the Service when done. It reports any request the workbench sends to another origin, which
should be none, and then exits non-zero. Each screenshot shows the scratch folder's path as /srv/stage-select, so
it shows no local path.

The seed is synthetic: DATs written here in Logiqx XML with invented game titles, and source set folders of ZIPs whose
checksums match them. It never reads a real DAT, a ROM or the Host. It seeds, all under
target/screenshots/.work/<label>/:

- roots: `sets` (read-only, but repairs may write to the Game Boy source set), `play` (writable) and `drop` (ingest);
- four DATs and four source sets: Atari - 2600, complete; Nintendo - Game Boy, with a misnamed file, two missing
  games, one a parent whose clone it holds, a file of wrong content and an unknown file, given a full audit and a
  repair proposal; Sega - Mega Drive - Genesis, missing two games, holding one of a two-ROM game's ROMs, so that game
  is incomplete, and an unknown file, so it needs review; NEC - PC Engine - TurboGrafx-16, audited once, then its
  folder removed and audited again, so Activity lists a failed job;
- a selection profile, Everyday, with a selection of the Atari and the Game Boy source sets, and a choice for a game
  group the Atari DAT lacks, so the Atari selection has a stale choice;
- a second selection profile, Handheld, with a selection of the Game Boy source set and the library folder
  play/game-boy-handheld, never planned, so the Game Boy's folders use two profiles;
- four library folders: play/atari-2600, its plan approved and built, then one built file changed and
  a stray file added and the folder checked, so its drift tab has drift; play/game-boy, its plan waiting for
  approval; play/game-boy-built, built, so its overview lists the games its source set lacks; and
  play/atari-2600-cleanup, built, then given a stray file and checked, and a cleanup planned that sets the stray file
  aside, so its plan tab shows a cleanup plan;
- the ingest folder `drop`, scanned, holding a file that a source set is missing and one nobody knows, and the ingest
  folder `downloads`, scanned, holding one more file nobody knows, so the Ingest page lists the items of two folders;
- the root `additions`, of kind additions, with one Game Boy addition added from `drop` through an approved plan;
- kept files: play/atari-2600-spare, built, then two strays set aside from it by an approved cleanup, with a plan to
  delete them waiting for approval; and a file discarded from `drop` through an approved plan, with a plan to
  restore it waiting for approval;
- removed games: play/atari-2600-removed, built, then one game set aside through an approved plan, so its overview
  lists it, and a plan to delete another waiting for approval;
- a folder deletion: play/atari-2600-old, built, then given a file Stage Select didn't write, with a plan to delete
  the folder waiting for approval.
- single copy: on for Atari - Atari 5200 alone, with a selection profile, Once, and two library folders,
  play/atari-5200 and play/atari-5200-too, neither chosen to hold its games, so play/atari-5200's plan, waiting for
  approval, places nothing and says why above Approve (the library-single-copy screen).

- 36 more source sets, each of a DAT the platform table lists (so each has a short code) with three invented games,
  every third audited, so the systems panel holds 40 systems;
- two disc DATs from Redump, each game a track and its cue sheet: Test - Disc Console, with a cue pack imported, and
  Test - CD Player, with none, so the DATs screen's Cue packs view lists it as needing one, and two revisions, so its
  older one can be deleted, as no source set uses it.

It doesn't seed curation, RomM, notifications, a stale library folder, a
DAT fetch, kept files from an approved repair, or a running or interrupted job. The activity-running
screen shows a running job all the same: the page itself hands the newest job's state and progress to its live
stream, and the Service never sees it. activity-running-detail does the same for the newest job that names a DAT
revision, opens its detail, hands its stream 20 progress events, and asserts the detail follows them and that naming
its DAT revision requested `/dats` no time, however often the detail redrew. activity-catalogue hands its stream a
failed job naming the CD Player DAT's older revision, deletes that revision as Delete older revisions… does, and
asserts the job's detail says the revision is no longer in the store, though no job ran; imports it again through
Import a DAT, and asserts the detail names it again; then makes `/dats` fail once, and asserts the detail falls back
and names the revision again once `/dats` answers. A step the Service
refuses (as an older ref may) is reported and skipped, and so is any screen whose route needs what it would have
made.

Twelve screens aren't a route alone. library-remove checks two of play/atari-2600-removed's built files and opens
the drawer that removes their games, with Delete chosen. library-delete opens play/atari-2600-old's lifecycle fold
and asks to delete the folder. root-register and source-set-register open the Register drawer of Roots and of
the systems panel's header (+), the latter with "Only some regions" chosen, and capture the drawer whole; root-edit
opens the root sets' row and its Edit drawer, and system-settings captures a system's settings column whole. Three are captured at 1440px
only. row-states checks the DATs list's fourth row, then
opens, checks, puts the keyboard cursor on and hovers its second row, and captures the list and its detail. It fails
the run if its cursor row's brackets (their computed background-image) are missing while the grid has keyboard
focus. systems-filtered presses the systems panel's
"Waiting on you" chip. systems-landing opens /systems alone and asserts it lands on the panel's first system, on a
stage as a system's page opens, or, with --empty, that it stays and offers Register. systems-landing-filtered presses
the panel's last status chip, chooses Systems in the top bar, and asserts it lands on the first system that chip
leaves, not the first of all. systems-rail-end opens the panel's last system and collapses it, and asserts the open
system's mark shows in the rail; systems-keys-in-dialog opens Change DAT from the settings column, presses Alt+Down and [ in its dropdown, and
asserts the system stays open and the panel shown. audit-entry opens the Game Boy audit's first matched entry and
asserts its detail says what it counts towards and how many other games list an identical ROM, looked up as it opens. systems-cells, systems-list and systems-rail set the panel's view, or collapse it, in local
storage before capturing; every other screen clears those keys, so the panel picks tiles for 40 systems. messages sets every Repack item of the repair plan to Leave, a draft that changes nothing in the store, and
captures the page down to that notice. folder-picker opens the source set form's folder picker in the root `sets`.
kept-across checks every row of Activity's kept files, of play/atari-2600-spare and `drop`, chooses Delete…, and
asserts the review shows files of two places, one line for each place's plan, and Approve above the files saying a
deleted kept file is gone for good. It plans those deletions in the scratch store, once per theme and width.
kept-restore-across chooses Restore… instead, and asserts Approve above the files saying nothing is overwritten,
the ingest folder's line saying what a restore does there, and the library folder's listed apart with "Plan the
cleanup". It plans the ingest folder's restore in the scratch store, and approves nothing.

Layout assertions run on the systems, Profiles and kept-files screens (LAYOUT_SCREENS) in each theme and width, and
the run prints each as PASS or FAIL and exits non-zero if any fails: no horizontal page scroll at 1440 and 1000 wide,
and, at 1440 x 900, the panel opening in tiles with at least 40 systems, neither it nor the page scrolling vertically.
On the Profiles screens (profile, profile-system, which opens the editor scoped to the Game Boy's system, and
new-profile): the profiles, the editor and the preview side by side at 1440, the profiles 240px and the preview 420px
wide, and stacked below 1100px; and the editor's scope the one the URL names. On Activity's kept files (activity-kept,
activity-kept-place) they assert the selection bar sits above the rows saying what checking allows, and that deleting
every kept file of a place is refused until one place is chosen; kept-deletion-old-link and kept-restore-old-link
assert a saved link to a library folder's own deletion review, or to an ingest folder's own restore review, lands on
that review in Activity; kept-restore asserts the restore's review puts Approve above the files and says what a
restore does for the ingest folder; source-set-kept asserts a source set's own kept files are a link into Activity,
with no list of its own; and ingest-kept asserts a saved link to an ingest folder's kept tab opens Activity's kept files
filtered to it. On the system page (the system-* screens and
the old source-set ones), the pipeline shows five stages with the path's stage the one selected and no `tab` left in
the query, each lands on the stage LANDS_ON names (an old `?tab=` link redirects to its stage), system-audit-failed
says what failed and offers "Audit again", system-audit-no-game lists the entries of no game, and
system-audit-unmatched (the Unmatched finding filter) lists the unmatched entries of no game beside the games;
system-keys opens stages by Enter and Space from the pipeline and asserts the focus stays on the stage opened. On every
system screen the settings column sits beside the stage, 348px wide, at 1440, and under it at 1000, with nothing in it
cut off. system-settings gives the Game Boy's DAT a second source set in the page's own reading of /source-sets (the
store is untouched) and asserts the column's storage override names it, its storage settings say how they compare
with your default, and change DAT, set aside and unregister are named in words, in view and coloured as any button.
The Select stage's screens assert its counts for chosen, unresolved and left out, its game groups with both exports on
their bar, and its head's links (system-select, one profile, no picker); the picker offering both of the Game Boy's
profiles with the URL's open (system-select-profiles); and, for a system with no library folder, the empty state
offering a new folder and a preview (system-select-none).
On the DATs screen (dats, dats-cue-packs,
dats-fetching, dats-delete-refused, dats-deletion, cue-removal): dats-fetching asserts an old link to the Fetching tab
opens the Revisions list; dats-delete-refused checks the Game Boy DAT and asserts the bar refuses Delete the DAT…,
naming its source set; dats-deletion checks Test - CD Player, chooses Delete older revisions… and asserts Approve
sits above the revisions saying it deletes 1 DAT revision and what can't be undone; cue-removal downloads the kept cue
pack from its route, checks every Cue packs row, chooses Remove… and asserts the review removes the pack and refuses
the DAT that needs one; dats-revision-link opens a revision by its SHA-256 and asserts its DAT's row opens showing it.
None of them approves.
system-repair asserts the plan's per-item choice shows without scrolling sideways at 1440 with the systems panel open,
and its columns read kind, your choice, current → proposed, why, outcome; system-repair-none (the Mega Drive source set,
no repair proposed) says why no repair is open and offers to propose one; and system-repair-read-only (the PC Engine
source set, which Stage Select may not change) says so, points to that setting in the settings column and offers no
proposal.
On the Build stage (system-build, system-build-empty, and the library-* screens, which are old
`/libraries/<id>?tab=…` links): an old link lands on its system's Build stage with its folder open (`folder=<id>`, no
`tab`), the open folder shows its plan, drift, builds and built files without leaving the stage and names its
selection profile with a link to the Select stage with that profile chosen, an old tab's part is scrolled into view
and its `part` dropped, a system with no library folder says so and offers New library folder, `/libraries` lands on
the systems and `/libraries/new` on the Build stage's New library folder drawer. On every screen it measures, yellow
appears only on the open system's marker and the emblem: no other visible element or pseudo-element draws in it, and
the only image is the emblem.
On the Settings page (settings, settings-source-sets, settings-jobs, settings-fetching, settings-ingest, settings-romm,
settings-notifications, settings-permissions, settings-override, and the old paths storage, operations,
operations-calibration, operations-fetching, unregistered, about and roots): each lands on the group and setting
SETTINGS_LANDS_ON names, its group current in the nav (an old path redirects there), with three columns at 1440, the
groups 240px and the setting pane 340px, stacked at 1000; every group's glance has loaded and the pane says what
changing the setting does. settings-romm and settings-notifications assert the token, webhook URL and secret fields
are empty, and settings-romm's pane shows the connection and RomM's platforms. settings-override gives the Game Boy's
DAT its own source set format in the page's own reading of /storage-policy (the store is untouched), asserts the pane
lists it with its source set, resets it, asserts "1 unsaved change" and discards.
On Ingest, ingest lists the items of both
ingest folders in one list and ingest-folder only drop's; additions asserts the selection bar sits above the additions;
ingest-old-link and additions-old-link assert a saved link to an ingest folder's plan, and to the additions, land on
the Ingest page, and system-additions-old-view a source set's old additions view on the Additions lens filtered to
its DAT; additions-retire checks every addition, chooses Retire… and asserts the review leads with what it
does and puts Approve above the additions, approving nothing. Later slices add theirs to LAYOUT_SCREENS and `layout`.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
import zlib
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target" / "screenshots"
WORK = OUT / ".work"

# A label or screen name: one path component, so it names a file or folder inside its parent and nowhere else. No
# leading dot, so a label can't name the tool's own work and cache folders either.
NAME = re.compile(r"[A-Za-z0-9_-][A-Za-z0-9._-]*")

THEMES = ["light", "dark"]
WIDTHS = [1440, 1000]
HEIGHT = 900

# Each screen's route; `{…}` names what the seed made, and a screen whose name the seed didn't make is skipped. A
# screen in RUNNING also shows a job running (see RUN).
SCREENS = {
    "home": "/",
    "systems": "/systems/{findings_set}",
    "systems-cells": "/systems/{findings_set}",
    "systems-list": "/systems/{findings_set}",
    "systems-rail": "/systems/{findings_set}",
    "systems-filtered": "/systems/{findings_set}",
    "systems-rail-end": "/systems/{findings_set}",
    "systems-keys-in-dialog": "/systems/{findings_set}",
    "systems-landing": "/systems",
    "systems-landing-filtered": "/systems/{findings_set}",
    "old-source-set-link": "/source-sets/{findings_set}?tab=repair",
    "source-set": "/systems/{findings_set}",
    "source-set-repair": "/systems/{findings_set}?tab=repair",
    "system-source": "/systems/{findings_set}/source",
    "system-audit": "/systems/{findings_set}/audit",
    "system-audit-no-game": "/systems/{findings_set}/audit?status=none",
    "system-audit-unmatched": "/systems/{findings_set}/audit?finding=unmatched",
    "system-keys": "/systems/{findings_set}/audit",
    "system-audit-failed": "/systems/{failed_set}/audit",
    "system-repair": "/systems/{findings_set}/repair",
    "system-repair-none": "/systems/{incomplete_set}/repair",
    "system-repair-read-only": "/systems/{failed_set}/repair",
    "system-select": "/systems/{selected_set}/select",
    "system-select-profiles": "/systems/{handheld_set}/select?profile=Handheld",
    "system-select-none": "/systems/{no_folder_set}/select",
    "system-build": "/systems/{selected_set}/build",
    "dats": "/dats",
    "audit": "/audits/{audit}",
    "audit-entry": "/audits/{audit}?finding=matched",
    "profiles": "/profiles",
    "profile": "/profiles/Everyday",
    "profile-system": "/profiles/Everyday?system={findings_set}",
    "new-profile": "/new-profile",
    "selection": "/selections/{selection}",
    "libraries": "/libraries",
    "library-new": "/libraries/new?source_set={selected_set}",
    "system-build-empty": "/systems/{incomplete_set}/build",
    "library": "/libraries/{library}",
    "library-plan": "/libraries/{library}?tab=plan",
    "library-no-source": "/libraries/{no_source_library}",
    "library-pending-plan": "/libraries/{pending_library}?tab=plan",
    "library-single-copy": "/libraries/{single_copy_library}?tab=plan",
    "library-drift": "/libraries/{library}?tab=drift",
    "library-kept": "/libraries/{kept_library}?tab=kept",
    "kept-deletion": "/activity/kept?deleting=library-folder-{kept_deletion}",
    "kept-deletion-old-link": "/libraries/{kept_library}?tab=kept&kept-deletion={kept_deletion}",
    "library-cleanup": "/libraries/{cleanup_library}?tab=plan",
    "library-removed": "/libraries/{removed_library}",
    "library-removal-plan": "/libraries/{removed_library}?tab=plan",
    "library-remove": "/libraries/{removed_library}",
    "library-folder-deletion": "/libraries/{deleting_library}?tab=plan",
    "library-delete": "/libraries/{deleting_library}",
    "build": "/builds/{build}",
    "additions": "/ingest?tab=additions",
    "additions-old-link": "/additions",
    "additions-retire": "/ingest?tab=additions",
    "source-set-additions": "/systems/{additions_set}/source",
    "system-additions-old-view": "/systems/{additions_set}/source?view=additions",
    "ingest": "/ingest",
    "ingest-folder": "/ingest?folder=drop",
    "ingest-old-link": "/ingest/drop?tab=plan&plan={addition_plan}",
    "ingest-kept": "/ingest/drop?tab=kept",
    "kept-restore": "/activity/kept?restoring=ingest-folder-{ingest_restore}",
    "kept-restore-old-link": "/ingest/drop?tab=kept&kept-restore={ingest_restore}",
    "source-set-kept": "/systems/{findings_set}?tab=kept",
    "ingest-plan": "/ingest/drop?tab=plan",
    "ingest-addition-plan": "/ingest/drop?tab=plan&plan={addition_plan}",
    "source-set-no-repair": "/systems/{incomplete_set}?tab=repair",
    "activity": "/activity",
    "activity-kept": "/activity/kept",
    "activity-kept-place": "/activity/kept?place=library-folder:{kept_library}",
    "kept-across": "/activity/kept",
    "kept-restore-across": "/activity/kept",
    "activity-running": "/activity",
    "activity-running-detail": "/activity",
    "activity-catalogue": "/activity",
    "welcome": "/welcome",
    "settings": "/settings",
    "roots": "/settings/roots",
    "storage": "/settings/storage",
    "settings-source-sets": "/settings/source-sets",
    "settings-jobs": "/settings/jobs?setting=ceilings",
    "settings-fetching": "/settings/fetching-dats",
    "settings-ingest": "/settings/ingest-folders",
    "settings-romm": "/settings/romm?setting=romm-token",
    "settings-notifications": "/settings/notifications?setting=webhook-url",
    "settings-permissions": "/settings/roots?setting=permission-policy",
    "settings-override": "/settings/storage?setting=source-set-format",
    "operations": "/settings/operations",
    "operations-calibration": "/settings/operations?tab=calibration",
    "operations-fetching": "/settings/operations#fetching",
    "unregistered": "/settings/unregistered",
    "about": "/settings/about",
    "row-states": "/dats",
    "dats-cue-packs": "/dats?tab=cue-packs",
    "dats-fetching": "/dats?tab=fetching",
    "dats-delete-refused": "/dats",
    "dats-deletion": "/dats",
    "cue-removal": "/dats?tab=cue-packs",
    "dats-revision-link": "/dats",
    "messages": "/systems/{findings_set}?tab=repair",
    "root-register": "/settings/roots",
    "root-edit": "/settings/roots?row=sets",
    "source-set-register": "/systems/{findings_set}",
    "folder-picker": "/systems/{findings_set}",
    "system-settings": "/systems/{findings_set}/source",
}

# Screens that need the systems panel in a view other than the one it picks: local storage keys the screen sets before
# it is captured. Every other screen has these keys cleared, so the panel picks its own view: tiles, above 12 systems.
PANEL_KEYS = ("stage-select.systems.view", "stage-select.systems.collapsed")
STORAGE = {
    "systems-cells": {"stage-select.systems.view": "cells"},
    "systems-list": {"stage-select.systems.view": "list"},
    "systems-rail": {"stage-select.systems.collapsed": "true"},
}

# Sets the panel's keys to `want`, clearing the rest of them; true when that changed anything, so the page reloads.
SET_STORAGE = """
([keys, want]) => {
  let changed = false;
  for (const k of keys) {
    const v = want[k] ?? null;
    if (localStorage.getItem(k) !== v) {
      if (v === null) localStorage.removeItem(k); else localStorage.setItem(k, v);
      changed = true;
    }
  }
  return changed;
}
"""


# What the layout assertions measure: the page's horizontal scroll, and the systems panel's view and scroll.
MEASURE = """
() => {
  const doc = document.documentElement;
  const panel = document.querySelector('.systems-panel');
  const body = panel?.querySelector('.panel-body');
  return {
    pageScrollWidth: doc.scrollWidth, pageClientWidth: doc.clientWidth,
    panelClass: panel?.className ?? null,
    systems: body ? body.querySelectorAll('a.sys').length : 0,
    pageScrollHeight: doc.scrollHeight, pageClientHeight: doc.clientHeight,
    bodyScrollHeight: body?.scrollHeight ?? 0, bodyClientHeight: body?.clientHeight ?? 0,
    // How far down the body its last system ends, with its bottom padding: what it needs, however tall it is.
    bodyNeeds: body ? Math.ceil(Math.max(0, ...[...body.querySelectorAll('a.sys')].map(
      (a) => a.getBoundingClientRect().bottom)) - body.getBoundingClientRect().top + body.scrollTop
      + parseFloat(getComputedStyle(body).paddingBottom)) : 0,
  };
}
"""

# Where the Profiles page's columns are: the profiles, the editor and the preview, and the editor's scope.
PROFILES_MEASURE = """
() => {
  const box = (sel) => {
    const e = document.querySelector(sel);
    if (!e) return null;
    const r = e.getBoundingClientRect();
    return {left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width};
  };
  return {
    list: box('.profiles-work .plist'), editor: box('.profiles-work .profile-editor'),
    preview: box('.profiles-work .profile-preview'),
    scope: document.querySelector('#scope')?.value ?? null,
  };
}
"""

# The screens the layout assertions measure. Later slices add theirs.
LAYOUT_SCREENS = {"activity-running-detail", "activity-catalogue", "systems", "systems-cells", "systems-list", "systems-rail", "systems-filtered", "systems-landing",
                  "systems-landing-filtered", "source-set", "old-source-set-link", "systems-rail-end", "systems-keys-in-dialog",
                  "profile", "profile-system", "new-profile",
                  "activity-kept", "activity-kept-place", "kept-across", "kept-deletion", "library-kept",
                  "kept-deletion-old-link", "kept-restore", "kept-restore-old-link", "kept-restore-across",
                  "ingest-kept",
                  "source-set-repair", "source-set-kept", "system-source", "system-audit", "system-audit-no-game",
                  "system-audit-failed", "system-repair", "system-repair-none", "system-repair-read-only",
                  "system-select", "system-build",
                  "system-audit-unmatched", "system-keys", "system-settings", "audit-entry",
                  "system-select-profiles", "system-select-none",
                  "dats", "dats-cue-packs", "dats-fetching", "dats-delete-refused", "dats-deletion", "cue-removal",
                  "dats-revision-link", "system-build-empty", "libraries", "library-new",
                  "library", "library-plan", "library-no-source", "library-pending-plan", "library-drift",
                  "library-single-copy", "library-cleanup", "library-removed", "library-removal-plan", "library-folder-deletion",
                  "settings", "roots", "storage", "settings-source-sets", "settings-jobs", "settings-fetching",
                  "settings-ingest", "settings-romm", "settings-notifications", "settings-permissions",
                  "settings-override", "operations", "operations-calibration", "operations-fetching", "unregistered",
                  "about",
                  "ingest", "ingest-folder", "ingest-old-link", "additions", "additions-old-link", "additions-retire",
                  "system-additions-old-view"}

# Where each Settings screen lands, as (path, the setting in hand): `/settings` alone on Storage, and each old tab on
# the group that holds its settings.
SETTINGS_LANDS_ON = {
    "settings": ("/settings/storage", "source-set-format"),
    "roots": ("/settings/roots", "roots"),
    "storage": ("/settings/storage", "source-set-format"),
    "settings-source-sets": ("/settings/source-sets", "check-every"),
    "settings-jobs": ("/settings/jobs", "ceilings"),
    "settings-fetching": ("/settings/fetching-dats", "fetch-redump"),
    "settings-ingest": ("/settings/ingest-folders", "ingest-settle"),
    "settings-romm": ("/settings/romm", "romm-token"),
    "settings-notifications": ("/settings/notifications", "webhook-url"),
    "settings-permissions": ("/settings/roots", "permission-policy"),
    "settings-override": ("/settings/storage", "source-set-format"),
    "operations": ("/settings/jobs", "pace"),
    "operations-calibration": ("/settings/jobs", "calibration"),
    "operations-fetching": ("/settings/fetching-dats", "fetch-redump"),
    "unregistered": ("/settings/roots", "unregistered"),
    "about": ("/settings/about", "about"),
}

# Where the Settings page's three parts are, which group and setting are open, and what the pane and the write-only
# fields show.
SETTINGS_MEASURE = """
() => {
  const box = (sel) => {
    const e = document.querySelector(sel);
    if (!e) return null;
    const r = e.getBoundingClientRect();
    return {left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width};
  };
  const pane = document.querySelector('.settings-page .setting-pane');
  const current = document.querySelector('.settings-page .set.current');
  return {
    groups: box('.settings-page .settings-groups'), group: box('.settings-page .settings-group'),
    pane: box('.settings-page .setting-pane'),
    openGroup: document.querySelector('.settings-groups a[aria-current=page]')?.getAttribute('href') ?? null,
    current: current?.id ?? null,
    paneText: pane?.textContent ?? '',
    glances: [...document.querySelectorAll('.settings-groups a small')].map((s) => s.textContent),
    secrets: [...document.querySelectorAll('.settings-group input[type=password], #set-webhook-url')]
      .map((i) => ({id: i.id, value: i.value, type: i.type})),
    unsaved: document.querySelector('.settings-head .actions .dim')?.textContent ?? '',
  };
}
"""


# The stage each system screen opens, by the path it lands on: an old `?tab=` link redirects to its stage, and a bare
# `/systems/<name>` to the first stage waiting on you, else Audit.
LANDS_ON = {
    "old-source-set-link": "repair",
    "source-set-repair": "repair",
    "source-set-kept": "source",
    "system-source": "source",
    "system-settings": "source",
    "system-audit": "audit",
    "system-audit-no-game": "audit",
    "system-audit-unmatched": "audit",
    "system-audit-failed": "audit",
    "system-repair": "repair",
    "system-repair-none": "repair",
    "system-repair-read-only": "repair",
    "system-select": "select",
    "system-select-profiles": "select",
    "system-select-none": "select",
    "system-build": "build",
    "system-build-empty": "build",
    "library-new": "build",
    "library": "build",
    "library-plan": "build",
    "library-no-source": "build",
    "library-pending-plan": "build",
    "library-single-copy": "build",
    "library-drift": "build",
    "library-cleanup": "build",
    "library-removed": "build",
    "library-removal-plan": "build",
    "library-folder-deletion": "build",
}

# What the seed made, by name, for the assertions that check a screen opened what its route names.
MADE = {}

# The Build stage screens that open a library folder: the seed's name for the folder, and the part an old tab shows.
FOLDER_OPENS = {
    "system-build": (None, None),
    "library": ("library", None),
    "library-plan": ("library", "plan"),
    "library-no-source": ("no_source_library", None),
    "library-pending-plan": ("pending_library", "plan"),
    "library-single-copy": ("single_copy_library", "plan"),
    "library-drift": ("library", "drift"),
    "library-cleanup": ("cleanup_library", "plan"),
    "library-removed": ("removed_library", None),
    "library-removal-plan": ("removed_library", "plan"),
    "library-folder-deletion": ("deleting_library", "plan"),
}

# The Build stage: the folder open and its parts, its link to the Select stage, an old tab's part, and the empty state.
BUILD_MEASURE = """
(part) => {
  const q = new URLSearchParams(location.search);
  const parts = ['folder-plan', 'folder-drift', 'folder-builds', 'folder-files', 'folder-selection', 'folder-romm',
                 'folder-permissions'];
  const section = part ? document.getElementById('folder-' + part) : null;
  const profile = document.querySelector('.open-folder .folder-facts a[href*="/select?profile="]');
  const kept = document.querySelector('.open-folder .folder-facts a[href^="/activity/kept"]');
  const dialogs = [...document.querySelectorAll('[role=dialog]')].filter((d) => d.checkVisibility());
  return {
    path: location.pathname, folder: q.get('folder'), part: q.get('part'), tab: q.get('tab'), isNew: q.get('new'),
    head: document.querySelector('.open-folder .folder-head h3')?.textContent ?? null,
    openRows: document.querySelectorAll('.stage-pane .list-row.open').length,
    sections: parts.filter((id) => document.getElementById(id)),
    profileHref: profile?.getAttribute('href') ?? null, keptHref: kept?.getAttribute('href') ?? null,
    partTop: section ? Math.round(section.getBoundingClientRect().top) : null, viewHeight: innerHeight,
    empty: document.querySelector('.stage-pane .stage-empty')?.textContent ?? '',
    dialogs: dialogs.map((d) => d.getAttribute('aria-label') || d.textContent.trim().slice(0, 40)),
    // The plan's Single copy section, what it says, and whether it sits above Approve.
    singleCopy: (() => {
      const s = document.querySelector('#folder-plan .single-copy');
      const approve = document.querySelector('#folder-plan .plan-approve');
      return s ? {text: s.textContent.replace(/\\s+/g, ' ').trim(),
                  above: !!approve && !!(s.compareDocumentPosition(approve) & Node.DOCUMENT_POSITION_FOLLOWING)}
               : null;
    })(),
  };
}
"""

# Every visible element and pseudo-element that draws in yellow, and every visible image: yellow belongs to the open
# system's marker and the emblem alone (DESIGN.md, "The Yellow Once Rule").
YELLOW = """
() => {
  const yellow = /rgba?\\(248, 208, 56/;
  const props = ['color', 'backgroundColor', 'backgroundImage', 'borderTopColor', 'borderRightColor',
                 'borderBottomColor', 'borderLeftColor', 'outlineColor', 'fill', 'stroke', 'boxShadow',
                 'textDecorationColor'];
  const name = (el, pseudo) => {
    const cls = typeof el.className === 'string' && el.className ? '.' + el.className.trim().split(/\\s+/).join('.') : '';
    return el.tagName.toLowerCase() + cls + (pseudo || '');
  };
  const drawn = (cs) => cs.display !== 'none' && cs.visibility !== 'hidden' && cs.opacity !== '0';
  const found = [];
  let markers = 0;
  for (const el of document.querySelectorAll('body *')) {
    if (!el.checkVisibility()) continue;
    const marker = el.matches('.sys[aria-current="true"] .chosen');
    for (const pseudo of [null, '::before', '::after']) {
      const cs = getComputedStyle(el, pseudo);
      if (pseudo && (cs.content === 'none' || cs.content === 'normal' || !drawn(cs))) continue;
      // A border or outline of no width draws nothing, whatever its colour.
      const hits = props.filter((p) => yellow.test(cs[p] || '')
        && !(p.startsWith('border') && parseFloat(cs[p.replace('Color', 'Width')]) === 0)
        && !(p === 'outlineColor' && (cs.outlineStyle === 'none' || parseFloat(cs.outlineWidth) === 0)));
      if (!hits.length) continue;
      if (marker && !pseudo) markers += 1; else found.push(name(el, pseudo) + ' ' + hits.join(','));
    }
  }
  const images = [...document.images].filter((i) => i.checkVisibility()).map((i) => i.getAttribute('src'));
  return {found: found.slice(0, 5), more: Math.max(0, found.length - 5), markers, images};
}
"""
EMBLEM = "/stage-select-emblem-small.svg"


def yellow_once(page, name, width):
    """Yellow on the open system's marker and the emblem only."""
    y = page.evaluate(YELLOW)
    others = [i for i in y["images"] if i != EMBLEM]
    return [(
        not y["found"] and not others and y["markers"] <= 1,
        f"{name} at {width}: yellow appears only on the open system's marker ({y['markers']}) and the emblem "
        f"(other yellow: {y['found']}{' and ' + str(y['more']) + ' more' if y['more'] else ''}; other images: "
        f"{others})",
    )]


def build_layout(page, name, width):
    """The Build stage's assertions for `name` at `width`."""
    results = []
    if name == "libraries":
        path = urllib.parse.urlsplit(page.url).path
        return [(path == "/systems", f"{name} at {width}: /libraries lands on the systems ({path})")]
    key, part = FOLDER_OPENS.get(name, (None, None))
    b = page.evaluate(BUILD_MEASURE, part)
    if name == "library-new":
        results.append((
            b["isNew"] == "1" and "New library folder" in " ".join(b["dialogs"]),
            f"{name} at {width}: /libraries/new opens the Build stage's New library folder drawer "
            f"(new={b['isNew']!r}, dialogs {b['dialogs']})",
        ))
        return results
    if name == "system-build-empty":
        results.append((
            "No library folder" in b["empty"] and "New library folder" in b["empty"] and not b["head"],
            f"{name} at {width}: with no library folder the stage says so and offers New library folder "
            f"({b['empty'][:80]!r})",
        ))
        return results
    if name not in FOLDER_OPENS:
        return results
    want = str(MADE[key]) if key else None
    results.append((
        b["folder"] is not None and (want is None or b["folder"] == want) and not b["tab"] and b["openRows"] == 1
        and b["head"],
        f"{name} at {width}: the folder {want or 'first'} is open beneath the list (folder={b['folder']!r}, "
        f"tab={b['tab']!r}, {b['openRows']} open row, {b['head']!r})",
    ))
    results.append((
        all(f"folder-{p}" in b["sections"] for p in ("plan", "drift", "builds", "files")),
        f"{name} at {width}: its plan, drift, builds and built files are on the stage ({b['sections']})",
    ))
    results.append((
        (b["profileHref"] or "").startswith(f"{b['path'].rsplit('/', 1)[0]}/select?profile=")
        and (b["keptHref"] or "").startswith("/activity/kept?place=library-folder"),
        f"{name} at {width}: its selection is one link away ({b['profileHref']!r}) and its kept files are a link "
        f"({b['keptHref']!r})",
    ))
    if name == "library-single-copy":
        sc = b["singleCopy"] or {}
        results.append((
            "Single copy places nothing in this plan, which copies 3 games from source set Atari - Atari 5200. You "
            "haven't chosen which of its play library folders holds its games, in its system's settings."
            in sc.get("text", "")
            and sc.get("above"),
            f"{name} at {width}: the plan says single copy places nothing, and why, above Approve "
            f"({sc.get('text', '')[:100]!r}, above={sc.get('above')})",
        ))
    if part:
        results.append((
            b["part"] is None and b["partTop"] is not None and 0 <= b["partTop"] < b["viewHeight"],
            f"{name} at {width}: the old tab's part, {part}, is in view ({b['partTop']}px of {b['viewHeight']}) "
            f"and part dropped ({b['part']!r})",
        ))
    return results

# The system page's pipeline: its stages, the one selected, and the path's stage.
PIPELINE = """
() => {
  const tabs = [...document.querySelectorAll('.pipeline [role=tab]')];
  const open = tabs.filter((t) => t.getAttribute('aria-selected') === 'true').map((t) => t.id);
  const parts = location.pathname.split('/').filter(Boolean);
  return {
    stages: tabs.length, open, pathStage: parts[0] === 'systems' && parts.length > 2 ? parts[2] : null,
    tab: new URLSearchParams(location.search).get('tab'),
    failed: document.querySelector('.stage-pane .message, .stage-pane [role=alert], .stage-pane .stage-empty')
      ?.textContent ?? '',
    noGameRows: [...document.querySelectorAll('.stage-pane [role=grid][aria-label="Entries of no game"]')]
      .reduce((n, g) => n + g.querySelectorAll('.list-row').length, 0),
  };
}
"""
# The Repair stage: where its plan's first choice sits against the list's scroller and the window, whether the systems
# panel is open, and what it says with no plan open.
REPAIR_MEASURE = """
() => {
  const pane = document.querySelector('.stage-pane');
  const choice = pane?.querySelector('[role=grid] select.choice');
  const scroller = choice?.closest('.list-scroll');
  const box = (e) => e ? e.getBoundingClientRect() : null;
  const c = box(choice), s = box(scroller);
  const header = [...(pane?.querySelectorAll('[role=columnheader]') ?? [])].map((h) => h.textContent.trim());
  return {
    choice: !!choice,
    inScroller: !!(c && s && c.left >= s.left && c.right <= s.left + scroller.clientWidth),
    scrollLeft: scroller?.scrollLeft ?? null,
    inWindow: !!(c && c.left >= 0 && c.right <= window.innerWidth),
    right: c?.right ?? null, scrollerRight: s ? s.left + scroller.clientWidth : null,
    panelOpen: document.querySelector('.systems-panel .collapse')?.getAttribute('aria-expanded') === 'true',
    header,
    text: pane?.textContent ?? '',
    propose: [...(pane?.querySelectorAll('button') ?? [])].some((b) => b.textContent.trim() === 'Propose a repair'),
    // The link to that setting, and whether its target is the settings column's control.
    setting: (() => {
      const a = pane?.querySelector('a[href$="#may-change"]');
      return a && document.querySelector('.settings-column #may-change') ? a.textContent : null;
    })(),
  };
}
"""

# The Select stage: its counts, its profile picker, its game groups and their selection bar, and its empty state.
SELECT_MEASURE = """
() => {
  const pane = document.querySelector('.stage-pane');
  const counts = [...pane.querySelectorAll('.kind-counts[aria-label="Game groups by status"] .kind-filter')]
    .map((b) => b.textContent.trim());
  const picker = pane.querySelector('nav[aria-label="Selection profiles of this system"]');
  const grid = pane.querySelector('[role=grid][aria-label="Game groups"]');
  return {
    counts,
    profiles: picker ? [...picker.querySelectorAll('a')].map((a) => a.textContent.trim()) : [],
    current: picker?.querySelector('[aria-current=page]')?.textContent.trim() ?? null,
    head: pane.querySelector('.stage-head')?.textContent.replace(/\\s+/g, ' ').trim() ?? '',
    rows: grid ? grid.querySelectorAll('.list-row').length : 0,
    exports: [...pane.querySelectorAll('button')].filter((b) => b.textContent.includes('Export as')).length,
    empty: pane.querySelector('.stage-empty')?.textContent.replace(/\\s+/g, ' ').trim() ?? '',
  };
}
"""

# Where the open stage and the settings column are, whether anything in the column is cut off, and what it says.
COLUMN_MEASURE = """
() => {
  const box = (e) => {
    if (!e) return null;
    const r = e.getBoundingClientRect();
    return {left: r.left, right: r.right, top: r.top, bottom: r.bottom, width: r.width};
  };
  const column = document.querySelector('.settings-column');
  const look = (b) => b && {color: getComputedStyle(b).color, border: getComputedStyle(b).borderTopColor};
  const plain = [...(column?.querySelectorAll('button') ?? [])].find((b) => b.textContent.trim() === 'Edit coverage');
  const rare = [...(column?.querySelectorAll('.rare button') ?? [])].map((b) => {
    const r = b.getBoundingClientRect();
    const c = column.getBoundingClientRect();
    return {text: b.textContent.trim(), ...look(b), inView: r.width > 0 && r.height > 0 && r.right <= c.right + 1};
  });
  // Every element of the column inside its box, across: nothing clipped at its right edge.
  const right = column ? Math.max(...[...column.querySelectorAll('*')].map((e) => e.getBoundingClientRect().right)) : 0;
  return {
    pane: box(document.querySelector('.stage-pane')), column: box(column),
    widest: right, clientWidth: document.documentElement.clientWidth,
    columnScroll: column ? column.scrollWidth - column.clientWidth : 0,
    reach: column?.querySelector('.set-note')?.textContent ?? null,
    defaults: [...(column?.querySelectorAll('.dflt') ?? [])].length,
    plain: look(plain) ?? {color: null, border: null}, rare,
  };
}
"""


def repair_layout(page, name, width):
    """The Repair stage's assertions: the plan's per-item choice in view without scrolling sideways at 1440 with the
    systems panel open, its columns in the plan's order; with no repair open, why, and proposing one; and, when Stage
    Select may not change the source set, saying so and pointing to that setting."""
    r = page.evaluate(REPAIR_MEASURE)
    results = []
    if name == "system-repair":
        if width == 1440:
            results.append((
                r["choice"] and r["panelOpen"] and r["inScroller"] and r["inWindow"] and r["scrollLeft"] == 0,
                f"{name} at {width}: the per-item choice shows without scrolling sideways, the systems panel open "
                f"(choice ends at {r['right']}, the list shows to {r['scrollerRight']}; panel open: {r['panelOpen']})",
            ))
        order = [h for h in r["header"] if h in ("Kind", "Your choice", "Current → proposed", "Why", "Outcome")]
        results.append((
            order == ["Kind", "Your choice", "Current → proposed", "Why", "Outcome"],
            f"{name} at {width}: the plan reads kind, your choice, current → proposed, why, outcome ({order})",
        ))
    if name == "system-repair-none":
        results.append((
            "No repair is open" in r["text"] and r["propose"],
            f"{name} at {width}: with no repair open it says why and offers to propose one "
            f"(propose: {r['propose']})",
        ))
    if name == "system-repair-read-only":
        results.append((
            "may not change this source set" in r["text"] and r["setting"] is not None and not r["propose"],
            f"{name} at {width}: it says Stage Select may not change the source set, points to that setting "
            f"({r['setting']!r}) and offers no proposal (propose: {r['propose']})",
        ))
    return results


# At least this many systems fit the tiles view at 1440 x 900 without scrolling.
TILES_FIT = 40


def layout(page, name, width):
    """The layout assertions for `name` at `width`, each as (passed, line)."""
    m = page.evaluate(MEASURE)
    results = [(
        m["pageScrollWidth"] <= m["pageClientWidth"],
        f"{name} at {width}: no horizontal page scroll ({m['pageScrollWidth']} <= {m['pageClientWidth']})",
    )]
    if name in ("activity-kept", "activity-kept-place"):
        k = page.evaluate(KEPT_MEASURE)
        results.append((
            k["bar"] is not None and k["grid"] is not None and k["bar"] < k["grid"]
            and "to act on several at once" in (k["barText"] or ""),
            f"{name} at {width}: the selection bar sits above the rows and says what checking allows "
            f"({k['bar']} < {k['grid']}: {k['barText']!r})",
        ))
        refused = any("Delete every kept file here" in b for b in k["refusedAction"])
        results.append((
            refused == (name == "activity-kept"),
            f"{name} at {width}: deleting every kept file of a place is refused until one place is chosen "
            f"(refused: {refused})",
        ))
    if name == "kept-restore-old-link":
        here = urllib.parse.urlsplit(page.url)
        query = urllib.parse.parse_qs(here.query)
        results.append((
            here.path == "/activity/kept" and query.get("restoring", [""])[0].startswith("ingest-folder-"),
            f"{name} at {width}: a saved link to an ingest folder's restore reopens it in Activity "
            f"({here.path}?{here.query})",
        ))
    if name == "kept-restore":
        k = page.evaluate(KEPT_MEASURE)
        results.append((
            k["approve"] is not None and k["grid"] is not None and k["approve"] < k["grid"]
            and k["nothingOverwritten"] and "assesses it again" in k["linesText"],
            f"{name} at {width}: Approve sits above the files ({k['approve']} < {k['grid']}), says nothing is "
            f"overwritten ({k['nothingOverwritten']}), and the ingest folder's line says what a restore does there "
            f"({k['linesText']!r})",
        ))
    if name == "ingest-kept":
        here = urllib.parse.urlsplit(page.url)
        query = urllib.parse.parse_qs(here.query)
        results.append((
            here.path == "/activity/kept" and query.get("place") == ["ingest-folder:drop"],
            f"{name} at {width}: a saved link to an ingest folder's kept files opens Activity's list, filtered to it "
            f"({here.path}?{here.query})",
        ))
    if name == "source-set-kept":
        k = page.evaluate(KEPT_MEASURE)
        results.append((
            k["grid"] is None and k["openInActivity"],
            f"{name} at {width}: the place's kept files are a link into Activity, with no list or restore of its own "
            f"(grid {k['grid']}, link {k['openInActivity']})",
        ))
    if name == "system-source":
        hrefs = page.evaluate("[...document.querySelectorAll('main a')].map(a => a.getAttribute('href'))")
        kept = [h for h in hrefs if h and h.startswith("/activity/kept?place=source-set")]
        results.append((
            bool(kept),
            f"{name} at {width}: the source set's kept files link into Activity's list, filtered to it ({kept})",
        ))
    if name == "dats-fetching":
        current = page.locator(".tabs [aria-current=page]").first.text_content().strip()
        results.append((
            current == "Revisions" and page.locator(".list-toolbar").get_by_text("Fetch from Redump now").count() > 0,
            f"{name} at {width}: an old link to the Fetching tab opens the Revisions list, which carries fetching "
            f"(open view: {current!r})",
        ))
    if name in ("ingest", "ingest-folder"):
        folders = page.evaluate(FOLDERS_SHOWN)
        want = ["downloads", "drop"] if name == "ingest" else ["drop"]
        results.append((
            folders == want,
            f"{name} at {width}: the items of {', '.join(want)} show in one list ({folders})",
        ))
    if name == "additions":
        k = page.evaluate(KEPT_MEASURE)
        results.append((
            k["bar"] is not None and k["grid"] is not None and k["bar"] < k["grid"]
            and "Check additions to act on several at once" in (k["barText"] or ""),
            f"{name} at {width}: the selection bar sits above the additions and says what checking allows "
            f"({k['bar']} < {k['grid']}: {k['barText']!r})",
        ))
    if name in ("ingest-old-link", "additions-old-link", "system-additions-old-view"):
        here = urllib.parse.urlsplit(page.url)
        query = urllib.parse.parse_qs(here.query)
        if name == "ingest-old-link":
            landed = (here.path == "/ingest" and query.get("folder") == ["drop"]
                      and query.get("view") == ["plan"] and "plan" in query)
            what = "a saved link to an ingest folder's plan opens it on the Ingest page"
        elif name == "system-additions-old-view":
            landed = (here.path == "/ingest" and query.get("tab") == ["additions"]
                      and bool(query.get("system")))
            what = "a saved link to a source set's additions opens the Additions lens filtered to its DAT"
        else:
            landed = here.path == "/ingest" and query.get("tab") == ["additions"]
            what = "a saved link to the additions opens the Additions lens"
        results.append((landed, f"{name} at {width}: {what} ({here.path}?{here.query})"))
    if name == "kept-deletion-old-link":
        here = urllib.parse.urlsplit(page.url)
        query = urllib.parse.parse_qs(here.query)
        results.append((
            here.path == "/activity/kept" and query.get("deleting", [""])[0].startswith("library-folder-"),
            f"{name} at {width}: a saved link to a library folder's deletion reopens it in Activity "
            f"({here.path}?{here.query})",
        ))
    landed = False
    if name == "systems-landing":
        order = page.evaluate(PANEL_ORDER)
        here = urllib.parse.urlsplit(page.url).path
        landed = bool(order["order"])
        if landed:
            results.append((
                on_system(here, order["order"][0]) and order["open"] == order["order"][0],
                f"{name} at {width}: /systems lands on the panel's first system ({here}; first {order['order'][0]})",
            ))
        else:
            offers = page.locator(".shell-work").get_by_role("button", name="Register a source set").count()
            results.append((
                here == "/systems" and offers == 1,
                f"{name} at {width}: with no systems, /systems stays and offers Register ({here}, {offers} button)",
            ))
    if name in LANDS_ON or name == "source-set" or landed:
        p = page.evaluate(PIPELINE)
        results.append((
            p["stages"] == 5 and len(p["open"]) == 1 and p["open"][0] == f"stage-{p['pathStage']}" and not p["tab"],
            f"{name} at {width}: five stages, the path's stage {p['pathStage']!r} the one selected ({p['open']}), "
            f"no tab left in the query ({p['tab']!r})",
        ))
        if name in LANDS_ON:
            results.append((
                p["pathStage"] == LANDS_ON[name],
                f"{name} at {width}: lands on {LANDS_ON[name]!r} ({p['pathStage']!r})",
            ))
        results.extend(column_layout(page, name, width))
        if name == "system-audit-failed":
            results.append((
                "failed" in p["failed"] and "Audit again" in p["failed"],
                f"{name} at {width}: the audit stage says what failed and offers Audit again ({p['failed'][:80]!r})",
            ))
        if name in ("system-audit-no-game", "system-audit-unmatched"):
            results.append((
                p["noGameRows"] > 0,
                f"{name} at {width}: the entries of no game are listed ({p['noGameRows']} rows)",
            ))
    if name in ("system-repair", "system-repair-none", "system-repair-read-only"):
        results.extend(repair_layout(page, name, width))
    if name in ("system-select", "system-select-profiles", "system-select-none"):
        results.extend(select_layout(page, name, width))
    if name == "systems" and width == 1440:
        results.append((
            "view-tiles" in (m["panelClass"] or ""),
            f"{name} at {width}: the panel opens in tiles with {m['systems']} systems ({m['panelClass']})",
        ))
        results.append((
            m["systems"] >= TILES_FIT and m["bodyScrollHeight"] <= m["bodyClientHeight"]
            and m["bodyNeeds"] <= m["bodyClientHeight"],
            f"{name} at {width}x{HEIGHT}: {m['systems']} tiles (at least {TILES_FIT}) without vertical scroll "
            f"(they need {m['bodyNeeds']}px of the panel's {m['bodyClientHeight']}px)",
        ))
        results.append((
            m["pageScrollHeight"] <= m["pageClientHeight"],
            f"{name} at {width}x{HEIGHT}: no vertical page scroll ({m['pageScrollHeight']} <= {m['pageClientHeight']})",
        ))
    if name in PROFILE_SCREENS:
        results.extend(profile_layout(page, name, width))
    if name in FOLDER_OPENS or name in ("libraries", "library-new", "system-build-empty"):
        results.extend(build_layout(page, name, width))
    results.extend(yellow_once(page, name, width))
    if name in SETTINGS_LANDS_ON:
        results.extend(settings_layout(page, name, width))
    return results


def settings_layout(page, name, width):
    """The Settings page's assertions: the screen lands on its group and setting, the URL says both, and the group
    list marks the group; the groups, the group's settings and the pane side by side at 1440, 240px and 340px at
    the sides, and stacked below 1100px; each group says how it stands; the pane says what changing the setting does;
    and a write-only field shows nothing saved."""
    m = page.evaluate(SETTINGS_MEASURE)
    path, setting = SETTINGS_LANDS_ON[name]
    here = urllib.parse.urlsplit(page.url)
    results = [(
        here.path == path and m["openGroup"] == path and m["current"] == f"setting-{setting}",
        f"{name} at {width}: lands on {path} with {setting!r} in hand ({here.path}?{here.query}, group "
        f"{m['openGroup']!r}, row {m['current']!r})",
    )]
    groups, group, pane = m["groups"], m["group"], m["pane"]
    if not (groups and group and pane):
        return results + [(False, f"{name} at {width}: the groups, the settings and the pane all show ({m})")]
    if width >= 1100:
        results.append((
            abs(groups["width"] - 240) <= 1 and abs(pane["width"] - 340) <= 1
            and groups["right"] <= group["left"] and group["right"] <= pane["left"]
            and abs(groups["top"] - group["top"]) <= 1 and abs(group["top"] - pane["top"]) <= 1,
            f"{name} at {width}: three columns side by side, the groups {groups['width']:.0f}px and the pane "
            f"{pane['width']:.0f}px wide",
        ))
    else:
        results.append((
            groups["bottom"] <= group["top"] and group["bottom"] <= pane["top"],
            f"{name} at {width}: the groups, the settings and the pane stacked in one column",
        ))
    results.append((
        len(m["glances"]) == 9 and all(g and g != "Loading…" for g in m["glances"]),
        f"{name} at {width}: each of the nine groups says how it stands ({m['glances']})",
    ))
    results.append((
        "What changing it does" in m["paneText"],
        f"{name} at {width}: the pane says what changing the setting does",
    ))
    if name in ("settings-romm", "settings-notifications"):
        results.append((
            bool(m["secrets"]) and all(s["value"] == "" for s in m["secrets"]),
            f"{name} at {width}: the write-only fields show nothing saved ({m['secrets']})",
        ))
    if name == "settings-romm":
        results.append((
            "Library folders and their platforms" in m["paneText"] and "Connection" in m["paneText"],
            f"{name} at {width}: the pane shows RomM's connection and each library folder's platform",
        ))
    return results


def column_layout(page, name, width):
    """The settings column beside the open stage at 1440, 348px wide; under it below 1100px; and nothing in it cut
    off at either width."""
    m = page.evaluate(COLUMN_MEASURE)
    pane, column = m["pane"], m["column"]
    if not pane or not column:
        return [(False, f"{name} at {width}: the stage and the settings column are shown ({pane}, {column})")]
    if width >= 1100:
        placed = column["left"] >= pane["right"] and abs(column["width"] - 348) <= 1 and column["top"] < pane["bottom"]
        where = f"beside the stage, 348px wide ({column['left']:.0f} >= {pane['right']:.0f}, {column['width']:.0f}px)"
    else:
        placed = column["top"] >= pane["bottom"] and abs(column["left"] - pane["left"]) <= 1
        where = f"under the stage ({column['top']:.0f} >= {pane['bottom']:.0f}, left {column['left']:.0f})"
    return [
        (placed, f"{name} at {width}: the settings column sits {where}"),
        (
            m["columnScroll"] <= 0 and m["widest"] <= column["right"] + 1 and column["right"] <= m["clientWidth"],
            f"{name} at {width}: nothing in the settings column is cut off (overflow {m['columnScroll']}, widest "
            f"{m['widest']:.0f} <= {column['right']:.0f} <= {m['clientWidth']})",
        ),
    ]


def select_layout(page, name, width):
    """The Select stage's assertions for `name` at `width`."""
    page.wait_for_timeout(300)
    m = page.evaluate(SELECT_MEASURE)
    if name == "system-select-none":
        return [(
            "No library folder" in m["empty"] and "New library folder" in m["empty"]
            and "Preview a selection" in m["empty"],
            f"{name} at {width}: without a library folder it says so and offers a new one and a preview "
            f"({m['empty'][:90]!r})",
        )]
    results = [
        (
            all(any(c.startswith(word) for c in m["counts"]) for word in ("Unresolved", "Chosen", "Left out")),
            f"{name} at {width}: counts for chosen, unresolved and left out filter the game groups ({m['counts']})",
        ),
        (
            m["rows"] > 0 and m["exports"] == 2,
            f"{name} at {width}: the game groups are listed with the two exports on their bar "
            f"({m['rows']} rows, {m['exports']} exports)",
        ),
    ]
    if name == "system-select":
        results.append((
            not m["profiles"] and "Edit the selection profile" in m["head"] and "Preview another" in m["head"],
            f"{name} at {width}: one profile, so no picker; the head links to its profile and a preview "
            f"({m['head'][:90]!r})",
        ))
    else:
        results.append((
            len(m["profiles"]) == 2 and (m["current"] or "").startswith("Handheld") and "Handheld" in m["head"],
            f"{name} at {width}: the picker offers both profiles with the URL's open ({m['profiles']}, "
            f"{m['current']!r})",
        ))
    return results


# The Profiles screens. profile-system opens the editor on the Game Boy's system (its DAT's name, GAME_BOY), the
# others on the profile's defaults.
PROFILE_SCREENS = {"profile", "profile-system", "new-profile"}


def profile_scope(name):
    """The scope the Profiles screen `name` opens its editor on: "" for the profile's defaults."""
    return GAME_BOY if name == "profile-system" else ""


def profile_layout(page, name, width):
    """The Profiles page's assertions: its three columns side by side at 1440, 240px and 420px at the sides, and
    stacked in one column below 1100px; and the editor open on the scope the URL names."""
    m = page.evaluate(PROFILES_MEASURE)
    lst, editor, preview = m["list"], m["editor"], m["preview"]
    if not (lst and editor and preview):
        return [(False, f"{name} at {width}: the profiles, the editor and the preview all show ({m})")]
    results = []
    if width >= 1100:
        results.append((
            abs(lst["width"] - 240) <= 1 and abs(preview["width"] - 420) <= 1
            and lst["right"] <= editor["left"] and editor["right"] <= preview["left"]
            and abs(lst["top"] - editor["top"]) <= 1 and abs(editor["top"] - preview["top"]) <= 1,
            f"{name} at {width}: three columns side by side, the profiles {lst['width']:.0f}px and the preview "
            f"{preview['width']:.0f}px wide",
        ))
    else:
        results.append((
            lst["bottom"] <= editor["top"] and editor["bottom"] <= preview["top"],
            f"{name} at {width}: the profiles, the editor and the preview stacked in one column",
        ))
    results.append((
        m["scope"] == profile_scope(name),
        f"{name} at {width}: the editor opens on {profile_scope(name) or 'your defaults'!r} ({m['scope']!r})",
    ))
    return results


# What the driven screens found, as (passed, line); `capture` takes them with the layout assertions.
DRIVEN_CHECKS = []

# Whether the open system's mark shows inside the panel's scroller, and where.
CURRENT_SHOWS = """
() => {
  const body = document.querySelector('.systems-panel .panel-body');
  const mark = body?.querySelector("a.sys[aria-current='true']");
  if (!mark) return {shows: false, top: null, bottom: null, viewTop: null, viewBottom: null};
  const b = body.getBoundingClientRect(), m = mark.getBoundingClientRect();
  return {shows: m.top >= b.top && m.bottom <= b.bottom, top: Math.round(m.top), bottom: Math.round(m.bottom),
          viewTop: Math.round(b.top), viewBottom: Math.round(b.bottom)};
}
"""


def rail_end(page):
    """The panel collapsed to its rail after opening its last system: the open system's mark scrolls into view."""
    page.locator(".systems-panel a.sys").last.click()
    page.wait_for_timeout(500)
    page.locator(".systems-panel .collapse").click()
    page.wait_for_timeout(500)
    m = page.evaluate(CURRENT_SHOWS)
    DRIVEN_CHECKS.append((
        m["shows"],
        f"systems-rail-end: the open system's mark shows in the rail after collapsing "
        f"({m['top']}..{m['bottom']} within {m['viewTop']}..{m['viewBottom']})",
    ))
    return page


def stage_keys(page):
    """The pipeline by keyboard: Right moves the focus to the next stage, Enter opens it and Space the one after, and
    the focus stays on the stage opened, since opening one keeps the tabs mounted."""
    page.locator("#stage-audit").focus()
    page.keyboard.press("ArrowRight")
    page.keyboard.press("Enter")
    page.wait_for_url("**/repair")
    page.wait_for_timeout(300)
    after_enter = page.evaluate("() => document.activeElement?.id")
    page.keyboard.press("ArrowRight")
    page.keyboard.press(" ")
    page.wait_for_url("**/select")
    page.wait_for_timeout(300)
    after_space = page.evaluate("() => document.activeElement?.id")
    DRIVEN_CHECKS.append((
        after_enter == "stage-repair" and after_space == "stage-select",
        f"system-keys: Enter and Space open a stage and its tab keeps the focus "
        f"(after Enter {after_enter!r}, after Space {after_space!r})",
    ))
    return page


def keys_in_dialog(page):
    """The Change DAT drawer, its dropdown focused: Alt with Down and `[` stay with the dropdown, so the panel
    neither opens another system nor collapses."""
    before = page.url
    page.locator(".settings-column").get_by_role("button", name="Change DAT…").click()
    select = page.locator(".drawer select").first
    select.wait_for()
    select.focus()
    page.keyboard.press("Alt+ArrowDown")
    page.keyboard.press("[")
    page.wait_for_timeout(500)
    stayed = page.url == before
    expanded = page.locator(".systems-panel .collapse").get_attribute("aria-expanded")
    open_drawer = page.locator(".drawer").count() > 0
    DRIVEN_CHECKS.append((
        stayed and expanded == "true" and open_drawer,
        f"systems-keys-in-dialog: Alt+Down and [ in the Change DAT dropdown leave the system open and the panel shown "
        f"(url {'kept' if stayed else 'changed'}, panel expanded {expanded}, drawer {'open' if open_drawer else 'gone'})",
    ))
    return Drawer(page) if open_drawer else page


# The systems the panel shows, in its order, as their links' paths; and the open one.
PANEL_ORDER = """
() => ({
  order: [...document.querySelectorAll('.systems-panel a.sys')].map((a) => a.getAttribute('href')),
  open: document.querySelector("a.sys[aria-current='true']")?.getAttribute('href') ?? null,
})
"""


def on_system(path, href):
    """Whether `path` is the system page `href` names, on any stage."""
    return bool(href) and (path == href or path.startswith(href + "/"))


def landing_filtered(page):
    """Systems in the top bar while the panel is filtered to its last status chip: it lands on the first system the
    filter leaves, not the first of all."""
    first_of_all = page.evaluate(PANEL_ORDER)["order"][0]
    chip = page.locator(".systems-panel .chips .chip").last
    label = chip.text_content().strip()
    chip.click()
    page.wait_for_timeout(300)
    page.locator(".bar").get_by_role("link", name="Systems").click()
    page.wait_for_url(lambda u: urllib.parse.urlsplit(u).path not in ("/systems", "/systems/"))
    page.wait_for_timeout(500)
    m = page.evaluate(PANEL_ORDER)
    here = urllib.parse.urlsplit(page.url).path
    DRIVEN_CHECKS.append((
        bool(m["order"]) and on_system(here, m["order"][0]) and m["open"] == m["order"][0]
        and not on_system(here, first_of_all),
        f"systems-landing-filtered: Systems, filtered to {label!r}, lands on the first system the filter leaves "
        f"({here}; first shown {m['order'][:1]}, first of all {first_of_all})",
    ))
    return page


def filtered(page):
    """The panel filtered to what waits on you, by its status chip."""
    page.locator(".chip").filter(has_text="Waiting on you").click()
    page.wait_for_timeout(300)
    return page


# Screens that show a list in a state the route alone can't: each is driven by the pointer and keyboard and captured
# as the list alone, not the full page, so the pointer stays where it was put. They are captured wide only: below
# 1100px the open row's detail is a drawer over the list.
class CursorHidden(Exception):
    """A cursor row draws no brackets while its grid has keyboard focus, or draws them without it."""


# The background-image a cursor row's brackets are drawn with, or "none".
BRACKETS = """
([selector, pseudo]) => {
  const row = document.querySelector(selector);
  return row ? getComputedStyle(row, pseudo).backgroundImage : 'no row';
}
"""


def brackets(page, selector, pseudo, focused):
    image = page.evaluate(BRACKETS, [selector, pseudo])
    if (image == "none") == focused or image == "no row":
        state = "with" if focused else "without"
        raise CursorHidden(f"{selector}{pseudo or ''} {state} keyboard focus has background-image {image!r}")


def row_states(page):
    """The DATs list's second row hovered, checked, under the keyboard cursor and open at once, its fourth checked."""
    rows = page.locator(".list-row")
    rows.nth(3).locator("input[type=checkbox]").click()
    # The last cell that shows something: a DAT nobody fetches leaves its Fetching cell empty.
    rows.nth(1).locator(".list-cell", has_text=re.compile(r"\S")).last.click()
    page.keyboard.press(" ")
    rows.nth(1).locator(".list-cell").first.hover()
    page.wait_for_timeout(300)
    brackets(page, ".list-row.cursor", "::after", True)
    return page.locator(".list-split")


def audit_entry(page):
    """The audit's first matched entry open: its detail lists the games it counts towards and, looked up as it opens,
    how many other games list an identical ROM."""
    page.locator(".list-row").first.locator(".list-cell", has_text=re.compile(r"\S")).last.click()
    # At 1000px the detail opens over the list, outside `.list-split`.
    detail = page.locator("dl.facts", has_text="Identical ROMs")
    detail.wait_for()
    said = detail.get_by_text(re.compile(r"(No other game lists|\d+ other games? lists?) an identical ROM"))
    said.wait_for(timeout=10000)
    counts = detail.get_by_text("Counts towards").count()
    line = said.first.inner_text()
    DRIVEN_CHECKS.append((
        counts == 1,
        f"audit-entry: the matched entry's detail says what it counts towards ({counts} found)",
    ))
    DRIVEN_CHECKS.append((
        bool(line),
        f"audit-entry: its detail says how many other games list an identical ROM ({line!r})",
    ))
    return page


# Shows the newest job that names a DAT revision running, in this page alone as RUN does, and returns its id and
# version.
RUN_WITH_REVISION = """
async () => {
  const job = (await (await fetch('/api/v1/jobs')).json()).find((j) => j.dat_revision);
  const version = job.version + 1;
  const running = { ...job, state: 'running', version, finished_at: null, error: null, throughput: undefined };
  window.__events.dispatchEvent(new MessageEvent('state', { data: JSON.stringify(running) }));
  return [job.id, version];
}
"""

# Hands the live stream `count` progress events for the job, each one more file done, a frame apart.
PROGRESS = """
async ([job, version, count]) => {
  for (let done = 1; done <= count; done++) {
    const data = JSON.stringify({ job, version, files_done: done, files_total: 40 });
    window.__events.dispatchEvent(new MessageEvent('progress', { data }));
    await new Promise((r) => setTimeout(r, 50));
  }
}
"""


def running_detail(page):
    """A running job's detail open while its progress arrives, as it redraws on each event: naming its DAT revision
    sends no request, however often it redraws (#549)."""
    page.wait_for_function("() => window.__events?.readyState === 1", timeout=15000)
    job, version = page.evaluate(RUN_WITH_REVISION)
    page.locator(".list-row", has_text=f"#{job}").first.locator(".list-cell").nth(1).click()
    detail = page.locator("dl.facts", has_text="DAT revision")
    detail.wait_for()
    asked = []

    def dats(r):
        if urllib.parse.urlsplit(r.url).path.endswith("/api/v1/dats"):
            asked.append(r.url)

    page.on("request", dats)
    page.evaluate(PROGRESS, [job, version, 20])
    page.wait_for_timeout(500)
    page.remove_listener("request", dats)
    shown = detail.inner_text()
    DRIVEN_CHECKS.append((
        not asked,
        f"activity-running-detail: 20 progress events with job #{job}'s detail open request /dats {len(asked)} times",
    ))
    DRIVEN_CHECKS.append((
        "20 / 40 files" in shown,
        f"activity-running-detail: the detail follows the progress ({' '.join(shown.split())[:120]!r})",
    ))
    return page


# Hands the live stream a failed job, version `version`, like the newest that names a DAT revision but numbered `id`
# and naming the DAT revision `sha`, in this page alone; the Service never sees it.
FAKE_FAILED = """
async ([id, sha, version]) => {
  const like = (await (await fetch('/api/v1/jobs')).json()).find((j) => j.dat_revision);
  const failed = { ...like, id, version, state: 'failed', dat_revision: sha, error: 'Stopped by the screenshot tool.',
                   finished_at: like.finished_at || like.created_at, queue_again: false, throughput: undefined };
  window.__events.dispatchEvent(new MessageEvent('state', { data: JSON.stringify(failed) }));
}
"""


def catalogue_refresh(page):
    """A failed job naming the CD Player DAT's older revision, while you delete that revision and import it again,
    neither of which runs a job, and while the workbench's catalogue of DAT revisions fails once and recovers: the
    job's detail follows each (#549)."""
    page.wait_for_function("() => window.__events?.readyState === 1", timeout=15000)
    revisions = page.evaluate("async () => (await (await fetch('/api/v1/dat-revisions')).json())")
    older = next(r for r in revisions if r["dat"] == f"Redump/{CD_PLAYER}")
    job = 1 + max(j["id"] for j in page.evaluate("async () => (await (await fetch('/api/v1/jobs')).json())"))
    detail = page.locator("dl.facts", has_text="DAT revision")

    def named():
        detail.wait_for()
        page.wait_for_timeout(500)
        text = " ".join(detail.inner_text().split())
        return text.split("DAT revision", 1)[1][:60].strip()

    def go(href):
        # The open detail makes the bar inert until it closes.
        page.keyboard.press("Escape")
        page.wait_for_timeout(300)
        page.locator(f"nav a[href='{href}']").click()
        page.wait_for_timeout(500)

    def open_job():
        page.locator(".list-row", has_text=f"#{job}").first.locator(".list-cell").nth(1).click()

    page.evaluate(FAKE_FAILED, [job, older["sha256"], 1])
    open_job()
    first = named()
    go("/dats")
    filter_list(page, CD_PLAYER)
    page.locator(".list-row").first.locator("input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Delete older revisions…").click()
    page.locator(".plan-approve button.primary").first.click()
    page.wait_for_function(
        "async (sha) => !(await (await fetch('/api/v1/dat-revisions')).json()).some((r) => r.sha256 === sha)",
        arg=older["sha256"], timeout=15000)
    page.wait_for_timeout(500)
    go("/activity")
    open_job()
    gone = named()
    DRIVEN_CHECKS.append((
        CD_PLAYER in first and gone.startswith("a DAT revision no longer in the store"),
        f"activity-catalogue: the job's detail names its revision ({first!r}), and after you delete it, which runs "
        f"no job, says so ({gone!r})",
    ))
    # The revision back as the seed made it, imported through the workbench, for what follows and the screens after.
    go("/dats")
    page.locator("main").get_by_role("button", name="Import a DAT").first.click()
    upload = page.locator("section[aria-label='Import a DAT']")
    upload.locator("input[type=file]").set_input_files({
        "name": f"{CD_PLAYER} (2026-01-01).dat", "mimeType": "application/xml", "buffer": disc_dat_xml(CD_PLAYER)})
    upload.get_by_role("button", name="Import").click()
    upload.locator(".message").first.wait_for(timeout=15000)
    go("/activity")
    open_job()
    again = named()
    DRIVEN_CHECKS.append((
        CD_PLAYER in again,
        f"activity-catalogue: after you import it again, which runs no job, the detail names it again ({again!r})",
    ))
    # `/dats` fails as the job settles again, so the catalogue's fetch fails; it is asked for again once it answers.
    page.route("**/api/v1/dats", lambda route: route.fulfill(status=500, body='{"error":"down"}'))
    page.evaluate(FAKE_FAILED, [job, older["sha256"], 2])
    page.wait_for_timeout(500)
    down = named()
    page.unroute("**/api/v1/dats")
    go("/dats")
    go("/activity")
    open_job()
    try:
        page.wait_for_function("(name) => document.querySelector('dl.facts')?.innerText.includes(name)",
                               arg=CD_PLAYER, timeout=30000)
    except Exception:
        pass  # The check below says what it shows instead.
    back = named()
    DRIVEN_CHECKS.append((
        down.startswith("a DAT revision") and CD_PLAYER in back,
        f"activity-catalogue: while /dats fails the detail falls back ({down!r}), and names the revision again "
        f"once /dats answers ({back!r})",
    ))
    return page


class Top:
    """The page from its top down to the bottom of `below`, for a screenshot."""

    def __init__(self, page, below):
        self.page, self.below = page, below

    def screenshot(self, path):
        box = self.below.bounding_box()
        width = self.page.viewport_size["width"]
        self.page.screenshot(path=path, full_page=True, clip={"x": 0, "y": 0, "width": width, "height": box["y"] + box["height"] + 16})


def messages(page):
    """The repair plan with every Repack item set to Leave: an outcome ("Set 6 items…") and a notice that you changed
    choices and must plan again. The choice is a draft in the page, so the store is unchanged."""
    page.locator("select.apply-all").first.select_option("Leave")
    page.wait_for_timeout(300)
    return Top(page, page.get_by_text("Plan again to see what"))


class Drawer:
    """An open drawer, whole: the window grows to hold the drawer's body for the screenshot, then shrinks back."""

    def __init__(self, page, drawer=None):
        self.page = page
        # The drawer to capture, when another is open beneath it (below 1100px, the open row's detail).
        self.drawer = drawer or page.locator(".drawer")

    def screenshot(self, path):
        size = self.page.viewport_size
        tall = self.drawer.locator(".drawer-body").evaluate("b => b.offsetTop + b.scrollHeight + 1")
        self.page.set_viewport_size({"width": size["width"], "height": max(size["height"], tall)})
        self.page.wait_for_timeout(300)
        self.drawer.screenshot(path=path)
        self.page.set_viewport_size(size)


def root_register(page):
    """The Roots screen's "Register a root" drawer: its Kind choices, each with its note."""
    page.get_by_role("button", name="Register a root").click()
    page.locator(".drawer").wait_for()
    return Drawer(page)


def root_edit(page):
    """The Roots screen's "Edit the root sets" drawer: what it says of the source sets in it Stage Select may change."""
    page.locator(".detail-actions").get_by_role("button", name="Edit the root sets").click()
    drawer = page.get_by_role("dialog", name="Edit the root sets")
    drawer.wait_for()
    page.wait_for_timeout(300)
    return Drawer(page, drawer)


# A second source set of the Game Boy's DAT, added to the page's own reading of /source-sets only: the store keeps
# one source set per DAT, so the panel's 40 systems stay as they are.
SPARE = "Nintendo - Game Boy (spare)"


def system_settings(page):
    """The settings column whole, its DAT given a second source set in what the page reads: the storage override
    names it, and the rare actions are named in words, not red."""
    def spare(route):
        response = route.fetch()
        sets = response.json()
        twin = next((dict(s, name=SPARE, path=SPARE) for s in sets if s["name"] == GAME_BOY), None)
        route.fulfill(response=response, json=sets + ([twin] if twin else []))

    page.route(re.compile(r".*/api/v1/source-sets$"), spare)
    page.reload(wait_until="load")
    column = page.locator(".settings-column")
    column.get_by_text("Your changes here apply").wait_for()
    page.wait_for_timeout(300)
    m = page.evaluate(COLUMN_MEASURE)
    DRIVEN_CHECKS.append((
        SPARE in (m["reach"] or ""),
        f"system-settings: the storage override names the DAT's other source set ({m['reach']!r})",
    ))
    DRIVEN_CHECKS.append((
        m["defaults"] > 0,
        f"system-settings: storage settings say how they compare with your default ({m['defaults']} labels)",
    ))
    rare = m["rare"]
    DRIVEN_CHECKS.append((
        [r["text"] for r in rare] == ["Change DAT…", "Set aside…", "Unregister…"]
        and all(r["inView"] and r["color"] == m["plain"]["color"] and r["border"] == m["plain"]["border"]
                for r in rare),
        f"system-settings: change DAT, set aside and unregister are named in words, last and in view, coloured "
        f"as any button ({[(r['text'], r['inView'], r['color']) for r in rare]} against {m['plain']})",
    ))
    page.unroute(re.compile(r".*/api/v1/source-sets$"))
    return Column(page)


def settings_override(page):
    """Settings › Storage with the Game Boy's DAT setting its own source set format, in what the page reads only:
    the pane lists that system with its source set, and resetting it from the pane waits for Save."""
    sets = page.evaluate("fetch('/api/v1/source-sets').then((r) => r.json())")
    dat = next((s["dat"] for s in sets if s["name"] == GAME_BOY), None)

    def own(route):
        response = route.fetch()
        policy = response.json()
        if dat:
            systems = policy.setdefault("source_sets", {}).setdefault("systems", {})
            systems[dat] = dict(systems.get(dat, {}), format="loose")
        route.fulfill(response=response, json=policy)

    page.route(re.compile(r".*/api/v1/storage-policy$"), own)
    page.reload(wait_until="load")
    pane = page.locator(".setting-pane")
    pane.get_by_text("1 system sets its own.").wait_for()
    listed = pane.locator("table.overrides").text_content() or ""
    DRIVEN_CHECKS.append((
        bool(dat) and dat in listed and GAME_BOY in listed,
        f"settings-override: the pane lists the system that sets its own, with its source set ({listed!r})",
    ))
    pane.get_by_role("button", name=f"Reset {dat} to your default").click()
    pane.get_by_text("Reset when you save").wait_for()
    unsaved = page.locator(".settings-head .actions .dim").text_content()
    DRIVEN_CHECKS.append((
        unsaved == "1 unsaved change",
        f"settings-override: resetting it from the pane waits for Save ({unsaved!r})",
    ))
    page.locator(".settings-head").get_by_role("button", name="Discard changes").click()
    page.unroute(re.compile(r".*/api/v1/storage-policy$"))
    return None


class Column:
    """The settings column whole: the window grows to hold it, then shrinks back."""

    def __init__(self, page):
        self.page = page

    def screenshot(self, path):
        size = self.page.viewport_size
        tall = self.page.locator(".settings-column").evaluate(
            "c => c.getBoundingClientRect().top + window.scrollY + c.scrollHeight + 16")
        self.page.set_viewport_size({"width": size["width"], "height": max(size["height"], int(tall))})
        self.page.wait_for_timeout(300)
        self.page.screenshot(path=path, full_page=True)
        self.page.set_viewport_size(size)


def source_set_register(page):
    """The systems panel's Register drawer with "Only some regions" chosen, so its coverage shows the presets."""
    page.locator(".panel-head").get_by_role("button", name="Register a source set").click()
    page.locator(".drawer").get_by_text("Only some regions").click()
    page.wait_for_timeout(300)
    return Drawer(page)


def folder_picker(page):
    """The folder picker, opened from the source set form's path in the root `sets`: its trail starts at the root,
    so it shows no local path."""
    page.locator(".panel-head").get_by_role("button", name="Register a source set").click()
    page.get_by_role("button", name="Browse for the source set's path").click()
    page.locator(".folder-list button").first.wait_for()
    page.wait_for_timeout(300)
    return page


def library_remove(page):
    """A library folder's built files with two checked, and the drawer that removes their games, Delete chosen."""
    files = page.locator("section[aria-labelledby=files-title]")
    rows = files.locator(".list-row")
    rows.first.wait_for()
    for n in range(2):
        rows.nth(n).locator("input[type=checkbox]").click()
    delete = files.get_by_role("button", name="Delete")
    if delete.is_visible():
        delete.click()
    else:
        # Narrower, the toolbar's last actions are in its More actions menu.
        files.get_by_role("button", name="More actions").click()
        page.get_by_role("menuitem", name="Delete").click()
    page.locator(".drawer").wait_for()
    return Drawer(page)


def library_delete(page):
    """A library folder's lifecycle fold open, asking you to confirm making the plan that deletes the folder."""
    # The open folder holds more than one lifecycle fold, and a closed fold's buttons are hidden, so find it by its summary.
    fold = page.locator("details.lifecycle").filter(
        has=page.locator("summary", has_text="Unregister, delete, set aside or move")
    )
    fold.locator("summary").click()
    fold.get_by_role("button", name="Delete library folder…").click()
    page.wait_for_timeout(300)
    return page


# Where Activity's kept files put their selection bar and the review across places its approve bar, against the rows.
KEPT_MEASURE = """
() => {
  const top = (el) => el ? Math.round(el.getBoundingClientRect().top) : null;
  const grid = document.querySelector('.list-grid');
  const bar = document.querySelector('.list-bar:not([hidden])');
  const approve = document.querySelector('.plan-approve');
  const places = [...document.querySelectorAll('.list-row')].map((r) => r.children[2]?.textContent.trim());
  return {
    grid: top(grid), bar: top(bar), barText: bar?.textContent.trim() ?? null, approve: top(approve),
    goneForGood: document.body.textContent.includes('A deleted kept file is gone for good'),
    nothingOverwritten: document.body.textContent.includes('Nothing is overwritten'),
    linesText: [...document.querySelectorAll('.place-lines li')].map((l) => l.textContent.trim()).join(' | '),
    planCleanup: [...document.querySelectorAll('.place-lines button')].some((b) => b.textContent.includes('Plan the cleanup')),
    openInActivity: [...document.querySelectorAll('a')].some((a) => a.textContent.includes("Open these in Activity's kept files")),
    places: [...new Set(places.filter(Boolean))],
    placeLines: document.querySelectorAll('.place-lines li').length,
    refusedAction: [...document.querySelectorAll('.list-toolbar button.refused')].map((b) => b.textContent.trim()),
  };
}
"""


# The ingest folders whose items the Ingest page's list shows, from its Folder column.
FOLDERS_SHOWN = """
() => {
  const heads = [...document.querySelectorAll('.list-head [role=columnheader]')].map((h) => h.textContent.trim());
  const at = heads.findIndex((h) => h.startsWith('Folder'));
  if (at < 0) return [];
  const rows = [...document.querySelectorAll('.list-row')].map((r) => r.children[at]?.textContent.trim());
  return [...new Set(rows.filter(Boolean))].sort();
}
"""


def additions_retire(page):
    """The Additions lens with every addition checked and Retire… chosen: the review of retiring them, Approve above
    the additions with what each will do. Nothing is approved."""
    page.locator(".list-head input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Retire…").click()
    page.locator(".plan-approve").first.wait_for(timeout=15000)
    page.wait_for_timeout(500)
    m = page.evaluate(KEPT_MEASURE)
    summary = page.evaluate("() => document.querySelector('.plan-line')?.textContent.trim() ?? null")
    DRIVEN_CHECKS.append((
        m["approve"] is not None and m["grid"] is not None and m["approve"] < m["grid"]
        and (summary or "").startswith("Retires "),
        f"additions-retire: Approve sits above the additions ({m['approve']} < {m['grid']}) after the line "
        f"saying what it does ({summary!r})",
    ))
    return page


def kept_across(page):
    """Activity's kept files with every row checked, files of two places, and Delete… chosen: one plan per place,
    reviewed together, Approve above the files and saying a deleted file is gone for good."""
    page.locator(".list-head input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Delete…").click()
    page.locator(".plan-approve, .place-lines").first.wait_for(timeout=15000)
    page.wait_for_timeout(500)
    m = page.evaluate(KEPT_MEASURE)
    DRIVEN_CHECKS.append((
        m["approve"] is not None and m["grid"] is not None and m["approve"] < m["grid"] and m["goneForGood"],
        f"kept-across: Approve sits above the files ({m['approve']} < {m['grid']}) and says a deleted kept file is "
        f"gone for good ({m['goneForGood']})",
    ))
    DRIVEN_CHECKS.append((
        len(m["places"]) >= 2 and m["placeLines"] >= 2,
        f"kept-across: files of {len(m['places'])} places ({', '.join(m['places'])}), one line for each of "
        f"{m['placeLines']} plans",
    ))
    return page


def kept_restore_across(page):
    """Activity's kept files with every row checked, of play/atari-2600-spare and `drop`, and Restore… chosen: the
    ingest folder's restore planned and approved here, the library folder's files listed apart to go back through its
    cleanup, and Approve above the files."""
    page.locator(".list-head input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Restore…").click()
    page.locator(".place-lines").first.wait_for(timeout=15000)
    page.wait_for_timeout(500)
    m = page.evaluate(KEPT_MEASURE)
    DRIVEN_CHECKS.append((
        m["approve"] is not None and m["grid"] is not None and m["approve"] < m["grid"] and m["nothingOverwritten"],
        f"kept-restore-across: Approve sits above the files ({m['approve']} < {m['grid']}) and says nothing is "
        f"overwritten ({m['nothingOverwritten']})",
    ))
    DRIVEN_CHECKS.append((
        m["planCleanup"] and "assesses it again" in m["linesText"] and "through its cleanup" in m["linesText"],
        f"kept-restore-across: each place's line says what a restore does there, the library folder's offering "
        f"Plan the cleanup ({m['planCleanup']}): {m['linesText']!r}",
    ))
    # The files no plan covers are in the URL: loading it again, as coming back to it does, rebuilds the hand-off.
    files = urllib.parse.parse_qs(urllib.parse.urlsplit(page.url).query).get("files", [""])[0]
    page.reload()
    page.locator(".place-lines").first.wait_for(timeout=15000)
    page.wait_for_timeout(1000)
    again = page.evaluate(KEPT_MEASURE)
    DRIVEN_CHECKS.append((
        "library-folder-" in files and again["planCleanup"] and "through its cleanup" in again["linesText"],
        f"kept-restore-across: the library folder's files are in the URL's files ({files!r}) and loading it again "
        f"still offers Plan the cleanup ({again['planCleanup']})",
    ))
    return page


def filter_list(page, text):
    """Types `text` into the list's filter and waits for the rows to follow."""
    page.locator(".list-toolbar input[type=search]").first.fill(text)
    page.wait_for_timeout(500)


def dats_delete_refused(page):
    """The Game Boy DAT checked: a source set uses it, so the bar refuses deleting it, naming the source set, before
    any review opens."""
    filter_list(page, "Nintendo - Game Boy")
    page.locator(".list-row").first.locator("input[type=checkbox]").click()
    page.wait_for_timeout(300)
    button = page.locator(".list-bar button").filter(has_text="Delete the DAT…")
    text = button.text_content().strip() if button.count() else ""
    refused = button.count() > 0 and "refused" in (button.get_attribute("class") or "")
    DRIVEN_CHECKS.append((
        refused and "Nintendo - Game Boy" in text and "Unregister it first" in text,
        f"dats-delete-refused: deleting the DAT of a registered source set is refused, naming it ({text!r})",
    ))
    return page


def dats_deletion(page):
    """The CD Player DAT checked and Delete older revisions… chosen: the review of its older revision, Approve above
    it saying what it deletes and what can't be undone."""
    filter_list(page, CD_PLAYER)
    page.locator(".list-row").first.locator("input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Delete older revisions…").click()
    page.locator(".plan-approve").first.wait_for(timeout=15000)
    page.wait_for_timeout(300)
    m = page.evaluate(KEPT_MEASURE)
    approve = page.locator(".plan-approve button.primary").first.text_content().strip()
    body = page.locator("main").text_content()
    DRIVEN_CHECKS.append((
        m["approve"] is not None and m["grid"] is not None and m["approve"] < m["grid"]
        and approve == "Approve and delete 1 DAT revision" and "gone from the store" in body,
        f"dats-deletion: Approve sits above the revisions ({m['approve']} < {m['grid']}), reads {approve!r}, and says "
        f"a deleted revision is gone from the store",
    ))
    return page


def dats_revision_link(page):
    """A link to the CD Player DAT's older revision, as an ingest folder's "Open the DAT revision" names it, by its
    SHA-256: it opens that DAT's row, showing the revision."""
    dats = page.evaluate("async () => (await fetch('/api/v1/dats')).json()")
    player = next((d for d in dats if d["name"] == CD_PLAYER), None)
    if not player or len(player["revisions"]) < 2:
        DRIVEN_CHECKS.append((False, "dats-revision-link: the seed has no CD Player DAT of two revisions"))
        return page
    older = player["revisions"][0]["sha256"]
    page.goto(f"{urllib.parse.urlsplit(page.url)._replace(query='').geturl()}?row={older}")
    page.locator(".revision.named").first.wait_for(timeout=15000)
    query = urllib.parse.parse_qs(urllib.parse.urlsplit(page.url).query)
    shown = page.locator(".revision[aria-current=true]")
    DRIVEN_CHECKS.append((
        query.get("row") == [player["dat"]] and query.get("revision") == [older] and shown.count() == 1,
        f"dats-revision-link: a link to a revision by its SHA-256 opens its DAT's row ({query.get('row')}) showing "
        f"that revision ({shown.count()} shown)",
    ))
    return page


def cue_removal(page):
    """The Disc Console's cue pack downloads from its own route; then every Cue packs row checked and Remove… chosen:
    the pack goes ahead and the DAT that needs one is refused, saying why, before you approve."""
    packs = page.evaluate("async () => (await fetch('/api/v1/cue-packs')).json()")
    kept = [p for p in packs if p["blob_present"]]
    if kept:
        origin = "{0.scheme}://{0.netloc}".format(urllib.parse.urlsplit(page.url))
        response = page.request.get(f"{origin}/api/v1/cue-packs/{kept[0]['sha256']}/file")
        body = response.body()
        DRIVEN_CHECKS.append((
            response.status == 200 and response.headers.get("content-type") == "application/zip"
            and body[:2] == b"PK",
            f"cue-removal: a cue pack downloads ({response.status}, {response.headers.get('content-type')}, "
            f"{len(body)} bytes)",
        ))
    else:
        DRIVEN_CHECKS.append((False, "cue-removal: the seed has no cue pack whose file is kept"))
    page.locator(".list-head input[type=checkbox]").click()
    page.locator(".list-bar").get_by_role("button", name="Remove…").click()
    page.locator(".plan-approve").first.wait_for(timeout=15000)
    page.wait_for_timeout(300)
    line = page.locator(".plan-line").first.text_content().strip()
    DRIVEN_CHECKS.append((
        line == "Removes 1 cue pack. 1 is refused and stays as it is.",
        f"cue-removal: the review says what goes and what is refused ({line!r})",
    ))
    return page


DRIVEN = {
    "activity-running-detail": running_detail,
    "activity-catalogue": catalogue_refresh,
    "settings-override": settings_override,
    "kept-across": kept_across,
    "kept-restore-across": kept_restore_across,
    "dats-delete-refused": dats_delete_refused,
    "dats-deletion": dats_deletion,
    "cue-removal": cue_removal,
    "dats-revision-link": dats_revision_link,
    "additions-retire": additions_retire,
    "systems-filtered": filtered,
    "systems-landing-filtered": landing_filtered,
    "systems-rail-end": rail_end,
    "systems-keys-in-dialog": keys_in_dialog,
    "library-remove": library_remove,
    "library-delete": library_delete,
    "row-states": row_states,
    "messages": messages,
    "root-register": root_register,
    "root-edit": root_edit,
    "source-set-register": source_set_register,
    "system-keys": stage_keys,
    "audit-entry": audit_entry,
    "folder-picker": folder_picker,
    "system-settings": system_settings,
}

# Driven screens captured at 1440px only.
WIDE_ONLY = {"row-states", "messages", "folder-picker"}

RUNNING = {"activity-running"}

# Screens that show only what the seed made, besides any whose route names `{…}`: a job to run, DAT rows to drive, a
# profile or an ingest folder by its seeded name. `--empty` leaves them out.
SEEDED = {"activity-running", "activity-running-detail", "activity-catalogue", "row-states", "profile", "ingest", "ingest-folder", "folder-picker", "additions",
          "additions-retire", "dats-delete-refused", "dats-deletion", "cue-removal", "dats-revision-link"}


def needs_seed(name, route):
    return name in SEEDED or "{" in route

# Records each EventSource the workbench opens, so RUN can hand it events.
RECORD_EVENTS = """
(() => {
  const Real = window.EventSource;
  window.EventSource = class extends Real {
    constructor(...args) { super(...args); window.__events = this; }
  };
})()
"""

# Shows the newest job running, 12 of 40 files done, in this page alone: its live stream gets that job's state and
# progress as if the Service had sent them. Nothing reaches the Service, which still holds the job as it finished.
RUN = """
async () => {
  const [job] = await (await fetch('/api/v1/jobs')).json();
  const version = job.version + 1;
  const running = { ...job, state: 'running', version, finished_at: null, error: null, throughput: undefined };
  const send = (name, data) => window.__events.dispatchEvent(new MessageEvent(name, { data: JSON.stringify(data) }));
  send('state', running);
  send('progress', { job: job.id, version, files_done: 12, files_total: 40 });
}
"""

ATARI = "Atari - 2600"
GAME_BOY = "Nintendo - Game Boy"
MEGA_DRIVE = "Sega - Mega Drive - Genesis"
PC_ENGINE = "NEC - PC Engine - TurboGrafx-16"


def payload(name):
    """A ROM's synthetic content: a few KiB that only `name` has."""
    seed = hashlib.sha256(name.encode()).digest()
    return seed * (64 + seed[0] % 64)


# Each system's DAT: its ROM extension and its games, each a name and the parent it is a clone of.
SYSTEMS = {
    ATARI: (".a26", [
        ("Asteroid Miner (USA)", None),
        ("Asteroid Miner (Europe)", "Asteroid Miner (USA)"),
        ("Canyon Glider (USA)", None),
        ("Harbor Patrol (USA) (Demo)", None),
        ("Lunar Courier (USA, Europe)", None),
        ("Night Market (USA) (Beta)", None),
    ]),
    GAME_BOY: (".gb", [
        ("Pocket Ranger (USA)", None),
        ("Pocket Ranger (Japan)", "Pocket Ranger (USA)"),
        ("Pocket Ranger 2 (USA)", None),
        ("Tile Tumbler (World)", None),
        ("Moss Garden (Europe) (En,Fr,De)", None),
        ("Signal Tower (USA) (Rev 1)", None),
        ("Signal Tower (USA)", "Signal Tower (USA) (Rev 1)"),
        ("Deep Current (Japan)", None),
    ]),
    MEGA_DRIVE: (".md", [
        ("Blade Circuit (USA)", None),
        ("Blade Circuit (Europe)", "Blade Circuit (USA)"),
        ("Cloud Fortress (World)", None),
        ("Iron Meadow (USA)", None),
        ("Rally Spirits (Japan)", None),
        ("Velvet Engine (USA, Europe)", None),
        ("Twin Reels (USA)", None),
    ]),
    PC_ENGINE: (".pce", [
        ("Comet Dancer (Japan)", None),
        ("Comet Dancer (USA)", "Comet Dancer (Japan)"),
        ("Paper Kingdom (Japan)", None),
    ]),
}

# More systems, so the panel holds 40: DATs the platform table lists, so each has a short code, each of three invented
# games. Every third is audited; each one audited after the first two lacks one game. The rest are never audited.
MORE = [
    "Atari - Atari 5200", "Atari - Atari 7800", "Atari - Atari Jaguar", "Atari - Atari Lynx", "Bandai - WonderSwan",
    "Bandai - WonderSwan Color", "Coleco - ColecoVision", "Commodore - Amiga", "Commodore - Commodore 64",
    "Commodore - VIC-20", "Emerson - Arcadia 2001", "Fairchild - Channel F", "GCE - Vectrex", "Magnavox - Odyssey 2",
    "Mattel - Intellivision", "Microsoft - MSX", "Microsoft - MSX2", "NEC - PC Engine SuperGrafx",
    "Nintendo - Family Computer Disk System", "Nintendo - Game Boy Advance", "Nintendo - Game Boy Color",
    "Nintendo - Nintendo 64", "Nintendo - Nintendo DS", "Nintendo - Nintendo Entertainment System",
    "Nintendo - Pokemon Mini", "Nintendo - Super Nintendo Entertainment System", "Nintendo - Virtual Boy",
    "Sega - 32X", "Sega - Game Gear", "Sega - Master System - Mark III", "Sega - SG-1000", "SNK - NeoGeo Pocket",
    "SNK - NeoGeo Pocket Color", "Tiger - Game.com", "Watara - SuperVision", "Welback - Mega Duck",
]
MORE_AUDITED = MORE[::3]
for _n, _system in enumerate(MORE):
    SYSTEMS[_system] = (".bin", [(f"{title} ({_n})", None) for title in ("Amber Relay", "Brass Orchard", "Cinder Atlas")])
# A missing game in each audited system after the first two, so their meters show one.
MORE_MISSING = {(s, f"Cinder Atlas ({MORE.index(s)})") for s in MORE_AUDITED[2:]}

# The Game Boy source set's flaws, and the Mega Drive one's missing games.
GB_MISNAMED = "Tile Tumbler (World)"
GB_MISSING = "Pocket Ranger 2 (USA)"
# A game group's parent the Game Boy source set lacks, though it holds the group's clone.
GB_LACKED = "Pocket Ranger (USA)"
GB_WRONG = "Deep Current (Japan)"
# A choice of the profile for a game group no DAT has, and an ingest folder file kept as an addition.
STALE_GROUP = "Vanished Racer"
ADDITION = "pocket-ranger-en.gb"
MD_MISSING = {"Iron Meadow (USA)", "Rally Spirits (Japan)"}
# A Mega Drive game of two ROMs, its source set holding only the first: an incomplete game.
MD_TWO_ROMS = "Twin Reels (USA)"


def roms(system, game):
    """The names of a game's ROMs: one, or two for MD_TWO_ROMS."""
    ext = SYSTEMS[system][0]
    if (system, game) == (MEGA_DRIVE, MD_TWO_ROMS):
        return [f"{game} (Part 1){ext}", f"{game} (Part 2){ext}"]
    return [game + ext]


def dat_xml(system, version):
    _, games = SYSTEMS[system]
    out = [
        '<?xml version="1.0"?>',
        "<datafile>",
        "  <header>",
        f"    <name>{system}</name>",
        f"    <version>{version}</version>",
        "    <homepage>No-Intro</homepage>",
        "  </header>",
    ]
    for game, parent in games:
        cloneof = f' cloneof="{parent}"' if parent else ""
        out.append(f'  <game name="{game}"{cloneof}>')
        for rom in roms(system, game):
            p = payload(rom)
            out.append(
                f'    <rom name="{rom}" size="{len(p)}" crc="{zlib.crc32(p):08x}" md5="{hashlib.md5(p).hexdigest()}"'
                f' sha1="{hashlib.sha1(p).hexdigest()}"/>'
            )
        out.append("  </game>")
    out.append("</datafile>")
    return ("\n".join(out) + "\n").encode()


# Two disc DATs, as Redump writes them, each game a track and its cue sheet: one with a cue pack imported for it, and
# one without, which the DATs screen's Cue packs tab lists as needing one.
DISC_DATS = {
    "Test - Disc Console": ["Lunar Signal (Europe)", "Night Harbour (USA)"],
    "Test - CD Player": ["Glass Orbit (Japan)"],
}


CD_PLAYER = "Test - CD Player"


def disc_dat_xml(system, version="2026-01-01 00-00-00"):
    out = ['<?xml version="1.0"?>', "<datafile>", "  <header>", f"    <name>{system}</name>",
           f"    <version>{version}</version>", "    <homepage>redump.org</homepage>",
           "    <url>http://redump.org/</url>", "  </header>"]
    for game in DISC_DATS[system]:
        out.append(f'  <game name="{game}">')
        for rom in (f"{game}.bin", f"{game}.cue"):
            p = payload(rom)
            out.append(
                f'    <rom name="{rom}" size="{len(p)}" crc="{zlib.crc32(p):08x}" md5="{hashlib.md5(p).hexdigest()}"'
                f' sha1="{hashlib.sha1(p).hexdigest()}"/>'
            )
        out.append("  </game>")
    out.append("</datafile>")
    return ("\n".join(out) + "\n").encode()


def cue_pack(system):
    """A cue pack of `system`'s cue sheets, as bytes."""
    import io
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for game in DISC_DATS[system]:
            info = zipfile.ZipInfo(f"{game}.cue", date_time=(2026, 1, 1, 0, 0, 0))
            z.writestr(info, payload(f"{game}.cue"))
    return buf.getvalue()


def write_zip(path, name, content):
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr(zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0)), content)


def write_set(folder, system):
    """Writes `system`'s source set folder, flawed as the seed says."""
    _, games = SYSTEMS[system]
    folder.mkdir(parents=True, exist_ok=True)
    for game, _ in games:
        rom = roms(system, game)[0]
        if (system, game) in ((GAME_BOY, GB_MISSING), (GAME_BOY, GB_LACKED)) or (
            system == MEGA_DRIVE and game in MD_MISSING
        ) or (system, game) in MORE_MISSING:
            continue
        content, name = payload(rom), game
        if (system, game) == (GAME_BOY, GB_MISNAMED):
            name = "Tile Tumbler (W) [!]"
        if (system, game) == (GAME_BOY, GB_WRONG):
            content = payload("overdump of " + rom)
        write_zip(folder / f"{name}.zip", rom, content)
    if system == GAME_BOY:
        (folder / "readme.txt").write_text("Notes kept beside the set.\n")
    if system == MEGA_DRIVE:
        (folder / "cover-scans.txt").write_text("Not a game: an unknown file to review.\n")


class Api:
    def __init__(self, base):
        self.base = base + "/api/v1"

    def call(self, method, path, body=None, raw=None, content_type=None):
        data, headers = None, {}
        if raw is not None:
            data, headers["Content-Type"] = raw, content_type
        elif body is not None:
            data, headers["Content-Type"] = json.dumps(body).encode(), "application/json"
        request = urllib.request.Request(self.base + path, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(request) as response:
                text = response.read()
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"{method} {path}: {e.code} {e.read().decode(errors='replace')[:400]}") from None
        return json.loads(text) if text else None

    def get(self, path):
        return self.call("GET", path)

    def post(self, path, body=None):
        return self.call("POST", path, body if body is not None else {})

    def upload_dat(self, file, content):
        boundary = "stage-select-screenshots"
        body = (
            f'--{boundary}\r\nContent-Disposition: form-data; name="source_url"\r\n\r\n\r\n'
            f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{file}"\r\n'
            "Content-Type: application/xml\r\n\r\n"
        ).encode() + content + f"\r\n--{boundary}--\r\n".encode()
        return self.call("POST", "/dat-revisions", raw=body, content_type=f"multipart/form-data; boundary={boundary}")

    def upload_cue_pack(self, dat, file, content):
        boundary = "stage-select-screenshots"
        body = (
            f'--{boundary}\r\nContent-Disposition: form-data; name="dat"\r\n\r\n{dat}\r\n'
            f'--{boundary}\r\nContent-Disposition: form-data; name="file"; filename="{file}"\r\n'
            "Content-Type: application/zip\r\n\r\n"
        ).encode() + content + f"\r\n--{boundary}--\r\n".encode()
        return self.call("POST", "/cue-packs", raw=body, content_type=f"multipart/form-data; boundary={boundary}")

    def follow(self, job):
        """Waits for the job to end, and returns it."""
        job_id = job["id"] if isinstance(job, dict) else job
        for _ in range(1200):
            job = self.get(f"/jobs/{job_id}")
            if job["state"] in ("succeeded", "failed", "interrupted"):
                return job
            time.sleep(0.1)
        raise RuntimeError(f"job {job_id} didn't end")


def seed(api, data):
    """Seeds the store through the API; returns what the routes name, and the steps it skipped."""
    made, failures = {}, []

    def step(what, fn):
        try:
            return fn()
        except Exception as e:  # An older ref may refuse a step; the rest still seed.
            failures.append(what)
            print(f"seed: skipped {what}: {e}", file=sys.stderr)
            return None

    sets, play, drop, additions = data / "sets", data / "play", data / "drop", data / "additions"
    downloads = data / "downloads"
    for system in SYSTEMS:
        write_set(sets / system, system)
    play.mkdir(parents=True)
    drop.mkdir(parents=True)
    downloads.mkdir(parents=True)
    additions.mkdir(parents=True)

    step("root sets", lambda: api.post("/roots", {
        "name": "sets", "path": str(sets), "kind": "sources"}))
    step("root play", lambda: api.post("/roots", {
        "name": "play", "path": str(play), "kind": "library"}))
    step("root drop", lambda: api.post("/roots", {
        "name": "drop", "path": str(drop), "kind": "ingest"}))
    step("root downloads", lambda: api.post("/roots", {
        "name": "downloads", "path": str(downloads), "kind": "ingest"}))

    for system in SYSTEMS:
        step(f"DAT {system}", lambda s=system: api.upload_dat(
            f"{s} (20260101-000000).dat", dat_xml(s, "20260101-000000")))
        # PC Engine is registered read-only, so the roots show a source set Stage Select may not change.
        step(f"source set {system}", lambda s=system: api.post("/source-sets", {
            "root": "sets", "path": s, "dat": f"No-Intro/{s}", "repairs_may_change": s != PC_ENGINE}))

    for system in DISC_DATS:
        step(f"DAT {system}", lambda s=system: api.upload_dat(f"{s} (2026-01-01).dat", disc_dat_xml(s)))
    # A newer revision of a DAT no source set uses, so its older one can be deleted.
    step(f"DAT {CD_PLAYER}, a newer revision", lambda: api.upload_dat(
        f"{CD_PLAYER} (2026-02-01).dat", disc_dat_xml(CD_PLAYER, "2026-02-01 00-00-00")))
    step("cue pack", lambda: api.upload_cue_pack(
        "Redump/Test - Disc Console", "Test - Disc Console (cues).zip", cue_pack("Test - Disc Console")))

    def audit(system, evidence=None):
        body = {"source_set": system}
        if evidence:
            body["evidence"] = evidence
        job = api.follow(api.post("/audits", body))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the audit {job['state']}")
        return job

    for system in MORE_AUDITED:
        step(f"audit {system}", lambda s=system: audit(s))
    for system in (ATARI, MEGA_DRIVE, PC_ENGINE):
        if step(f"audit {system}", lambda s=system: audit(s)) and system == MEGA_DRIVE:
            made["incomplete_set"] = urllib.parse.quote(MEGA_DRIVE)
    job = step(f"full audit {GAME_BOY}", lambda: audit(GAME_BOY, "full"))
    if job:
        made["findings_set"] = urllib.parse.quote(GAME_BOY)
        made["audit"] = job.get("audit")
    step(f"repair {GAME_BOY}", lambda: api.post(f"/source-sets/{urllib.parse.quote(GAME_BOY)}/repairs"))

    def profile():
        saved = api.post("/profiles/Everyday/versions", {
            # A choice for a game group the Atari DAT lacks: a stale choice.
            "profile": {"choices": {ATARI: {STALE_GROUP: [STALE_GROUP + " (USA)"]}}}, "base_version": None,
            "queue": [{"source_set": ATARI, "revision": None}, {"source_set": GAME_BOY, "revision": None}],
        })
        selections = {}
        for job in saved["jobs"]:
            job = api.follow(job)
            if job["state"] != "succeeded":
                raise RuntimeError(f"selection job {job['id']} {job['state']}")
            record = api.get(f"/selections/{job['selection']}")
            selections[record["source_set"]] = record["id"]
        return selections

    selections = step("selection profile Everyday and its selections", profile) or {}
    if ATARI in selections:
        made["selection"] = selections[ATARI]
        made["selected_set"] = urllib.parse.quote(ATARI)

    def library(system, path, approve):
        folder = api.post("/libraries", {"root": "play", "path": path, "source_set": system, "profile": "Everyday"})
        plan = api.post(f"/libraries/{folder['id']}/plans", {"selection": selections[system]})
        if not approve:
            return folder["id"], None
        job = api.follow(api.post(f"/plans/{plan['id']}/approval", {"digest": plan["digest"]}))
        if job["state"] != "succeeded":
            raise RuntimeError(f"build {job['id']} {job['state']}")
        build = next(b for b in api.get(f"/libraries/{folder['id']}/builds") if b["job"] == job["id"])
        return folder["id"], build["id"]

    built = step("library folder play/atari-2600, built", lambda: library(ATARI, "atari-2600", True))
    if built:
        made["library"], made["build"] = built
    def drift():
        folder = data / "play" / "atari-2600"
        (folder / "Stray Disk (USA).zip").write_bytes(payload("a stray"))
        built = sorted(folder.glob("*.zip"))[0]
        built.write_bytes(payload("changed by hand"))
        job = api.follow(api.post(f"/libraries/{made['library']}/checks"))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the check {job['state']}")

    if built:
        step("drift in play/atari-2600, checked", drift)
    pending = step("library folder play/game-boy, planned", lambda: library(GAME_BOY, "game-boy", False))
    if pending:
        made["pending_library"] = pending[0]

    lacking = step("library folder play/game-boy-built, built", lambda: library(GAME_BOY, "game-boy-built", True))
    if lacking:
        made["no_source_library"] = lacking[0]

    def handheld():
        saved = api.post("/profiles/Handheld/versions", {
            "profile": {}, "base_version": None, "queue": [{"source_set": GAME_BOY, "revision": None}],
        })
        for job in saved["jobs"]:
            job = api.follow(job)
            if job["state"] != "succeeded":
                raise RuntimeError(f"selection job {job['id']} {job['state']}")
        api.post("/libraries", {"root": "play", "path": "game-boy-handheld", "source_set": GAME_BOY,
                                "profile": "Handheld"})
        return True

    if step("selection profile Handheld, its selection and play/game-boy-handheld", handheld) is not None:
        made["handheld_set"] = urllib.parse.quote(GAME_BOY)
    # Mega Drive has no library folder, so its Select stage has no selection to show.
    made["no_folder_set"] = urllib.parse.quote(MEGA_DRIVE)

    def cleanup():
        folder, _ = library(ATARI, "atari-2600-cleanup", True)
        (data / "play" / "atari-2600-cleanup" / "Stray Disk (USA).zip").write_bytes(payload("a stray"))
        job = api.follow(api.post(f"/libraries/{folder}/checks"))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the check {job['state']}")
        api.post(f"/libraries/{folder}/cleanups", {"entries": {"Stray Disk (USA).zip": "keep_aside"}})
        return folder

    cleanup_library = step("library folder play/atari-2600-cleanup, a cleanup planned", cleanup)
    if cleanup_library:
        made["cleanup_library"] = cleanup_library

    def ingest():
        api.call("PATCH", "/settings", {"ingest_folders": {"drop": {"settle_secs": 0}}})
        api.post("/ingest-folders", {"root": "drop"})
        rom = GB_MISSING + ".gb"
        (drop / rom).write_bytes(payload(rom))
        (drop / "unsorted-0412.bin").write_bytes(payload("nobody knows"))
        # The first scan sees each file; the second, with it settled, assesses it.
        for _ in range(2):
            api.follow(api.post("/ingest-folders/drop/scans"))

    step("ingest folder drop", ingest)

    def second_folder():
        api.call("PATCH", "/settings", {"ingest_folders": {"downloads": {"settle_secs": 0}}})
        api.post("/ingest-folders", {"root": "downloads"})
        (downloads / "homebrew-0921.bin").write_bytes(payload("homebrew nobody knows"))
        for _ in range(2):
            api.follow(api.post("/ingest-folders/downloads/scans"))

    step("ingest folder downloads", second_folder)

    def addition():
        api.post("/roots", {"name": "additions", "path": str(additions), "kind": "additions"})
        (drop / ADDITION).write_bytes(payload(ADDITION))
        for _ in range(2):
            api.follow(api.post("/ingest-folders/drop/scans"))
        items = api.get("/ingest-folders/drop/items")
        item = next(i for i in items if i["name"] == ADDITION)
        plan = api.post("/ingest-folders/drop/plans", {
            "action": "addition", "items": [item["id"]],
            "additions": {str(item["id"]): {
                "system": f"No-Intro/{GAME_BOY}", "name": "Pocket Ranger (USA) (Fan Translation)",
                "parent": "Pocket Ranger (USA)"}},
        })
        api.post(f"/ingest-plans/{plan['id']}/approval", {"digest": plan["digest"]})
        made["addition_plan"] = plan["id"]
        for _ in range(120):
            sets = api.get("/additions-sets")
            if any(a["additions"] for a in sets):
                return True
            time.sleep(0.5)
        raise RuntimeError("the addition wasn't published")

    if step("an addition, from drop", addition):
        made["additions_set"] = urllib.parse.quote(GAME_BOY)

    def failed_audit():
        shutil.rmtree(sets / PC_ENGINE)
        job = api.follow(api.post("/audits", {"source_set": PC_ENGINE}))
        if job["state"] != "failed":
            raise RuntimeError(f"the audit {job['state']}")
        return job

    if step("a failed audit", failed_audit):
        made["failed_set"] = urllib.parse.quote(PC_ENGINE)

    def kept_library():
        # Built, then two strays put in it and the folder checked; a cleanup sets them aside as kept files.
        made["kept_library"], _ = library(ATARI, "atari-2600-spare", True)
        strays = ("Stray Disk (USA).zip", "Old Save (USA).zip")
        for name in strays:
            (play / "atari-2600-spare" / name).write_bytes(payload("a stray " + name))
        job = api.follow(api.post(f"/libraries/{made['kept_library']}/checks"))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the check {job['state']}")
        plan = api.post(f"/libraries/{made['kept_library']}/cleanups",
                        {"entries": {name: "keep_aside" for name in strays}})
        job = api.follow(api.post(f"/plans/{plan['id']}/approval", {"digest": plan["digest"]}))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the cleanup {job['id']} {job['state']}")
        if not api.get(f"/libraries/{made['kept_library']}/kept-files"):
            raise RuntimeError("the cleanup kept nothing")
        deletion = api.post(f"/libraries/{made['kept_library']}/kept-deletions", {"all": True})
        made["kept_deletion"] = deletion["id"]

    if ATARI in selections:
        step("kept files in play/atari-2600-spare, a deletion planned", kept_library)

    def discard():
        (drop / "scan-0007.bin").write_bytes(payload("a scanner's leftover"))
        for _ in range(2):
            api.follow(api.post("/ingest-folders/drop/scans"))
        item = next(i for i in api.get("/ingest-folders/drop/items") if i["name"] == "scan-0007.bin")
        plan = api.post("/ingest-folders/drop/plans", {"action": "discard", "items": [item["id"]]})
        api.post(f"/ingest-plans/{plan['id']}/approval", {"digest": plan["digest"]})
        for _ in range(120):
            if api.get("/ingest-folders/drop/kept-files"):
                return
            time.sleep(0.5)
        raise RuntimeError("the discarded file wasn't kept")

    step("a file discarded from drop, kept", discard)

    def ingest_restore():
        kept = api.get("/ingest-folders/drop/kept-files")
        restore = api.post("/ingest-folders/drop/kept-restores", {"ids": [k["id"] for k in kept]})
        made["ingest_restore"] = restore["id"]

    step("a restore of drop's kept file planned", ingest_restore)

    def removed_library():
        # Built, then one game set aside through an approved plan, and a plan to delete another left for review.
        made["removed_library"], _ = library(ATARI, "atari-2600-removed", True)
        games = sorted({f["game"] for f in api.get(f"/libraries/{made['removed_library']}/files")})
        plan = api.post(f"/libraries/{made['removed_library']}/game-removals",
                        {"games": [games[0]], "action": "set_aside"})
        job = api.follow(api.post(f"/plans/{plan['id']}/approval", {"digest": plan["digest"]}))
        if job["state"] != "succeeded":
            raise RuntimeError(f"the removal {job['id']} {job['state']}")
        api.post(f"/libraries/{made['removed_library']}/game-removals", {"games": [games[1]], "action": "delete"})

    if ATARI in selections:
        step("removed games in play/atari-2600-removed, a deletion planned", removed_library)

    def deleting_library():
        # Built, then given a file Stage Select didn't write, and its deletion planned: the plan lists what it leaves.
        made["deleting_library"], _ = library(ATARI, "atari-2600-old", True)
        (play / "atari-2600-old" / "notes.txt").write_bytes(payload("a note of yours"))
        api.post(f"/libraries/{made['deleting_library']}/folder-deletions")

    if ATARI in selections:
        step("play/atari-2600-old, its deletion planned", deleting_library)

    def single_copy():
        # Single copy on for one more system with two library folders and neither chosen to hold its games: the
        # first folder's plan places nothing and says why above Approve.
        system = MORE_AUDITED[0]
        policy = api.get("/storage-policy")
        policy["play_libraries"].setdefault("systems", {})[f"No-Intro/{system}"] = {"single_copy": True}
        api.call("PUT", "/storage-policy", policy)
        saved = api.post("/profiles/Once/versions", {
            "profile": {}, "base_version": None, "queue": [{"source_set": system, "revision": None}],
        })
        selection = None
        for job in saved["jobs"]:
            job = api.follow(job)
            if job["state"] != "succeeded":
                raise RuntimeError(f"selection job {job['id']} {job['state']}")
            selection = job["selection"]
        folder = api.post("/libraries", {"root": "play", "path": "atari-5200", "source_set": system, "profile": "Once"})
        api.post("/libraries", {"root": "play", "path": "atari-5200-too", "source_set": system, "profile": "Once"})
        plan = api.post(f"/libraries/{folder['id']}/plans", {"selection": selection})
        if not plan["content"].get("places_nothing"):
            raise RuntimeError("the plan doesn't say why single copy places nothing")
        made["single_copy_library"] = folder["id"]

    step("single copy on for one more system, its plan placing nothing", single_copy)
    return made, failures


def build(tree, site, target):
    """Builds the workbench into `site` and the Service under `target`; returns the Service's binary."""
    subprocess.run(
        ["cargo", "leptos", "build", "--release"],
        cwd=tree,
        check=True,
        env={**os.environ, "LEPTOS_SITE_ROOT": str(site), "CARGO_TARGET_DIR": str(target)},
    )
    return target / "release" / "stage-select"


def is_name(name):
    return NAME.fullmatch(name) is not None


def inside(path, parent):
    """`path`, resolved, once it is checked to be inside `parent`; nothing is deleted or written outside it."""
    resolved, parent = path.resolve(), parent.resolve()
    if resolved == parent or parent not in resolved.parents:
        raise SystemExit(f"{path} is not inside {parent}")
    return resolved


def remove_worktree(tree):
    """Removes the temporary worktree at `tree`, however far `git worktree add` got."""
    tree = inside(tree, WORK)
    if tree.exists():
        subprocess.run(["git", "worktree", "remove", "--force", str(tree)], cwd=ROOT)
    if tree.exists():
        shutil.rmtree(tree)
    subprocess.run(["git", "worktree", "prune"], cwd=ROOT, check=True)


def built_ref(ref, label):
    """Builds `ref` from a temporary git worktree, which it removes; returns the binary and the site."""
    tree = inside(WORK / label / "tree", WORK)
    remove_worktree(tree)
    try:
        subprocess.run(["git", "worktree", "add", "--detach", str(tree), ref], cwd=ROOT, check=True)
        site = WORK / label / "site"
        # Shared by every ref, so a later ref's build is incremental.
        return build(tree, site, OUT / ".ref-target"), site
    finally:
        remove_worktree(tree)


def clone_lists():
    dest = OUT / ".clone-lists"
    subprocess.run([str(ROOT / "tools/clone-lists/fetch"), str(dest)], cwd=ROOT, check=True)
    return dest


def stop(service):
    """Stops the Service: asks it to, waits a bounded time, then kills it, and reaps it either way."""
    if service.poll() is not None:
        return
    service.terminate()
    try:
        service.wait(timeout=10)
    except subprocess.TimeoutExpired:
        service.kill()
        service.wait()


@contextmanager
def serving(binary, site, work):
    """Runs the Service until the block ends, however it ends; yields its URL."""
    lists = clone_lists()
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    url = f"http://127.0.0.1:{port}"
    service = None
    with open(work / "service.log", "w") as log:
        try:
            service = subprocess.Popen(
                [str(binary), "--store", str(work / "store"), "serve", "--listen", f"127.0.0.1:{port}",
                 "--ui", str(site), "--dev-identity", "Screenshots", "--clone-lists", str(lists)],
                stdout=log,
                stderr=subprocess.STDOUT,
            )
            for _ in range(300):
                try:
                    urllib.request.urlopen(f"{url}/api/v1/health")
                    break
                except OSError:
                    if service.poll() is not None:
                        raise RuntimeError(f"the Service stopped; see {work / 'service.log'}")
                    time.sleep(0.1)
            else:
                raise RuntimeError("the Service didn't answer")
            yield url
        finally:
            if service is not None:
                stop(service)


def interrupted(signum, _frame):
    # Raising runs every `finally`, so the Service, the browser and a temporary worktree are cleaned up.
    raise SystemExit(128 + signum)


# The scratch folder as screenshots show it, so a PR shows no local path.
SHOWN_AS = "/srv/stage-select"

# Replaces the scratch folder's path in the page's text and fields with SHOWN_AS, and keeps replacing it in whatever
# the page renders afterwards, such as a job's error that loads after the screen settles.
MASK = """
([from, to]) => {
  const mask = () => {
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    for (let n = walker.nextNode(); n; n = walker.nextNode()) {
      if (n.nodeValue.includes(from)) n.nodeValue = n.nodeValue.split(from).join(to);
    }
    for (const f of document.querySelectorAll('input, textarea')) {
      if (f.value.includes(from)) f.value = f.value.split(from).join(to);
      if (f.placeholder.includes(from)) f.placeholder = f.placeholder.split(from).join(to);
    }
    for (const e of document.querySelectorAll('[title]')) {
      if (e.title.includes(from)) e.title = e.title.split(from).join(to);
    }
  };
  mask();
  if (!window.__masking) {
    window.__masking = new MutationObserver(mask);
    window.__masking.observe(document.body, {
      subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['title'],
    });
  }
}
"""

# True once the screen shows no visible loading note or pending status, and its fonts are in.
SETTLED = """
() => document.fonts.status === 'loaded'
  && document.querySelector('main') !== null
  && ![...document.querySelectorAll('.loading-note, .pending-status')].some((e) => e.checkVisibility())
"""


def capture(url, screens, label, work):
    from playwright.sync_api import sync_playwright

    out = inside(OUT / label, OUT)
    out.mkdir(parents=True, exist_ok=True)
    origin = urllib.parse.urlsplit(url).netloc
    foreign = set()
    checks = []

    def request(r):
        u = urllib.parse.urlsplit(r.url)
        if u.scheme in ("http", "https", "ws", "wss") and u.netloc != origin:
            foreign.add(r.url)

    with sync_playwright() as p:
        browser = p.chromium.launch()
        for theme in THEMES:
            for width in WIDTHS:
                context = browser.new_context(viewport={"width": width, "height": HEIGHT}, reduced_motion="reduce")
                context.add_init_script(f"localStorage.setItem('stage-select.theme', '{theme}')")
                context.add_init_script(RECORD_EVENTS)
                page = context.new_page()
                page.on("request", request)
                for name, route in screens.items():
                    if name in WIDE_ONLY and width < 1100:
                        continue
                    page.goto(url + route, wait_until="load")
                    if page.evaluate(SET_STORAGE, [list(PANEL_KEYS), STORAGE.get(name, {})]):
                        page.reload(wait_until="load")
                    page.evaluate(MASK, [str(work), SHOWN_AS])
                    try:
                        page.wait_for_function(SETTLED, timeout=15000)
                    except Exception:
                        print(f"capture: {name} still loading after 15 s; capturing it as it is", file=sys.stderr)
                    if name in RUNNING:
                        page.wait_for_function("() => window.__events?.readyState === 1", timeout=15000)
                        page.wait_for_timeout(500)
                        page.evaluate(RUN)
                    page.wait_for_timeout(500)
                    page.evaluate(MASK, [str(work), SHOWN_AS])
                    path = inside(out / f"{name}-{theme}-{width}.png", OUT)
                    if name in DRIVEN:
                        shot = DRIVEN[name](page)
                    else:
                        shot = None
                    if name in LAYOUT_SCREENS:
                        page.wait_for_timeout(300)
                        for passed, line in layout(page, name, width) + DRIVEN_CHECKS:
                            checks.append((passed, f"{theme}: {line}"))
                    DRIVEN_CHECKS.clear()
                    if shot is not None:
                        shot.screenshot(path=str(path))
                    else:
                        page.screenshot(path=str(path), full_page=True)
                    print(path.relative_to(ROOT), flush=True)
                context.close()
        browser.close()
    return foreign, checks


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--ref", help="capture this git ref, built in a temporary worktree, instead of this tree")
    parser.add_argument("--label", help='the folder under target/screenshots; by default "after", or the ref')
    parser.add_argument("--screens", help="comma-separated screen names to capture; by default every one")
    parser.add_argument("--route", action="append", default=[], metavar="NAME=PATH",
                        help="add or replace a screen; PATH may name {findings_set}, {audit}, {selection}, "
                             "{library}, {pending_library}, {cleanup_library}, {build} or {additions_set}")
    parser.add_argument("--list", action="store_true", help="list the screens and stop")
    parser.add_argument("--empty", action="store_true",
                        help="seed nothing, to capture the screens as a first run sees them; leaves out the screens "
                             "that show what the seed made")
    args = parser.parse_args()

    screens = dict(SCREENS)
    for item in args.route:
        name, _, path = item.partition("=")
        if not is_name(name) or not path.startswith("/"):
            parser.error(f"--route {item!r}: want NAME=/path, NAME being letters, digits, '.', '_' or '-', not starting with '.'")
        screens[name] = path
    if args.list:
        for name, route in screens.items():
            print(f"{name:24} {route}")
        return
    if args.screens:
        wanted = [s.strip() for s in args.screens.split(",") if s.strip()]
        unknown = [s for s in wanted if s not in screens]
        if unknown:
            parser.error(f"unknown screens: {', '.join(unknown)}; see --list")
        seeded = [s for s in wanted if args.empty and needs_seed(s, screens[s])]
        if seeded:
            parser.error(f"--empty seeds nothing, and these screens show what the seed made: {', '.join(seeded)}")
        screens = {s: screens[s] for s in wanted}
    elif args.empty:
        screens = {s: route for s, route in screens.items() if not needs_seed(s, route)}

    label = args.label or (re.sub(r"[^A-Za-z0-9._-]+", "-", args.ref).lstrip(".") if args.ref else "after")
    if not is_name(label):
        parser.error(f"label {label!r}: want one folder name of letters, digits, '.', '_' or '-', not starting with '.'")
    for signum in (signal.SIGINT, signal.SIGTERM):
        signal.signal(signum, interrupted)
    work = inside(WORK / label, WORK)
    for scratch in ("store", "data"):
        shutil.rmtree(inside(work / scratch, work), ignore_errors=True)
    work.mkdir(parents=True, exist_ok=True)

    if args.ref:
        binary, site = built_ref(args.ref, label)
    else:
        site = work / "site"
        binary = build(ROOT, site, Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve())

    with serving(binary, site, work) as url:
        made, failures = ({}, []) if args.empty else seed(Api(url), work / "data")
        MADE.update(made)
        routes = {}
        for name, route in screens.items():
            try:
                routes[name] = route.format(**made)
            except KeyError as e:
                print(f"capture: skipped {name}: the seed made no {e}", file=sys.stderr)
        foreign, checks = capture(url, routes, label, work)
    if checks:
        print("Layout assertions:")
        for passed, line in checks:
            print(f"  {'PASS' if passed else 'FAIL'} {line}")
    if failures:
        print(f"seed: {len(failures)} step(s) skipped: {', '.join(failures)}", file=sys.stderr)
    if foreign:
        print("The workbench requested another origin:", *sorted(foreign), sep="\n  ", file=sys.stderr)
        sys.exit(1)
    if not all(passed for passed, _ in checks):
        print("A layout assertion failed.", file=sys.stderr)
        sys.exit(1)


if __name__ == "__main__":
    main()
