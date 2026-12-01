//! The system's settings column (ADR 0034, "Settings stay in view"): beside the open stage, every setting that applies
//! to this system, never folded. In order: this Source Set's own settings (Coverage, Follow, whether Stage Select may
//! change it, the Single Copy holder), exports of what is missing, the Storage Policy as it applies here, the Library
//! Folders built from it with their Selection Profiles, and last the rare and destructive actions, each reviewed
//! before it happens. Below 1100px it moves under the stage.

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::build::{ChangeLibraryFolder, LibraryFolder};
use stage_select_api::storage::{StoragePolicy, StorageScope, is_disc_system};
use stage_select_api::{
    AuditSummary, Dat, DatChange, DatFormat, Placements, ProfileRecord, SetDat, SetFollow,
    SetHoldingFolder, SetRepairsMayChange, SourceSetChanged, SourceSetRecord, SourceSetSystem,
};

use super::SystemContext;
use crate::api;
use crate::app::Loading;
use crate::coverage_model::{label, regions_line};
use crate::dats_model::dat_href;
use crate::events::use_live;
use crate::parts::choice::Choice;
use crate::parts::help::Help;
use crate::parts::icon::Icon;
use crate::parts::message::{Problem, Said};
use crate::parts::overlay::Drawer;
use crate::parts::status::{GameFlag, Placement, StatusIcon};
use crate::placement_model::{
    Holding, flag_detail, folder_at, folder_name, lost_line, placed_line, review_line,
};
use crate::profiles_model::scoped_profile_href;
use crate::screens::coverage::{self, CoverageDrawer};
use crate::screens::fetching::FETCHING_SETTING;
use crate::screens::lifecycle::{Paths, PlanAction, UnregisterAction};
use crate::screens::source_sets::new_library_href;
use crate::screens::storage::{
    CHD_NOTE, DELETE_WARNING, LAYOUT_NOTE, PlaceConvertedNote, SBI_NOTE, SINGLE_COPY_NOTE,
    SetLayoutHelp, single_copy_unavailable,
};
use crate::selection_model::capitalised;
use crate::source_set_model::{
    self as model, ExportScope, MAY_CHANGE, MAY_CHANGE_NOTE, MissingExport, no_coverage,
};
use crate::storage_model::{
    self as storage, Against, DEFAULT_KEY, Setting, Value, against, against_line, choices,
    default_of, default_option, own_of, saved_line, set_own, value_of,
};
use crate::system_model::build::folder_href;
use crate::system_model::repair::MAY_CHANGE_ID;
use crate::system_model::settings::{
    FolderProfile, Rare, additions_line, folder_profiles, others_of_dat, profile_choices,
    profile_system, reach_line, set_aside_href, uses_line,
};

/// What following a DAT does.
const FOLLOW_NOTE: &str =
    "A newer revision of its DAT then makes it stale; following never starts an audit.";

/// The column beside the open stage, and the drawers its settings open: the coverage editor, mounted here so that
/// `?edit=coverage` opens it from any stage, and Change DAT.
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
    let changing_dat = RwSignal::new(false);
    view! {
        <aside class="settings-column" aria-labelledby="settings-title">
            <h2 id="settings-title">"Settings for this system"</h2>
            <h3>"This source set"</h3>
            <SourceSetSettings cx />
            <h3>"Export what's missing"</h3>
            <Exports cx />
            <h3>"Storage"</h3>
            <StorageSettings cx />
            <h3>"Library folders"</h3>
            <LibraryFolders cx />
            <h3>"Rarely needed"</h3>
            <RareActions cx changing_dat />
        </aside>
        // A MAME Source Set takes no Coverage, so not even a link opens the editor for it.
        {move || {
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
        }}
        <Drawer open=changing_dat title="Change DAT">
            // Mounted as it opens, so each opening previews afresh.
            {move || {
                changing_dat.get().then(|| {
                    cx.summary().map(|s| {
                        view! { <ChangeDat set=s.set open=changing_dat refresh=cx.refresh said=cx.said /> }
                    })
                })
            }}
        </Drawer>
    }
}

