//! Settings (ADR 0034, "Six pages"): one page in three parts, at `/settings/:group`. The groups, each with its state
//! at a glance; the open group's settings, each with its control and a line of help; and a pane for the setting in
//! hand, in the URL's `setting`, saying what changing it does and when, and where it has overrides, which Systems or
//! Roots set their own, with a reset. Its pure logic is `settings_page_model`.
//!
//! Every change waits for one Save in the page head. Your unsaved changes are kept app-wide ([`SettingsDrafts`]), so
//! another group, another page and coming back keep them; the head counts them and each group and setting marks its
//! own. A reload asks before it drops them. The Storage Policy is saved onto the policy as the Service has it at that
//! moment, so a System's own value set meanwhile on its page stays; the other settings save only the sections that
//! changed.

use std::collections::BTreeSet;

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_navigate, use_params_map, use_query_map};
use stage_select_api::calibration::Calibration;
use stage_select_api::romm::{RommCheck, RommFolderPlatform, RommTestRequest};
use stage_select_api::settings::{
    Ceiling, NotifyEvent, Pace, SecretUpdate, SettingsUpdate, SettingsView,
};
use stage_select_api::storage::{StoragePolicy, StorageScope};
use stage_select_api::{Job, Root, SourceSetRecord};

use crate::api;
use crate::app::Loading;
use crate::calibration_model;
use crate::dats_model::fetching_href;
use crate::events::use_live;
use crate::parts::legend::{Legend, present};
use crate::parts::message::{Message, MessageKind, Problem, Said};
use crate::parts::overlay::Tooltip;
use crate::parts::pending::{ActionPending, Pending};
use crate::parts::status::{StatusBadge, StatusIcon};
use crate::parts::url_state::use_query_edit;
use crate::permissions_model::{PolicyDraft, PolicyField};
use crate::screens::about::About;
use crate::screens::fetching::FOLLOWING;
use crate::screens::lifecycle::Unregistered;
use crate::screens::roots::Roots;
use crate::screens::source_sets::set_href;
use crate::screens::storage::{
    LAYOUTS, PlaceConvertedNote, SetLayoutHelp, format_label, formats, layout_label,
    set_layout_label,
};
use crate::settings_model::{
    CadenceDraft, CeilingField, CeilingKey, Draft, OwnCeilings, Refreshed, archive_memory, at_pace,
    ceiling, ceiling_curve, ceiling_keys, own_ceilings, pace_label, refreshed, romm_check_lines,
    romm_platform_label, romm_releases, secret_state, source_label,
};
use crate::settings_page_model::{
    Entry, Facts, Group, Overrides, RootSetting, SETTING, ceiling_overrides, changed, differs_line,
    glance, in_hand, landing, overrides_line, permission_overrides, root_overrides_line,
    system_overrides, unsaved_line,
};
use crate::storage_model::{self as storage, Value};

/// Your settings as saved and as you are changing them, kept for as long as the workbench is open, so that leaving
/// Settings and coming back keeps your unsaved changes. Each is `None` until it first loads.
#[derive(Clone, Copy)]
pub struct SettingsDrafts {
    saved: RwSignal<Option<SettingsView>>,
    /// Each Root's own Ceilings as saved, from `/roots`: the settings show a Root's inherited readers as its own.
    own: RwSignal<OwnCeilings>,
    draft: RwSignal<Option<Draft>>,
    /// Settings someone saved elsewhere while you had changes here, shown once you discard yours.
    newer: RwSignal<Option<SettingsView>>,
    saved_policy: RwSignal<Option<StoragePolicy>>,
    policy: RwSignal<Option<StoragePolicy>>,
    /// Whether any change is unsaved, kept by the page. The drafts outlive the page, so the question before a reload
    /// does too.
    dirty: RwSignal<bool>,
}

/// Provides the drafts app-wide; the App calls it once. A reload or closing the tab asks first while you have
/// unsaved changes, on any page: the listener lives as long as the drafts.
pub fn provide_settings_drafts() {
    let dirty = RwSignal::new(false);
    provide_context(SettingsDrafts {
        saved: RwSignal::new(None),
        own: RwSignal::new(OwnCeilings::new()),
        draft: RwSignal::new(None),
        newer: RwSignal::new(None),
        saved_policy: RwSignal::new(None),
        policy: RwSignal::new(None),
        dirty,
    });
    let _ = window_event_listener(leptos::ev::beforeunload, move |ev| {
        if dirty.try_get_untracked().unwrap_or(false) {
            ev.prevent_default();
        }
    });
}

