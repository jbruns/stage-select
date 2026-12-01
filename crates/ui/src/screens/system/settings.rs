//! The system's settings. `Column` is the slot beside the open stage that #449 fills with every setting of the system
//! (ADR 0034, "Settings stay in view"); until then it holds only the coverage editor's drawer, and the settings stay
//! as they were, at the foot of the Source stage (`Foot`): the Coverage, "About it", export and lifecycle folds and
//! Single Copy. #449 moves `Foot`'s parts into `Column` and drops `Foot` from the Source stage.

use leptos::prelude::*;
use leptos_router::components::A;
use stage_select_api::build::LibraryFolder;
use stage_select_api::{
    AuditSummary, Placements, SetFollow, SetHoldingFolder, SetRepairsMayChange, SourceSetChanged,
    SourceSetRecord,
};

use super::SystemContext;
use crate::api;
use crate::coverage_model::{label, regions_line};
use crate::dats_model::dat_href;
use crate::events::use_live;
use crate::model::when;
use crate::parts::choice::Choice;
use crate::parts::icon::Icon;
use crate::parts::message::Problem;
use crate::parts::status::{GameFlag, Placement, StatusIcon};
use crate::placement_model::{
    Holding, flag_detail, folder_name, lost_line, placed_line, review_line,
};
use crate::screens::coverage::{self, CoverageDrawer};
use crate::screens::fetching::FETCHING_SETTING;
use crate::screens::lifecycle::{LifecycleSection, Paths, PlanAction, UnregisterAction};
use crate::source_set_model::{
    self as model, ExportScope, MAY_CHANGE, MAY_CHANGE_NOTE, MissingExport, no_coverage,
};
use crate::system_model::{Stage, stage_href};

/// What following a DAT does, for the toggle's tooltip.
const FOLLOW_HINT: &str =
    "A newer revision of its DAT then makes it stale; following never starts an audit";

/// The slot of the settings column, beside the open stage. Empty until #449, but for the coverage editor's drawer,
/// mounted here so that `?edit=coverage` opens it from any stage.
#[component]
pub fn Column(cx: SystemContext) -> impl IntoView {
    let takes_coverage = Memo::new(move |_| {
        cx.revisions
            .with(|r| no_coverage(r.iter().map(|r| r.format)).is_none())
    });
    let coverage = Signal::derive(move || {
        cx.facts
            .with(|f| f.as_ref().map(|f| f.summary.set.coverage.clone()))
    });
    // A MAME Source Set takes no Coverage, so not even a link opens the editor for it.
    move || {
        takes_coverage.get().then(|| {
            view! {
                <CoverageDrawer
                    name=cx.name()
                    open=cx.editing
                    coverage
                    refresh=cx.refresh
                    said=cx.said
                />
            }
        })
    }
}

