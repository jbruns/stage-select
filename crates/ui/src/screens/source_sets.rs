use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use stage_select_api::planning::PlanningKind;
use stage_select_api::repair::{PlanRepair, RepairPlan};
use stage_select_api::{
    AddSourceSet, AuditEvidence, Dat, Job, PathTemplateDefaults, Root, SourceSetRecord, StartAudit,
};

use crate::api;
use crate::app::navigator;
use crate::coverage_model::Draft;
use crate::parts::choice::Choice;
use crate::parts::folder_picker::{Create, FolderPicker, Within};
use crate::parts::message::{Live as MessageLive, Message, MessageKind, Problem};
use crate::parts::outcome::Reports;
use crate::parts::pending::PendingStatus;
use crate::parts::planning::MakingPlan;
use crate::parts::status::StatusIcon;
use crate::parts::tabs::tab_link;
use crate::parts::url_state::encode;
use crate::registration;
use crate::screens::coverage::CoverageEditor;
use crate::screens::repair::MAKING_PLAN;
use crate::source_set_model::{
    self as model, CREATE_SET, CREATE_SET_NOTE, MAY_CHANGE, MAY_CHANGE_NOTE,
};
use crate::system_model::{Stage, stage_href};

/// A source set's page.
pub fn set_href(name: &str) -> String {
    format!("/systems/{}", encode(name))
}

/// Where you review the repair plan `id` of the source set `name`.
pub fn repair_plan_href(name: &str, id: i64) -> String {
    tab_link(
        &stage_href(name, Stage::Repair),
        None,
        &[("plan", &id.to_string())],
    )
}

/// Proposes a repair of `name` from its latest audit, with the default choices: the one way a page outside the
/// source set's Repair tab proposes one, then opens it at [`repair_plan_href`]. `making` shows how far it has got.
pub async fn propose_repair(name: &str, making: MakingPlan) -> Result<RepairPlan, String> {
    let id = making
        .make(
            &model::api_path(name, Some("repair-plannings")),
            &PlanRepair::default(),
        )
        .await?;
    api::get(&format!("/repairs/{id}")).await
}

/// A repair being proposed from a page: whether one is on its way, and why the last was refused.
#[derive(Clone, Copy)]
pub struct Proposal {
    pending: RwSignal<bool>,
    problem: RwSignal<Option<String>>,
    making: MakingPlan,
}

impl Proposal {
    pub fn new() -> Proposal {
        Proposal {
            pending: RwSignal::new(false),
            problem: RwSignal::new(None),
            making: MakingPlan::new(PlanningKind::Repair),
        }
    }

    pub fn pending(self) -> Signal<bool> {
        self.pending.into()
    }

    /// Proposes a repair of `name` and, once the Service returns the plan, opens it at [`repair_plan_href`]: the plan
    /// is named before the Repair tab loads, so it opens on it. A second start while one is on its way does nothing.
    pub fn start(self, name: String, navigate: Callback<String>) {
        if self.pending.get_untracked() {
            return;
        }
        self.pending.set(true);
        self.problem.set(None);
        leptos::task::spawn_local(async move {
            match propose_repair(&name, self.making).await {
                Ok(plan) => navigate.run(repair_plan_href(&name, plan.id)),
                Err(message) => self
                    .problem
                    .set(Some(format!("Couldn't propose a repair: {message}"))),
            }
            self.pending.set(false);
        });
    }
}

impl Default for Proposal {
    fn default() -> Self {
        Self::new()
    }
}

/// The Repair button, primary unless `secondary`: it proposes a repair of `name` and opens the plan. `title` says what
/// it proposes from.
#[component]
pub fn RepairNow(
    proposal: Proposal,
    name: String,
    title: &'static str,
    #[prop(optional)] secondary: bool,
) -> impl IntoView {
    let navigate = navigator();
    let name = StoredValue::new(name);
    view! {
        <button
            type="button"
            class=(!secondary).then_some("primary")
            disabled=proposal.pending()
            title=title
            on:click=move |_| proposal.start(name.get_value(), navigate)
        >
            "Repair"
        </button>
    }
}

/// How `proposal` is going: the plan being made, or why it was refused.
#[component]
pub fn ProposalStatus(proposal: Proposal) -> impl IntoView {
    view! {
        <Show when=move || proposal.pending.get()>
            <PendingStatus
                status=proposal.making.status(MAKING_PLAN)
                percent=proposal.making.percent()
            />
        </Show>
        {move || proposal.problem.get().map(|message| view! { <Problem message /> })}
    }
}

/// Where you preview a selection of the source set.
pub fn preview_href(name: &str) -> String {
    format!("/selections/new?source_set={}", encode(name))
}

/// Where you make a library folder for the source set: its system's Build stage, with the form open.
pub fn new_library_href(name: &str) -> String {
    crate::system_model::build::new_folder_href(name, None)
}

