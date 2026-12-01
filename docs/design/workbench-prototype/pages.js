// The pages beside Systems. Each is a head, then a list with the open row's detail beside it: no tabs that repeat a
// list, and no fold over a control. Every row and number here is synthetic.
const sysLink = (i) => `<a href="#" data-page="systems" data-sys="${i}">${esc(SYSTEMS[i].name)}</a>`;
const lens = (names, open) => `<span class="lens" role="group">${names.map((n) => `<button type="button" data-lens="${n}" aria-pressed="${n === open}">${n}</button>`).join("")}</span>`;
const rowsOf = (rows, cells) => rows.map((r, i) => `<tr data-row="${i}" aria-selected="${i === state.row}" tabindex="0">${cells(r)}</tr>`);
// A managed list: every asset is acted on where it is listed. Rows are checked one by one or all at once, and the
// bar above the list names what the checked rows can do. Destructive actions open a plan to review, never act at once.
const checked = (i) => state.checked.has(i);
const mrows = (rows, cells) => rows.map((r, i) => `<tr data-row="${i}" aria-selected="${i === state.row}" class="${checked(i) ? "checked" : ""}"><td class="ck"><input type="checkbox" data-ck="${i}" aria-label="Select this row" ${checked(i) ? "checked" : ""}></td>${cells(r, i)}</tr>`);
const mhead = (heads, total) => [`<input type="checkbox" data-ckall="${total}" aria-label="Select every row" ${state.checked.size === total && total ? "checked" : ""}>`, ...heads];
const selbar = (what, summary, actions) => `<div class="selbar${state.checked.size ? " on" : ""}">${state.checked.size
  ? `<b>${state.checked.size} selected</b><span class="dim">${summary}</span>${actions}<button class="btn small quiet" type="button" data-act="clear">Clear</button>`
  : `<span class="dim">Check ${what} to act on several at once.</span>`}</div>`;
const act = (label, name, cls = "", why = "") => `<button class="btn small ${cls}" type="button" data-act="${name}" ${why ? `disabled title="${esc(why)}"` : ""}>${label}</button>`;
const kib = (n) => (n >= 1024 ? `${(n / 1024).toFixed(1)} MiB` : `${n} KiB`);
const side = (title, body) => `<aside class="settings" aria-label="${esc(title)}"><h2>${esc(title)}</h2>${body}</aside>`;
const kv = (pairs) => `<dl class="kv">${pairs.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join("")}</dl>`;
const progress = (pct) => `<span class="bar-meter" role="img" aria-label="${pct}% done">${Array.from({ length: 10 }, (_, i) => `<i class="${i < Math.round(pct / 10) ? "on" : ""}"></i>`).join("")}</span>`;

const INGEST = [
  { st: ["check", "good", "Matches a source set"], item: "Lantern Keep (USA, Europe).zip", size: "128 KiB", sys: 0, prop: "Fill the missing game", choices: ["Fill through a repair", "Dismiss"],
    why: "Its payload matches every checksum of Lantern Keep (USA, Europe), which your source set is missing." },
  { st: ["help", "review", "No DAT match"], item: "moss-garden-hack.gb", size: "64 KiB", sys: null, prop: "Add as an addition", choices: ["Add as an addition", "Discard", "Dismiss"],
    why: "No DAT revision you hold lists this payload. As an addition it is kept by its own checksums; that is not a DAT match." },
  { st: ["loader", "active", "Arriving"], item: "tide-chart.zip.part", size: "12 KiB", sys: null, prop: "Wait", choices: ["Wait"],
    why: "Its size changed between the last two scans, so it is still being written. The folder is scanned every 60 seconds." },
  { st: ["check", "neutral", "Done"], item: "Signal Tower (USA).zip", size: "128 KiB", sys: 0, prop: "Moved", choices: ["Done"],
    why: "Ingest plan #2 moved it into your source set on 2026-11-30 03:40 UTC." },
];
const JOBS = [
  { st: ["squareX", "failed", "Failed"], job: "Audit", on: 2, pct: null, rate: "", took: "0.4 s", why: "The audit stopped before it read a file: the folder sets: NEC - PC Engine - TurboGrafx-16 can't be read. Nothing was changed.", next: "Check the root's path, then audit again." },
  { st: ["loader", "active", "Running"], job: "Audit", on: 5, pct: 62, rate: "212 MiB/s", took: "4 min 12 s", why: "Reading payloads: 2,252 of 3,632 games.", next: "" },
  { st: ["loader", "active", "Running"], job: "Audit", on: 32, pct: 18, rate: "100 MiB/s", took: "11 min 40 s", why: "Reading payloads: 1,858 of 10,325 games.", next: "" },
  { st: ["check", "good", "Succeeded"], job: "Build #1", on: 0, pct: null, rate: "", took: "2.1 s", why: "Wrote 5 games, 1.1 MiB, into play: game-boy-built. Source files unchanged.", next: "" },
  { st: ["check", "good", "Succeeded"], job: "Audit #4", on: 0, pct: null, rate: "", took: "1.3 s", why: "5 complete, 0 incomplete, 3 missing. Every payload read.", next: "" },
];
// file, place kind, place, system, set aside by, KiB, when, what restoring does ("" when it can't be restored: why)
const KEPT = [
  ["Pocket Ranger (Japan).zip", "Source set", "sets: Nintendo - Game Boy", 0, "Repair #1, repacked", 96, "2026-11-30", "Puts the original back in place of the repacked file"],
  ["Deep Current (Japan).zip", "Source set", "sets: Nintendo - Game Boy", 0, "Repair #1, set aside", 128, "2026-11-30", "Puts it back in your source set, which is then stale"],
  ["readme.txt", "Source set", "sets: Nintendo - Game Boy", 0, "Repair #1, set aside", 2, "2026-11-30", "Puts it back in your source set, which is then stale"],
  ["stray-notes.txt", "Library folder", "play: atari-2600-spare", 4, "Cleanup plan #5", 2, "2026-11-30", "Puts it back in the library folder"],
  ["Old Save (USA).sav", "Library folder", "play: atari-2600-spare", 4, "Cleanup plan #5", 8, "2026-11-30", "Puts it back in the library folder"],
  ["Canyon Glider (USA) (Proto).zip", "Library folder", "play: atari-2600", 4, "Build #2, no longer selected", 24, "2026-11-29", "Puts it back in the library folder"],
  ["unknown-dump.bin", "Ingest folder", "ingest: drop", null, "Ingest plan #1, discarded", 64, "2026-11-29", "Moves it back into the ingest folder to be assessed again"],
  ["Nintendo - Game Boy (20251201).dat", "Ingest folder", "ingest: drop", 0, "Ingest plan #1, imported", 412, "2026-11-29", "Moves it back into the ingest folder to be assessed again"],
  ["Tile Tumbler (World) (Hack).gb", "Additions set", "additions: Nintendo - Game Boy", 0, "Retired addition", 64, "2026-11-28", "Restores the addition"],
];
const ADDITIONS = [
  ["Moss Garden (Europe) (Translation)", 0, "In use", "Ingest folder drop", 64, "Moss Garden (Europe) (En,Fr,De)"],
  ["Tile Tumbler (World) (Hack)", 0, "Retired", "Ingest folder drop", 64, "Tile Tumbler (World)"],
  ["Canyon Glider (USA) (Proto 2)", 4, "In use", "Drift in play: atari-2600", 24, "Canyon Glider (USA)"],
];
const CUES = [
  ["Test - Disc Console", "redump-cues-2026-11.zip", 412, "Imported", "Kept", 3],
  ["Sony - PlayStation", "psx-cues-2026-11.zip", 10325, "Fetched", "Kept", 32],
  ["Sega - Saturn", "saturn-cues-2026-10.zip", 2823, "Fetched", "Kept", 33],
];
const DATS = SYSTEMS.slice(0, 14).map((s, i) => ({
  i, name: s.name, provider: s.provider, rev: s.provider === "MAME" ? "0.271" : i === 0 ? "20260101-000000" : "20260101-000000", revs: 1 + (i % 3),
  newer: i === 0, cue: s.provider === "Redump" ? (i === 3 ? "needs" : "has") : null, fetch: s.provider === "No-Intro" ? "You import it" : "Due in 6 days",
}));