/// The settings as they were on the old Overview, at the foot of the Source stage until #449 moves them to the column.
#[component]
pub fn Foot(cx: SystemContext) -> impl IntoView {
    let name = StoredValue::new(cx.name());
    let follows = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.summary.set.follow))
    });
    let follow = Callback::new(move |follow: bool| {
        let request = SetFollow { follow };
        leptos::task::spawn_local(async move {
            let path = model::api_path(&name.get_value(), Some("follow"));
            if let Err(problem) = api::put::<_, SourceSetRecord>(&path, &request).await {
                cx.said.set(Some(Err(format!(
                    "Couldn't change whether it follows its DAT: {problem}"
                ))));
            }
            cx.refresh.update(|n| *n += 1);
        });
    });
    let may_change = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.summary.set.repairs_may_change))
    });
    let let_change = Callback::new(move |on: bool| {
        let request = SetRepairsMayChange {
            repairs_may_change: on,
        };
        leptos::task::spawn_local(async move {
            let set = name.get_value();
            let path = model::api_path(&set, Some("repairs-may-change"));
            cx.said.set(Some(
                match api::put::<_, SourceSetChanged>(&path, &request).await {
                    Ok(changed) => Ok(model::may_change_said(&set, on, &changed.voided)),
                    Err(problem) => Err(format!(
                        "Couldn't change whether Stage Select may change it: {problem}"
                    )),
                },
            ));
            cx.refresh.update(|n| *n += 1);
        });
    });
    // Drawn again only when what it shows changes, not on every reload of the facts.
    let shown = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref().map(|f| {
                let s = &f.summary;
                (
                    s.set.coverage.clone(),
                    s.coverage_unavailable,
                    s.latest.clone(),
                    s.set.last_verified_against.clone(),
                    crate::placement_model::present_games(s),
                    s.set.dat.clone(),
                )
            })
        })
    });
    move || {
        let (coverage, unavailable, latest, verified, present, dat) = shown.get()?;
        let refused = cx
            .revisions
            .with(|r| no_coverage(r.iter().map(|r| r.format)));
        let (glyph, kind) = coverage::glyph(coverage.as_deref(), unavailable);
        let (kind, line) = match (refused, coverage.as_deref()) {
            (Some(why), _) => ("Every game", why.to_owned()),
            (None, None) => (kind, regions_line(None)),
            (None, Some(regions)) => (
                kind,
                format!("{}: {}", label(Some(regions)), regions_line(Some(regions))),
            ),
        };
        let facts = latest.clone().map(|a| {
            view! {
                <dt>"Against"</dt>
                <dd>
                    <crate::screens::dats::RevisionName
                        sha256=a.dat_revision_sha256.clone()
                        version=a.dat_revision_version.clone()
                    />
                </dd>
                {crate::model::warning_counts(&a).map(|said| view! {
                    <dt>"Warnings"</dt>
                    <dd>{said}</dd>
                })}
            }
        });
        let name_now = name.get_value();
        Some(view! {
            <h2 class="stage-sub">"Settings"</h2>
            <SingleCopy name=name_now.clone() present />
            <details class="fold">
                <summary>"Coverage"</summary>
                <p>
                    <Icon glyph label=kind />
                    " "
                    {line}
                </p>
                {refused.is_none().then(|| view! {
                    <div class="actions">
                        <button type="button" on:click=move |_| cx.editing.set(true)>
                            "Edit coverage"
                        </button>
                    </div>
                })}
            </details>
            <details class="fold">
                <summary>"About it"</summary>
                <dl class="facts">
                    <dt>"Fetching its DAT"</dt>
                    <dd>
                        <A href=dat_href(&dat)>"Where it stands"</A>
                        " · "
                        <A href=FETCHING_SETTING>"Turn it on or off"</A>
                    </dd>
                    {facts}
                    <dt>"Last verified against"</dt>
                    <dd>
                        {verified.map_or("Never".to_string(), |last| format!("{} ({})", last.version, when(&last.finished_at)))}
                    </dd>
                </dl>
                <label class="inline" title=FOLLOW_HINT>
                    <input
                        type="checkbox"
                        prop:checked=follows
                        on:change=move |ev| follow.run(event_target_checked(&ev))
                    />
                    " Follow its DAT"
                </label>
                <Choice checked=may_change on_change=let_change note=|| MAY_CHANGE_NOTE>
                    {MAY_CHANGE}
                </Choice>
            </details>
            {latest
                .filter(|a| !a.pruned)
                .map(|a| view! {
                    <ExportMissing
                        name=name_now.clone()
                        latest=a
                        coverage_set=coverage.is_some()
                        unavailable
                    />
                })}
            <SetLifecycle name=name_now />
        })
    }
}

