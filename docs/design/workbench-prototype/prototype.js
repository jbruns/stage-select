// The prototype's behaviour: the systems panel (three views and a rail), the pipeline, and the open stage.
// Vanilla JS over synthetic data; the workbench itself is Leptos and shares none of this.
const $ = (sel, root = document) => root.querySelector(sel);
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const num = (n) => n.toLocaleString("en");

const ICONS = {
  check: '<circle cx="12" cy="12" r="9.5"/><path d="m8.5 12 2.5 2.5 4.5-5"/>',
  dashed: '<circle cx="12" cy="12" r="9.5" stroke-dasharray="3.2 3.2"/><circle cx="12" cy="12" r="1.2"/>',
  off: '<circle cx="12" cy="12" r="9.5"/><path d="m5.5 5.5 13 13"/>',
  circleMinus: '<circle cx="12" cy="12" r="9.5"/><path d="M8 12h8"/>',
  shield: '<path d="M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.6 0C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.2-2.7a1.2 1.2 0 0 1 1.6 0C14.5 3.8 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>',
  wrench: '<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.8-3.8a6 6 0 0 1-8 8l-6.9 6.9a2.1 2.1 0 0 1-3-3l6.9-6.9a6 6 0 0 1 8-8z"/>',
  triangle: '<path d="m21.7 18-8-14a2 2 0 0 0-3.4 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.7-3z"/><path d="M12 9v4M12 17h.01"/>',
  clock: '<circle cx="12" cy="12" r="9.5"/><path d="M12 6.5V12l3.5 2"/>',
  help: '<circle cx="12" cy="12" r="9.5"/><path d="M9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3M12 17h.01"/>',
  squareX: '<rect x="3" y="3" width="18" height="18" rx="2"/><path d="m15 9-6 6M9 9l6 6"/>',
  loader: '<path d="M12 2v4M12 18v4M4.9 4.9l2.9 2.9M16.2 16.2l2.9 2.9M2 12h4M18 12h4M4.9 19.1l2.9-2.9M16.2 7.8l2.9-2.9"/>',
  box: '<path d="M21 8 12 3 3 8v8l9 5 9-5zM3 8l9 5 9-5M12 13v8"/>',
  archive: '<rect x="2" y="3" width="20" height="5" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8M10 12h4"/>',
  pencil: '<path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  copy: '<rect x="8" y="8" width="13" height="13" rx="2"/><path d="M4 16V5a1 1 0 0 1 1-1h11"/>',
  cells: '<rect x="3" y="3" width="7.5" height="7.5"/><rect x="13.5" y="3" width="7.5" height="7.5"/><rect x="3" y="13.5" width="7.5" height="7.5"/><rect x="13.5" y="13.5" width="7.5" height="7.5"/>',
  tiles: '<rect x="3" y="3" width="18" height="18"/><path d="M3 9h18M3 15h18M9 3v18M15 3v18"/>',
  list: '<path d="M3 6h18M3 12h18M3 18h18"/>',
  panelClose: '<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M9 3v18M16 15l-3-3 3-3"/>',
  panelOpen: '<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M9 3v18M14 9l3 3-3 3"/>',
  theme: '<circle cx="12" cy="12" r="9.5"/><path d="M12 2.5v19a9.5 9.5 0 0 0 0-19z" fill="currentColor"/>',
};
const icon = (name, tone = "") => `<svg class="i ${tone ? "t-" + tone : ""}" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name]}</svg>`;
const mark = (iconName, tone, label) => `<span class="st">${icon(iconName, tone)}<span>${esc(label)}</span></span>`;

const GAME = {
  complete: { label: "Complete", tone: "good", icon: "check" },
  incomplete: { label: "Incomplete", tone: "review", icon: "dashed" },
  missing: { label: "Missing", tone: "neutral", icon: "off" },
};
const KIND = {
  repack: { label: "Repack", tone: "active", icon: "box" },
  rename: { label: "Rename", tone: "active", icon: "pencil" },
  aside: { label: "Set aside", tone: "review", icon: "archive" },
};

// ---- State, kept in the URL's hash (system and stage) and in local storage (how the panel looks).
const store = {
  get(key, fallback) { try { return localStorage.getItem("ss-proto." + key) ?? fallback; } catch { return fallback; } },
  set(key, value) { try { localStorage.setItem("ss-proto." + key, value); } catch { /* the page works without it */ } },
};
const hash = new URLSearchParams(location.hash.slice(1));
const state = {
  sys: Math.min(Math.max(+hash.get("s") || 0, 0), SYSTEMS.length - 1),
  stage: hash.get("stage"),
  // A link may name the view, the rail and the theme; otherwise they are as you last left them.
  view: hash.get("view") || store.get("view", SYSTEMS.length > 12 ? "tiles" : "cells"),
  collapsed: hash.has("panel") ? hash.get("panel") === "rail" : store.get("collapsed", "0") === "1",
  page: hash.get("p") || "systems",
  row: +hash.get("row") || 0, lens: hash.get("lens"),
  checked: new Set((hash.get("ck") || "").split(",").filter(Boolean).map(Number)), plan: hash.get("plan") ? { what: hash.get("plan"), done: false } : null, // the rows checked in the open list, and the plan made from them
  query: "",
  only: null, // a status group the panel filters on
  gameFilter: null,
  approved: false, folder: 0, built: false,
};