const PAGES = {
  ingest() {
    if (state.lens === "Additions") return additionsLens();
    const it = INGEST[state.row] ?? INGEST[0];
    return `<div class="page-head"><h1>Ingest</h1>${lens(["Arriving", "Additions"], "Arriving")}<label class="dim" for="ifolder">Folder</label><select id="ifolder"><option>drop</option><option>downloads</option></select>
      <div class="actions"><button class="btn primary" type="button">Plan 2 decisions</button><button class="btn" type="button">Scan now</button></div>
      <p class="strip"><span>Folder <b>ingest: drop</b></span><span>Scanned <b>2026-11-30 03:58 UTC</b>, every <b>60 s</b></span><span>2 items wait on your decision. Nothing moves until you approve a plan.</span></p></div>
    <div class="work"><section class="pane">
      <div class="counts-row"><button class="count" type="button">${icon("check", "good")}<span>Matches a source set</span> <b>1</b></button><button class="btn small" type="button">Fill 1</button>
        <button class="count" type="button">${icon("help", "review")}<span>No DAT match</span> <b>1</b></button><button class="btn small" type="button">Add 1 as an addition</button>
        <button class="count" type="button">${icon("loader", "active")}<span>Arriving</span> <b>1</b></button><button class="count" type="button">${icon("check", "neutral")}<span>Done</span> <b>1</b></button>
        <label class="filter"><span class="visually-hidden">Filter items</span><input type="search" placeholder="Filter by item, system or status"></label></div>
      <div class="pane-body">${table(["Status", "Item", "System", "Proposed", "Your choice", "Size#"], rowsOf(INGEST, (r) => `<td>${mark(...r.st)}</td><td class="mono name">${esc(r.item)}</td><td>${r.sys === null ? '<span class="dim">None</span>' : sysLink(r.sys)}</td><td>${esc(r.prop)}</td><td><select aria-label="Choice for ${esc(r.item)}" ${r.choices.length < 2 ? "disabled" : ""}>${r.choices.map((c) => `<option>${c}</option>`).join("")}</select></td><td class="num">${r.size}</td>`))}</div>
    </section>${side(it.item, `<p class="text">${mark(...it.st)}</p><p class="text dim">${esc(it.why)}</p>${kv([["Size", `<span class="mono">${it.size}</span>`], ["CRC32", '<span class="mono">7c1f09a2</span>'], ["SHA-1", '<span class="mono">3b9d…e41a</span> <button class="btn small quiet" type="button">Copy</button>'], ["System", it.sys === null ? "None" : sysLink(it.sys)], ["Proposed", esc(it.prop)]])}<div class="side-actions"><button class="btn small" type="button">Plan this item</button><button class="btn small" type="button">Dismiss</button></div>`)}</div>`;
  },
  activity() {
    const kept = state.lens === "Kept files";
    const top = (strip, actions = "") => `<div class="page-head"><h1>Activity</h1>${lens(["Jobs", "Kept files"], kept ? "Kept files" : "Jobs")}${actions}${strip}</div>`;
    if (kept) return keptLens(top);
    const head = top('<p class="strip"><span>Reading <b>312 MiB/s</b> of <b>400 MiB/s</b> cap</span><span><b>1,204</b> files/s</span><span>CPU <b>41%</b></span><span>2 jobs running, 1 failed and not yet seen</span></p>',
      '<div class="actions"><label for="pace">Pace</label> <select id="pace"><option>Default</option><option>Gentle</option><option>Unthrottled</option></select></div>');
    const j = JOBS[state.row] ?? JOBS[0];
    return `${head}<div class="work"><section class="pane">
      <div class="counts-row"><button class="count" type="button">${icon("squareX", "failed")}<span>Failed</span> <b>1</b></button><button class="count" type="button">${icon("loader", "active")}<span>Running</span> <b>2</b></button><button class="count" type="button">${icon("check", "good")}<span>Succeeded</span> <b>2</b></button>
        <button class="btn small" type="button">Mark all failures seen</button><label class="filter"><span class="visually-hidden">Filter jobs</span><input type="search" placeholder="Filter by job or system"></label></div>
      <div class="pane-body">${table(["State", "Job", "System", "Progress", "Rate#", "Took#"], rowsOf(JOBS, (r) => `<td>${mark(...r.st)}</td><td class="name">${esc(r.job)}</td><td>${sysLink(r.on)}</td><td>${r.pct === null ? '<span class="dim">—</span>' : `${progress(r.pct)}<span class="mono">${r.pct}%</span>`}</td><td class="num">${r.rate || "—"}</td><td class="num">${r.took}</td>`))}</div>
    </section>${side(`${j.job}, ${SYSTEMS[j.on].name}`, `<p class="text t-${j.st[1]}">${mark(...j.st)}</p><p class="text">${esc(j.why)}${j.next ? ` <span class="dim">${esc(j.next)}</span>` : ""}</p>${kv([["System", sysLink(j.on)], ["Took", `<span class="mono">${j.took}</span>`], ...(j.rate ? [["Reading", `<span class="mono">${j.rate}</span> of <span class="mono">400 MiB/s</span> cap`], ["Workers", '<span class="mono">4</span> of <span class="mono">4</span> the pace allows']] : [])])}<div class="side-actions">${j.pct === null ? `<button class="btn small" type="button">${j.st[2] === "Failed" ? "Audit again" : "Open what it made"}</button>` : '<button class="btn small" type="button">Cancel the job…</button>'}</div>`)}</div>`;
  },
  profiles() {
    const leave = ["Add-ons", "Aftermarket", "Applications", "Audio", "Bad dumps", "BIOS", "Bonus discs", "Coverdiscs", "Demos, kiosks and samples", "Educational", "Manuals", "Multimedia", "Pirate", "Preproduction", "Promotional", "Unlicensed", "Video"];
    const on = new Set(["Bad dumps", "Demos, kiosks and samples", "Pirate", "Preproduction"]);
    const opts = ["Prefer versions that support RetroAchievements", "Prefer the oldest production versions", "Follow the region order strictly", "Prefer licensed versions", "Keep every version, not one per game"];
    const order = (xs) => `<div class="order">${xs.map((x, i) => `<span><b>${i + 1}</b>${x}</span>`).join("")}<button class="btn small" type="button">Add…</button></div>`;
    const groups = GAME_BOY.groups;
    return `<div class="page-head"><h1>Selection profiles</h1>
      <div class="actions"><span class="dim">2 unsaved changes</span><button class="btn primary" type="button">Save version 2</button><button class="btn" type="button">Discard changes</button><button class="btn" type="button">New profile</button></div></div>
    <div class="work wide">
      <section class="pane plist" aria-label="Your profiles"><div class="pane-head"><h2>Profiles</h2></div>
        <button type="button" aria-pressed="true">Everyday<small>Version 1 · 7 library folders</small></button>
        <button type="button" aria-pressed="false">Handheld<small>Version 3 · 2 library folders</small></button></section>
      <section class="pane"><div class="pane-head"><h2>Everyday</h2><span class="sum">Version 1, the newest.</span>
        <div class="right"><label for="scope">Settings for</label><select id="scope"><option>Every system (your defaults)</option><option>Nintendo - Game Boy</option><option>Sega - Mega Drive - Genesis</option><option>MAME 0.271</option></select><button class="btn small" type="button">Reset to defaults</button></div></div>
        <div class="pane-body"><div class="form">
          <fieldset><legend>Regions, in order</legend>${order(["USA", "World", "Europe", "Japan"])}</fieldset>
          <fieldset><legend>Languages, in order</legend>${order(["English"])}</fieldset>
          <fieldset><legend>Video standards, in order</legend>${order(["NTSC", "PAL"])}</fieldset>
          <fieldset><legend>Options</legend>${opts.map((o, i) => `<label><input type="checkbox" ${i === 0 ? "checked" : ""}>${o}</label>`).join("")}</fieldset>
          <fieldset style="grid-column:1/-1"><legend>Leave out</legend><div class="cols" style="grid-template-columns:repeat(auto-fit,minmax(200px,1fr))">${leave.map((l) => `<label><input type="checkbox" ${on.has(l) ? "checked" : ""}>${l}</label>`).join("")}</div></fieldset>
          <fieldset><legend>Always include</legend><input type="text" aria-label="Always include" placeholder="One name per line"></fieldset>
          <fieldset><legend>Always exclude</legend><input type="text" aria-label="Always exclude" placeholder="One name per line"></fieldset>
        </div></div>
        <p class="pane-foot"><span>Used by 7 library folders</span><span>3 versions saved</span><span><a href="#">Retire this profile…</a></span></p></section>
      <section class="pane" aria-label="Selection preview"><div class="pane-head"><h2>Preview</h2><div class="right"><label for="against">Against</label><select id="against"><option>Nintendo - Game Boy</option><option>Atari - 2600</option></select></div></div>
        <div class="counts-row"><button class="count" type="button">${icon("check", "good")}<span>Kept</span> <b>7</b></button><button class="count" type="button">${icon("copy", "neutral")}<span>Clones</span> <b>1</b></button><button class="count" type="button">${icon("off", "neutral")}<span>Left out</span> <b>1</b></button><button class="count" type="button">${icon("help", "review")}<span>Unresolved</span> <b>0</b></button></div>
        <p class="note">${icon("check", "good")}<span>Your changes choose the same 7 games selection #2 chose, and leave out the same 1.</span></p>
        <div class="pane-body">${table(["Status", "Game group", "Kept"], groups.map((g) => `<tr><td>${g[1] === "chosen" ? mark("check", "good", "Kept") : mark("off", "neutral", "Left out")}</td><td>${esc(g[0])}</td><td>${g[1] === "chosen" ? esc(g[2]) : `<span class="dim">${esc(g[5])}</span>`}</td></tr>`))}</div></section>
    </div>`;
  },
  dats() {
    const d = DATS[state.row] ?? DATS[0];
    const cue = (r) => (r.cue === null ? '<span class="dim">Not needed</span>' : r.cue === "needs" ? mark("triangle", "review", "Needs one") : mark("check", "good", "Imported"));
    if (state.lens === "Cue packs") return cueLens();
    const sel = [...state.checked], inUse = sel.length > 0;
    return `<div class="page-head"><h1>DATs</h1>${lens(["Revisions", "Cue packs"], "Revisions")}
      <div class="actions"><button class="btn primary" type="button">Import a DAT</button><button class="btn" type="button">Import a cue pack</button><button class="btn" type="button">Fetch what's due</button></div></div>
    <div class="work"><section class="pane">
      <div class="counts-row"><button class="count" type="button">${icon("clock", "review")}<span>Newer revision waiting</span> <b>1</b></button><button class="count" type="button">${icon("triangle", "review")}<span>Needs a cue pack</span> <b>1</b></button><button class="count" type="button">${icon("squareX", "failed")}<span>Fetch failed</span> <b>0</b></button>
        <label class="filter"><span class="visually-hidden">Filter DATs</span><input type="search" placeholder="Filter by DAT or provider"><span class="mono dim">${DATS.length} of ${SYSTEMS.length}</span></label></div>
      ${selbar("DATs", "Their newest revisions", act("Download", "noop") + act("Fetch now", "noop") + act("Delete older revisions…", "noop", "danger") + act("Delete the DAT…", "noop", "danger", "A source set uses each of these DATs. Unregister it first."))}
      <div class="pane-body">${table(mhead(["DAT", "Provider", "Newest revision", "Revisions#", "Cue pack", "Fetching"], DATS.length), mrows(DATS, (r) => `<td class="name">${esc(r.name)}</td><td>${esc(r.provider)}</td><td class="mono">${r.newer ? `${mark("clock", "review", "20260201-000000")}` : r.rev}</td><td class="num">${r.revs + (r.newer ? 1 : 0)}</td><td>${cue(r)}</td><td class="dim">${r.fetch}</td>`))}</div>
    </section>${side(d.name, `${d.newer ? `<p class="text">${mark("clock", "review", "A newer revision waits")}</p><p class="text dim">Your source set was last audited against 20260101-000000. Audit it against 20260201-000000 when you choose; nothing starts by itself.</p>` : ""}${kv([["Provider", esc(d.provider)], ["Used by", sysLink(d.i)], ["Cue pack", cue(d)], ["Fetching", d.fetch]])}
      <h3>Revisions</h3>${(d.newer ? ["20260201-000000", d.rev] : [d.rev]).map((r) => `<div class="set"><span class="mono">${r}</span><span class="val"><button class="btn small" type="button">Download</button><button class="btn small danger" type="button" ${r === d.rev && !d.newer ? 'disabled title="The latest audit used this revision"' : ""}>Delete…</button></span></div>`).join("")}`)}</div>`;
  },
  settings() {
    const g = SETTINGS.find((x) => x.name === state.lens) ?? SETTINGS[0];
    const at = Math.min(state.row, g.rows.length - 1);
    return `<div class="page-head"><h1>Settings</h1>
      <div class="actions"><span class="dim">No unsaved changes</span><button class="btn primary" type="button" disabled>Save</button></div>
      <p class="strip"><span>Your defaults for every system, and which systems differ. A system's page edits the same settings for that system alone.</span></p></div>
    <div class="work wide">
      <section class="pane plist" aria-label="Groups of settings"><div class="pane-head"><h2>Groups</h2></div>
        ${SETTINGS.map((x) => `<button type="button" data-lens="${x.name}" aria-pressed="${x === g}">${x.name}<small>${x.note}</small></button>`).join("")}</section>
      <section class="pane"><div class="pane-head"><h2>${g.name}</h2><span class="sum">${g.sum}</span></div>
        <div class="pane-body">${g.rows.map((r, i) => `<div class="set" data-setrow="${i}" aria-current="${i === at}"><label for="set-${i}">${r.label}</label><span class="val">${differs(r)}${r.control.replace("<select", `<select id="set-${i}"`).replace("<input", `<input id="set-${i}"`)}</span><small>${r.help}</small></div>`).join("")}
        ${g.table ? `<h3 class="open-folder">Your roots</h3>${g.table()}` : ""}</div></section>
      <div id="set-side" class="side-wrap">${settingSide(g, at)}</div>
    </div>`;
  },
};