/// Where the source set keeps its games under single copy: how many each library folder holds as their only copy,
/// the folder that holds them and, when several are built from it, your choice of it; and the games a build found
/// need review.
#[component]
fn SingleCopy(name: String, present: Option<u64>) -> impl IntoView {
    let live = use_live();
    let name = StoredValue::new(name);
    let refresh = RwSignal::new(0u64);
    let loaded = LocalResource::new(move || {
        live.settled.track();
        refresh.track();
        let path = model::api_path(&name.get_value(), Some("placements"));
        async move {
            let placements: Placements = api::get(&path).await?;
            let folders: Vec<LibraryFolder> = api::get("/libraries").await?;
            Ok::<_, String>((placements, folders))
        }
    });
    let problem = RwSignal::new(None::<String>);
    let choosing = RwSignal::new(false);
    let choose = move |folder: Option<i64>| {
        choosing.set(true);
        problem.set(None);
        let request = SetHoldingFolder { folder };
        leptos::task::spawn_local(async move {
            let path = model::api_path(&name.get_value(), Some("holding-folder"));
            if let Err(message) = api::put::<_, Placements>(&path, &request).await {
                problem.set(Some(format!(
                    "Couldn't change the folder holding its games: {message}"
                )));
            }
            choosing.set(false);
            refresh.update(|n| *n += 1);
        });
    };
    move || {
        let (placements, folders) = match loaded.get()? {
            Ok(loaded) => loaded,
            Err(message) => return Some(view! { <Problem message /> }.into_any()),
        };
        let holding = Holding::of(&folders, &name.get_value(), placements.holding_folder);
        if holding == Holding::NoFolder
            && placements.placed.is_empty()
            && placements.review_flags.is_empty()
        {
            return None;
        }
        let placed = if placements.placed.is_empty() {
            view! { <p>"No games placed: each is kept in your source set's own folder."</p> }
                .into_any()
        } else {
            view! {
                <ul class="plain">
                    {placements
                        .placed
                        .iter()
                        .map(|p| {
                            let line = placed_line(p.games, present, &folder_name(&folders, p.library_folder));
                            let lost = lost_line(p.lost).map(|l| view! { ". " <strong>{l}</strong> });
                            view! {
                                <li>
                                    <StatusIcon status=Placement::Placed />
                                    " "
                                    <A href=format!("/libraries/{}", p.library_folder)>{line}</A>
                                    {lost}
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            }
            .into_any()
        };
        let note = holding.note();
        let choice = match holding {
            Holding::NoFolder => ().into_any(),
            Holding::Only(id) => view! {
                <p>
                    "Library folder holding placed games: "
                    <A href=format!("/libraries/{id}")>{folder_name(&folders, id)}</A>
                </p>
            }
            .into_any(),
            Holding::Choose {
                folders: bound,
                chosen,
            } => {
                let options = bound
                    .iter()
                    .map(|id| {
                        view! {
                            <option value=id.to_string() selected=chosen == Some(*id)>
                                {folder_name(&folders, *id)}
                            </option>
                        }
                    })
                    .collect_view();
                view! {
                    <label class="stacked" for="holding-folder">
                        "Library folder holding placed games"
                    </label>
                    <select
                        id="holding-folder"
                        disabled=choosing
                        on:change=move |ev| choose(event_target_value(&ev).parse::<i64>().ok())
                    >
                        <option value="" selected=chosen.is_none()>
                            "None chosen"
                        </option>
                        {options}
                    </select>
                }
                .into_any()
            }
        };
        let flags = (!placements.review_flags.is_empty()).then(|| {
            view! {
                <h3>{review_line(placements.review_flags.len())}</h3>
                <ul class="plain">
                    {placements
                        .review_flags
                        .iter()
                        .map(|f| {
                            view! {
                                <li>
                                    <StatusIcon status=GameFlag::NeedsReview />
                                    " "
                                    <strong>{f.game.clone()}</strong>
                                    {format!(": {}", flag_detail(f))}
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            }
        });
        Some(
            view! {
                <section aria-labelledby="single-copy-title">
                    <h3 id="single-copy-title">"Single copy"</h3>
                    {placed}
                    {choice}
                    <p class="note">{note}</p>
                    {move || problem.get().map(|message| view! { <Problem message /> })}
                    {flags}
                </section>
            }
            .into_any(),
        )
    }
}

/// Downloads of what the latest audit found missing: in the source set's coverage, in the whole DAT, or among one
/// selection's winners.
#[component]
fn ExportMissing(
    name: String,
    latest: AuditSummary,
    coverage_set: bool,
    unavailable: bool,
) -> impl IntoView {
    let set = api::segment(&name);
    let scope = RwSignal::new(ExportScope::default_for(coverage_set));
    let cant_scope = move || {
        (unavailable && scope.get() == ExportScope::Coverage).then(|| {
            view! {
                <p class="note" role="status">
                    "Your coverage can't be applied now, as the games' regions can't be read, so this fixdat can't \
                    be made. Choose the whole DAT to list everything missing."
                </p>
            }
        })
    };
    let selections = {
        let set = set.clone();
        LocalResource::new(move || {
            let path = format!("/selections?source_set={set}");
            async move { api::get::<Vec<stage_select_api::SelectionRecord>>(&path).await }
        })
    };
    let options = move || {
        selections.get().and_then(Result::ok).map(|records| {
            model::export_selections(&latest, &records)
                .into_iter()
                .map(|s| view! { <option value=s.id.to_string()>{model::selection_option(s)}</option> })
                .collect_view()
        })
    };
    let link = move |export: MissingExport| {
        let set = set.clone();
        move || api::url(&model::missing_export_path(&set, export, scope.get()))
    };
    view! {
        <details class="fold">
            <summary>"Export what's missing"</summary>
            <p class="note">
                "Lists what your latest audit found missing, as a fixdat or a have/miss CSV. Nothing is fetched. \
                The have/miss CSV lists every game of the DAT unless you choose a selection. To export some games \
                only, check them in the audit's games list."
            </p>
            <div class="form">
                <label>
                    "Games"
                    <select on:change=move |ev| scope.set(ExportScope::parse(&event_target_value(&ev)))>
                        {coverage_set.then(|| view! {
                            <option value=ExportScope::Coverage.value()>"Missing in your coverage"</option>
                        })}
                        <option value=ExportScope::Dat.value()>"The whole DAT"</option>
                        {options}
                    </select>
                </label>
            </div>
            <div class="actions">
                <a class="button" href=link(MissingExport::Fixdat) download="">
                    "Download fixdat"
                </a>
                <a class="button" href=link(MissingExport::HaveMiss) download="">
                    "Download have/miss CSV"
                </a>
            </div>
            {cant_scope}
        </details>
    }
}

/// Setting the source set aside, or unregistering it.
#[component]
fn SetLifecycle(name: String) -> impl IntoView {
    let base = model::api_path(&name, None);
    let review = name.clone();
    let href = Callback::new(move |plan: i64| {
        format!("{}?plan={plan}", stage_href(&review, Stage::Repair))
    });
    view! {
        <LifecycleSection>
            <PlanAction
                label="Set aside"
                explain="Set aside plans to keep every file of the source set aside in its own folder, renamed in \
                    place so that it takes no more space, and then to unregister it. You review the plan before \
                    anything moves; once its kept files are deleted, the folder can be registered again."
                    .to_string()
                path=format!("{base}/set-aside")
                href
            />
            <UnregisterAction
                what=format!("the source set {name}")
                paths=Paths {
                    holds: format!("{base}/holds"),
                    unregister: format!("{base}/unregistration"),
                }
                left="Its files stay where they are, no longer managed."
            />
        </LifecycleSection>
    }
}