/// Queues an incremental audit of `name` against its default DAT revision, and reports the job or its refusal.
pub fn start_audit(name: String, reports: Reports) {
    leptos::task::spawn_local(async move {
        reports.started(queue_audit(&name).await, &format!("Couldn't audit {name}"));
    });
}

/// Queues an incremental Audit of `name` against its default DAT Revision.
pub async fn queue_audit(name: &str) -> Result<Job, String> {
    let request = StartAudit {
        source_set: name.to_owned(),
        revision: None,
        evidence: AuditEvidence::Incremental,
    };
    api::post("/audits", &request).await
}

/// Queues a check of `name` for files changed since its latest audit, and reports the job or its refusal.
pub fn start_check(name: String, reports: Reports) {
    leptos::task::spawn_local(async move {
        let path = model::api_path(&name, Some("stat-walks"));
        let started = api::post::<_, Job>(&path, &()).await;
        reports.started(started, &format!("Couldn't check {name} for changes"));
    });
}

/// Why a source set's or a library folder's folder can't be used, as a notice of what is stored; nothing when it can.
pub fn folder_notice(line: Option<String>) -> impl IntoView {
    line.map(|line| {
        view! {
            <Message kind=MessageKind::NOTICE live=MessageLive::Off>
                <p>{line}</p>
            </Message>
        }
    })
}

