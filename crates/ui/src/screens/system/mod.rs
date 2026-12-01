//! A system's page (ADR 0034): one Source Set and everything built from it, as its head, a pipeline of five stages and
//! the open stage beside the slot of its settings column. The stage is the path's last segment,
//! `/systems/<name>/<stage>`; `/systems/<name>` lands on the first stage that waits on you, else Audit, or on the stage
//! an old link's `tab` names.
//!
//! # One seam per stage
//!
//! Each stage is a module of its own (`source`, `audit`, `repair`, `select`, `build`), and each exports one component,
//! `Pane`, taking the system's [`SystemContext`] and nothing else. Its block in the pipeline is
//! `system_model::<stage>::block`, from the one `SystemFacts`. The page knows each stage only by those two names, so a
//! later slice replaces a stage by rewriting its two modules, and the settings column by filling `settings::Column`,
//! without touching this module or another stage. What a stage needs that the context lacks, it loads itself.

mod audit;
mod build;
mod repair;
mod select;
mod settings;
mod source;

use leptos::html;
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use stage_select_api::{
    AuditEvidence, AuditSummary, Dat, DatChange, DatRevisionRecord, Job, SelectionRecord, SetDat,
    SourceSetRecord, SourceSetSummary, StartAudit,
};
use wasm_bindgen::JsCast;

use crate::api;
use crate::app::{Loading, navigator};
use crate::events::use_live;
use crate::model::{audit_choices, audit_evidence_label, revision_label};
use crate::parts::icon::{Glyph, Icon};
use crate::parts::message::{Problem, Said};
use crate::parts::outcome::{JobOutcome, Report, Reports, ShowReports};
use crate::parts::overlay::{Drawer, Menu, MenuItem};
use crate::parts::status::StatusBadge;
use crate::parts::tabs::step;
use crate::screens::audit::FollowAudit;
use crate::screens::library_folders::live_jobs;
use crate::screens::repair::RepairDesk;
use crate::screens::source_sets::{
    Proposal, ProposalStatus, RepairNow, new_library_href, preview_href, repair_plan_href,
    start_audit, start_check,
};
use crate::source_set_model as set_model;
use crate::summary_model;
use crate::system_model::{
    Primary, Stage, StageBlock, SystemFacts, blocks, default_stage, failed_audit, landing, primary,
    shown_primary, stage_href,
};
use crate::systems_model::SystemStatus;

/// What the page hands each stage: the system's name and facts, its revisions, and the page's own state that outlives
/// a change of stage (its repair desk, its reports, what it said, the coverage editor).
#[derive(Clone, Copy)]
pub struct SystemContext {
    name: StoredValue<String>,
    /// The last facts loaded: `None` until the first load.
    pub facts: Memo<Option<SystemFacts>>,
    /// The bound DAT's revisions, oldest first.
    pub revisions: Memo<Vec<DatRevisionRecord>>,
    pub desk: RepairDesk,
    /// Bumped to load the facts again, after a write that starts no Job.
    pub refresh: RwSignal<u64>,
    /// The jobs and refusals the page's actions started, shown under its head.
    pub reports: Reports,
    /// What the page's last request said, shown under its head.
    pub said: RwSignal<Option<Result<String, String>>>,
    /// Whether the coverage editor is open.
    pub editing: RwSignal<bool>,
}

impl SystemContext {
    /// The Source Set's name.
    pub fn name(&self) -> String {
        self.name.get_value()
    }

    /// The Source Set's summary, once loaded.
    pub fn summary(&self) -> Option<SourceSetSummary> {
        self.facts.with(|f| f.as_ref().map(|f| f.summary.clone()))
    }

    /// Audits it with the defaults, its job shown under the head.
    pub fn audit(&self) {
        self.reports.clear();
        start_audit(self.name(), self.reports);
    }

    /// Checks it for changes since its latest audit.
    pub fn check(&self) {
        self.reports.clear();
        start_check(self.name(), self.reports);
    }
}

/// What the page loads besides the live book: its summary and revisions, the failed jobs, and its latest selection.
#[derive(Clone, PartialEq)]
struct Loaded {
    summary: SourceSetSummary,
    revisions: Vec<DatRevisionRecord>,
    failed: Vec<Job>,
    selection: Option<SelectionRecord>,
}