// ---- Deriving what the panel and the pipeline show.
const split = (name) => {
  const at = name.indexOf(" - ");
  return at < 0 ? ["", name] : [name.slice(0, at), name.slice(at + 3)];
};
const meter = (s, n) => {
  const total = s.c + s.i + s.m;
  if (!total) return `<span class="meter none" aria-hidden="true">${"<i></i>".repeat(n)}</span>`;
  // Every count above zero gets at least one segment; the rest are shared in proportion.
  const counts = [s.c, s.i, s.m];
  let seg = counts.map((v) => (v ? Math.max(1, Math.round((v / total) * n)) : 0));
  while (seg.reduce((a, b) => a + b) > n) seg[seg.indexOf(Math.max(...seg))]--;
  while (seg.reduce((a, b) => a + b) < n) seg[seg.indexOf(Math.max(...seg))]++;
  return `<span class="meter" aria-hidden="true">${["c", "p", "m"].map((k, i) => `<i class="${k}"></i>`.repeat(seg[i])).join("")}</span>`;
};
const countsText = (s) => (s.c + s.i + s.m ? `${num(s.c)} / ${num(s.i)} / ${num(s.m)}` : "no counts yet");
const sysLabel = (s) => `${s.name}: ${STATUS[s.status].label}${s.c + s.i + s.m ? `, ${s.c} complete, ${s.i} incomplete, ${s.m} missing` : ""}`;

function stagesOf(s) {
  const total = s.c + s.i + s.m, audited = s.status !== "never" && s.status !== "unusable";
  const ok = { tone: "good", icon: "check" }, wait = { tone: "review", icon: "wrench" }, none = { tone: "neutral", icon: "circleMinus" };
  const findings = s.i + s.m > 0;
  const kept = Math.max(0, Math.round((s.c + s.i + s.m) * 0.62));
  const gb = s.name === "Nintendo - Game Boy";
  const hold = s.status === "unusable"
    ? { state: { tone: "failed", icon: "squareX", label: "Unusable" }, fig: "—", f1: "The folder can't be read", f2: "Nothing was changed", waits: true }
    : { state: { ...ok, label: "Registered" }, fig: total ? num(total) : "—", f1: total ? `${num(total)} games in the DAT` : "Registered, not read yet", f2: `sets: ${s.name}` };
  const audit = !audited
    ? { state: { ...none, label: "Not audited" }, fig: "—", f1: s.status === "never" ? "Never audited" : "No audit can run", f2: s.status === "never" ? "Audit it to see what you hold" : "Fix the folder first", waits: s.status === "never", off: s.status !== "never" }
    : s.status === "running"
      ? { state: { tone: "active", icon: "loader", label: "Running" }, fig: "62%", f1: "Audit running", f2: `${num(Math.round(total * 0.62))} of ${num(total)} games read`, waits: true }
      : { state: s.status === "stale" ? { tone: "review", icon: "clock", label: "Stale" } : s.status === "claims" ? { tone: "review", icon: "help", label: "On claims" } : s.status === "review" ? { tone: "review", icon: "triangle", label: "Needs review" } : { ...ok, label: "Verified" },
          fig: `${num(s.c)} / ${num(s.i)} / ${num(s.m)}`, f1: s.status === "stale" ? "Files changed since this audit" : s.status === "claims" ? "Matched on claims, not payloads" : `${num(s.c)} complete, ${num(s.m)} missing`,
          f2: gb ? "#4 full: every payload read" : "Latest audit, 2026-11-30", waits: ["stale", "claims", "review"].includes(s.status) };
  const repair = s.status === "repair"
    ? { state: { ...wait, label: "Waits for you" }, fig: "#1", f1: "Plan #1 waits for you", f2: gb ? "Repacks 4, renames 1, sets aside 2" : "Review it, then approve", waits: true }
    : !audited ? { state: { ...none, label: "No plan" }, fig: "—", f1: "Nothing to plan from", f2: "A repair is proposed from an audit", off: true }
    : findings ? { state: { ...none, label: "None proposed" }, fig: "—", f1: "No repair proposed", f2: "Propose one from the latest audit" }
    : { state: { ...ok, label: "Nothing to repair" }, fig: "0", f1: "Nothing to repair", f2: "Every entry matches its DAT" };
  const select = !total ? { state: { ...none, label: "No selection" }, fig: "—", f1: "No selection yet", f2: "Profile Everyday v1", off: true }
    : { state: { ...ok, label: "Current" }, fig: gb ? "7 of 8" : `${num(kept)}`, f1: gb ? "Keeps 7 of 8 game groups" : `Keeps ${num(kept)} game groups`, f2: "Everyday v1, 0 unresolved" };
  const build = !s.folders ? { state: { ...none, label: "No folder" }, fig: "0", f1: "No library folder", f2: total ? "Make one to build into" : "Audit first", off: !total }
    : gb ? { state: { ...wait, label: "1 plan waiting" }, fig: "2", f1: "2 library folders", f2: "1 current, 1 plan waiting", waits: false }
    : { state: { ...ok, label: "Current" }, fig: num(s.folders), f1: `${num(s.folders)} library folder${s.folders > 1 ? "s" : ""}`, f2: "Built from the latest audit" };
  const names = ["Source", "Audit", "Repair", "Select", "Build"];
  return [hold, audit, repair, select, build].map((st, i) => ({ key: names[i].toLowerCase(), name: names[i], ...st }));
}
const defaultStage = (s) => (stagesOf(s).find((st) => st.waits) ?? stagesOf(s)[1]).key;

function gamesOf(s) {
  if (s.name === "Nintendo - Game Boy") return GAME_BOY.games;
  const total = s.c + s.i + s.m, shown = Math.min(total, 60), rows = [];
  let seed = s.name.length * 7919;
  const next = () => (seed = (seed * 1103515245 + 12345) % 2147483648);
  for (let k = 0; k < shown; k++) {
    const title = `${TITLE_A[next() % TITLE_A.length]} ${TITLE_B[next() % TITLE_B.length]} ${REGIONS[next() % REGIONS.length]}`;
    const at = (k + 0.5) / shown * total;
    const status = at < s.c ? "complete" : at < s.c + s.i ? "incomplete" : "missing";
    rows.push([title, status, status === "complete" ? "Matched" : status === "incomplete" ? "Matched" : "", status === "incomplete" ? "1 ROM absent" : status === "missing" ? "No source" : "", status === "missing" ? "" : "In your source set"]);
  }
  return rows;
}