/// The settings of this Source Set alone: none has a default. Coverage with its editor, Follow, whether Stage Select
/// may change it, and the library folder holding its placed games.
#[component]
fn SourceSetSettings(cx: SystemContext) -> impl IntoView {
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
                    crate::placement_model::present_games(s),
                    s.set.dat.clone(),
                )
            })
        })
    });
    let dat = Memo::new(move |_| shown.with(|s| s.as_ref().map(|s| s.3.clone())));
    let coverage = move || {
        let (coverage, unavailable, _, _) = shown.get()?;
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
        Some(view! {
            <div class="set">
                <span>"Coverage"</span>
                <span class="val">
                    <Icon glyph label=kind />
                    {refused.is_none().then(|| view! {
                        <button type="button" class="small" on:click=move |_| cx.editing.set(true)>
                            "Edit coverage"
                        </button>
                    })}
                </span>
                <small>{line}</small>
            </div>
        })
    };
    view! {
        {coverage}
        <div class="set">
            <Choice
                checked=follows
                on_change=follow
                note=move || view! {
                    {FOLLOW_NOTE}
                    " Fetching its DAT: "
                    <A href=dat_href(&dat.get().unwrap_or_default())>"where it stands"</A>
                    " · "
                    <A href=FETCHING_SETTING>"turn it on or off"</A>
                }
            >
                "Follow its DAT"
            </Choice>
        </div>
        <div class="set" id=MAY_CHANGE_ID>
            <Choice checked=may_change on_change=let_change note=|| MAY_CHANGE_NOTE>
                {MAY_CHANGE}
            </Choice>
        </div>
        {move || shown.get().map(|(_, _, present, _)| view! { <SingleCopy name=name.get_value() present /> })}
    }
}

/// Exports of what the latest audit found missing, while it keeps its games.
#[component]
fn Exports(cx: SystemContext) -> impl IntoView {
    let shown = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref().map(|f| {
                (
                    f.summary.latest.clone(),
                    f.summary.set.coverage.is_some(),
                    f.summary.coverage_unavailable,
                )
            })
        })
    });
    move || {
        let (latest, coverage_set, unavailable) = shown.get()?;
        Some(match latest.filter(|a| !a.pruned) {
            Some(latest) => view! {
                <ExportMissing name=cx.name() latest coverage_set unavailable />
            }
            .into_any(),
            None => view! {
                <div class="set">
                    <small>"Nothing to export until an audit has read its games."</small>
                </div>
            }
            .into_any(),
        })
    }
}

/// The two scopes of the Storage Policy, each a setting of its own here.
const SCOPES: [(StorageScope, &str); 2] = [
    (StorageScope::SourceSets, "Its source sets"),
    (StorageScope::PlayLibraries, "Its play libraries"),
];

/// A change of one setting, or with `None` its reset to your default.
type Change = (StorageScope, Setting, Option<Value>);