/// `/settings/:group`: a path without a group, or an old one, lands where `landing` says, replacing it.
#[component]
pub fn SettingsPage() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let location = use_location();
    let navigate = use_navigate();
    let slug = Memo::new(move |_| params.read().get("group"));
    // The group, query and hash all come from the router's one URL, so a redirect never pairs a new hash with an
    // old path: the route's params can update a step after the hash does.
    Effect::new(move || {
        let path = location.pathname.get();
        let group = path
            .strip_prefix("/settings")
            .map(|g| g.trim_matches('/').to_string());
        let Some(group) = group else { return };
        let pairs: Vec<(String, String)> = query.with(|q| {
            q.latest_values()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        });
        // The router's hash can be empty on the first run; the window's is the link as it was opened.
        let hash = Some(location.hash.get_untracked())
            .filter(|h| !h.is_empty())
            .or_else(|| {
                let at = window().location();
                (at.pathname().ok().as_deref() == Some(path.as_str()))
                    .then(|| at.hash().ok())
                    .flatten()
            })
            .unwrap_or_default();
        let group = (!group.is_empty()).then_some(group);
        if let Some(to) = landing(group.as_deref(), &pairs, &hash) {
            navigate(
                &to,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    let group = Memo::new(move |_| slug.get().as_deref().and_then(Group::parse));
    view! { <Page group /> }
}

/// What every part of the page shares.
#[derive(Clone, Copy)]
struct Cx {
    d: SettingsDrafts,
    group: Memo<Option<Group>>,
    in_hand: Memo<Option<Entry>>,
    hold: Callback<Entry>,
    changes: Memo<BTreeSet<Entry>>,
    roots: LocalResource<Result<Vec<Root>, String>>,
    sets: LocalResource<Result<Vec<SourceSetRecord>, String>>,
    romm_test: Action<RommTestRequest, Result<RommCheck, String>>,
}

impl Cx {
    /// Reads the draft, or `fallback` before it loads.
    fn with_draft<T>(self, fallback: T, f: impl FnOnce(&Draft) -> T) -> T {
        self.d.draft.with(|d| d.as_ref().map_or(fallback, f))
    }

    fn edit(self, f: impl FnOnce(&mut Draft)) {
        self.d.draft.update(|d| {
            if let Some(d) = d {
                f(d)
            }
        });
    }

    fn edit_policy(self, f: impl FnOnce(&mut StoragePolicy)) {
        self.d.policy.update(|p| {
            if let Some(p) = p {
                f(p)
            }
        });
    }

    fn unsaved(self, entry: Entry) -> bool {
        self.changes.with(|c| c.contains(&entry))
    }
}

#[component]
fn Page(group: Memo<Option<Group>>) -> impl IntoView {
    let d = expect_context::<SettingsDrafts>();
    let live = use_live();
    let writes = api::writes();
    let query = use_query_map();
    let saving = RwSignal::new(false);
    let said = RwSignal::new(None::<Result<String, String>>);

    let loaded = {
        let writes = writes.clone();
        LocalResource::new(move || {
            live.settings.track();
            writes.track();
            async {
                let settings = api::get::<SettingsView>("/settings").await?;
                let roots = api::get::<Vec<Root>>("/roots").await?;
                Ok::<_, String>((settings, own_ceilings(&roots)))
            }
        })
    };
    let loaded_policy = {
        let writes = writes.clone();
        LocalResource::new(move || {
            writes.track();
            api::get::<StoragePolicy>("/storage-policy")
        })
    };
    let roots = {
        let writes = writes.clone();
        LocalResource::new(move || {
            writes.track();
            live.settled.track();
            api::get::<Vec<Root>>("/roots")
        })
    };
    let sets = LocalResource::new(move || {
        writes.track();
        api::get::<Vec<SourceSetRecord>>("/source-sets")
    });

    let changes = Memo::new(move |_| {
        let (Some(saved), Some(draft)) = (d.saved.get(), d.draft.get()) else {
            return BTreeSet::new();
        };
        let (saved_policy, policy) = (d.saved_policy.get(), d.policy.get());
        let empty = StoragePolicy::default();
        let own = d.own.get();
        changed(
            &saved,
            &own,
            &draft,
            saved_policy.as_ref().unwrap_or(&empty),
            policy.as_ref().or(saved_policy.as_ref()).unwrap_or(&empty),
        )
    });
    let dirty = Memo::new(move |_| changes.with(|c| !c.is_empty()));

    // The settings as the Service has them now: shown at once when you have no changes, kept aside when someone
    // changed what you are changing.
    Effect::new(move || {
        let Some(Ok((now, own))) = loaded.get() else {
            return;
        };
        if saving.get_untracked() {
            return;
        }
        let dirty = dirty.get_untracked();
        match d.saved.get_untracked() {
            None => {
                d.draft.set(Some(Draft::of(&now, &own)));
                d.saved.set(Some(now));
                d.own.set(own);
            }
            Some(saved) => match refreshed(&saved, &now, &own, dirty) {
                Refreshed::Same if d.own.with_untracked(|o| *o == own) => {}
                Refreshed::Same | Refreshed::Show => {
                    if !dirty {
                        d.draft.set(Some(Draft::of(&now, &own)));
                    }
                    d.saved.set(Some(now));
                    d.own.set(own);
                }
                Refreshed::Newer => d.newer.set(Some(now)),
            },
        }
    });
    // The Storage Policy as the Service has it now, with your changes kept on top of it.
    Effect::new(move || {
        let Some(Ok(now)) = loaded_policy.get() else {
            return;
        };
        if saving.get_untracked() {
            return;
        }
        match (d.saved_policy.get_untracked(), d.policy.get_untracked()) {
            (Some(saved), _) if saved == now => {}
            (Some(saved), Some(policy)) if saved != policy => {
                d.policy.set(Some(storage::rebase(&saved, &policy, &now)));
                d.saved_policy.set(Some(now));
            }
            _ => {
                d.policy.set(Some(now.clone()));
                d.saved_policy.set(Some(now));
            }
        }
    });
    Effect::new(move || d.dirty.set(dirty.get()));

    let in_hand = Memo::new(move |_| {
        let setting = query.with(|q| q.get(SETTING));
        group.get().map(|g| in_hand(g, setting.as_deref()))
    });
    let edit_query = use_query_edit();
    let hold = Callback::new(move |entry: Entry| {
        if in_hand.get_untracked() != Some(entry) {
            edit_query.run(vec![(SETTING, Some(entry.key().to_string()))]);
        }
    });
    let romm_test = Action::new_local(|request: &RommTestRequest| {
        let request = request.clone();
        async move { api::post::<_, RommCheck>("/romm/test", &request).await }
    });
    let cx = Cx {
        d,
        group,
        in_hand,
        hold,
        changes,
        roots,
        sets,
        romm_test,
    };

    let save = move |_| {
        let (Some(saved), Some(draft)) = (d.saved.get_untracked(), d.draft.get_untracked()) else {
            return;
        };
        let own = d.own.get_untracked();
        let update = match draft.update(&saved, &own) {
            Ok(update) => update,
            Err(problem) => return said.set(Some(Err(problem))),
        };
        let storage = match (d.saved_policy.get_untracked(), d.policy.get_untracked()) {
            (Some(saved), Some(policy)) if saved != policy => Some((saved, policy)),
            _ => None,
        };
        saving.set(true);
        leptos::task::spawn_local(async move {
            let mut problem = None;
            if let Some((saved, policy)) = &storage {
                let put = async {
                    let now = api::get::<StoragePolicy>("/storage-policy").await?;
                    let next = storage::rebase(saved, policy, &now);
                    api::put::<_, StoragePolicy>("/storage-policy", &next).await
                };
                match put.await {
                    Ok(now) => {
                        d.policy.set(Some(now.clone()));
                        d.saved_policy.set(Some(now));
                    }
                    Err(message) => {
                        problem = Some(format!("Couldn't save the storage policy: {message}"))
                    }
                }
            }
            if problem.is_none() && update != SettingsUpdate::default() {
                let patched = async {
                    let now = api::patch::<_, SettingsView>("/settings", &update).await?;
                    // A Root's own Ceilings are saved with the Root, so they are read again with it.
                    let roots = api::get::<Vec<Root>>("/roots").await?;
                    Ok::<_, String>((now, own_ceilings(&roots)))
                };
                match patched.await {
                    Ok((now, own)) => {
                        d.draft.set(Some(Draft::of(&now, &own)));
                        d.saved.set(Some(now));
                        d.own.set(own);
                        d.newer.set(None);
                    }
                    Err(message) if storage.is_some() => {
                        problem = Some(format!(
                            "Saved the storage policy, but couldn't save your other settings: {message}"
                        ))
                    }
                    Err(message) => problem = Some(message),
                }
            }
            saving.set(false);
            said.set(Some(match problem {
                None => Ok("Saved your settings. Each applies as its pane says.".to_string()),
                Some(problem) => Err(problem),
            }));
        });
    };
    let discard = move |_| {
        if let Some(now) = d.newer.try_update(Option::take).flatten() {
            d.saved.set(Some(now));
        }
        let own = d.own.get_untracked();
        d.draft
            .set(d.saved.get_untracked().as_ref().map(|s| Draft::of(s, &own)));
        d.policy.set(d.saved_policy.get_untracked());
        said.set(None);
    };

    view! {
        <div class="page-head settings-head">
            <h1>"Settings"</h1>
            <div class="actions">
                <span class="dim" aria-live="polite">{move || changes.with(|c| unsaved_line(c.len()))}</span>
                <button
                    type="button"
                    class="primary"
                    disabled=move || !dirty.get() || saving.get()
                    on:click=save
                >
                    {move || if saving.get() { "Saving…" } else { "Save" }}
                </button>
                <button type="button" disabled=move || !dirty.get() || saving.get() on:click=discard>
                    "Discard changes"
                </button>
            </div>
            <p class="lede">
                "Your defaults for every system, and which systems differ. A system's page sets its own."
            </p>
        </div>
        {move || {
            d.newer
                .with(Option::is_some)
                .then(|| {
                    view! {
                        <Message kind=MessageKind::NOTICE>
                            "Your settings were changed elsewhere since you opened them. Save to replace them with yours, or discard your changes to see them."
                        </Message>
                    }
                })
        }}
        // Before you save, what saving deletes in RomM.
        {move || {
            romm_release(d)
                .map(|words| view! { <Message kind=MessageKind::NOTICE>{words}</Message> })
        }}
        <Said said />
        {move || match (loaded.get(), loaded_policy.get()) {
            (Some(Err(message)), _) | (_, Some(Err(message))) => {
                view! { <Problem message=format!("Couldn't load your settings: {message}") /> }.into_any()
            }
            _ => ().into_any(),
        }}
        <div class="settings-page">
            <Groups cx />
            <section class="pane settings-group" aria-labelledby="group-title">
                {move || {
                    group
                        .get()
                        .map(|g| {
                            view! {
                                <div class="pane-head">
                                    <h2 id="group-title">{g.label()}</h2>
                                    <p class="sum">{g.summary()}</p>
                                </div>
                                <div class="pane-body">
                                    {move || {
                                        if d.draft.with(Option::is_none) && g != Group::About && g != Group::Roots {
                                            view! { <Loading what="your settings" /> }.into_any()
                                        } else {
                                            view! { <GroupRows group=g cx /> }.into_any()
                                        }
                                    }}
                                </div>
                            }
                        })
                }}
            </section>
            {move || in_hand.get().map(|entry| view! { <SettingPane entry cx /> })}
        </div>
    }
}

/// The groups, each a link with its state at a glance and whether it holds unsaved changes.
#[component]
fn Groups(cx: Cx) -> impl IntoView {
    let d = cx.d;
    let count = Memo::new(move |_| cx.roots.get().and_then(Result::ok).map(|r| r.len()));
    view! {
        <nav class="pane plist settings-groups" aria-label="Groups of settings">
            {Group::ALL
                .into_iter()
                .map(|g| {
                    let line = move || {
                        d.saved.with(|s| {
                            d.saved_policy.with(|p| {
                                glance(
                                    g,
                                    Facts {
                                        settings: s.as_ref(),
                                        policy: p.as_ref(),
                                        roots: count.get(),
                                    },
                                )
                            })
                        })
                    };
                    let unsaved = move || {
                        cx.changes.with(|c| c.iter().any(|e| e.group() == g))
                    };
                    view! {
                        <a
                            href=g.href()
                            aria-current=move || (cx.group.get() == Some(g)).then_some("page")
                        >
                            <span class="group-name">
                                {g.label()}
                                {move || unsaved().then(|| view! { <span class="tag">"Unsaved"</span> })}
                            </span>
                            <small>{line}</small>
                        </a>
                    }
                })
                .collect_view()}
        </nav>
    }
}

/// One setting of the open group: its label and control, its line of help, and anything it shows in full beneath.
/// Focusing or clicking it puts it in hand.
#[component]
fn Row(
    entry: Entry,
    cx: Cx,
    #[prop(optional, into)] mark: Option<Signal<Option<String>>>,
    #[prop(optional)] below: Option<ViewFn>,
    children: Children,
) -> impl IntoView {
    let current = move || cx.in_hand.get() == Some(entry);
    view! {
        <div
            class="set"
            class:current=current
            id=format!("setting-{}", entry.key())
            aria-current=move || current().then_some("true")
            on:focusin=move |_| cx.hold.run(entry)
            on:click=move |_| cx.hold.run(entry)
        >
            <div class="set-line">
                <label class="set-label" for=format!("set-{}", entry.key())>
                    {entry.label()}
                </label>
                {move || cx.unsaved(entry).then(|| view! { <span class="tag">"Unsaved"</span> })}
                {move || mark.and_then(|m| m.get()).map(|m| view! { <span class="tag">{m}</span> })}
                <span class="val">{children()}</span>
            </div>
            <small class="set-help">{entry.help()}</small>
            {below.map(|below| view! { <div class="set-below">{below.run()}</div> })}
        </div>
    }
}

#[component]
fn GroupRows(group: Group, cx: Cx) -> impl IntoView {
    group
        .entries()
        .iter()
        .map(|&entry| control(entry, cx))
        .collect_view()
}

/// How many Systems set their own value of a Storage Policy setting, as saved, as its row's mark.
fn differs_mark(cx: Cx, entry: Entry) -> Signal<Option<String>> {
    Signal::derive(move || {
        let Overrides::PerSystem(scope, setting) = entry.overrides() else {
            return None;
        };
        cx.d.saved_policy
            .with(|p| differs_line(p.as_ref()?, scope, setting))
    })
}

/// The row of `entry`, with its control.
fn control(entry: Entry, cx: Cx) -> AnyView {
    let id = format!("set-{}", entry.key());
    let mark = differs_mark(cx, entry);
    match entry {
        Entry::SourceSetFormat | Entry::LibraryFormat => {
            let scope = match entry {
                Entry::SourceSetFormat => StorageScope::SourceSets,
                _ => StorageScope::PlayLibraries,
            };
            view! {
                <Row entry cx mark>
                    <select
                        id=id
                        prop:value=move || cx.d.policy.with(|p| p.as_ref().map(|p| p.scope(scope).format.as_str()).unwrap_or_default())
                        on:change=move |ev| {
                            if let Some(f) = stage_select_api::storage::StorageFormat::parse(&event_target_value(&ev)) {
                                cx.edit_policy(|p| storage::scope_mut(p, scope).format = f);
                            }
                        }
                    >
                        {formats(scope, None)
                            .iter()
                            .map(|&f| view! { <option value=f.as_str()>{format_label(f)}</option> })
                            .collect_view()}
                    </select>
                </Row>
            }
            .into_any()
        }
        Entry::SourceSetDeleteOriginals
        | Entry::LibraryDeleteOriginals
        | Entry::SingleCopy
        | Entry::PlaceConverted => {
            let Overrides::PerSystem(scope, setting) = entry.overrides() else {
                return ().into_any();
            };
            let get = move |p: &StoragePolicy| {
                let s = p.scope(scope);
                match setting {
                    storage::Setting::DeleteOriginals => s.delete_originals,
                    storage::Setting::SingleCopy => s.single_copy,
                    _ => s.place_converted,
                }
            };
            let below = (entry == Entry::PlaceConverted)
                .then(|| ViewFn::from(|| view! { <PlaceConvertedNote /> }));
            view! {
                <Row entry cx mark below=below.unwrap_or_else(|| ViewFn::from(|| ()))>
                    <input
                        id=id
                        type="checkbox"
                        prop:checked=move || cx.d.policy.with(|p| p.as_ref().is_some_and(get))
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            cx.edit_policy(|p| {
                                let s = storage::scope_mut(p, scope);
                                match setting {
                                    storage::Setting::DeleteOriginals => s.delete_originals = on,
                                    storage::Setting::SingleCopy => s.single_copy = on,
                                    _ => s.place_converted = on,
                                }
                            });
                        }
                    />
                </Row>
            }
            .into_any()
        }
        Entry::SetLayout => view! {
            <Row entry cx mark below=ViewFn::from(|| view! { <SetLayoutHelp /> })>
                <select
                    id=id
                    prop:value=move || cx.d.policy.with(|p| p.as_ref().map(|p| p.source_sets.set_layout.as_str()).unwrap_or_default())
                    on:change=move |ev| {
                        if let Some(l) = stage_select_api::storage::SetLayout::parse(&event_target_value(&ev)) {
                            cx.edit_policy(|p| p.source_sets.set_layout = l);
                        }
                    }
                >
                    {stage_select_api::storage::SetLayout::ALL
                        .iter()
                        .map(|&l| view! { <option value=l.as_str()>{set_layout_label(l)}</option> })
                        .collect_view()}
                </select>
            </Row>
        }
        .into_any(),
        Entry::DiscLayout => view! {
            <Row entry cx mark>
                <select
                    id=id
                    prop:value=move || cx.d.policy.with(|p| p.as_ref().map(|p| p.play_libraries.layout.as_str()).unwrap_or_default())
                    on:change=move |ev| {
                        if let Some(l) = stage_select_api::storage::DiscLayout::parse(&event_target_value(&ev)) {
                            cx.edit_policy(|p| p.play_libraries.layout = l);
                        }
                    }
                >
                    {LAYOUTS
                        .iter()
                        .map(|&l| view! { <option value=l.as_str()>{layout_label(l)}</option> })
                        .collect_view()}
                </select>
            </Row>
        }
        .into_any(),
        Entry::Sbi => view! {
            <Row entry cx mark>
                <span id=id class="dim">"Per system"</span>
            </Row>
        }
        .into_any(),
        Entry::ChdTimeLimits => view! {
            <Row entry cx>
                <NumberInput cx id get=|d| d.chd_seconds.clone() set=|d, v| d.chd_seconds = v label="Each chdman run's time limit, in seconds" unit="seconds, plus" />
                <NumberInput cx id="set-chd-per-gib".to_string() get=|d| d.chd_seconds_per_gib.clone() set=|d, v| d.chd_seconds_per_gib = v label="Time added for each GiB, in seconds" unit="a GiB" />
            </Row>
        }
        .into_any(),
        Entry::CheckEvery => view! {
            <Row entry cx>
                <NumberInput cx id get=|d| d.check_every_minutes.clone() set=|d, v| d.check_every_minutes = v label="Check for changed files every, in minutes" unit="minutes" />
            </Row>
        }
        .into_any(),
        Entry::AuditsKept => view! {
            <Row entry cx>
                <NumberInput cx id get=|d| d.audits_keep.clone() set=|d, v| d.audits_keep = v label="Full audits kept for each source set" unit="for each source set" />
            </Row>
        }
        .into_any(),
        Entry::SelectionsKept => view! {
            <Row entry cx>
                <NumberInput cx id get=|d| d.selections_keep.clone() set=|d, v| d.selections_keep = v label="Full selections kept for each source set" unit="for each source set" />
            </Row>
        }
        .into_any(),
        Entry::SourceSetPath => view! {
            <Row entry cx>
                <TextInput cx id get=|d| d.source_set_template.clone() set=|d, v| d.source_set_template = v />
            </Row>
        }
        .into_any(),
        Entry::LibraryFolderPath => view! {
            <Row entry cx>
                <TextInput cx id get=|d| d.library_folder_template.clone() set=|d, v| d.library_folder_template = v />
            </Row>
        }
        .into_any(),
        Entry::Pace => {
            let below = ViewFn::from(move || {
                move || {
                    (cx.with_draft(None, |d| Some(d.pace)) == Some(Pace::Unthrottled)).then(|| {
                        view! {
                            <Message kind=MessageKind::NOTICE>
                                "Unthrottled, jobs use every ceiling in full, with no limit on reads or writes, and can slow everything else on this server. The header shows Unthrottled while it is on."
                            </Message>
                        }
                    })
                }
            });
            view! {
                <Row entry cx below>
                    <select
                        id=id
                        prop:value=move || cx.with_draft(String::new(), |d| d.pace.as_str().to_string())
                        on:change=move |ev| {
                            if let Some(pace) = Pace::parse(&event_target_value(&ev)) {
                                cx.edit(|d| d.pace = pace);
                            }
                        }
                    >
                        {Pace::ALL
                            .into_iter()
                            .map(|p| view! { <option value=p.as_str()>{pace_label(p)}</option> })
                            .collect_view()}
                    </select>
                </Row>
            }
            .into_any()
        }
        Entry::Ceilings => view! {
            <Row entry cx below=ViewFn::from(move || view! { <CeilingsTable cx /> })>
                <span id=id class="dim">"Below, for the host and each root"</span>
            </Row>
        }
        .into_any(),
        Entry::ArchiveDictionary => {
            let below = ViewFn::from(move || {
                let cost = move || {
                    cx.d.saved.with(|s| {
                        cx.d.draft.with(|d| match (s, d) {
                            (Some(s), Some(d)) => archive_memory(&s.jobs, d),
                            _ => None,
                        })
                    })
                };
                view! { <p class="note small" aria-live="polite">{cost}</p> }
            });
            view! {
                <Row entry cx below>
                    <NumberInput cx id get=|d| d.max_dictionary_mib.clone() set=|d, v| d.max_dictionary_mib = v label="Largest 7z dictionary, in MiB, from 1 to 4096" unit="MiB" />
                </Row>
            }
            .into_any()
        }
        Entry::Calibration => view! {
            <Row entry cx below=ViewFn::from(|| view! { <CalibrationResults /> })>
                <CalibrationControl id />
            </Row>
        }
        .into_any(),
        Entry::FetchRedump => view! {
            <Row entry cx>
                <Check cx id get=|d| d.fetch.redump set=|d, on| d.fetch.redump = on />
            </Row>
        }
        .into_any(),
        Entry::FetchMame => {
            let below = ViewFn::from(|| {
                view! {
                    <p class="note small">
                        <A href=fetching_href()>"Where fetching stands, and fetch now, on DATs"</A>
                        " · "
                        <A href=FOLLOWING>"Choose what is fetched: follow a DAT from a system's settings"</A>
                    </p>
                }
            });
            view! {
                <Row entry cx below>
                    <Check cx id get=|d| d.fetch.mame set=|d, on| d.fetch.mame = on />
                </Row>
            }
            .into_any()
        }
        Entry::IngestSettle | Entry::IngestScan => {
            let settle = entry == Entry::IngestSettle;
            view! {
                <Row entry cx>
                    <IngestInputs cx settle />
                </Row>
            }
            .into_any()
        }
        Entry::UseRomm => view! {
            <Row entry cx>
                <Check cx id get=|d| d.romm_enabled set=|d, on| d.romm_enabled = on />
            </Row>
        }
        .into_any(),
        Entry::RommAddress => view! {
            <Row entry cx>
                <TextInput cx id get=|d| d.romm_base_url.clone() set=|d, v| d.romm_base_url = v />
            </Row>
        }
        .into_any(),
        Entry::RommToken => view! {
            <Row entry cx>
                <SecretField
                    cx
                    id
                    label="RomM token"
                    kind="password"
                    is_set=Signal::derive(move || cx.d.saved.with(|s| s.as_ref().is_some_and(|s| s.romm.token_set)))
                    get=|d| d.romm_token.clone()
                    set=|d, v| d.romm_token = v
                />
            </Row>
        }
        .into_any(),
        Entry::RommRoot => view! {
            <Row entry cx>
                <select
                    id=id
                    prop:value=move || cx.with_draft(String::new(), |d| d.romm_root.clone())
                    on:change=move |ev| {
                        let root = event_target_value(&ev);
                        cx.edit(|d| d.romm_root = root);
                    }
                >
                    <option value="">"None chosen"</option>
                    {move || {
                        cx.roots
                            .get()
                            .and_then(Result::ok)
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|r| r.kind != stage_select_api::roots::RootKind::Ingest)
                            .map(|r| {
                                let selected = cx.with_draft(false, |d| d.romm_root == r.name);
                                let label = r.name.clone();
                                view! { <option value=r.name selected=selected>{label}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </Row>
        }
        .into_any(),
        Entry::RommConnection => {
            let test = cx.romm_test;
            let run_test = move |_| {
                let request = cx.with_draft(None, |d| {
                    Some(RommTestRequest {
                        base_url: Some(d.romm_base_url.trim().to_owned()).filter(|u| !u.is_empty()),
                        token: d.romm_token.clone(),
                    })
                });
                if let Some(request) = request {
                    test.dispatch_local(request);
                }
            };
            view! {
                <Row entry cx>
                    <button id=id type="button" class="small" disabled=move || test.pending().get() on:click=run_test>
                        "Test the connection"
                    </button>
                </Row>
            }
            .into_any()
        }
        Entry::WebhookUrl => view! {
            <Row entry cx>
                <SecretField
                    cx
                    id
                    label="Webhook URL"
                    kind="url"
                    is_set=Signal::derive(move || cx.d.saved.with(|s| s.as_ref().is_some_and(|s| s.notify.url_set)))
                    get=|d| d.url.clone()
                    set=|d, v| d.url = v
                />
            </Row>
        }
        .into_any(),
        Entry::SigningSecret => view! {
            <Row entry cx>
                <SecretField
                    cx
                    id
                    label="Signing secret"
                    kind="password"
                    is_set=Signal::derive(move || cx.d.saved.with(|s| s.as_ref().is_some_and(|s| s.notify.secret_set)))
                    get=|d| d.secret.clone()
                    set=|d, v| d.secret = v
                />
            </Row>
        }
        .into_any(),
        Entry::Events => view! {
            <Row entry cx>
                <ul class="checks" id=id>
                    {NotifyEvent::ALL
                        .into_iter()
                        .map(|event| {
                            view! {
                                <li>
                                    <label class="inline">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || cx.with_draft(false, |d| d.events.contains(&event))
                                            on:change=move |ev| {
                                                let on = event_target_checked(&ev);
                                                cx.edit(|d| d.set_event(event, on));
                                            }
                                        />
                                        {event_label(event)}
                                    </label>
                                </li>
                            }
                        })
                        .collect_view()}
                </ul>
            </Row>
        }
        .into_any(),
        Entry::WorkbenchAddress => view! {
            <Row entry cx>
                <TextInput cx id get=|d| d.workbench_url.clone() set=|d, v| d.workbench_url = v />
            </Row>
        }
        .into_any(),
        Entry::RootList => view! {
            <Row entry cx below=ViewFn::from(|| view! { <Roots /> })>
                <span id=id></span>
            </Row>
        }
        .into_any(),
        Entry::PermissionPolicy => view! {
            <Row entry cx>
                <PolicyInputs cx root=None />
            </Row>
        }
        .into_any(),
        Entry::Unregistered => view! {
            <Row entry cx below=ViewFn::from(|| view! { <Unregistered /> })>
                <span id=id></span>
            </Row>
        }
        .into_any(),
        Entry::About => view! {
            <Row entry cx below=ViewFn::from(|| view! { <About /> })>
                <span id=id></span>
            </Row>
        }
        .into_any(),
    }
}

/// The pane for the setting in hand: what it is, what changing it does and when, and where it has overrides, the
/// Systems or Roots that set their own, with a reset.
#[component]
fn SettingPane(entry: Entry, cx: Cx) -> impl IntoView {
    let unsaved = move || cx.unsaved(entry);
    view! {
        <aside class="settings-column setting-pane" aria-labelledby="setting-title">
            <h2 id="setting-title">{entry.label()}</h2>
            <p class="text">{entry.help()}</p>
            {move || {
                unsaved()
                    .then(|| {
                        view! { <p class="text"><span class="tag">"Unsaved"</span> " Applies once you save."</p> }
                    })
            }}
            <h3>"What changing it does"</h3>
            <p class="text">{entry.effect()}</p>
            {match entry.overrides() {
                Overrides::PerSystem(scope, setting) => {
                    view! { <SystemOverrides cx scope setting /> }.into_any()
                }
                Overrides::PerRoot(RootSetting::Ceilings) => view! { <CeilingOverrides cx /> }.into_any(),
                Overrides::PerRoot(RootSetting::Permissions) => {
                    view! { <PermissionOverrides cx /> }.into_any()
                }
                Overrides::None if entry.group() == Group::Romm => view! { <RommPane cx /> }.into_any(),
                Overrides::None => {
                    entry
                        .applies()
                        .map(|words| {
                            view! {
                                <h3>"Where it applies"</h3>
                                <p class="text dim">{words}</p>
                            }
                        })
                        .into_any()
                }
            }}
        </aside>
    }
}

/// The Systems that set their own value of a Storage Policy setting, as saved, each with its value, its Source Sets
/// and a reset to your default, which waits for Save like any change.
#[component]
fn SystemOverrides(cx: Cx, scope: StorageScope, setting: storage::Setting) -> impl IntoView {
    let d = cx.d;
    let rows = Memo::new(move |_| {
        let sets = cx.sets.get().and_then(Result::ok).unwrap_or_default();
        d.saved_policy.with(|p| {
            p.as_ref()
                .map(|p| system_overrides(p, scope, setting, &sets))
                .unwrap_or_default()
        })
    });
    let reset_pending = move |system: &str| {
        d.policy.with(|p| {
            p.as_ref()
                .is_some_and(|p| storage::own_of(p, scope, system, setting).is_none())
        })
    };
    let reset_all = move |_| {
        let systems: Vec<String> = rows.with(|r| r.iter().map(|o| o.system.clone()).collect());
        cx.edit_policy(|p| {
            for system in &systems {
                storage::set_own(p, scope, system, setting, None);
            }
        });
    };
    view! {
        <h3>"Systems that set their own"</h3>
        <p class="text">
            {move || rows.with(|r| overrides_line(r.len()))}
            {move || rows.with(Vec::is_empty).then(|| view! { " " <A href="/systems">"Open a system"</A> })}
        </p>
        {move || {
            let shown = rows.get();
            (!shown.is_empty())
                .then(|| {
                    view! {
                        <div class="side-actions">
                            <button
                                type="button"
                                class="small"
                                disabled=move || rows.with(|r| r.iter().all(|o| reset_pending(&o.system)))
                                on:click=reset_all
                            >
                                "Reset every one to your default"
                            </button>
                        </div>
                        <table class="overrides" aria-label="Systems that set their own">
                            <thead>
                                <tr>
                                    <th scope="col">"System"</th>
                                    <th scope="col">"Its value"</th>
                                    <th scope="col"><span class="visually-hidden">"Reset"</span></th>
                                </tr>
                            </thead>
                            <tbody>
                                {shown
                                    .into_iter()
                                    .map(|o| {
                                        let system = StoredValue::new(o.system.clone());
                                        let pending = move || reset_pending(&system.get_value());
                                        // What the reset takes away, put back by "Keep its own".
                                        let restore = d
                                            .saved_policy
                                            .with_untracked(|p| {
                                                p.as_ref().and_then(|p| storage::own_of(p, scope, &o.system, setting))
                                            })
                                            .unwrap_or(Value::On(false));
                                        let sets = if o.source_sets.is_empty() {
                                            view! { <span class="dim">"No source set now"</span> }.into_any()
                                        } else {
                                            o.source_sets
                                                .iter()
                                                .enumerate()
                                                .map(|(i, name)| {
                                                    let href = set_href(name);
                                                    let name = name.clone();
                                                    view! {
                                                        {(i > 0).then_some(", ")}
                                                        <A href=href>{name}</A>
                                                    }
                                                })
                                                .collect_view()
                                                .into_any()
                                        };
                                        let value = if o.kept {
                                            format!("{}, kept", o.value)
                                        } else {
                                            o.value.to_string()
                                        };
                                        view! {
                                            <tr>
                                                <th scope="row">
                                                    <span class="data">{o.system.clone()}</span>
                                                    <br />
                                                    <small>{sets}</small>
                                                </th>
                                                <td>{value}</td>
                                                <td class="numeric">
                                                    {move || {
                                                        if pending() {
                                                            view! {
                                                                <span class="tag">"Reset when you save"</span>
                                                                <button
                                                                    type="button"
                                                                    class="small quiet"
                                                                    on:click=move |_| {
                                                                        cx.edit_policy(|p| storage::set_own(p, scope, &system.get_value(), setting, Some(restore)));
                                                                    }
                                                                >
                                                                    "Keep its own"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        } else {
                                                            view! {
                                                                <button
                                                                    type="button"
                                                                    class="small"
                                                                    aria-label=format!("Reset {} to your default", system.get_value())
                                                                    on:click=move |_| {
                                                                        cx.edit_policy(|p| storage::set_own(p, scope, &system.get_value(), setting, None));
                                                                    }
                                                                >
                                                                    "Reset"
                                                                </button>
                                                            }
                                                                .into_any()
                                                        }
                                                    }}
                                                </td>
                                            </tr>
                                        }
                                    })
                                    .collect_view()}
                            </tbody>
                        </table>
                        <p class="text dim">
                            "A system's value reaches every source set of its DAT. Set a new one on the system's page."
                        </p>
                    }
                })
        }}
    }
}

/// The Roots that set their own Ceilings, as saved, with a reset that clears your values for that root.
#[component]
fn CeilingOverrides(cx: Cx) -> impl IntoView {
    let d = cx.d;
    let rows = Memo::new(move |_| {
        let own = d.own.get();
        d.saved.with(|s| {
            s.as_ref()
                .map(|s| ceiling_overrides(s, &Draft::of(s, &own).ceilings))
                .unwrap_or_default()
        })
    });
    let typed = move |root: &str| {
        cx.with_draft(false, |d| {
            CeilingField::ROOT.into_iter().any(|f| {
                d.ceilings
                    .get(&(Some(root.to_owned()), f))
                    .is_some_and(|t| !t.trim().is_empty())
            })
        })
    };
    view! {
        <h3>"Roots that set their own"</h3>
        <p class="text">{move || rows.with(|r| root_overrides_line(r.len()))}</p>
        {move || {
            rows.get()
                .into_iter()
                .map(|o| {
                    let root = StoredValue::new(o.root.clone());
                    let reset = move |_| {
                        let root = root.get_value();
                        cx.edit(|d| {
                            for f in CeilingField::ROOT {
                                if let Some(t) = d.ceilings.get_mut(&(Some(root.clone()), f)) {
                                    t.clear();
                                }
                            }
                        });
                    };
                    let keep = move |_| {
                        let root = root.get_value();
                        let own = d.own.get_untracked();
                        let was = d.saved.with_untracked(|s| s.as_ref().map(|s| Draft::of(s, &own).ceilings));
                        if let Some(was) = was {
                            cx.edit(|d| {
                                for f in CeilingField::ROOT {
                                    let key = (Some(root.clone()), f);
                                    if let Some(v) = was.get(&key) {
                                        d.ceilings.insert(key, v.clone());
                                    }
                                }
                            });
                        }
                    };
                    view! {
                        <div class="pane-row">
                            <div class="set-line">
                                <span class="pane-row-name data">{o.root.clone()}</span>
                                <span class="val">
                                    {o.value.clone()}
                                    {move || {
                                        if typed(&root.get_value()) {
                                            view! {
                                                <button type="button" class="small" aria-label=format!("Reset the ceilings of {}", root.get_value()) on:click=reset>
                                                    "Reset"
                                                </button>
                                            }
                                                .into_any()
                                        } else {
                                            view! {
                                                <span class="tag">"Reset when you save"</span>
                                                <button type="button" class="small quiet" on:click=keep>"Keep its own"</button>
                                            }
                                                .into_any()
                                        }
                                    }}
                                </span>
                            </div>
                        </div>
                    }
                })
                .collect_view()
        }}
        <p class="text dim">"Set a root's own in the ceilings table, on its rows."</p>
    }
}

/// Each Root's own permission policy, as typed: a root left empty uses every root's, and a reset empties it.
#[component]
fn PermissionOverrides(cx: Cx) -> impl IntoView {
    let d = cx.d;
    let count = Memo::new(move |_| {
        d.saved.with(|s| {
            s.as_ref()
                .map_or(0, |s| permission_overrides(&s.permissions).len())
        })
    });
    let own = Memo::new(move |_| {
        d.saved.with(|s| {
            s.as_ref()
                .map(|s| permission_overrides(&s.permissions))
                .unwrap_or_default()
        })
    });
    let roots = Memo::new(move |_| {
        d.saved.with(|s| {
            s.as_ref()
                .map(|s| {
                    s.jobs
                        .roots
                        .iter()
                        .map(|r| r.root.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    view! {
        <h3>"Roots that set their own"</h3>
        <p class="text">{move || root_overrides_line(count.get())}</p>
        {move || {
            let roots = roots.get();
            if roots.is_empty() {
                return view! {
                    <p class="text dim">
                        "You have no roots yet. " <A href=Entry::RootList.group().href()>"Register a root"</A> " first."
                    </p>
                }
                    .into_any();
            }
            roots
                .into_iter()
                .map(|root| {
                    let name = StoredValue::new(root.clone());
                    let own_draft = move || cx.with_draft(false, |d| d.permissions.root(&name.get_value()) != PolicyDraft::default());
                    let saved_value = move || {
                        own.with(|o| o.iter().find(|o| o.root == name.get_value()).map(|o| o.value.clone()))
                    };
                    view! {
                        <div class="pane-row">
                            <div class="set-line">
                                <span class="pane-row-name data">{root.clone()}</span>
                                {move || saved_value().map(|v| view! { <span class="dim">{format!("Its own: {v}")}</span> })}
                                <span class="val">
                                    {move || {
                                        own_draft()
                                            .then(|| {
                                                view! {
                                                    <button
                                                        type="button"
                                                        class="small"
                                                        aria-label=format!("Reset {} to every root's", name.get_value())
                                                        on:click=move |_| cx.edit(|d| d.permissions.reset(&name.get_value()))
                                                    >
                                                        "Reset"
                                                    </button>
                                                }
                                            })
                                    }}
                                </span>
                            </div>
                            <div class="set-line">
                                <PolicyInputs cx root=Some(root) />
                            </div>
                        </div>
                    }
                })
                .collect_view()
                .into_any()
        }}
        <p class="text dim">"Leave a root's empty to use every root's, and every root's empty to keep the host's defaults."</p>
    }
}

/// What saving your changes deletes in RomM, if anything.
fn romm_release(d: SettingsDrafts) -> Option<&'static str> {
    d.saved.with(|s| {
        let s = s.as_ref()?;
        d.draft
            .with(|draft| romm_releases(&s.romm, draft.as_ref()?))
    })
}

/// RomM's connection, as the last test found it, and each library folder's RomM platform.
#[component]
fn RommPane(cx: Cx) -> impl IntoView {
    let live = use_live();
    let test = cx.romm_test;
    let platforms = LocalResource::new(move || {
        cx.d.saved.track();
        live.settled.track();
        api::get::<Vec<RommFolderPlatform>>("/romm/platforms")
    });
    view! {
        <h3>"Connection"</h3>
        <ActionPending action=test status="Testing the connection…".to_string()>
            {move || match test.value().get() {
                None => view! {
                    <p class="text dim">"Not tested yet. Choose Test the connection under Connection."</p>
                }
                    .into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(check)) => view! {
                    <ul class="checks text" role="status" aria-label="What the test found">
                        {romm_check_lines(&check)
                            .into_iter()
                            .map(|(tone, line)| view! { <li class=tone.class()>{line}</li> })
                            .collect_view()}
                    </ul>
                }
                    .into_any(),
            }}
        </ActionPending>
        <h3>"Library folders and their platforms"</h3>
        <Pending
            pending=Signal::derive(move || platforms.get().is_none())
            status="Loading the platforms…"
            problem=Signal::derive(move || platforms.get().and_then(Result::err))
        >
            {move || {
                let rows = platforms.get().and_then(Result::ok).unwrap_or_default();
                if rows.is_empty() {
                    return view! {
                        <p class="text dim">
                            "You have no library folders. " <A href="/systems">"Create one from a system's Build stage"</A> "."
                        </p>
                    }
                        .into_any();
                }
                view! {
                    <table class="overrides" aria-label="RomM platforms">
                        <thead>
                            <tr>
                                <th scope="col">"Library folder"</th>
                                <th scope="col">"RomM platform"</th>
                            </tr>
                        </thead>
                        <tbody>
                            {rows
                                .into_iter()
                                .map(|row| {
                                    let (cell, why) = romm_platform_label(&row.platform);
                                    view! {
                                        <tr>
                                            <th scope="row" class="data">{format!("{}: {}", row.root, row.path)}</th>
                                            <td>
                                                {match why {
                                                    Some(why) => view! {
                                                        <Tooltip label=why.to_string() focusable=true>{cell}</Tooltip>
                                                    }
                                                        .into_any(),
                                                    None => view! { <code>{cell}</code> }.into_any(),
                                                }}
                                            </td>
                                        </tr>
                                    }
                                })
                                .collect_view()}
                        </tbody>
                    </table>
                }
                    .into_any()
            }}
        </Pending>
    }
}

fn event_label(event: NotifyEvent) -> &'static str {
    match event {
        NotifyEvent::JobFinished => "A job finishes",
        NotifyEvent::JobFailed => "A job fails",
        NotifyEvent::SourceSetStale => "A source set goes stale",
        NotifyEvent::DatRevisionNew => "A new DAT revision arrives",
        NotifyEvent::FetchFailed => "A fetch fails",
        NotifyEvent::DriftFound => "A check finds changed files in a source set",
    }
}

/// A whole number as typed, with its unit after it.
#[component]
fn NumberInput(
    cx: Cx,
    id: String,
    get: fn(&Draft) -> String,
    set: fn(&mut Draft, String),
    label: &'static str,
    unit: &'static str,
) -> impl IntoView {
    view! {
        <input
            id=id
            type="text"
            inputmode="numeric"
            size="6"
            class="data"
            aria-label=label
            prop:value=move || cx.with_draft(String::new(), get)
            on:input=move |ev| {
                let value = event_target_value(&ev);
                cx.edit(|d| set(d, value));
            }
        />
        <span class="unit">{unit}</span>
    }
}

/// Text as typed.
#[component]
fn TextInput(
    cx: Cx,
    id: String,
    get: fn(&Draft) -> String,
    set: fn(&mut Draft, String),
) -> impl IntoView {
    view! {
        <input
            id=id
            type="text"
            class="data"
            size="22"
            prop:value=move || cx.with_draft(String::new(), get)
            on:input=move |ev| {
                let value = event_target_value(&ev);
                cx.edit(|d| set(d, value));
            }
        />
    }
}

/// On or off.
#[component]
fn Check(cx: Cx, id: String, get: fn(&Draft) -> bool, set: fn(&mut Draft, bool)) -> impl IntoView {
    view! {
        <input
            id=id
            type="checkbox"
            prop:checked=move || cx.with_draft(false, get)
            on:change=move |ev| {
                let on = event_target_checked(&ev);
                cx.edit(|d| set(d, on));
            }
        />
    }
}

/// Each ingest folder's settle time or scan interval, one field each.
#[component]
fn IngestInputs(cx: Cx, settle: bool) -> impl IntoView {
    // The folders alone, so typing in one input, which edits the draft, keeps every input in place.
    let roots = Memo::new(move |_| {
        cx.with_draft(Vec::new(), |d| {
            d.ingest_folders.keys().cloned().collect::<Vec<_>>()
        })
    });
    move || {
        let roots = roots.get();
        if roots.is_empty() {
            return view! {
                <span class="dim">
                    "You have no ingest folders. " <A href=Entry::RootList.group().href()>"Register an ingest root"</A>
                </span>
            }
                .into_any();
        }
        roots
            .into_iter()
            .enumerate()
            .map(|(i, root)| {
                let r = StoredValue::new(root.clone());
                let value = move || {
                    cx.with_draft(String::new(), |d| {
                        d.ingest_folders.get(&r.get_value()).map_or_else(String::new, |c: &CadenceDraft| {
                            if settle { c.settle_secs.clone() } else { c.scan_every_minutes.clone() }
                        })
                    })
                };
                let id = if i == 0 {
                    format!("set-{}", if settle { Entry::IngestSettle } else { Entry::IngestScan }.key())
                } else {
                    String::new()
                };
                view! {
                    <span class="per-folder">
                        <span class="data">{root.clone()}</span>
                        <input
                            id=id
                            type="text"
                            inputmode="numeric"
                            size="5"
                            class="data"
                            aria-label=format!("{root}: {}", if settle { "assess an item unchanged for, in seconds" } else { "scan on its own every, in minutes" })
                            prop:value=value
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                cx.edit(|d| {
                                    if let Some(c) = d.ingest_folders.get_mut(&r.get_value()) {
                                        if settle { c.settle_secs = v } else { c.scan_every_minutes = v }
                                    }
                                });
                            }
                        />
                        <span class="unit">{if settle { "seconds" } else { "minutes" }}</span>
                    </span>
                }
            })
            .collect_view()
            .into_any()
    }
}

/// The permission policy's three fields, for every root (`root` none) or one root's own.
#[component]
fn PolicyInputs(cx: Cx, root: Option<String>) -> impl IntoView {
    let root = StoredValue::new(root);
    let field = move |which: PolicyField| {
        let get = move |d: &Draft| -> String {
            match root.get_value() {
                None => which.of(&d.permissions.every).clone(),
                Some(r) => which.of(&d.permissions.root(&r)).clone(),
            }
        };
        let placeholder = move || match root.get_value() {
            None => which.placeholder().to_string(),
            Some(_) => cx.with_draft(String::new(), |d| {
                let every = which.of(&d.permissions.every).clone();
                if every.is_empty() {
                    which.placeholder().to_string()
                } else {
                    every
                }
            }),
        };
        let id = match (root.get_value(), which) {
            (None, PolicyField::FileMode) => format!("set-{}", Entry::PermissionPolicy.key()),
            _ => String::new(),
        };
        let whose = root.get_value().unwrap_or_else(|| "every root".into());
        view! {
            <label class="inline policy-field">
                <span class="unit">{which.label()}</span>
                <input
                    id=id
                    type="text"
                    inputmode="numeric"
                    size="5"
                    class="data"
                    aria-label=format!("{whose}: {}", which.label())
                    placeholder=placeholder
                    prop:value=move || cx.with_draft(String::new(), get)
                    on:input=move |ev| {
                        let value = event_target_value(&ev);
                        cx.edit(|d| {
                            let draft = match root.get_value() {
                                None => &mut d.permissions.every,
                                Some(r) => d.permissions.root_mut(&r),
                            };
                            *which.of_mut(draft) = value;
                        });
                    }
                />
            </label>
        }
    };
    view! {
        {field(PolicyField::FileMode)}
        {field(PolicyField::FolderMode)}
        {field(PolicyField::Group)}
    }
}

/// A write-only secret: whether it is set, a field to replace it, and a button to clear it.
#[component]
fn SecretField(
    cx: Cx,
    id: String,
    label: &'static str,
    kind: &'static str,
    is_set: Signal<bool>,
    get: fn(&Draft) -> SecretUpdate,
    set: fn(&mut Draft, SecretUpdate),
) -> impl IntoView {
    let update = move || cx.with_draft(SecretUpdate::Keep, get);
    view! {
        <span class="secret">
            <span class="dim">{move || secret_state(is_set.get(), &update())}</span>
            <input
                id=id
                type=kind
                autocomplete="off"
                size="22"
                aria-label=label
                placeholder=move || if is_set.get() { "Type a new one to replace it" } else { "" }
                prop:value=move || match update() {
                    SecretUpdate::Set(text) => text,
                    _ => String::new(),
                }
                on:input=move |ev| {
                    let text = event_target_value(&ev);
                    cx.edit(|d| set(d, if text.is_empty() { SecretUpdate::Keep } else { SecretUpdate::Set(text) }));
                }
            />
            <button
                type="button"
                class="small"
                disabled=move || !is_set.get() || update() == SecretUpdate::Clear
                on:click=move |_| cx.edit(|d| set(d, SecretUpdate::Clear))
            >
                "Clear"
            </button>
            {move || {
                (update() != SecretUpdate::Keep)
                    .then(|| {
                        view! {
                            <button type="button" class="small quiet" on:click=move |_| cx.edit(|d| set(d, SecretUpdate::Keep))>
                                {format!("Keep the saved {}", label.to_lowercase())}
                            </button>
                        }
                    })
            }}
        </span>
    }
}

/// Start a calibration, or see where the one running stands and cancel it.
#[component]
fn CalibrationControl(id: String) -> impl IntoView {
    let live = use_live();
    let active = Memo::new(move |_| {
        live.book.with(|book| {
            let jobs = book.newest_first();
            calibration_model::active(jobs.iter().map(|l| (&l.job, l.progress.as_ref())))
        })
    });
    let start =
        Action::new_local(|_: &()| async { api::post::<_, Job>("/calibrations", &()).await });
    let cancel = Action::new_local(|job: &i64| {
        let path = format!("/jobs/{job}/cancellation");
        async move { api::post::<_, Job>(&path, &serde_json::json!({})).await }
    });
    let id = StoredValue::new(id);
    view! {
        <ActionPending action=start status="Starting calibration…">
            <ActionPending action=cancel status="Cancelling calibration…">
                {move || match active.get() {
                    None => view! {
                        <button
                            id=id.get_value()
                            type="button"
                            class="small"
                            disabled=move || start.pending().get()
                            on:click=move |_| {
                                start.dispatch_local(());
                            }
                        >
                            "Calibrate"
                        </button>
                    }
                        .into_any(),
                    Some(calibrating) => {
                        let job = calibrating.job;
                        view! {
                            <span>{calibrating.stands} " (job " {job} ")"</span>
                            <button
                                id=id.get_value()
                                type="button"
                                class="small"
                                disabled=calibrating.cancelling || cancel.pending().get()
                                on:click=move |_| {
                                    cancel.dispatch_local(job);
                                }
                            >
                                "Cancel calibration"
                            </button>
                        }
                            .into_any()
                    }
                }}
            </ActionPending>
        </ActionPending>
    }
}

/// The calibration that applies now: each measurement's status, its knee and its curve.
#[component]
fn CalibrationResults() -> impl IntoView {
    let live = use_live();
    let results = LocalResource::new(move || {
        live.settled.get();
        api::get::<Calibration>("/calibration")
    });
    move || match results.get() {
        None => view! { <Loading what="the calibration" /> }.into_any(),
        Some(Err(message)) => view! { <Problem message /> }.into_any(),
        Some(Ok(calibration)) => {
            let rows = calibration_model::rows(&calibration);
            let statuses = present(rows.iter().map(|r| r.status));
            let reasons: Vec<String> = rows.iter().filter_map(|r| r.reason.clone()).collect();
            let body = rows
                .into_iter()
                .map(|row| {
                    let (workers, rate) = match row.knee {
                        Some(knee) => (
                            knee.workers.to_string(),
                            calibration_model::mib_per_s(knee.bytes_per_s),
                        ),
                        None => ("–".to_owned(), "–".to_owned()),
                    };
                    view! {
                        <tr>
                            <td><StatusBadge status=row.status /></td>
                            <th scope="row">{row.what}</th>
                            <td>{row.of}</td>
                            <td class="numeric">{workers}</td>
                            <td class="numeric">{rate}</td>
                            <td>{calibration_model::curve(&row.curve)}</td>
                        </tr>
                    }
                })
                .collect_view();
            view! {
                <div class="table-scroll">
                    <table aria-label="Calibration results">
                        <thead>
                            <tr>
                                <th scope="col"><span class="label">"Status"</span></th>
                                <th scope="col"><span class="label">"Measured"</span></th>
                                <th scope="col"><span class="label">"Of"</span></th>
                                <th scope="col" class="numeric"><span class="label">"Workers at the knee"</span></th>
                                <th scope="col" class="numeric"><span class="label">"MiB/s at the knee"</span></th>
                                <th scope="col"><span class="label">"MiB/s by workers"</span></th>
                            </tr>
                        </thead>
                        <tbody>{body}</tbody>
                    </table>
                </div>
                <Legend statuses=statuses list="calibration" />
                {(!reasons.is_empty())
                    .then(|| {
                        view! {
                            <ul class="note small">
                                {reasons.into_iter().map(|r| view! { <li>{r}</li> }).collect_view()}
                            </ul>
                        }
                    })}
                <p class="note small">
                    "The knee is the fewest workers within 10% of the fastest, never past a step that was slower than the one before. The host's are hash workers; a root's are payload readers. A filesystem that caches what it reads, such as ZFS with its ARC, can make a root look faster than it is: calibrate after a quiet period."
                </p>
            }
                .into_any()
        }
    }
}

/// Every Ceiling of the Host and of each Root: what the pace makes of it, where it comes from, what a calibration
/// measured, and your own value.
#[component]
fn CeilingsTable(cx: Cx) -> impl IntoView {
    let live = use_live();
    let d = cx.d;
    let calibration = LocalResource::new(move || {
        live.settled.get();
        api::get::<Calibration>("/calibration")
    });
    // The calibration's row for the Host (`None`) or a Root, for its curve and whether it is stale.
    let measured = move |root: Option<String>| {
        calibration.with(|c| {
            let rows = calibration_model::rows(c.as_ref()?.as_ref().ok()?);
            match root {
                None => rows.into_iter().next(),
                Some(root) => rows.into_iter().skip(1).find(|r| r.what == root),
            }
        })
    };
    let rows = move || {
        d.saved.with(|s| {
            let Some(s) = s else { return Vec::new() };
            ceiling_keys(&s.jobs)
                .into_iter()
                .filter_map(|key| {
                    let c = ceiling(&s.jobs, &key)?.clone();
                    let observed = match &key {
                        (Some(root), CeilingField::WriteMibPerS) => s
                            .jobs
                            .roots
                            .iter()
                            .find(|r| r.root == *root)
                            .and_then(|r| r.observed_write_mib_per_s),
                        _ => None,
                    };
                    Some((key, c, observed))
                })
                .collect::<Vec<_>>()
        })
    };
    view! {
        <div class="table-scroll">
            <table aria-label="Ceilings">
                <thead>
                    <tr>
                        <th scope="col"><span class="label">"Of"</span></th>
                        <th scope="col"><span class="label">"Limit"</span></th>
                        <th scope="col" class="numeric"><span class="label">"At this pace"</span></th>
                        <th scope="col" class="numeric"><span class="label">"Ceiling"</span></th>
                        <th scope="col"><span class="label">"Source"</span></th>
                        <th scope="col"><span class="label">"Yours"</span></th>
                        <th scope="col"><span class="label">"Calibration"</span></th>
                        <th scope="col"><span class="label">"MiB/s by workers"</span></th>
                    </tr>
                </thead>
                <tbody>
                    {move || {
                        rows()
                            .into_iter()
                            .map(|(key, c, observed)| view! { <CeilingRow key c observed cx measured /> })
                            .collect_view()
                    }}
                </tbody>
            </table>
        </div>
        <div class="actions">
            <button
                type="button"
                class="small"
                on:click=move |_| {
                    // The latest measurements, even in settings kept aside while you have changes.
                    let latest = d
                        .newer
                        .with_untracked(|n| n.as_ref().map(|n| n.jobs.clone()))
                        .or_else(|| d.saved.with_untracked(|s| s.as_ref().map(|s| s.jobs.clone())));
                    if let Some(latest) = latest {
                        cx.edit(|d| d.use_measured(&latest));
                    }
                }
            >
                "Use measured values"
            </button>
            <button
                type="button"
                class="small"
                on:click=move |_| {
                    if let Some(jobs) = d.saved.with_untracked(|s| s.as_ref().map(|s| s.jobs.clone())) {
                        cx.edit(|d| d.reset_ceilings(&jobs));
                    }
                }
            >
                "Clear all of yours"
            </button>
        </div>
    }
}

#[component]
fn CeilingRow(
    key: CeilingKey,
    c: Ceiling,
    observed: Option<u64>,
    cx: Cx,
    measured: impl Fn(Option<String>) -> Option<calibration_model::Row> + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let (root, field) = key.clone();
    let of = root.clone().unwrap_or_else(|| "Host".into());
    let id = format!(
        "ceiling-{}-{field:?}",
        root.as_deref()
            .unwrap_or("host")
            .replace(|ch: char| !ch.is_ascii_alphanumeric(), "-")
    );
    let ceiling_value = c.ceiling;
    let now = move || cx.with_draft(String::new(), |d| at_pace(d.pace, field, ceiling_value));
    let shown = c.ceiling.map(|v| v.to_string()).unwrap_or_else(|| {
        if field.is_rate() {
            "No limit".into()
        } else {
            "–".into()
        }
    });
    let source = source_label(c.source);
    let yours = {
        let draft_key = key.clone();
        let get_key = key.clone();
        let placeholder = observed
            .map(|o| format!("{o}, seen in past jobs"))
            .unwrap_or_default();
        let label = format!("Your {} for {of}", field.label().to_lowercase());
        let suggest = observed.map(|o| {
            let typed = key.clone();
            let key = key.clone();
            view! {
                <button
                    type="button"
                    class="small"
                    disabled=move || cx.with_draft(true, |d| !d.ceilings.get(&typed).is_none_or(|t| t.trim().is_empty()))
                    on:click=move |_| cx.edit(|d| {
                        d.ceilings.insert(key.clone(), o.to_string());
                    })
                >
                    {format!("Start at {o}")}
                </button>
            }
        });
        view! {
            <input
                id=id
                type="text"
                inputmode="numeric"
                size="6"
                aria-label=label
                placeholder=placeholder
                prop:value=move || cx.with_draft(String::new(), |d| d.ceilings.get(&get_key).cloned().unwrap_or_default())
                on:input=move |ev| {
                    let value = event_target_value(&ev);
                    cx.edit(|d| {
                        d.ceilings.insert(draft_key.clone(), value);
                    });
                }
            />
            {suggest}
        }
    };
    // Read as the calibration loads and each time it is fetched again, as a calibration ends.
    let calibrated = Memo::new(move |_| {
        field
            .calibrated()
            .then(|| measured(root.clone()))
            .flatten()
            .map(|r| (r.status, ceiling_curve(field, &r.curve)))
    });
    let status = move || match calibrated.get() {
        Some((status, _)) => view! { <StatusIcon status /> }.into_any(),
        None => "–".into_any(),
    };
    let curve = move || {
        calibrated
            .get()
            .and_then(|(_, curve)| curve)
            .unwrap_or_else(|| "–".into())
    };
    view! {
        <tr>
            <td>{of}</td>
            <th scope="row">{field.label()}</th>
            <td class="numeric">{now}</td>
            <td class="numeric">{shown}</td>
            <td>{source}</td>
            <td>{yours}</td>
            <td>{status}</td>
            <td>{curve}</td>
        </tr>
    }
}