/// Why the source set is stale, one line each with its cause's icon, and whether it follows its DAT; then what a check
/// found of files whose permissions or owner alone changed, which leaves it fresh.
pub fn stale_lines(set: &SourceSetRecord) -> AnyView {
    let causes = model::stale_causes(&set.stale);
    let unconfirmed =
        model::unconfirmed_line(set.unconfirmed).map(|line| view! { <p class="note">{line}</p> });
    let causes = (!causes.is_empty()).then(|| {
        view! {
            <ul class="plain reasons">
                {causes
                    .into_iter()
                    .map(|(cause, line)| {
                        view! {
                            <li>
                                <StatusIcon status=cause tab_stop=false />
                                " "
                                {line}
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        }
    });
    view! { {causes} {unconfirmed} }.into_any()
}

/// The form to register a Source Set; `on_added` gets its name.
#[component]
pub(crate) fn Register(on_added: Callback<String>) -> impl IntoView {
    let roots = LocalResource::new(|| async {
        api::get::<Vec<Root>>("/roots")
            .await
            .map(registration::set_roots)
    });
    let dats = LocalResource::new(|| api::get::<Vec<Dat>>("/dats"));
    let defaults = LocalResource::new(|| api::get::<PathTemplateDefaults>("/path-templates"));
    let root = RwSignal::new(String::new());
    let dat = RwSignal::new(String::new());
    let template = RwSignal::new(None::<String>);
    // The path you typed over the proposal; `None` follows the template.
    let typed = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let draft = RwSignal::new(Draft::every());
    let order = RwSignal::new(Vec::<String>::new());
    let may_change = RwSignal::new(true);
    let create = RwSignal::new(false);

    let proposal = Memo::new(move |_| {
        let Some(template) = template.get() else {
            return Err("Loading the path template…".to_string());
        };
        let dat = dat.get();
        let dats = dats.get().and_then(Result::ok).unwrap_or_default();
        match dats.iter().find(|d| d.dat == dat) {
            Some(d) => registration::propose(&template, d),
            None => Err("Choose a DAT to propose a path.".to_string()),
        }
    });
    let path = Memo::new(move |_| {
        registration::chosen_path(typed.get().as_deref(), &proposal.get()).unwrap_or_default()
    });
    let chosen_dat = Memo::new(move |_| {
        let dat = dat.get();
        dats.get()
            .and_then(Result::ok)
            .and_then(|dats| dats.into_iter().find(|d| d.dat == dat))
    });
    // A MAME ListXML's Source Set covers every Game: the editor is hidden, and starts over at every Game.
    let refused = Memo::new(move |_| registration::no_coverage(chosen_dat.get().as_ref()));
    Effect::new(move || {
        if refused.get().is_some() {
            draft.set(Draft::every());
        }
    });
    let within = Signal::derive(move || {
        roots
            .get()
            .and_then(Result::ok)?
            .into_iter()
            .find(|r| r.name == root.get())
            .map(|r| Within::new(r.path, r.name))
    });
    let preview = move || {
        let root_path = roots
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .find(|r| r.name == root.get())
            .map(|r| r.path)
            .unwrap_or_default();
        let proposal = proposal.get();
        match (typed.get(), &proposal) {
            (None, Err(reason)) => Err(reason.clone()),
            _ => registration::preview(&root_path, &path.get()),
        }
    };

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let chosen = path.get_untracked();
        if chosen.trim().is_empty() {
            problem.set(Some(
                "Type a path, or change the template so it proposes one.".into(),
            ));
            return;
        }
        let drafted = order.with_untracked(|o| draft.with_untracked(|d| d.coverage(o)));
        let coverage =
            match registration::coverage_for(chosen_dat.get_untracked().as_ref(), drafted) {
                Ok(coverage) => coverage,
                Err(message) => {
                    problem.set(Some(message));
                    return;
                }
            };
        let request = AddSourceSet {
            root: root.get_untracked(),
            path: Some(chosen),
            template: None,
            dat: dat.get_untracked(),
            coverage,
            repairs_may_change: may_change.get_untracked(),
            create: create.get_untracked(),
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let added = api::post::<_, SourceSetRecord>("/source-sets", &request).await;
            busy.set(false);
            match added {
                // The form may be gone by now.
                Ok(set) => {
                    on_added.try_run(set.name);
                }
                Err(message) => problem.set(Some(message)),
            }
        });
    };

    Effect::new(move || {
        if let Some(Ok(roots)) = roots.get()
            && root.get_untracked().is_empty()
            && let Some(first) = roots.first()
        {
            root.set(first.name.clone());
        }
    });
    Effect::new(move || {
        if let Some(Ok(dats)) = dats.get()
            && dat.get_untracked().is_empty()
            && let Some(first) = dats.first()
        {
            dat.set(first.dat.clone());
        }
    });
    Effect::new(move || {
        if let Some(Ok(defaults)) = defaults.get()
            && template.get_untracked().is_none()
        {
            template.set(Some(defaults.source_set));
        }
    });

    view! {
        <section aria-label="Register a source set">
            <form class="form" on:submit=submit>
                <label>
                    "Root"
                    <select required prop:value=root on:change=move |ev| root.set(event_target_value(&ev))>
                        {move || {
                            roots
                                .get()
                                .and_then(Result::ok)
                                .unwrap_or_default()
                                .into_iter()
                                .map(|r| {
                                    let label = format!("{} ({})", r.name, r.path);
                                    view! { <option value=r.name>{label}</option> }
                                })
                                .collect_view()
                        }}
                    </select>
                </label>
                {move || {
                    roots
                        .get()
                        .and_then(Result::ok)
                        .filter(Vec::is_empty)
                        .map(|_| {
                            view! {
                                <p class="note">
                                    "A source set goes only in a source sets root, and you have none. Register \
                                     one under Settings, then Roots."
                                </p>
                            }
                        })
                }}
                <label>
                    "DAT"
                    <select required prop:value=dat on:change=move |ev| dat.set(event_target_value(&ev))>
                        {move || {
                            dats.get()
                                .and_then(Result::ok)
                                .unwrap_or_default()
                                .into_iter()
                                .map(|d| view! { <option value=d.dat.clone()>{d.dat.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <label>
                    "Path template"
                    <input
                        type="text"
                        class="data"
                        title="Tokens: {provider}, {dat} and {platform}"
                        prop:value=move || template.get().unwrap_or_default()
                        on:input=move |ev| template.set(Some(event_target_value(&ev)))
                    />
                </label>
                <div class="path-group">
                    <label for="set-path">"Path in the root"</label>
                    <div class="path-field">
                        <input
                            id="set-path"
                            type="text"
                            class="data"
                            placeholder="Type a path"
                            prop:value=path
                            on:input=move |ev| typed.set(Some(event_target_value(&ev)))
                        />
                        <FolderPicker
                            field="the source set's path"
                            value=path
                            within=within
                            disabled=Signal::derive(move || within.with(Option::is_none))
                            on_choose=move |chosen: String| typed.set(Some(chosen))
                            create=Some(Create {
                                label: CREATE_SET,
                                run: Callback::new(move |chosen: String| {
                                    typed.set(Some(chosen));
                                    create.set(true);
                                }),
                            })
                        />
                    </div>
                </div>
                {move || match refused.get() {
                    Some(why) => view! { <p class="note">{why}</p> }.into_any(),
                    None => view! { <CoverageEditor draft order /> }.into_any(),
                }}
                <Choice
                    checked=may_change
                    on_change=Callback::new(move |on| may_change.set(on))
                    note=|| MAY_CHANGE_NOTE
                >
                    {MAY_CHANGE}
                </Choice>
                <Choice checked=create on_change=Callback::new(move |on| create.set(on)) note=|| CREATE_SET_NOTE>
                    {CREATE_SET}
                </Choice>
                {move || {
                    (typed.get().is_some() && proposal.get().is_ok())
                        .then(|| {
                            view! {
                                <button type="button" on:click=move |_| typed.set(None)>
                                    "Use the proposed path"
                                </button>
                            }
                        })
                }}
                <button type="submit" class="primary" disabled=busy>
                    "Register"
                </button>
            </form>
            <p class="note" aria-live="polite">
                {move || match preview() {
                    Ok(folder) => view! { "Registers " <code>{folder}</code> }.into_any(),
                    Err(reason) => reason.into_any(),
                }}
            </p>
            <p class="note small">
                "The path template proposes a path from the DAT: {provider} is its provider, {dat} its name and \
                {platform} its front-end folder name. Change the template or type over the path. A registered \
                source set keeps its path when the template changes."
            </p>
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </section>
    }
}