// ---- The systems panel.
function visibleSystems() {
  const q = state.query.trim().toLowerCase();
  return SYSTEMS.map((s, i) => ({ s, i }))
    .filter(({ s }) => (!q || s.name.toLowerCase().includes(q) || STATUS[s.status].label.toLowerCase().includes(q)) && (!state.only || STATUS[s.status].group === state.only))
    .sort((a, b) => STATUS_ORDER.indexOf(a.s.status) - STATUS_ORDER.indexOf(b.s.status) || a.s.name.localeCompare(b.s.name));
}
function sysButton({ s, i }, segments) {
  const st = STATUS[s.status], [maker, rest] = split(s.name);
  return `<button class="sys" type="button" data-sys="${i}" tabindex="${i === state.sys ? 0 : -1}" aria-current="${i === state.sys}" title="${esc(sysLabel(s))}" aria-label="${esc(sysLabel(s))}">
    <i class="chosen"></i><span class="st">${icon(st.icon, st.tone)}<span>${st.label}</span></span>
    <span><span class="maker">${esc(maker || s.provider)}</span><span class="name">${esc(rest)}</span></span>
    <span class="abbr">${esc(s.code)}</span>${meter(s, segments)}<span class="counts">${countsText(s)}</span></button>`;
}
function renderPanel() {
  const shell = $("#shell"), body = $("#sys-body"), rows = visibleSystems();
  shell.dataset.view = state.view;
  shell.toggleAttribute("data-collapsed", state.collapsed);
  $("#sys-count").textContent = rows.length === SYSTEMS.length ? `${SYSTEMS.length}` : `${rows.length} of ${SYSTEMS.length}`;
  document.querySelectorAll(".seg button").forEach((b) => {
    b.innerHTML = icon(b.dataset.view);
    b.setAttribute("aria-pressed", b.dataset.view === state.view);
  });
  const collapse = $("#collapse");
  collapse.innerHTML = icon(state.collapsed ? "panelOpen" : "panelClose");
  collapse.title = state.collapsed ? "Show the systems panel ( [ )" : "Hide the systems panel ( [ )";
  collapse.setAttribute("aria-label", collapse.title);
  collapse.setAttribute("aria-expanded", !state.collapsed);

  const groups = ["Waiting on you", "Running", "Not started", "Verified"];
  const tones = { "Waiting on you": ["triangle", "review"], Running: ["loader", "active"], "Not started": ["circleMinus", "neutral"], Verified: ["shield", "good"] };
  $("#sys-chips").innerHTML = groups.map((g) => {
    const n = SYSTEMS.filter((s) => STATUS[s.status].group === g).length;
    return n || state.only === g ? `<button class="chip" type="button" data-only="${g}" aria-pressed="${state.only === g}">${icon(...tones[g])}${g} <b>${n}</b></button>` : "";
  }).join("");

  if (!rows.length) {
    body.className = "panel-body";
    body.innerHTML = `<p class="empty-shell">No system matches. Clear the filter to see all ${SYSTEMS.length}.</p>`;
  } else if (state.collapsed) {
    body.className = "panel-body view-rail";
    body.innerHTML = rows.map((r) => sysButton(r, 0)).join("");
  } else if (state.view === "list") {
    body.className = "panel-body view-list";
    body.innerHTML = groups.map((g) => {
      const of = rows.filter(({ s }) => STATUS[s.status].group === g);
      return of.length ? `<h3>${g} <span class="mono">${of.length}</span></h3>${of.map((r) => sysButton(r, 6)).join("")}` : "";
    }).join("");
  } else {
    body.className = `panel-body view-${state.view}`;
    body.innerHTML = rows.map((r) => sysButton(r, state.view === "cells" ? 10 : 8)).join("");
  }
  // One tab stop: the open system, or the first shown when a filter hides it. Arrow keys move from there.
  if (!body.querySelector('.sys[tabindex="0"]')) body.querySelector(".sys")?.setAttribute("tabindex", "0");
  const cur = body.querySelector('[aria-current="true"]');
  cur?.scrollIntoView({ block: "nearest" });
  placeCursor(body, cur, "panel", state.view === "list" && !state.collapsed ? 0 : 6);
  if (!$("#legend").innerHTML) $("#legend").innerHTML = `<ul>${STATUS_ORDER.map((k) => `<li>${icon(STATUS[k].icon, STATUS[k].tone)}${STATUS[k].label}</li>`).join("")}</ul>
    <p>The meter, left to right: <span class="meter"><i class="c"></i></span> complete, <span class="meter"><i class="p"></i></span> incomplete, <span class="meter"><i class="m"></i></span> missing.</p>`;
}

// The cursor: one set of corner brackets for each region, moved onto what is open instead of redrawn there.
const cursorAt = {};
function placeCursor(box, target, key, pad) {
  box.querySelector(":scope > .cursor")?.remove();
  if (!target) { delete cursorAt[key]; return; }
  const c = document.createElement("i");
  c.className = "cursor"; c.setAttribute("aria-hidden", "true");
  const to = { x: target.offsetLeft - pad, y: target.offsetTop - pad, w: target.offsetWidth + 2 * pad, h: target.offsetHeight + 2 * pad };
  const put = (r) => { c.style.transform = `translate(${r.x}px, ${r.y}px)`; c.style.width = `${r.w}px`; c.style.height = `${r.h}px`; };
  put(cursorAt[key] ?? to); box.append(c); c.getBoundingClientRect(); put(to);
  cursorAt[key] = to;
}