/// The Storage Policy as it applies to this system: both scopes, each setting that applies here with how it compares
/// with your default. The column edits the system's override, never the default; the override reaches every source
/// set of this DAT, and says so.
#[component]
fn StorageSettings(cx: SystemContext) -> impl IntoView {
    let writes = api::writes();
    let system = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().map(|f| f.summary.set.dat.clone()))
    });
    let listxml = Memo::new(move |_| {
        cx.revisions
            .with(|r| r.iter().any(|r| r.format == DatFormat::Listxml))
    });
    let loaded = LocalResource::new(move || {
        writes.track();
        async move {
            let policy = api::get::<StoragePolicy>("/storage-policy").await?;
            let sets = api::get::<Vec<SourceSetRecord>>("/source-sets").await?;
            Ok::<_, String>((policy, sets))
        }
    });
    // The last policy and source sets loaded, kept while they load again.
    let policy = RwSignal::new(None::<StoragePolicy>);
    let sets = RwSignal::new(None::<Vec<SourceSetRecord>>);
    Effect::new(move || {
        if let Some(Ok((loaded, records))) = loaded.get() {
            policy.set(Some(loaded));
            sets.set(Some(records));
        }
    });
    let saving = RwSignal::new(false);
    let outcome = RwSignal::new(None::<Result<String, String>>);
    let change = Callback::new(move |(scope, setting, value): Change| {
        let Some(system) = system.get_untracked() else {
            return;
        };
        saving.set(true);
        outcome.set(None);
        leptos::task::spawn_local(async move {
            // Changed on the policy as the Service has it now, so a change made elsewhere meanwhile stays.
            let saved = async {
                let mut now = api::get::<StoragePolicy>("/storage-policy").await?;
                set_own(&mut now, scope, &system, setting, value);
                api::put::<_, StoragePolicy>("/storage-policy", &now).await
            }
            .await;
            saving.set(false);
            match saved {
                Ok(saved) => {
                    policy.set(Some(saved));
                    outcome.set(Some(Ok(saved_line(scope, setting, value.is_none()))));
                }
                Err(message) => outcome.set(Some(Err(format!(
                    "Couldn't change the storage policy for this system: {message}"
                )))),
            }
        });
    });
    let reach = move || {
        let system = system.get()?;
        let others = sets.with(|sets| {
            sets.as_ref().map(|sets| {
                others_of_dat(&cx.name(), &system, sets)
                    .into_iter()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
        })?;
        Some(view! { <p class="set-note">{reach_line(&others)}</p> })
    };
    // Which settings show: built again only when that changes, not on every change of the policy.
    let shown = Memo::new(move |_| {
        let system = system.get()?;
        let arcade = storage::is_arcade(&system, listxml.get());
        policy
            .with(|p| {
                let p = p.as_ref()?;
                Some(
                    SCOPES
                        .iter()
                        .map(|&(scope, head)| {
                            // One set for a system that isn't arcade shows too, so you can clear it.
                            let arcade =
                                arcade || own_of(p, scope, &system, Setting::SetLayout).is_some();
                            (scope, head, storage::settings(scope, &system, arcade))
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .map(|scopes| (system, scopes))
    });
    let rows = move || {
        let (system, scopes) = shown.get()?;
        Some(
            scopes
                .into_iter()
                .map(|(scope, head, settings)| {
                    let rows = settings
                        .into_iter()
                        .map(|setting| {
                            view! {
                                <StorageRow
                                    scope
                                    setting
                                    system=system.clone()
                                    policy
                                    saving
                                    change
                                />
                            }
                        })
                        .collect_view();
                    view! {
                        <h4>{head}</h4>
                        {rows}
                    }
                })
                .collect_view(),
        )
    };
    view! {
        {reach}
        {move || match loaded.get() {
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ if policy.with(Option::is_none) => view! { <Loading what="the storage policy" /> }.into_any(),
            _ => ().into_any(),
        }}
        {rows}
        <Said said=outcome />
        <div class="set">
            <small>
                "Saving changes no file: each folder's next plan proposes what your change needs. "
                <A href="/settings/storage">"Your defaults are under settings."</A>
            </small>
        </div>
    }
}

/// Where one setting stands under the policy as it is now.
#[derive(Clone, PartialEq)]
struct RowState {
    default: Option<Value>,
    value: Value,
    /// The select's option shown: the System's own value, or the one following the default.
    selected: &'static str,
    compared: Against,
    /// The select's first option, naming the default.
    first: String,
    /// Why single copy has no effect here, if it doesn't.
    unavailable: Option<String>,
}

/// One setting of the Storage Policy: a checkbox or a select whose first option follows your default, how it
/// compares with your default with a reset beside one that differs, and what it does. It stays mounted as the policy
/// changes, so a control keeps the focus once you change it.
#[component]
fn StorageRow(
    scope: StorageScope,
    setting: Setting,
    system: String,
    policy: RwSignal<Option<StoragePolicy>>,
    saving: RwSignal<bool>,
    change: Callback<Change>,
) -> impl IntoView {
    let id = format!("storage-{}-{}", scope.as_str(), setting.key());
    let system = StoredValue::new(system);
    let state = Memo::new(move |_| {
        let system = system.get_value();
        policy.with(|p| {
            p.as_ref().map(|p| {
                let default = default_of(p, scope, &system, setting);
                RowState {
                    default,
                    value: value_of(p, scope, &system, setting),
                    selected: own_of(p, scope, &system, setting)
                        .filter(|v| Some(*v) != default)
                        .map_or(DEFAULT_KEY, Value::key),
                    compared: against(p, scope, &system, setting),
                    first: default_option(p, scope, &system, setting).unwrap_or_default(),
                    unavailable: (setting == Setting::SingleCopy)
                        .then(|| single_copy_unavailable(p, &system))
                        .flatten(),
                }
            })
        })
    });
    let label_line = move || {
        let compared = state.with(|s| s.as_ref().map(|s| s.compared))?;
        let line = against_line(compared, scope, &system.get_value())?;
        Some(match compared {
            Against::Differs(_) | Against::Kept => view! {
                <small class="dflt">
                    {format!("{line}. ")}
                    <button
                        type="button"
                        class="small"
                        disabled=saving
                        on:click=move |_| change.run((scope, setting, None))
                    >
                        "Reset to default"
                    </button>
                </small>
            }
            .into_any(),
            _ => view! { <small class="dflt">{line}</small> }.into_any(),
        })
    };
    let control = if setting.is_toggle() {
        view! {
            <Choice
                checked=Signal::derive(move || state.with(|s| s.as_ref().is_some_and(|s| s.value == Value::On(true))))
                on_change=Callback::new(move |on: bool| {
                    let chosen = Value::On(on);
                    let default = state.with_untracked(|s| s.as_ref().and_then(|s| s.default));
                    // Choosing your default's value follows the default rather than overriding it.
                    let value = (Some(chosen) != default).then_some(chosen);
                    change.run((scope, setting, value));
                })
                note=move || label_line()
            >
                {setting.label()}
            </Choice>
        }
        .into_any()
    } else {
        let options = move || {
            let (default, selected) =
                state.with(|s| s.as_ref().map(|s| (s.default, s.selected)))?;
            let system = system.get_value();
            Some(
                choices(setting, scope, &system)
                    .into_iter()
                    .filter(|v| Some(*v) != default)
                    .map(|v| {
                        view! {
                            <option value=v.key() selected=v.key() == selected>
                                {capitalised(v.short(scope, &system))}
                            </option>
                        }
                    })
                    .collect_view(),
            )
        };
        let described = format!("{id}-default");
        view! {
            <label for=id.clone()>{setting.label()}</label>
            <select
                id=id.clone()
                aria-describedby=described.clone()
                prop:value=move || state.with(|s| s.as_ref().map_or(DEFAULT_KEY, |s| s.selected))
                on:change=move |ev| change.run((scope, setting, setting.parse(&event_target_value(&ev))))
            >
                <option value=DEFAULT_KEY>
                    {move || state.with(|s| s.as_ref().map(|s| s.first.clone()).unwrap_or_default())}
                </option>
                {options}
            </select>
        }
        .into_any()
    };
    let unavailable = move || state.with(|s| s.as_ref().and_then(|s| s.unavailable.clone()));
    view! {
        <div class="set" class:toggle=setting.is_toggle()>
            {control}
            // A checkbox's comparison is its `Choice` note; a select's is named by its `aria-describedby`.
            {(!setting.is_toggle()).then(|| view! { <span class="set-span" id=format!("{id}-default")>{label_line}</span> })}
            {note(scope, setting, &system.get_value(), unavailable)}
        </div>
    }
}

/// What a setting does, folded under one line.
fn note(
    scope: StorageScope,
    setting: Setting,
    system: &str,
    unavailable: impl Fn() -> Option<String> + Send + Sync + 'static,
) -> AnyView {
    match setting {
        Setting::Format if scope == StorageScope::PlayLibraries && is_disc_system(system) => {
            view! { <Help summary="How CHD is made and checked"><p>{CHD_NOTE}</p></Help> }
                .into_any()
        }
        Setting::Format => ().into_any(),
        Setting::DeleteOriginals => view! {
            <Help summary="You can't get a deleted original back"><p>{DELETE_WARNING}</p></Help>
        }
        .into_any(),
        Setting::SetLayout => view! { <SetLayoutHelp /> }.into_any(),
        Setting::DiscLayout => view! {
            <Help summary="Where each layout puts a disc's files"><p>{LAYOUT_NOTE}</p></Help>
        }
        .into_any(),
        Setting::SingleCopy => view! {
            {move || unavailable().map(|why| view! { <small>{why}</small> })}
            <Help summary="Builds place each game as its only copy"><p>{SINGLE_COPY_NOTE}</p></Help>
        }
        .into_any(),
        Setting::PlaceConverted => view! {
            <Help summary="Only with single copy on: a placed CHD is the game's only copy">
                <PlaceConvertedNote />
            </Help>
        }
        .into_any(),
        Setting::Sbi => view! {
            <Help summary="This system only: there is no default"><p>{SBI_NOTE}</p></Help>
        }
        .into_any(),
    }
}

/// The library folders built from this source set, each with its selection profile, changed here; and the profile's
/// one setting for this system, building its additions, with a link to edit it in the profile.
#[component]
fn LibraryFolders(cx: SystemContext) -> impl IntoView {
    let live = use_live();
    let writes = api::writes();
    // A profile files this system's settings under the name its DAT's header gives it, which `/systems` reports,
    // not under the DAT's own name.
    let loaded = LocalResource::new(move || {
        live.settled.track();
        writes.track();
        async move {
            let folders = api::get::<Vec<LibraryFolder>>("/libraries").await?;
            let profiles = api::get::<Vec<ProfileRecord>>("/profiles").await?;
            // Without them, each folder still shows, saying it can't tell whether additions are built.
            let systems = api::get::<Vec<SourceSetSystem>>("/systems")
                .await
                .unwrap_or_default();
            Ok::<_, String>((folders, profiles, systems))
        }
    });
    // The last folders and profiles loaded, kept while they load again.
    let good = Memo::new(
        move |previous: Option<&Option<Result<_, String>>>| match loaded.get() {
            None => previous.cloned().flatten(),
            Some(now) => Some(now),
        },
    );
    let problem = RwSignal::new(None::<String>);
    let changing = RwSignal::new(false);
    view! {
        {move || {
            Some(match good.get()? {
                Err(message) => view! { <Problem message /> }.into_any(),
                Ok((folders, profiles, systems)) => {
                    let name = cx.name();
                    let system = profile_system(&systems, &name).map(str::to_owned);
                    let rows = folder_profiles(&folders, &profiles, &name, system.as_deref());
                    if rows.is_empty() {
                        return Some(view! {
                            <div class="set">
                                <span>"No library folder is built from this source set yet."</span>
                                <span class="val">
                                    <A href=new_library_href(&cx.name()) attr:class="button small">
                                        "New library folder"
                                    </A>
                                </span>
                            </div>
                        }
                        .into_any());
                    }
                    rows.into_iter()
                        .map(|row| {
                            let choices = profile_choices(&profiles, &row.profile);
                            view! { <FolderSetting row choices set=name.clone() system=system.clone() changing problem /> }
                        })
                        .collect_view()
                        .into_any()
                }
            })
        }}
        {move || problem.get().map(|message| view! { <Problem message /> })}
        {move || {
            good.with(|g| matches!(g, Some(Ok((folders, _, _))) if folders.iter().any(|f| f.source_set == cx.name())))
                .then(|| view! {
                    <div class="set">
                        <small>"Another selection profile changes what the folder's next plan builds."</small>
                    </div>
                })
        }}
    }
}

/// One library folder: its selection profile, and whether that profile builds this system's additions.
#[component]
fn FolderSetting(
    row: FolderProfile,
    choices: Vec<String>,
    /// The source set the folder is built from, whose Build stage opens it.
    set: String,
    /// The name profiles file this system under; `None` when its DAT can't be read.
    system: Option<String>,
    changing: RwSignal<bool>,
    problem: RwSignal<Option<String>>,
) -> impl IntoView {
    let id = row.id;
    let select = format!("folder-{id}-profile");
    let current = row.profile.clone();
    let node = NodeRef::<leptos::html::Select>::new();
    let saved = StoredValue::new(row.profile.clone());
    let rebind = move |profile: String| {
        changing.set(true);
        problem.set(None);
        let request = ChangeLibraryFolder {
            source_set: None,
            profile: Some(profile),
        };
        leptos::task::spawn_local(async move {
            if let Err(message) =
                api::patch::<_, LibraryFolder>(&format!("/libraries/{id}"), &request).await
            {
                // The folder keeps its profile, so its select shows it again.
                if let Some(select) = node.get_untracked() {
                    select.set_value(&saved.get_value());
                }
                problem.set(Some(format!(
                    "Couldn't change the library folder's selection profile: {message}"
                )));
            }
            changing.set(false);
        });
    };
    let options = choices
        .into_iter()
        .map(|p| {
            let selected = p == current;
            view! { <option value=p.clone() selected=selected>{p.clone()}</option> }
        })
        .collect_view();
    // Without the system's name, the profile opens on its defaults: a scope under the DAT's name is one no build
    // reads.
    let edit = scoped_profile_href(&row.profile, system.as_deref());
    let edit_label = match system {
        Some(_) => format!("Edit it in {} for this system", row.profile),
        None => format!("Open {}", row.profile),
    };
    view! {
        <div class="set folder-set">
            <A href=folder_href(&set, id)><code class="path">{row.place.clone()}</code></A>
            <span></span>
            <label for=select.clone()>"Selection profile"</label>
            <select
                id=select
                node_ref=node
                disabled=changing
                on:change=move |ev| rebind(event_target_value(&ev))
            >
                {options}
            </select>
            <span>"Build additions too"</span>
            <span class="val">{additions_line(row.additions)}</span>
            <small>
                <A href=edit>{edit_label}</A>
                ". "
                {uses_line(&row.profile, row.uses)}
            </small>
        </div>
    }
}

/// The rare and destructive actions, last and in view: each named in words, and reviewed before it happens. Change
/// DAT previews what it would change; setting aside makes a repair plan to review; unregistering says what holds it.
#[component]
fn RareActions(cx: SystemContext, changing_dat: RwSignal<bool>) -> impl IntoView {
    let name = cx.name();
    let base = model::api_path(&name, None);
    let review = name.clone();
    let href = Callback::new(move |plan: i64| set_aside_href(&review, plan));
    view! {
        <div class="set rare">
            <span>{Rare::ChangeDat.label()}</span>
            <span class="val">
                <button type="button" class="small" on:click=move |_| changing_dat.set(true)>
                    {format!("{}…", Rare::ChangeDat.label())}
                </button>
            </span>
            <small>{Rare::ChangeDat.review()}</small>
        </div>
        <div class="set rare">
            <PlanAction
                label=Rare::SetAside.label()
                explain="Set aside plans to keep every file of the source set aside in its own folder, renamed in \
                    place so that it takes no more space, and then to unregister it. You review the plan before \
                    anything moves; once its kept files are deleted, the folder can be registered again."
                    .to_string()
                path=format!("{base}/set-aside")
                href
            />
            <small>{Rare::SetAside.review()}</small>
        </div>
        <div class="set rare">
            <UnregisterAction
                what=format!("the source set {name}")
                paths=Paths {
                    holds: format!("{base}/holds"),
                    unregister: format!("{base}/unregistration"),
                }
                left="Its files stay where they are, no longer managed."
            />
            <small>{Rare::Unregister.review()}</small>
        </div>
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
                <small role="status">
                    "Your coverage can't be applied now, as the games' regions can't be read, so this fixdat can't \
                    be made. Choose the whole DAT to list everything missing."
                </small>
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
        <div class="set">
            <label for="export-games">"Games"</label>
            <select id="export-games" on:change=move |ev| scope.set(ExportScope::parse(&event_target_value(&ev)))>
                {coverage_set.then(|| view! {
                    <option value=ExportScope::Coverage.value()>"Missing in your coverage"</option>
                })}
                <option value=ExportScope::Dat.value()>"The whole DAT"</option>
                {options}
            </select>
            {cant_scope}
        </div>
        <div class="set">
            <span>"Download"</span>
            <span class="val">
                <a class="button small" href=link(MissingExport::Fixdat) download="">"Fixdat"</a>
                <a class="button small" href=link(MissingExport::HaveMiss) download="">"Have/miss CSV"</a>
            </span>
            <Help summary="What the exports list">
                <p>
                    "They list what your latest audit found missing, as a fixdat or a have/miss CSV. Nothing is \
                    fetched. The have/miss CSV lists every game of the DAT unless you choose a selection. To export \
                    some games only, check them in the audit's games list."
                </p>
            </Help>
        </div>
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
            view! { <small>"No games placed: each is kept in your source set's own folder."</small> }
                .into_any()
        } else {
            view! {
                <ul class="plain set-span">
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
                                    <A href=folder_at(&folders, p.library_folder)>{line}</A>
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
                <span>"Library folder holding placed games"</span>
                <span class="val">
                    <A href=folder_at(&folders, id)>{folder_name(&folders, id)}</A>
                </span>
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
                    <label for="holding-folder">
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
                <h4>{review_line(placements.review_flags.len())}</h4>
                <ul class="plain set-span">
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
                <div class="set single-copy" role="group" aria-label="Single copy">
                    {choice}
                    <small>{note}</small>
                    {placed}
                    {move || problem.get().map(|message| view! { <Problem message /> })}
                    {flags}
                </div>
            }
            .into_any(),
        )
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
            .map(|dats| model::dat_choices(&dats, &current))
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
            model::api_path(&name.get_value(), Some("dat-change")),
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
            let path = model::api_path(&name.get_value(), Some("dat"));
            let changed = api::put::<_, DatChange>(&path, &request).await;
            busy.set(false);
            match changed {
                Ok(change) => {
                    said.set(Some(Ok(model::dat_changed_said(&change))));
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
                                {model::dat_change_lines(&change)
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