async fn load(name: String) -> Result<Loaded, String> {
    let sets: Vec<SourceSetSummary> = api::get("/source-set-summaries").await?;
    let summary = sets
        .into_iter()
        .find(|s| s.set.name == name)
        .ok_or_else(|| "That source set is gone.".to_string())?;
    let dats: Vec<Dat> = api::get("/dats").await?;
    let revisions = dats
        .into_iter()
        .find(|d| d.dat == summary.set.dat)
        .map(|d| d.revisions)
        .unwrap_or_default();
    let failed: Vec<Job> = api::get("/failed-jobs").await?;
    let selections: Vec<SelectionRecord> =
        api::get(&format!("/selections?source_set={}", api::segment(&name))).await?;
    let selection = selections.into_iter().max_by_key(|s| s.id);
    Ok(Loaded {
        summary,
        revisions,
        failed,
        selection,
    })
}

/// A system's page, at `/systems/<name>` and `/systems/<name>/<stage>`.
#[component]
pub fn SystemPage() -> impl IntoView {
    let params = use_params_map();
    let name = Memo::new(move |_| params.read().get("name").unwrap_or_default());
    let set = LocalResource::new(move || {
        let name = name.get();
        async move { api::get::<SourceSetRecord>(&set_model::api_path(&name, None)).await }
    });
    move || match set.get() {
        None => view! { <Loading what="the system" /> }.into_any(),
        Some(Err(message)) => view! {
            <h1>"System"</h1>
            <Problem message />
        }
        .into_any(),
        // Each system's page is its own, from its repair desk down: one left for another's is gone, not kept while the
        // other loads.
        Some(Ok(set)) if set.name == name.get() => view! { <Page set /> }.into_any(),
        Some(Ok(_)) => view! { <Loading what="the system" /> }.into_any(),
    }
}