// ---- The system: head, pipeline, the open stage and its settings.
function primaryAction(s) {
  switch (s.status) {
    case "repair": return ["Review repair #1", "repair"];
    case "review": return ["Propose repair", "repair"];
    case "running": return ["Open the job", "audit"];
    case "unusable": return ["See what failed", "source"];
    case "verified": return s.folders ? ["Plan build", "build"] : ["New library folder", "build"];
    default: return ["Audit", "audit"];
  }
}
function renderSystem() {
  const paged = state.page !== "systems";
  $("#shell").dataset.page = state.page;
  $("#system").hidden = paged; $("#page").hidden = !paged;
  document.querySelectorAll(".bar nav a").forEach((a) => a.toggleAttribute("aria-current", a.dataset.page === state.page));
  if (paged) { $("#page").innerHTML = PAGES[state.page](); history.replaceState(null, "", "#p=" + state.page); return; }
  const s = SYSTEMS[state.sys], st = STATUS[s.status], stages = stagesOf(s);
  const open = stages.find((x) => x.key === state.stage) ? state.stage : defaultStage(s);
  state.stage = open;
  const [primary, goes] = primaryAction(s);
  const mame = s.provider === "MAME";
  $("#system").innerHTML = `
  <div class="sys-head">
    <h1>${esc(s.name)} <span class="status t-${st.tone}">${icon(st.icon)}<span>${st.label}</span></span></h1>
    <div class="actions">
      ${goes !== open ? `<button class="btn primary" type="button" data-go="${goes}">${primary}</button>` : s.status === "running" ? `<button class="btn" type="button">${primary}</button>` : ""}
      ${primary === "Audit" && goes !== open ? "" : '<button class="btn" type="button">Audit</button>'}
      <button class="btn" type="button">Audit with options…</button>
    </div>
    <p class="facts"><span>DAT <b>${esc(s.provider)} / ${esc(s.name)}</b></span><span>Revision <b>${mame ? "0.271" : "20260101-000000"}</b></span><span>Folder <b>sets: ${esc(s.name)}</b></span></p>
  </div>
  <div class="pipeline" role="tablist" aria-label="Stages of this system">
    ${stages.map((x, i) => `<button class="stage${x.waits ? " waits" : ""}${x.state.tone === "failed" ? " fails" : ""}${x.off ? " off" : ""}" type="button" role="tab" id="tab-${x.key}" aria-controls="pane" aria-selected="${x.key === open}" tabindex="${x.key === open ? 0 : -1}" data-stage="${x.key}">
      ${i ? '<i class="tip"></i>' : ""}
      <span class="top"><span class="n">${i + 1}</span><span class="nm">${x.name}</span><span class="state">${icon(x.state.icon, x.state.tone)}<span>${x.state.label}</span></span></span>
      <span class="fig${String(x.fig).length > 9 ? " long" : ""}">${x.fig}</span><span class="f1">${esc(x.f1)}</span><span class="f2">${esc(x.f2)}</span></button>`).join("")}
  </div>
  <div class="work">
    <section class="pane" id="pane" role="tabpanel" aria-labelledby="tab-${open}">${PANES[open](s)}</section>
    ${settings(s)}
  </div>`;
  placeCursor($(".pipeline"), $(`#tab-${open}`), "pipeline", 7);
  const next = new URLSearchParams({ s: state.sys, stage: open });
  history.replaceState(null, "", "#" + next);
}

const table = (heads, rows) => `<table><thead><tr>${heads.map((h) => `<th${h.endsWith("#") ? ' class="num"' : ""}>${h.replace("#", "")}</th>`).join("")}</tr></thead><tbody>${rows.join("")}</tbody></table>`;
const empty = (title, text, action) => `<div class="pane-body"><div class="empty"><h3>${title}</h3><p class="dim">${text}</p>${action ? `<button class="btn primary" type="button">${action}</button>` : ""}</div></div>`;