// Settings, in groups. `over` lists the systems that set their own value: [system, its value]. Without it, the
// setting applies everywhere and no system can differ.
const pick = (...opts) => `<select>${opts.map((o) => `<option>${o}</option>`).join("")}</select>`;
const tick = (on) => `<input type="checkbox" ${on ? "checked" : ""}>`;
const text = (v, size = 8, unit = "") => `<input type="text" class="mono" value="${v}" size="${size}">${unit ? ` <span>${unit}</span>` : ""}`;
const differs = (r) => (!r.over ? "" : r.over.length ? `<span class="differ">${r.over.length === 1 ? "1 system differs" : r.over.length + " systems differ"}</span>` : '<span class="differ none">Every system</span>');
const SETTINGS = [
  { name: "Storage", note: "6 settings on systems differ", sum: "How games are stored. Each is a default a system can set for itself.", rows: [
    { label: "Source sets store games as", control: pick("TorrentZip", "Loose", "Loose folder", "CHD for discs"), over: [[32, "CHD for discs"], [33, "CHD for discs"]], help: "The form a repair brings each game to.",
      effect: "Changing this makes the next repair of 38 source sets propose repacking their games. Nothing is rewritten until you approve each plan. The 2 systems that differ keep their own." },
    { label: "Play libraries store games as", control: pick("TorrentZip", "Loose", "Loose folder", "CHD for discs"), over: [[32, "CHD for discs"], [33, "CHD for discs"], [34, "CHD for discs"]], help: "The form a build writes each game in.",
      effect: "Changing this makes the next build of 41 library folders plan to write every game again in the new form." },
    { label: "Single copy", control: tick(false), over: [], help: "A game already in the right form is moved into one library folder, not copied.",
      effect: "Turning this on changes nothing until each system names the library folder that holds its placed games. None has one yet." },
    { label: "Place converted games too", control: tick(false), over: [], help: "With single copy, also place games a build had to convert.", effect: "Has no effect while single copy is off." },
    { label: "Delete originals after conversion", control: tick(false), over: [[32, "On"]], help: "Off, a converted game's original becomes a kept file.",
      effect: "Turning this on stops repairs keeping converted originals. A deleted original can't be restored. 1 system already does this." },
    { label: "Disc layout", control: pick("ES-DE", "Flat"), over: [], help: "Where a multi-disc game's discs and playlist go in a library folder.", effect: "Changing this makes the next build of 9 library folders plan to move their multi-disc games." },
    { label: "CHD time limit", control: text("600", 5, "seconds, plus") + " " + text("240", 4, "a GiB"), help: "The longest a disc's conversion may run.", effect: "Applies to conversions that start after you save." },
  ] },
  { name: "Selection", note: "2 systems differ", sum: "What a new library folder selects with.", rows: [
    { label: "Selection profile", control: pick("Everyday", "Handheld"), over: [[5, "Handheld"], [6, "Handheld"]], help: "The profile a system's selection uses unless it names its own.",
      effect: "Changing this makes 38 systems' selections out of date. Each next build is a plan that shows what would be added and set aside." },
    { label: "Build additions too", control: tick(false), over: [], help: "A build also writes the system's additions into its library folders.", effect: "Turning this on adds 3 additions to the next builds of 2 systems." },
  ] },
  { name: "Source sets", note: "Checked every 360 minutes", sum: "How source sets are registered, checked and remembered.", rows: [
    { label: "Check for changed files every", control: text("360", 6, "minutes"), help: "0 checks only when you ask.", effect: "A check reads names, sizes and times, never payloads. At 360 minutes, 40 systems are checked 4 times a day." },
    { label: "Full audits kept for each source set", control: text("20", 5), help: "Older audits are dropped; the newest is always kept.", effect: "Lowering this drops older audits at the next audit of each system. 3 systems hold more than 10." },
    { label: "Full selections kept for each source set", control: text("20", 5), help: "Older selections are dropped.", effect: "Lowering this drops older selections at each system's next selection." },
    { label: "Path proposed for a source set", control: text("{provider}/{dat}", 22), help: "What registration proposes under a root.", effect: "A new source set for No-Intro's Game Boy DAT would be proposed at <span class='mono'>sets: No-Intro/Nintendo - Game Boy</span>. Registered source sets don't move." },
    { label: "Path proposed for a library folder", control: text("{platform}", 22), help: "What a new library folder proposes under a root.", effect: "A new library folder for Game Boy would be proposed at <span class='mono'>play: gb</span>." },
  ] },
  { name: "Jobs", note: "Default pace, 4 at once", sum: "How hard Stage Select works your disks and CPU.", rows: [
    { label: "Pace", control: pick("Default", "Gentle", "Unthrottled"), help: "The share of every ceiling that all jobs use.", effect: "Reaches jobs already running. Gentle would slow the 2 running audits from 312 MiB/s to about 100 MiB/s." },
    { label: "Ceilings", control: '<span class="mono">4</span> jobs, <span class="mono">8</span> hash workers <button class="btn small" type="button">Adjust</button><button class="btn small" type="button">Calibrate</button>', help: "From the calibration of 2026-11-29. Each root can have its own.", effect: "Calibration reads and writes test files in each root to measure it. It changes none of your files." },
    { label: "Largest 7z dictionary", control: text("128", 5, "MiB"), help: "A 7z in an ingest folder that needs more is refused.", effect: "At 128 MiB, reading one such archive may use about 160 MiB of memory for each archive worker." },
  ] },
  { name: "Fetching DATs", note: "Redump on, MAME off", sum: "Whether newer DAT revisions are fetched for you. A fetched revision never starts an audit.", rows: [
    { label: "Fetch from Redump", control: tick(true), help: "Checked once a day. 8 of your DATs come from Redump.", effect: "Turning this off leaves 8 DATs for you to import by hand." },
    { label: "Fetch from MAME", control: tick(false), help: "With its support files.", effect: "Turning this on fetches the newest MAME release when it appears. 1 of your DATs comes from MAME." },
  ] },
  { name: "Ingest folders", note: "2 folders", sum: "When each ingest folder is scanned.", rows: [
    { label: "drop: assess an item unchanged for", control: text("60", 5, "seconds"), help: "An item still being written waits.", effect: "Raise this if items arrive slowly, such as over a network copy." },
    { label: "drop: scan on its own every", control: text("60", 5, "minutes"), help: "Empty scans only when you ask.", effect: "The folder was last scanned at 03:58 UTC and would next be scanned at 04:58." },
    { label: "downloads: assess an item unchanged for", control: text("300", 5, "seconds"), help: "An item still being written waits.", effect: "Raise this if items arrive slowly." },
    { label: "downloads: scan on its own every", control: text("", 5, "minutes"), help: "Empty scans only when you ask.", effect: "This folder is scanned only when you choose Scan now." },
  ] },
  { name: "RomM", note: "On, connected", sum: "Asks your RomM to scan a platform after a build changes it. A RomM that is down never stops a build.", rows: [
    { label: "Use RomM", control: tick(true), help: "Needs the address, the token and the root below.", effect: "Turning this off stops scan requests and updates to the Additions collection. Nothing in RomM is removed.", romm: true },
    { label: "Address", control: text("https://romm.example", 24), help: "With no path after it. Use https unless RomM is on your own network.", effect: "Your saved token is sent only to the address it was saved with. Changing the address asks for the token again.", romm: true },
    { label: "Token", control: '<span>Set</span> <button class="btn small" type="button">Replace</button><button class="btn small" type="button">Clear</button>', help: "Write-only: it can be replaced or cleared, not read. Every backup of the store holds it.", effect: "Use a client token of a user that isn't an admin.", romm: true },
    { label: "Root that is RomM's library", control: pick("play", "None"), help: "The folder whose subfolders RomM reads as platforms.", effect: "Each library folder directly in this root is the platform its folder name gives.", romm: true },
    { label: "Connection", control: '<button class="btn small" type="button">Test the connection</button>', help: "Tests the address and token as entered, without saving them.", effect: "", romm: true },
  ] },
  { name: "Notifications", note: "Off", sum: "Posts events to a URL you choose.", rows: [
    { label: "Webhook URL", control: '<span>Not set</span> <button class="btn small" type="button">Set</button>', help: "Write-only once saved.", effect: "Nothing is posted until a URL is set." },
    { label: "Signing secret", control: '<span>Not set</span> <button class="btn small" type="button">Set</button>', help: "Each event is signed with it, so the receiver can tell it is yours.", effect: "" },
    { label: "Events", control: '<span>Failures only</span> <button class="btn small" type="button">Choose</button>', help: "Which events are posted.", effect: "With failures only, the last 7 days would have posted 1 event." },
    { label: "Your workbench's address", control: text("", 24), help: "Used for the links in each event.", effect: "Empty, events carry no links." },
    { label: "Test", control: '<button class="btn small" type="button" disabled title="Set a webhook URL first">Send a test event</button>', help: "", effect: "" },
  ] },
  { name: "Roots", note: "5 roots", sum: "The folders Stage Select may work in. It reads nothing outside them.", rows: [
    { label: "File mode", control: text("0644", 6), where: "Every root, unless you give a root its own when you edit it. None has its own.", help: "For files Stage Select writes.", effect: "Applies to files written after you save. Existing files keep their mode." },
    { label: "Folder mode", control: text("0755", 6), where: "Every root, unless you give a root its own when you edit it. None has its own.", help: "For folders Stage Select makes.", effect: "Applies to folders made after you save." },
    { label: "Group", control: text("", 12), where: "Every root, unless you give a root its own when you edit it. None has its own.", help: "Empty keeps the default of the system Stage Select runs on.", effect: "Applies to files and folders written after you save." },
  ], table: () => `<div class="selbar"><button class="btn small" type="button">Register a root</button></div>` + table(["Name", "Kind", "Path", "Holds", ""], [["Source sets", "sets", "/srv/stage-select/sets", "Read-only; repairs may change 38", "40 source sets"], ["Play library", "play", "/srv/stage-select/play", "Writable", "44 library folders"], ["Ingest", "drop", "/srv/stage-select/drop", "Writable", "4 items"], ["Ingest", "downloads", "/srv/stage-select/downloads", "Writable", "0 items"], ["Additions", "additions", "/srv/stage-select/additions", "Writable", "1 additions set"]].map((r) => `<tr title="${r[3]}"><td class="mono">${r[1]}</td><td>${r[0]}</td><td class="mono">${r[2]}</td><td class="dim">${r[4]}</td><td class="num"><button class="btn small" type="button">Edit</button></td></tr>`)) },
  { name: "About", note: "Licences and setup", sum: "Where selection comes from, and the licences of what Stage Select is built on.", rows: [
    { label: "About Stage Select", control: '<button class="btn small" type="button">Open About</button>', help: "The selection engine, the default orders, clone lists and icons.", effect: "" },
    { label: "First-run setup", control: '<button class="btn small" type="button">Set up again</button>', help: "Walks through roots, DATs and your first system again. It changes nothing until you save.", effect: "" },
  ] },
];
const ROMM_FOLDERS = [["play: gb", 0, "gb", true], ["play: gba", 5, "gba", true], ["play: psx", 32, "psx", true], ["play: atari-2600", 4, "atari2600", true], ["play: handheld/gbc", 6, "", "Nested deeper than RomM reads"], ["spare: atari-2600-spare", 4, "", "Outside RomM's root"]];
function settingSide(g, at) {
  const r = g.rows[at];
  const body = [];
  if (r.effect) body.push(`<h3>What changing it does</h3><p class="text">${r.effect}</p>`);
  if (r.romm) body.push(`<h3>Connection</h3>${kv([["RomM", `${mark("check", "good", "Reached")}, version <span class="mono">5.4</span>, tested`], ["Signs in as", "stage-select, not an admin"], ["Scopes", mark("check", "good", "All 6 it needs")], ["Last scan asked", '<span class="mono">2026-11-30 03:52 UTC</span>, gb: scanned']])}
    <h3>Library folders and their platforms</h3>${table(["Library folder", "Platform"], ROMM_FOLDERS.map((f) => `<tr title="${esc(SYSTEMS[f[1]].name)}"><td class="mono"><a href="#" data-page="systems" data-sys="${f[1]}">${f[0]}</a></td><td class="wrap">${f[3] === true ? `<span class="mono">${f[2]}</span>` : mark("triangle", "review", f[3])}</td></tr>`))}`);
  else if (r.over) body.push(`<h3>Systems that differ</h3>${r.over.length
    ? `${selbar("systems", "", act("Reset to your default", "noop"))}${table(mhead(["System", "Its value"], r.over.length), r.over.map(([i, v], k) => `<tr class="${checked(k) ? "checked" : ""}"><td class="ck"><input type="checkbox" data-ck="${k}" aria-label="Select ${esc(SYSTEMS[i].name)}" ${checked(k) ? "checked" : ""}></td><td>${sysLink(i)}</td><td>${esc(v)}</td></tr>`))}<p class="text dim">The other ${SYSTEMS.length - r.over.length} systems use your default.</p>`
    : `<p class="text dim">None. All ${SYSTEMS.length} systems use your default. A system can set its own on its page.</p>`}`);
  else body.push(`<h3>Where it applies</h3><p class="text dim">${r.where ?? "Everywhere. No system sets its own."}</p>`);
  return side(r.label, `${r.help ? `<p class="text">${r.help}</p>` : ""}${body.join("")}`);
}