#[component]
fn Page(set: SourceSetRecord) -> impl IntoView {
    let live = use_live();
    let writes = api::writes();
    let params = use_params_map();
    let query = use_query_map();
    let name = StoredValue::new(set.name.clone());
    let desk = RepairDesk::new(set.name.clone(), set.dat.clone());
    let refresh = RwSignal::new(0u64);
    let loaded = LocalResource::new(move || {
        live.settled.track();
        writes.track();
        desk.track();
        refresh.track();
        load(name.get_value())
    });
    let good = Memo::new(
        move |previous: Option<&Option<Loaded>>| match loaded.get() {
            Some(Ok(l)) => Some(l),
            _ => previous.cloned().flatten(),
        },
    );
    let facts = Memo::new(move |_| {
        let loaded = good.get()?;
        let jobs = live_jobs(live);
        let name = name.get_value();
        let summary = loaded.summary;
        let failed = failed_audit(
            loaded.failed.iter().chain(jobs.iter()),
            &summary.set,
            summary.latest.as_ref(),
        )
        .cloned();
        let job_running = summary
            .repair
            .as_ref()
            .and_then(|o| o.job)
            .is_some_and(|job| jobs.iter().any(|j| j.id == job && !j.state.is_final()));
        let repair =
            set_model::repair_state(summary.repair.as_ref(), job_running, desk.proposing().get());
        let folders = set_model::folder_lines(&summary, &jobs)
            .into_iter()
            .map(|l| l.status)
            .collect();
        Some(SystemFacts {
            running: set_model::running(&jobs).contains(&name),
            auditing: summary_model::audit_job(jobs.iter(), &name),
            failed_audit: failed,
            repair,
            selection: loaded.selection,
            folders,
            summary,
        })
    });
    let revisions = Memo::new(move |_| {
        good.with(|g| g.as_ref().map(|l| l.revisions.clone()))
            .unwrap_or_default()
    });
    let cx = SystemContext {
        name,
        facts,
        revisions,
        desk,
        refresh,
        reports: Reports::new(),
        said: RwSignal::new(None),
        editing: RwSignal::new(query.read_untracked().get("edit").as_deref() == Some("coverage")),
    };

    // The stage in the path; without one, or one it doesn't know, the page lands on the stage an old `tab` names at
    // once, or on the first stage that waits once the facts are in.
    let stage = Memo::new(move |_| params.read().get("stage").and_then(|s| Stage::parse(&s)));
    let navigate = use_navigate();
    Effect::new(move || {
        if stage.get().is_some() {
            return;
        }
        let pairs: Vec<(String, String)> = query.with(|q| {
            q.latest_values()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        });
        let has_tab = pairs.iter().any(|(k, _)| k == "tab");
        let open = match facts.with(|f| f.as_ref().map(default_stage)) {
            Some(open) => open,
            None if has_tab => Stage::Audit,
            None => return,
        };
        let to = landing(&name.get_value(), &pairs, open);
        navigate(
            &to,
            NavigateOptions {
                replace: true,
                ..Default::default()
            },
        );
    });

    let options = RwSignal::new(false);
    let changing_dat = RwSignal::new(false);
    view! {
        <div class="system">
            <Head cx stage options changing_dat />
            {move || match loaded.get() {
                Some(Err(message)) if good.with(Option::is_none) => {
                    view! { <Problem message /> }.into_any()
                }
                _ if good.with(Option::is_none) => view! { <Loading what="its status" /> }.into_any(),
                _ => ().into_any(),
            }}
            // Mounted once its facts are here and kept, so opening a stage moves the selection, not the focus.
            <Show when=move || facts.with(Option::is_some)>
                <Pipeline cx stage />
            </Show>
            <div class="system-work">
                <section
                    class="stage-pane"
                    id="stage-pane"
                    role="tabpanel"
                    aria-labelledby=move || stage.get().map(|s| format!("stage-{}", s.slug()))
                >
                    {move || {
                        if facts.with(Option::is_none) {
                            return ().into_any();
                        }
                        match stage.get() {
                            Some(Stage::Source) => view! { <source::Pane cx /> }.into_any(),
                            Some(Stage::Audit) => view! { <audit::Pane cx /> }.into_any(),
                            Some(Stage::Repair) => view! { <repair::Pane cx /> }.into_any(),
                            Some(Stage::Select) => view! { <select::Pane cx /> }.into_any(),
                            Some(Stage::Build) => view! { <build::Pane cx /> }.into_any(),
                            None => ().into_any(),
                        }
                    }}
                </section>
                <settings::Column cx />
            </div>
        </div>
        <Drawer open=changing_dat title="Change DAT">
            // Mounted as it opens, so each opening previews afresh.
            {move || {
                changing_dat.get().then(|| {
                    cx.summary().map(|s| {
                        view! { <ChangeDat set=s.set open=changing_dat refresh said=cx.said /> }
                    })
                })
            }}
        </Drawer>
        <Drawer open=options title="Audit with options">
            // Read once as it opens: a job settling while it's open keeps the form, and the outcome under it.
            {move || {
                options.get().then(|| {
                    cx.facts.get_untracked().map(|f| {
                        view! {
                            <StartAuditForm
                                name=name.get_value()
                                latest=f.summary.latest
                                revisions=revisions.get_untracked()
                            />
                        }
                    })
                })
            }}
        </Drawer>
    }
}