const PANES = {
  source(s) {
    const total = s.c + s.i + s.m, bad = s.status === "unusable";
    return `<div class="pane-head"><h2>Source set</h2><span class="sum">Your files for this system, and where they are.</span>
      <div class="right"><button class="btn small" type="button">Check for changes</button></div></div>
    ${bad ? `<div class="note t-failed">${icon("squareX")}<p><b>The folder can't be read.</b> <span class="dim">The latest audit stopped before it read a file. Nothing was changed. The counts shown are from audit #4, before it.</span></p>
      <p class="acts"><button class="btn primary" type="button">Audit again</button><a href="#" data-page="settings">Check the root's path under Settings</a></p></div>` : ""}
    <div class="pane-body"><dl class="kv">
      <dt>Root and path</dt><dd class="mono">sets: ${esc(s.name)}</dd>
      <dt>DAT</dt><dd>${esc(s.provider)} / ${esc(s.name)}</dd>
      <dt>Registered</dt><dd class="mono">2026-11-30 03:45 UTC</dd>
      <dt>Evidence</dt><dd>${bad ? "Audit #5 read nothing. Audit #4, before it, read every payload" : total ? (s.status === "claims" ? "Claims: archive directories, payloads not read" : "Full: every payload read") : "Nothing read yet"}</dd>
      <dt>Kept files</dt><dd>${s.status === "repair" ? "None yet. Repair #1 would set aside 2." : "None"}</dd>
      <dt>Additions</dt><dd>${s.name === "Nintendo - Game Boy" ? '<a href="#">1 addition</a>, added from ingest folder drop' : "None"}</dd>
    </dl>
    <p class="sub">History</p>
    ${table(["When", "What", "Result"], [
      ...(bad ? ['<tr><td class="mono">2026-11-30 03:58</td><td><a href="#">Audit #5</a>, full</td><td>' + mark("squareX", "failed", "Failed: the folder can't be read") + "</td></tr>"] : []),
      ...(s.status === "repair" ? ['<tr><td class="mono">2026-11-30 03:46</td><td>Repair plan #1 proposed</td><td>Waits for you</td></tr>'] : []),
      ...(total ? [`<tr><td class="mono">2026-11-30 03:45</td><td><a href="#">Audit #4</a>, full</td><td>${num(s.c)} complete, ${num(s.i)} incomplete, ${num(s.m)} missing</td></tr>`] : []),
      '<tr><td class="mono">2026-11-30 03:45</td><td>Registered</td><td>No file read</td></tr>',
    ])}</div>`;
  },
  audit(s) {
    const total = s.c + s.i + s.m;
    if (!total) return `<div class="pane-head"><h2>Games</h2></div>${s.status === "unusable" ? empty("No audit to show", "The folder can't be read, so there is nothing to audit. Open Source to see why.") : empty("Not audited yet", "An audit reads every file and checks it against the DAT. It never changes your files.", "Audit")}`;
    const all = gamesOf(s), f = state.gameFilter;
    const rows = all.filter((g) => !f || (f === "review" ? g[2] && g[2] !== "Matched" : g[1] === f));
    const review = s.name === "Nintendo - Game Boy" ? 2 : s.i + (s.status === "review" ? 3 : 0);
    const count = (key, look, n) => `<button class="count" type="button" data-gf="${key}" aria-pressed="${f === key}">${icon(look.icon, look.tone)}<span>${look.label}</span> <b>${num(n)}</b></button>`;
    return `<div class="pane-head"><h2>Games</h2><span class="sum">From <a href="#">audit #4</a>, 2026-11-30 03:45 UTC. ${s.status === "claims" ? "Matched on claims: no payload was read." : "Every payload read."}</span></div>
    <div class="counts-row">${count("complete", GAME.complete, s.c)}${count("incomplete", GAME.incomplete, s.i)}${count("missing", GAME.missing, s.m)}${count("review", { icon: "triangle", tone: "review", label: "Needs review" }, review)}
      <label class="filter"><span class="visually-hidden">Filter games</span><input type="search" placeholder="Filter by game, file or status"><span class="mono dim">${num(rows.length)} of ${num(total)}</span></label></div>
    ${selbar("games", "of this system", act("Export as a fixdat", "noop") + act("Export as CSV", "noop"))}
    <div class="pane-body">${rows.length ? table(mhead(["Status", "Game", "Finding", "Why", "Kept in"], rows.length), rows.map((g, gi) => `<tr class="${checked(gi) ? "checked" : ""}"><td class="ck"><input type="checkbox" data-ck="${gi}" aria-label="Select ${esc(g[0])}" ${checked(gi) ? "checked" : ""}></td><td>${mark(GAME[g[1]].icon, GAME[g[1]].tone, GAME[g[1]].label)}</td><td>${esc(g[0])}</td><td>${g[2] && g[2] !== "Matched" ? mark("triangle", "review", g[2]) : esc(g[2] || "—")}</td><td class="dim">${esc(g[3])}</td><td class="dim">${esc(g[4] || "—")}</td></tr>`)) : empty("No game has this status", "Choose the count again to turn the filter off.")}</div>
    ${all.length < total ? `<p class="pane-foot">This prototype lists the first ${all.length} games. The workbench lists every one.</p>` : ""}`;
  },
  repair(s) {
    if (s.status !== "repair") {
      const none = s.i + s.m === 0 || s.status === "never" || s.status === "unusable";
      return `<div class="pane-head"><h2>Repair</h2></div>${none ? empty("Nothing to repair", s.c ? "Every entry of the latest audit matches its DAT." : "A repair is proposed from an audit. Audit this system first.") : empty("No repair proposed", "A repair renames, repacks and fills what the latest audit found, and sets aside what no game needs. Nothing changes until you approve its plan.", "Propose repair")}`;
    }
    const items = GAME_BOY.repair, done = state.approved;
    const by = (k) => items.filter((r) => r[0] === k).length;
    return `<div class="pane-head"><h2>Repair plan #1</h2><span class="sum">Repacks ${by("repack")} entries, renames ${by("rename")}, sets aside ${by("aside")} files.</span></div>
    <div class="counts-row">${Object.entries(KIND).map(([k, look]) => `<span class="pair"><span class="count">${icon(look.icon, look.tone)}<span>${look.label}</span> <b>${by(k)}</b></span><select aria-label="Apply to all ${look.label.toLowerCase()} items" ${done ? "disabled" : ""}><option>As below</option><option>Apply all</option><option>Leave all</option></select></span>`).join("")}</div>
    <div class="approve">${done
      ? `${icon("check", "good")}<p><b style="color:var(--text)">All 7 done.</b> Your source set changed as the plan said. An audit follows, to confirm it.</p>`
      : `<button class="btn primary" type="button" id="approve">Approve and make ${items.length} changes</button><button class="btn" type="button">Plan again</button><p>Nothing changes until you approve. What a repair replaces or sets aside becomes a kept file.</p>`}</div>
    <div class="pane-body">${table(["Kind", "Your choice", "Entry", "Why", "Outcome"], items.map((r) => `<tr><td>${mark(KIND[r[0]].icon, KIND[r[0]].tone, KIND[r[0]].label)}</td><td><select aria-label="Choice for ${esc(r[1])}" ${done ? "disabled" : ""}><option>${r[0] === "aside" ? "Set aside" : "Apply"}</option><option>Leave</option></select></td><td class="mono change">${r[1] === r[2] ? esc(r[1]) : `${esc(r[1])}<span class="to">to</span>${esc(r[2])}`}</td><td class="dim wrap">${esc(r[3])}</td><td>${done ? mark("check", "good", "Done") : ""}</td></tr>`))}</div>`;
  },
  select(s) {
    const total = s.c + s.i + s.m;
    if (!total) return `<div class="pane-head"><h2>Selection</h2></div>${empty("No selection yet", "A selection picks one release of each game group, with the rule that chose it. It needs an audit to say what you have.")}`;
    const gb = s.name === "Nintendo - Game Boy";
    const groups = gb ? GAME_BOY.groups : gamesOf(s).slice(0, 40).map((g, k) => [g[0].replace(/ \(.*/, "").toLowerCase(), k % 9 === 8 ? "leftout" : "chosen", g[0], 1 + (k % 3), g[1], k % 9 === 8 ? "Demos, kiosks and samples" : k % 3 ? "Region order: USA first" : "Only version"]);
    const chosen = groups.filter((g) => g[1] === "chosen").length;
    return `<div class="pane-head"><h2>Selection #2</h2><span class="sum">Profile <a href="#">Everyday</a> version 1. What it leaves out stays in your source set.</span>
      <div class="right"><button class="btn small" type="button">Edit profile</button><button class="btn small" type="button">Preview another</button></div></div>
    <div class="counts-row"><button class="count" type="button">${icon("check", "good")}<span>Chosen</span> <b>${chosen}</b></button><button class="count" type="button">${icon("help", "review")}<span>Unresolved</span> <b>0</b></button><button class="count" type="button">${icon("off", "neutral")}<span>Left out</span> <b>${groups.length - chosen}</b></button>
      <label class="filter"><span class="visually-hidden">Filter game groups</span><input type="search" placeholder="Filter by game group or game"></label></div>
    <div class="pane-body">${table(["Status", "Game group", "Kept", "Versions#", "You have", "Rule"], groups.map((g) => `<tr><td>${g[1] === "chosen" ? mark("check", "good", "Chosen") : mark("off", "neutral", "Left out")}</td><td>${esc(g[0])}</td><td>${g[1] === "chosen" ? esc(g[2]) : '<span class="dim">' + esc(g[2]) + "</span>"}</td><td class="num">${g[3]}</td><td>${mark(GAME[g[4]].icon, GAME[g[4]].tone, GAME[g[4]].label)}</td><td class="dim">${esc(g[5])}</td></tr>`))}</div>`;
  },
  build(s) {
    const total = s.c + s.i + s.m;
    if (!s.folders) return `<div class="pane-head"><h2>Library folders</h2></div>${total ? empty("No library folder yet", "A library folder is where a selection is built for your front end. Your source set stays as it is.", "New library folder") : empty("Nothing to build from", "Audit this system first, then make a library folder for its selection.")}`;
    const gb = s.name === "Nintendo - Game Boy";
    const short = split(s.name)[1].toLowerCase().replace(/[^a-z0-9]+/g, "-");
    const folders = gb ? GAME_BOY.folders : Array.from({ length: s.folders }, (_, k) => [`play: ${short}${k ? "-" + (k + 1) : ""}`, k === 1 && s.folders > 2 ? "drift" : "current", k === 1 && s.folders > 2 ? "Drift: 2 files differ" : "Current", `${num(Math.round(total * 0.62))} games`, "Built 2026-11-30 03:52 UTC"]);
    const at = Math.min(state.folder, folders.length - 1), f = folders[at], built = state.built && f[1] === "plan";
    const writes = (gb ? GAME_BOY.games : gamesOf(s)).filter((g) => g[1] === "complete").slice(0, 5);
    const look = { plan: ["wrench", "review"], current: ["check", "good"], drift: ["triangle", "review"] };
    const detail = f[1] === "plan"
      ? `<div class="approve">${built
          ? `${icon("check", "good")}<p><b style="color:var(--text)">All ${writes.length} written.</b> A check follows, to confirm the folder matches its plan.</p>`
          : `<button class="btn primary" type="button" id="approve-build">Approve and write ${writes.length} games</button><button class="btn" type="button">Plan again</button><p>Nothing is written until you approve. Your source set stays as it is.</p>`}</div>
        ${table(["Action", "Game", "From", "Outcome"], writes.map((g) => `<tr><td>${mark("box", "active", "Write")}</td><td>${esc(g[0])}</td><td class="dim">Your source set</td><td>${built ? mark("check", "good", "Done") : ""}</td></tr>`))}
        <dl class="kv"><dt>Last check</dt><dd>${built ? "Running now" : "None: nothing is built here yet"}</dd><dt>Builds</dt><dd>${built ? "Build #2, just now" : "None yet"}</dd></dl>`
      : `<dl class="kv"><dt>Holds</dt><dd>${esc(f[3])}</dd>
          <dt>Last check</dt><dd>${f[1] === "drift" ? mark("triangle", "review", "2 files differ from the latest build") + ' <button class="btn small" type="button">Review drift</button>' : mark("check", "good", "Matches its latest build") + ', <span class="mono">2026-11-30 03:55 UTC</span>'}</dd>
          <dt>Kept files</dt><dd>None</dd></dl>
        <p class="acts"><button class="btn" type="button">Plan build</button><button class="btn" type="button">Check now</button><button class="btn" type="button">Clean up…</button><button class="btn danger" type="button">Delete this library folder…</button></p>
        <p class="sub">Builds</p>
        ${table(["When", "Build", "Result"], ['<tr><td class="mono">2026-11-30 03:52</td><td><a href="#">Build #1</a></td><td>' + mark("check", "good", "Wrote " + esc(f[3].split(" · ")[0])) + "</td></tr>"])}`;
    return `<div class="pane-head"><h2>Library folders</h2><span class="sum">Built from selection #2. Each build is a plan you approve.</span>
      <div class="right"><button class="btn small" type="button">New library folder</button></div></div>
    <div class="pane-body">${table(["Status", "Folder", "Holds"], folders.map((x, k) => `<tr data-folder="${k}" tabindex="0" aria-selected="${k === at}"><td>${mark(look[x[1]][0], look[x[1]][1], built && x[1] === "plan" ? "Built" : x[2])}</td><td class="mono">${esc(x[0])}</td><td>${esc(built && x[1] === "plan" ? writes.length + " games" : x[3])}</td></tr>`))}
    <h3 class="open-folder"><span class="mono">${esc(f[0])}</span>${f[1] === "plan" ? " <span>Build plan #3</span>" : ""}</h3>
    ${detail}</div>`;
  },
};

const dflt = (differs) => (differs
  ? `<small class="dflt differs">Differs from your default, ${differs}. <button class="btn small quiet" type="button">Reset to default</button></small>`
  : '<small class="dflt">Your default</small>');
function settings(s) {
  const disc = s.provider === "Redump" && s.c > 0;
  const mame = s.provider === "MAME", folders = s.folders > 1;
  const short = split(s.name)[1].toLowerCase().replace(/[^a-z0-9]+/g, "-");
  return `<aside class="settings" aria-label="Settings for this system"><h2>Settings for this system</h2>
    <h3>Source set</h3>
    <div class="set"><span>Coverage</span><span class="val">${mame ? "None for an arcade DAT" : 'Every region <button class="btn small" type="button">Edit</button>'}</span></div>
    <div class="set"><label for="follow">Follow its DAT</label><span class="val"><input id="follow" type="checkbox"></span></div>
    <div class="set"><label for="may">Stage Select may change this source set</label><span class="val"><input id="may" type="checkbox" checked></span><small>Off, repairs are refused and single copy copies each game.</small></div>
    <div class="set"><span>Export what's missing</span><span class="val"><button class="btn small" type="button">Fixdat</button><button class="btn small" type="button">CSV</button></span></div>
    <h3>Storage</h3>
    <div class="set"><label for="fmt">Format</label><select id="fmt">${disc ? "<option>CHD</option>" : ""}<option>TorrentZip</option><option>Loose</option><option>Loose folder</option></select>${dflt(disc ? "TorrentZip" : "")}</div>
    <div class="set"><label for="single">Single copy</label><span class="val"><input id="single" type="checkbox"></span>${dflt("")}</div>
    <div class="set"><label for="holder">Library folder holding placed games</label><select id="holder" ${folders ? "" : "disabled"}><option>None chosen</option>${folders ? `<option>play: ${short}</option><option>play: ${short}-built</option>` : ""}</select>${folders ? "<small>Until you choose one, builds place nothing and copy each game.</small>" : ""}</div>
    <h3>Selection</h3>
    <div class="set"><label for="profile">Selection profile</label><select id="profile">${s.name.includes("Game Boy") && s.name !== "Nintendo - Game Boy" ? "<option>Handheld v3</option><option>Everyday v1</option>" : "<option>Everyday v1</option><option>Handheld v3</option>"}</select>${dflt(s.name.includes("Game Boy") && s.name !== "Nintendo - Game Boy" ? "Everyday" : "")}</div>
    <div class="set"><label for="adds">Build its additions too</label><span class="val"><input id="adds" type="checkbox"></span>${dflt("")}</div>
    <h3>Rarely needed</h3>
    <div class="set"><span>Its DAT</span><span class="val"><button class="btn small" type="button">Change DAT…</button></span></div>
    <div class="set last"><span>This system</span><span class="val"><button class="btn small danger" type="button">Unregister or set aside…</button></span></div>
  </aside>`;
}

// ---- Wiring.
function openSystem(i, focus) {
  state.sys = i; state.stage = null; state.gameFilter = null; state.approved = false; state.folder = 0; state.built = false; state.checked.clear();
  renderPanel(); renderSystem();
  if (focus) $(`.sys[data-sys="${i}"]`)?.focus();
}
document.addEventListener("click", (e) => {
  const nav = e.target.closest("[data-page]");
  if (nav) { e.preventDefault(); state.page = nav.dataset.page; state.row = 0; state.lens = null; state.checked.clear(); state.plan = null; if (nav.dataset.sys) state.sys = +nav.dataset.sys; renderPanel(); renderSystem(); return; }
  const row = e.target.closest("tr[data-row]");
  if (row && !e.target.closest("button, select, a, input")) { state.row = +row.dataset.row; renderSystem(); return; }
  // A setting's help, effect and the systems that differ follow the row you click or tab into.
  const setrow = e.target.closest("[data-setrow]");
  if (setrow) focusSetting(setrow);
  const folder = e.target.closest("tr[data-folder]");
  if (folder) { state.folder = +folder.dataset.folder; renderSystem(); $(`tr[data-folder="${state.folder}"]`)?.focus(); return; }
  const t = e.target.closest("button");
  if (!t) return;
  if (t.dataset.lens) { state.lens = t.dataset.lens; state.row = 0; state.checked.clear(); state.plan = null; renderSystem(); return; }
  if (t.dataset.act) {
    const a = t.dataset.act;
    if (a === "clear") state.checked.clear();
    else if (a === "plan-delete" || a === "plan-restore") state.plan = { what: a.slice(5), done: false };
    else if (a === "one-delete" || a === "one-restore") { state.checked = new Set([state.row]); state.plan = { what: a.slice(4), done: false }; }
    else if (a === "plan-approve") state.plan.done = true;
    else if (a === "plan-close") { if (state.plan.done) state.checked.clear(); state.plan = null; }
    renderSystem(); return;
  }
  if (t.dataset.sys) openSystem(+t.dataset.sys, true);
  else if (t.dataset.view) { state.view = t.dataset.view; state.collapsed = false; store.set("view", state.view); store.set("collapsed", "0"); renderPanel(); }
  else if (t.id === "collapse") toggleCollapsed();
  else if (t.dataset.only) { state.only = state.only === t.dataset.only ? null : t.dataset.only; renderPanel(); }
  else if (t.dataset.stage || t.dataset.go) { state.stage = t.dataset.stage || t.dataset.go; state.gameFilter = null; state.checked.clear(); renderSystem(); $(`#tab-${state.stage}`)?.focus(); }
  else if (t.dataset.gf) { state.gameFilter = state.gameFilter === t.dataset.gf ? null : t.dataset.gf; renderSystem(); $(`[data-gf="${t.dataset.gf}"]`)?.focus(); }
  else if (t.id === "approve") { state.approved = true; renderSystem(); }
  else if (t.id === "approve-build") { state.built = true; renderSystem(); }
  else if (t.id === "theme") {
    const dark = document.documentElement.dataset.theme === "dark";
    document.documentElement.dataset.theme = dark ? "light" : "dark";
    store.set("theme", dark ? "light" : "dark");
  }
});
function focusSetting(row) {
  if (+row.dataset.setrow === state.row) return;
  state.row = +row.dataset.setrow; state.checked.clear();
  document.querySelectorAll("[data-setrow]").forEach((x) => x.setAttribute("aria-current", x === row));
  const g = SETTINGS.find((x) => x.name === state.lens) ?? SETTINGS[0];
  $("#set-side").innerHTML = settingSide(g, state.row);
}
document.addEventListener("focusin", (e) => { const row = e.target.closest?.("[data-setrow]"); if (row) focusSetting(row); });
function toggleCollapsed() {
  state.collapsed = !state.collapsed;
  store.set("collapsed", state.collapsed ? "1" : "0");
  renderPanel();
  $("#collapse").focus();
}
document.addEventListener("change", (e) => {
  const t = e.target;
  if (state.page === "settings" && (t.dataset.ck !== undefined || t.dataset.ckall !== undefined)) {
    if (t.dataset.ck !== undefined) state.checked.has(+t.dataset.ck) ? state.checked.delete(+t.dataset.ck) : state.checked.add(+t.dataset.ck);
    else { const n = +t.dataset.ckall; state.checked = state.checked.size === n ? new Set() : new Set(Array.from({ length: n }, (_, i) => i)); }
    $("#set-side").innerHTML = settingSide(SETTINGS.find((x) => x.name === state.lens) ?? SETTINGS[0], state.row); return;
  }
  if (t.dataset.ck !== undefined) { state.checked.has(+t.dataset.ck) ? state.checked.delete(+t.dataset.ck) : state.checked.add(+t.dataset.ck); renderSystem(); }
  else if (t.dataset.ckall !== undefined) { const n = +t.dataset.ckall; state.checked = state.checked.size === n ? new Set() : new Set(Array.from({ length: n }, (_, i) => i)); renderSystem(); }
});
$("#sys-filter").addEventListener("input", (e) => { state.query = e.target.value; renderPanel(); });
document.addEventListener("keydown", (e) => {
  const typing = /^(INPUT|SELECT|TEXTAREA)$/.test(e.target.tagName);
  if (e.key === "[" && !typing) { e.preventDefault(); toggleCollapsed(); return; }
  // Alt+Up and Alt+Down step through the systems as the panel orders them, wherever the focus is.
  if (e.altKey && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
    const order = visibleSystems().map((r) => r.i), at = order.indexOf(state.sys);
    const to = order[(at + (e.key === "ArrowDown" ? 1 : order.length - 1)) % order.length];
    if (to !== undefined) { e.preventDefault(); openSystem(to, false); }
    return;
  }
  // A list row opens with Enter or Space, as a click does.
  if ((e.key === "Enter" || e.key === " ") && e.target.matches?.("tr[data-row], tr[data-folder]")) {
    e.preventDefault();
    const sel = e.target.dataset.row !== undefined ? `tr[data-row="${e.target.dataset.row}"]` : `tr[data-folder="${e.target.dataset.folder}"]`;
    e.target.click(); $(sel)?.focus(); return;
  }
  // Arrow keys move through the panel's systems and through the pipeline's stages.
  const inPanel = e.target.closest?.("#sys-body"), inPipe = e.target.closest?.(".pipeline");
  if (!inPanel && !inPipe) return;
  const all = [...(inPanel || inPipe).querySelectorAll("button")], at = all.indexOf(e.target);
  const cols = inPipe ? 1 : state.collapsed || state.view === "list" ? 1 : state.view === "cells" ? 2 : 4;
  const step = { ArrowRight: 1, ArrowLeft: -1, ArrowDown: inPipe ? 1 : cols, ArrowUp: inPipe ? -1 : -cols }[e.key];
  if (e.key === "Home") { e.preventDefault(); all[0]?.focus(); }
  else if (e.key === "End") { e.preventDefault(); all.at(-1)?.focus(); }
  else if (step && all[at + step]) { e.preventDefault(); all[at + step].focus(); }
});

document.documentElement.dataset.theme = hash.get("theme") || store.get("theme", matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light");
$("#theme").innerHTML = icon("theme");
renderPanel();
renderSystem();
// The brackets follow their target when the layout moves under them: fonts arriving, the panel folding, a resize.
const settle = () => {
  const body = $("#sys-body");
  placeCursor(body, body.querySelector('[aria-current="true"]'), "panel", state.view === "list" && !state.collapsed ? 0 : 6);
  if (state.page === "systems" && $(".pipeline")) placeCursor($(".pipeline"), $(`#tab-${state.stage}`), "pipeline", 7);
};
new ResizeObserver(settle).observe($("#sys-body"));
new ResizeObserver(settle).observe($("#system"));
document.fonts?.ready.then(settle);