function keptLens(head) {
  const places = ["Source set", "Library folder", "Ingest folder", "Additions set"];
  const total = KEPT.reduce((a, r) => a + r[5], 0), sel = [...state.checked].sort((a, b) => a - b).map((i) => KEPT[i]);
  const selKib = sel.reduce((a, r) => a + r[5], 0), selPlaces = [...new Set(sel.map((r) => r[2]))];
  const k = KEPT[state.row] ?? KEPT[0];
  const strip = `<p class="strip keeps">${places.map((p) => `<span>${p}s <b>${kib(KEPT.filter((r) => r[1] === p).reduce((a, r) => a + r[5], 0))}</b></span>`).join("")}<span>Kept in all <b>${kib(total)}</b>, ${KEPT.length} files</span></p>`;
  if (state.plan) {
    const verb = state.plan.what === "delete" ? "Delete" : "Restore", done = state.plan.done;
    return `${head(strip)}<div class="work one"><section class="pane">
      <div class="pane-head"><h2>${verb} ${sel.length} kept file${sel.length > 1 ? "s" : ""}</h2><span class="sum">${verb}s ${kib(selKib)} in ${selPlaces.length} place${selPlaces.length > 1 ? "s" : ""}. One plan for each place, approved together.</span></div>
      <div class="approve">${done ? `${icon("check", "good")}<p><b style="color:var(--text)">All ${sel.length} done.</b> ${state.plan.what === "delete" ? `${kib(selKib)} freed.` : "Each source set a file went back into is now stale; its next audit settles it."}</p><button class="btn" type="button" data-act="plan-close">Back to kept files</button>`
        : `<button class="btn primary" type="button" data-act="plan-approve">Approve ${selPlaces.length} plan${selPlaces.length > 1 ? "s" : ""} and ${verb.toLowerCase()} ${sel.length} file${sel.length > 1 ? "s" : ""}</button><button class="btn" type="button" data-act="plan-close">Cancel</button><p>${state.plan.what === "delete" ? "A deleted kept file is gone for good." : "Nothing is overwritten: a file goes back only while its name is free."}</p>`}</div>
      <div class="pane-body">${table(["Plan", "Kept in", "File", "What happens", "Size#", "Outcome"], sel.map((r) => `<tr><td class="mono">#${7 + selPlaces.indexOf(r[2])}</td><td class="mono">${esc(r[2])}</td><td class="mono">${esc(r[0])}</td><td class="dim">${state.plan.what === "delete" ? "Deleted" : esc(r[7])}</td><td class="num">${kib(r[5])}</td><td>${done ? mark("check", "good", "Done") : ""}</td></tr>`))}</div></section></div>`;
  }
  return `${head(strip)}<div class="work"><section class="pane">
    <div class="counts-row"><label class="dim" for="kplace">Kept in</label><select id="kplace"><option>Every place</option>${places.map((p) => `<option>${p}s</option>`).join("")}</select>
      <label class="dim" for="kkind">Set aside by</label><select id="kkind"><option>Anything</option><option>A repair</option><option>A build or cleanup</option><option>An ingest plan</option><option>Retiring an addition</option></select>
      <label class="dim" for="kage">Older than</label><select id="kage"><option>Any age</option><option>7 days</option><option>30 days</option><option>90 days</option></select>
      <label class="filter"><span class="visually-hidden">Filter kept files</span><input type="search" placeholder="Filter by file or folder"><span class="mono dim">${KEPT.length} of ${KEPT.length}</span></label></div>
    ${selbar("kept files", `${kib(selKib)} in ${selPlaces.length} place${selPlaces.length === 1 ? "" : "s"}`, act("Restore…", "plan-restore") + act("Delete…", "plan-delete", "danger"))}
    <div class="pane-body">${table(mhead(["File", "Kept in", "Set aside by", "Size#", "When"], KEPT.length), mrows(KEPT, (r) => `<td class="mono name">${esc(r[0])}</td><td class="mono">${esc(r[2])}</td><td>${esc(r[4])}</td><td class="num">${kib(r[5])}</td><td class="mono dim">${r[6]}</td>`))}</div>
  </section>${side(k[0], `${kv([["Kept in", `<span class="mono">${esc(k[2])}</span>`], ["System", k[3] === null ? "None" : sysLink(k[3])], ["Set aside by", esc(k[4])], ["Size", `<span class="mono">${kib(k[5])}</span>`], ["Restoring", esc(k[7])]])}<div class="side-actions"><button class="btn small" type="button" data-act="one-restore">Restore…</button><button class="btn small danger" type="button" data-act="one-delete">Delete…</button></div>`)}</div>`;
}
function additionsLens() {
  const a = ADDITIONS[state.row] ?? ADDITIONS[0], sel = [...state.checked].map((i) => ADDITIONS[i]);
  const anyRetired = sel.some((r) => r[2] === "Retired"), anyUsed = sel.some((r) => r[2] === "In use");
  return `<div class="page-head"><h1>Ingest</h1>${lens(["Arriving", "Additions"], "Additions")}
    <p class="strip"><span>Files no DAT knows that you chose to keep, in an additions set for each system. <b>${ADDITIONS.length}</b> additions, <b>${kib(ADDITIONS.reduce((x, r) => x + r[4], 0))}</b></span></p></div>
  <div class="work"><section class="pane">
    <div class="counts-row"><button class="count" type="button">${icon("check", "good")}<span>In use</span> <b>2</b></button><button class="count" type="button">${icon("archive", "neutral")}<span>Retired</span> <b>1</b></button>
      <label class="filter"><span class="visually-hidden">Filter additions</span><input type="search" placeholder="Filter by name or system"></label></div>
    ${selbar("additions", "", act("Download", "noop") + act("Restore", "noop", "", anyRetired ? "" : "None of these is retired") + act("Retire…", "noop", "danger", anyUsed ? "" : "Each of these is already retired"))}
    <div class="pane-body">${table(mhead(["State", "Addition", "System", "From", "Size#"], ADDITIONS.length), mrows(ADDITIONS, (r) => `<td>${r[2] === "In use" ? mark("check", "good", "In use") : mark("archive", "neutral", "Retired")}</td><td class="name">${esc(r[0])}</td><td>${sysLink(r[1])}</td><td class="dim">${esc(r[3])}</td><td class="num">${kib(r[4])}</td>`))}</div>
  </section>${side(a[0], `<div class="set"><label for="aname">Name</label><input id="aname" type="text" value="${esc(a[0])}" size="26"></div><div class="set"><label for="aparent">Parent game</label><input id="aparent" type="text" value="${esc(a[5])}" size="26"></div>
    ${kv([["System", sysLink(a[1])], ["From", esc(a[3])], ["Size", `<span class="mono">${kib(a[4])}</span>`], ["SHA-1", '<span class="mono">9f02…77c1</span> <button class="btn small quiet" type="button">Copy</button>']])}
    <p class="text dim">Kept by its own checksums. That is not a DAT match.</p>
    <div class="side-actions"><button class="btn small" type="button">Save name</button><button class="btn small" type="button">Download</button>${a[2] === "Retired" ? '<button class="btn small" type="button">Restore</button>' : '<button class="btn small danger" type="button">Retire…</button>'}</div>`)}</div>`;
}
function cueLens() {
  const c = CUES[state.row] ?? CUES[0];
  return `<div class="page-head"><h1>DATs</h1>${lens(["Revisions", "Cue packs"], "Cue packs")}
    <div class="actions"><button class="btn primary" type="button">Import a cue pack</button><button class="btn" type="button">Fetch what's due</button></div></div>
  <div class="work"><section class="pane">
    <div class="counts-row"><button class="count" type="button">${icon("triangle", "review")}<span>DATs that need one</span> <b>1</b></button><button class="count" type="button">${icon("check", "good")}<span>Kept</span> <b>3</b></button>
      <label class="filter"><span class="visually-hidden">Filter cue packs</span><input type="search" placeholder="Filter by DAT or file"></label></div>
    ${selbar("cue packs", "", act("Download", "noop") + act("Remove…", "noop", "danger"))}
    <div class="pane-body">${table(mhead(["DAT", "File", "Cue sheets#", "Origin", "File kept"], CUES.length), mrows(CUES, (r) => `<td class="name">${esc(r[0])}</td><td class="mono">${esc(r[1])}</td><td class="num">${num(r[2])}</td><td>${r[3]}</td><td>${mark("check", "good", r[4])}</td>`))}</div>
  </section>${side(c[1], `${kv([["DAT", esc(c[0])], ["Used by", sysLink(c[5])], ["Cue sheets", `<span class="mono">${num(c[2])}</span>`], ["Origin", c[3]]])}<p class="text dim">Without it, a repair writes each disc's cue sheet from the DAT's checksums alone.</p><div class="side-actions"><button class="btn small" type="button">Download</button><button class="btn small danger" type="button">Remove…</button></div>`)}</div>`;
}