/// The system's head: its name, its status, at most one primary action (only one that leads to another stage than
/// the open one), auditing, and the rarer actions under a menu; then what the page's actions started.
#[component]
fn Head(
    cx: SystemContext,
    stage: Memo<Option<Stage>>,
    options: RwSignal<bool>,
    changing_dat: RwSignal<bool>,
) -> impl IntoView {
    let live = use_live();
    let navigate = navigator();
    let proposal = Proposal::new();
    let name = cx.name;
    let auditing = Memo::new(move |_| {
        live.book.with(|b| {
            summary_model::audit_job(b.newest_first().iter().map(|l| &l.job), &name.get_value())
        })
    });
    let shown = Memo::new(move |_| {
        let open = stage.get()?;
        cx.facts.with(|f| {
            let f = f.as_ref()?;
            let next = summary_model::next_step(&f.summary, auditing.get());
            shown_primary(primary(f, next), open)
        })
    });
    let audited = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(SystemFacts::audited))
    });
    let status = Memo::new(move |_| cx.facts.with(|f| f.as_ref().map(SystemFacts::status)));
    let started = Signal::derive(move || {
        cx.reports
            .get()
            .into_iter()
            .filter_map(|r| match r {
                Report::Job(job) => Some(job.id),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    view! {
        <header class="page-head system-head">
            <h1>{name.get_value()}</h1>
            {move || status.get().map(|s| match s {
                SystemStatus::SourceSet(s) => view! { <StatusBadge status=s /> }.into_any(),
                SystemStatus::LibraryFolder(s) => view! { <StatusBadge status=s /> }.into_any(),
            })}
        </header>
        <div class="actions system-actions">
            {move || match shown.get() {
                Some(Primary::SeeFolder) => view! {
                    <A href=stage_href(&name.get_value(), Stage::Source) attr:class="button primary">
                        "See why its folder can't be used"
                    </A>
                }
                .into_any(),
                Some(Primary::Review(plan)) => view! {
                    <A href=repair_plan_href(&name.get_value(), plan) attr:class="button primary">
                        {format!("Review repair #{plan}")}
                    </A>
                }
                .into_any(),
                Some(Primary::Propose) => view! {
                    <RepairNow
                        proposal
                        name=name.get_value()
                        title="Proposes a repair from its latest audit, and opens the plan for your review. Nothing changes until you approve it."
                    />
                }
                .into_any(),
                Some(Primary::Audit) => view! {
                    <button type="button" class="primary" on:click=move |_| cx.audit()>"Audit"</button>
                }
                .into_any(),
                None => ().into_any(),
            }}
            {move || (shown.get() != Some(Primary::Audit)).then(|| view! {
                <button type="button" on:click=move |_| cx.audit()>"Audit"</button>
            })}
            <button type="button" on:click=move |_| options.set(true)>
                "Audit with options"
            </button>
            <Menu glyph=Glyph::Ellipsis label="More actions">
                <MenuItem
                    label="Check for changes"
                    on_select=Callback::new(move |()| cx.check())
                    disabled=Signal::derive(move || !audited.get())
                />
                <MenuItem
                    label="Preview a selection"
                    on_select=Callback::new(move |()| navigate.run(preview_href(&name.get_value())))
                />
                <MenuItem
                    label="New library folder"
                    on_select=Callback::new(move |()| navigate.run(new_library_href(&name.get_value())))
                />
                <MenuItem
                    label="Change DAT…"
                    on_select=Callback::new(move |()| changing_dat.set(true))
                />
            </Menu>
        </div>
        <Said said=cx.said />
        <ProposalStatus proposal />
        <ShowReports reports=cx.reports />
        <FollowAudit source_set=name.get_value() shown=started repair=cx.desk.audit_job() />
    }
}

/// The five stages in a row, each with its state, one figure and two facts, as a tab list: the open stage is the one
/// tab stop, and the arrow keys, Home and End move between them.
#[component]
fn Pipeline(cx: SystemContext, stage: Memo<Option<Stage>>) -> impl IntoView {
    let row = NodeRef::<html::Div>::new();
    let focus = move |at: usize| {
        let link = row
            .get_untracked()
            .and_then(|r| r.query_selector_all("a.stage").ok())
            .and_then(|links| links.item(at as u32))
            .and_then(|l| l.dyn_into::<web_sys::HtmlElement>().ok());
        if let Some(link) = link {
            let _ = link.focus();
        }
    };
    let blocks = Memo::new(move |_| cx.facts.with(|f| f.as_ref().map(blocks)));
    // The five tabs stay mounted: each reads its own block and whether it is open, so neither a reload of the facts
    // nor opening a stage replaces the element that has the focus.
    let tabs = Stage::ALL
        .into_iter()
        .enumerate()
        .map(|(at, tab)| {
            let block = Memo::new(move |_| blocks.with(|b| b.as_ref().map(|b| b[at].1.clone())));
            let open = Signal::derive(move || stage.get() == Some(tab));
            let on_keydown = move |ev: web_sys::KeyboardEvent| {
                if let Some(to) = step(at, Stage::ALL.len(), &ev.key()) {
                    ev.prevent_default();
                    focus(to);
                } else if ev.key() == " " {
                    // A tab opens on Space as on Enter; a link alone would scroll the page.
                    ev.prevent_default();
                    if let Some(link) = ev
                        .current_target()
                        .and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        link.click();
                    }
                }
            };
            view! { <StageLink cx stage=tab block open on_keydown /> }
        })
        .collect_view();
    view! {
        <div class="pipeline" role="tablist" aria-label="Stages of this system" node_ref=row>
            {tabs}
        </div>
    }
}

#[component]
fn StageLink(
    cx: SystemContext,
    stage: Stage,
    block: Memo<Option<StageBlock>>,
    open: Signal<bool>,
    on_keydown: impl FnMut(web_sys::KeyboardEvent) + 'static,
) -> impl IntoView {
    let read = move |f: fn(&StageBlock) -> String| {
        move || block.with(|b| b.as_ref().map(f).unwrap_or_default())
    };
    let class = move || {
        block.with(|b| {
            b.as_ref().map_or("stage".to_string(), |b| {
                format!(
                    "stage{}{}{}",
                    if b.waits { " waits" } else { "" },
                    if b.off { " off" } else { "" },
                    if b.state.tone == crate::parts::status::Tone::Failed {
                        " fails"
                    } else {
                        ""
                    },
                )
            })
        })
    };
    let label = move || {
        block.with(|b| {
            b.as_ref().map(|b| {
                format!(
                    "{} {}: {}. {}. {}. {}.",
                    stage.number(),
                    stage.label(),
                    b.state.label,
                    b.figure,
                    b.first,
                    b.second
                )
            })
        })
    };
    let look = move || block.with(|b| b.as_ref().map(|b| b.state));
    let long = move || block.with(|b| b.as_ref().is_some_and(|b| b.figure.chars().count() > 9));
    view! {
        <a
            href=stage_href(&cx.name(), stage)
            class=class
            id=format!("stage-{}", stage.slug())
            role="tab"
            aria-selected=move || open.get().to_string()
            aria-controls="stage-pane"
            aria-label=label
            tabindex=move || if open.get() { "0" } else { "-1" }
            on:keydown=on_keydown
        >
            <span class="top" aria-hidden="true">
                <span class="n">{stage.number()}</span>
                <span class="nm">{stage.label()}</span>
                {move || look().map(|look| view! {
                    <span class=format!("state {}", look.tone.class())>
                        <Icon glyph=look.glyph label=look.label tab_stop=false />
                        <span class="word">{look.label}</span>
                    </span>
                })}
            </span>
            <span class="fig" class:long=long aria-hidden="true">{read(|b| b.figure.clone())}</span>
            <span class="f1" aria-hidden="true">{read(|b| b.first.clone())}</span>
            <span class="f2" aria-hidden="true">{read(|b| b.second.clone())}</span>
        </a>
    }
}

/// Binding the source set to another DAT of its format: a choice of DAT, what the change would do or why it's
/// refused, and a confirmation.
#[component]
fn ChangeDat(
    set: SourceSetRecord,
    open: RwSignal<bool>,
    refresh: RwSignal<u64>,
    said: RwSignal<Option<Result<String, String>>>,
) -> impl IntoView {
    let name = StoredValue::new(set.name.clone());
    let current = set.dat.clone();
    let dats = LocalResource::new(|| api::get::<Vec<Dat>>("/dats"));
    let choices = Memo::new(move |_| {
        dats.get()
            .and_then(Result::ok)
            .map(|dats| set_model::dat_choices(&dats, &current))
    });
    let chosen = RwSignal::new(String::new());
    Effect::new(move || {
        if chosen.get_untracked().is_empty()
            && let Some(first) = choices.get().and_then(|c| c.into_iter().next())
        {
            chosen.set(first);
        }
    });
    let preview = LocalResource::new(move || {
        let dat = chosen.get();
        let path = format!(
            "{}?dat={}",
            set_model::api_path(&name.get_value(), Some("dat-change")),
            api::segment(&dat)
        );
        async move {
            if dat.is_empty() {
                return None;
            }
            Some(api::get::<DatChange>(&path).await)
        }
    });
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let confirm = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let request = SetDat {
            dat: chosen.get_untracked(),
        };
        busy.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let path = set_model::api_path(&name.get_value(), Some("dat"));
            let changed = api::put::<_, DatChange>(&path, &request).await;
            busy.set(false);
            match changed {
                Ok(change) => {
                    said.set(Some(Ok(set_model::dat_changed_said(&change))));
                    refresh.update(|n| *n += 1);
                    open.set(false);
                }
                Err(message) => problem.set(Some(format!("Couldn't change its DAT: {message}"))),
            }
        });
    };
    view! {
        <p>{format!("Bound to {}.", set.dat)}</p>
        {move || match choices.get() {
            None => view! { <Loading what="the DATs" /> }.into_any(),
            Some(choices) if choices.is_empty() => view! {
                <p class="note">"No other DAT of its DAT format is imported. Import the DAT you want first."</p>
            }
            .into_any(),
            Some(choices) => view! {
                <form class="form" on:submit=confirm>
                    <label>
                        "Bind it to"
                        <select required prop:value=chosen on:change=move |ev| chosen.set(event_target_value(&ev))>
                            {choices
                                .into_iter()
                                .map(|d| view! { <option value=d.clone()>{d.clone()}</option> })
                                .collect_view()}
                        </select>
                    </label>
                    {move || match preview.get().flatten() {
                        None => view! { <p class="note">"Checking what it would change…"</p> }.into_any(),
                        Some(Err(message)) => view! { <Problem message /> }.into_any(),
                        Some(Ok(change)) => view! {
                            <ul>
                                {set_model::dat_change_lines(&change)
                                    .into_iter()
                                    .map(|line| view! { <li>{line}</li> })
                                    .collect_view()}
                            </ul>
                        }
                        .into_any(),
                    }}
                    <button
                        type="submit"
                        class="primary"
                        disabled=move || busy.get() || !matches!(preview.get().flatten(), Some(Ok(_)))
                    >
                        "Change DAT"
                    </button>
                </form>
            }
            .into_any(),
        }}
        {move || problem.get().map(|message| view! { <Problem message /> })}
    }
}

#[component]
fn StartAuditForm(
    name: String,
    latest: Option<AuditSummary>,
    revisions: Vec<DatRevisionRecord>,
) -> impl IntoView {
    let (default, newer) = audit_choices(latest.as_slice(), &revisions);
    let default = match default {
        Some(r) => format!("{}, the default", revision_label(r)),
        None => "The default".to_string(),
    };
    let newer: Vec<_> = newer.into_iter().cloned().collect();
    let revision = RwSignal::new(String::new());
    let evidence = RwSignal::new(AuditEvidence::Incremental);
    let outcome = RwSignal::new(None::<Result<Job, String>>);
    let name = StoredValue::new(name);
    let start = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let chosen = revision.get_untracked();
        let request = StartAudit {
            source_set: name.get_value(),
            revision: (!chosen.is_empty()).then_some(chosen),
            evidence: evidence.get_untracked(),
        };
        leptos::task::spawn_local(async move {
            outcome.set(Some(api::post::<_, Job>("/audits", &request).await));
        });
    };
    view! {
        <form class="form" on:submit=start>
            <label>
                "DAT revision"
                <select prop:value=revision on:change=move |ev| revision.set(event_target_value(&ev))>
                    <option value="">{default}</option>
                    {newer
                        .into_iter()
                        .map(|r| {
                            let label = format!("{}, newer", revision_label(&r));
                            view! { <option value=r.sha256>{label}</option> }
                        })
                        .collect_view()}
                </select>
            </label>
            <label>
                "Evidence"
                <select
                    prop:value=move || evidence.get().as_str()
                    on:change=move |ev| {
                        if let Some(chosen) = AuditEvidence::parse(&event_target_value(&ev)) {
                            evidence.set(chosen);
                        }
                    }
                >
                    {AuditEvidence::ALL
                        .into_iter()
                        .map(|e| view! { <option value=e.as_str()>{audit_evidence_label(e)}</option> })
                        .collect_view()}
                </select>
            </label>
            <button type="submit" class="primary">
                "Start audit"
            </button>
        </form>
        {move || {
            outcome
                .get()
                .map(|outcome| match outcome {
                    Ok(job) => view! { <JobOutcome job=job.id seed=job /> }.into_any(),
                    Err(message) => view! { <Problem message /> }.into_any(),
                })
        }}
    }
}

/// An empty or blocked stage: what comes next, and the action that takes it.
#[component]
pub fn NextAction(
    /// What comes next, in a sentence.
    line: String,
    children: Children,
) -> impl IntoView {
    view! {
        <div class="stage-empty">
            <p>{line}</p>
            <div class="actions">{children()}</div>
        </div>
    }
}
