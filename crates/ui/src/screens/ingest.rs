//! The Ingest page: one page, two lenses. Items lists what has arrived in every Ingest Folder in one list, with a
//! folder filter that carries the folder's own actions, its plan and its own kept files; Additions lists every
//! Addition as a managed list (`screens::additions`). Old links to `/ingest/:root` and `/additions` land here. The pure
//! logic is in `ingest_model` and `additions_model`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::NavigateOptions;
use leptos_router::components::{A, Redirect};
use leptos_router::hooks::{use_params_map, use_query_map};
use stage_select_api::Job;
use stage_select_api::additions::{AdditionsSet, NewAddition};
use stage_select_api::dat::shown_version;
use stage_select_api::ingest::{
    Assessment, DismissIngestItems, IngestFolder, IngestItem, IngestPlan, Proposal,
    RegisterIngestFolder,
};

use crate::api;
use crate::app::{Loading, navigator, use_ingest_changed};
use crate::events::use_live;
use crate::ingest_model::{
    self, Ask, Asked, Choices, Count, Decision, FOLDER, FolderItem, Lens, Made, VIEW, VIEW_PLAN,
};
use crate::kept_model::KeptPlace;
use crate::model::when;
use crate::parts::help::Help;
use crate::parts::icon::{Glyph, LabelledIcon};
use crate::parts::legend::{Legend, present};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::list_model;
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::outcome::{JobOutcome, job_href};
use crate::parts::overlay::Tooltip;
use crate::parts::pending::ActionPending;
use crate::parts::plan::{self, KindCounts};
use crate::parts::status::{IngestStatus, Status, StatusBadge, StatusIcon};
use crate::parts::tabs::{Tab, Tabs};
use crate::parts::url_state::{use_list_query, use_query_edit};
use crate::screens::additions::{
    AdditionFields, AdditionsList, SYSTEM, SetView, in_system, new_addition,
};
use crate::screens::ingest_plan::IngestPlanReview;
use crate::screens::lifecycle::{LifecycleSection, Paths, UnregisterAction};

/// The query as pairs, in order.
fn pairs(query: &leptos_router::params::ParamsMap) -> Vec<(String, String)> {
    query
        .latest_values()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// An old link to an Ingest Folder's own page: the Ingest page filtered to the folder, its tab's view kept.
#[component]
pub fn OldFolderLink() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let to = ingest_model::folder_redirect(
        &params.with_untracked(|p| p.get("root").unwrap_or_default()),
        &query.with_untracked(pairs),
    );
    view! { <Redirect path=to options=NavigateOptions { replace: true, ..Default::default() } /> }
}

/// An old link to the additions: the Ingest page's Additions lens, its filter kept.
#[component]
pub fn OldAdditionsLink() -> impl IntoView {
    let query = use_query_map();
    let to = ingest_model::additions_redirect(&query.with_untracked(pairs));
    view! { <Redirect path=to options=NavigateOptions { replace: true, ..Default::default() } /> }
}

/// The Ingest page: its two lenses, each in the URL's `tab`.
#[component]
pub fn Ingest() -> impl IntoView {
    let query = use_query_map();
    let lens = Memo::new(move |_| Lens::parse(query.with(|q| q.get("tab")).as_deref()));
    let tabs = Signal::derive(move || {
        let now = query.with(pairs);
        Lens::ALL
            .into_iter()
            .map(|l| Tab::new(ingest_model::lens_href(l, &now), l.label(), l == lens.get()))
            .collect::<Vec<_>>()
    });
    view! {
        <header class="page-head top">
            <h1>"Ingest"</h1>
        </header>
        <Tabs label="Ingest" tabs />
        {move || match lens.get() {
            Lens::Items => view! { <ItemsLens /> }.into_any(),
            Lens::Additions => view! { <AdditionsLens /> }.into_any(),
        }}
    }
}

/// What the Items lens loads: every ingest root, and each registered folder's items and plans, by folder.
#[derive(Debug, Clone, PartialEq)]
struct Loaded {
    folders: Vec<IngestFolder>,
    items: Vec<(String, Vec<IngestItem>)>,
    plans: Vec<(String, Vec<IngestPlan>)>,
}

async fn load() -> Result<Loaded, String> {
    let folders = api::get::<Vec<IngestFolder>>("/ingest-folders").await?;
    let mut items = Vec::new();
    let mut plans = Vec::new();
    for f in folders.iter().filter(|f| f.id.is_some()) {
        let base = format!("/ingest-folders/{}", api::segment(&f.root));
        let of = api::get::<Vec<IngestItem>>(&format!("{base}/items"))
            .await
            .map_err(|e| format!("The items of ingest folder {}: {e}", f.root))?;
        let made = api::get::<Vec<IngestPlan>>(&format!("{base}/plans"))
            .await
            .map_err(|e| format!("The plans of ingest folder {}: {e}", f.root))?;
        items.push((f.root.clone(), of));
        plans.push((f.root.clone(), made));
    }
    Ok(Loaded {
        folders,
        items,
        plans,
    })
}

/// The Items lens: the folder filter with the folder's own actions, then either the folder's plan or own kept files
/// in the list's place, or the items of the folders shown.
#[component]
fn ItemsLens() -> impl IntoView {
    let live = use_live();
    // Shared with the Ingest badge, which counts again after every change made here.
    let refresh = use_ingest_changed();
    let loaded = LocalResource::new(move || {
        live.settled.track();
        refresh.track();
        load()
    });
    let latest = Memo::new(move |prev: Option<&Option<Loaded>>| match loaded.get() {
        Some(Ok(l)) => Some(l),
        _ => prev.cloned().flatten(),
    });
    let query = use_query_map();
    let folder = Memo::new(move |_| query.with(|q| q.get(FOLDER)));
    let view_of = Memo::new(move |_| query.with(|q| q.get(VIEW)));
    let plan_id =
        Memo::new(move |_| query.with(|q| q.get("plan").and_then(|v| v.parse::<i64>().ok())));
    let chosen = Memo::new(move |_| {
        let root = folder.get()?;
        latest.with(|l| {
            l.as_ref()
                .and_then(|l| l.folders.iter().find(|f| f.root == root).cloned())
        })
    });
    // What you chose to add items as, and the decision you picked for each, by item id: kept here, so they outlive a
    // reload and a change of filter.
    let edits = RwSignal::new(BTreeMap::<i64, NewAddition>::new());
    let picks = RwSignal::new(BTreeMap::<i64, Decision>::new());

    let loading = move || match (latest.get(), loaded.get()) {
        (None, None) => view! { <Loading what="the ingest folders" /> }.into_any(),
        (_, Some(Err(message))) => view! { <Problem message /> }.into_any(),
        _ => ().into_any(),
    };
    view! {
        {loading}
        <FolderBar latest chosen refresh />
        <p class="lede">{move || match chosen.get() {
            Some(f) => folder_head(&f),
            None => latest.with(|l| match l.as_ref().map_or(0, |l| l.folders.len()) {
                0 => String::new(),
                1 => "Items of your 1 ingest folder.".to_string(),
                n => format!("Items of all {n} ingest folders. Choose a folder to scan it or see its kept files."),
            }),
        }}</p>
        {move || {
            let root = folder.get();
            match (root, view_of.get().as_deref()) {
                (Some(root), Some(VIEW_PLAN)) => {
                    let shown = Signal::derive(move || match plan_id.get() {
                        Some(id) => Some(Some(id)),
                        None => latest.with(|l| {
                            l.as_ref().map(|l| {
                                let plans = l.plans.iter().find(|(f, _)| *f == root).map(|(_, p)| p.as_slice()).unwrap_or_default();
                                ingest_model::shown_plan(plans, None)
                            })
                        }),
                    });
                    view! { <FolderPlan shown refresh /> }.into_any()
                }
                _ => view! { <Items latest folder refresh edits picks /> }.into_any(),
            }
        }}
        <Help summary="Where new files arrive, to be assessed and moved by plans you approve">
            <p>
                "An ingest folder is a writable root of kind ingest where new files arrive. A scan assesses each \
                item against every source set once its size and times stop changing; items leave a folder only \
                through a plan you approve, one plan per folder. Decide for every item of a status at once, for the \
                items you check, or item by item in its choice, then plan your decisions. Dismissing moves nothing."
            </p>
            {move || chosen.get().filter(|f| f.id.is_some()).map(|f| folder_facts(&f))}
        </Help>
        {move || chosen.get().filter(|f| f.id.is_some()).map(|f| {
            let base = format!("/ingest-folders/{}", api::segment(&f.root));
            view! {
                <LifecycleSection>
                    <UnregisterAction
                        what=format!("the ingest folder {}", f.root)
                        paths=Paths {
                            holds: format!("{base}/holds"),
                            unregister: format!("{base}/unregistration"),
                        }
                        left="Its files, kept files included, stay where they are, no longer managed."
                    />
                </LifecycleSection>
            }
        })}
    }
}

/// The folder filter, and beside it the chosen folder's own actions: register it, scan it now, and its kept files.
#[component]
fn FolderBar(
    latest: Memo<Option<Loaded>>,
    chosen: Memo<Option<IngestFolder>>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let query = use_query_map();
    let edit = use_query_edit();
    let current = Memo::new(move |_| query.with(|q| q.get(FOLDER).unwrap_or_default()));
    let options = move || {
        latest.with(|l| {
            l.as_ref()
                .map(|l| l.folders.clone())
                .unwrap_or_default()
                .into_iter()
                .map(|f| {
                    let root = f.root.clone();
                    let text = match f.id {
                        Some(_) => root.clone(),
                        None => format!("{root} (not registered)"),
                    };
                    view! {
                        <option value=root.clone() selected=move || current.with(|c| *c == root)>
                            {text}
                        </option>
                    }
                })
                .collect_view()
        })
    };
    let registering = Action::new_local(move |root: &String| {
        let body = RegisterIngestFolder { root: root.clone() };
        async move {
            let done = api::post::<_, IngestFolder>("/ingest-folders", &body).await;
            if done.is_ok() {
                refresh.update(|n| *n += 1);
            }
            done
        }
    });
    let scanning = Action::new_local(move |root: &String| {
        let path = format!("/ingest-folders/{}/scans", api::segment(root));
        async move {
            let started = api::post::<_, Job>(&path, &()).await;
            if started.is_ok() {
                refresh.update(|n| *n += 1);
            }
            started
        }
    });
    let actions = move || {
        chosen.get().map(|f| {
            let root = StoredValue::new(f.root.clone());
            match f.id {
                None => view! {
                    <button
                        type="button"
                        disabled=registering.pending()
                        on:click=move |_| { registering.dispatch_local(root.get_value()); }
                    >
                        <LabelledIcon glyph=Glyph::CirclePlus label=format!("Register {}", f.root) />
                    </button>
                }
                .into_any(),
                Some(_) => {
                    let kept = KeptPlace::IngestFolder(f.root.clone());
                    view! {
                        <button
                            type="button"
                            disabled=scanning.pending()
                            on:click=move |_| { scanning.dispatch_local(root.get_value()); }
                        >
                            <LabelledIcon glyph=Glyph::RefreshCw label="Scan now" />
                        </button>
                        <A href=kept.kept_href()>"Kept files"</A>
                    }
                    .into_any()
                }
            }
        })
    };
    view! {
        <div class="filters folder-bar">
            <label>
                "Folder"
                <select on:change=move |ev| {
                    let v = event_target_value(&ev);
                    edit.run(vec![
                        (FOLDER, (!v.is_empty()).then_some(v)),
                        (VIEW, None),
                        ("plan", None),
                        ("row", None),
                        ("sel", None),
                        ("all", None),
                    ]);
                }>
                    <option value="" selected=move || current.with(String::is_empty)>
                        "Every folder"
                    </option>
                    {options}
                </select>
            </label>
            <span class="actions">{actions}</span>
        </div>
        <ActionPending action=registering status="Registering…">
            {move || ().into_view()}
        </ActionPending>
        <ActionPending action=scanning status="Starting a scan…">
            {move || scanning.value().get().and_then(Result::ok).map(|job| view! {
                <JobOutcome job=job.id seed=job />
            })}
        </ActionPending>
    }
}

/// A folder's plan, in the list's place: the one the URL names, or else its newest.
#[component]
fn FolderPlan(shown: Signal<Option<Option<i64>>>, refresh: RwSignal<u64>) -> impl IntoView {
    let query = use_query_map();
    let back =
        Memo::new(move |_| ingest_model::ingest_href(query.with(|q| q.get(FOLDER)).as_deref()));
    view! {
        <p>
            <A href=move || back.get()>"Back to the items"</A>
        </p>
        {move || match shown.get() {
            None => view! { <Loading what="the plans" /> }.into_any(),
            Some(None) => view! {
                <p class="note">
                    "There's no plan yet. A decision on the items makes one, and nothing moves until you approve it."
                </p>
            }
            .into_any(),
            Some(Some(plan)) => view! { <IngestPlanReview plan refresh /> }.into_any(),
        }}
    }
}

/// The head of the items of `folder`: when it was last scanned, and how often it is.
fn folder_head(folder: &IngestFolder) -> String {
    if folder.id.is_none() {
        return format!(
            "Ingest folder {} isn't registered, so it isn't scanned.",
            folder.root
        );
    }
    let last = match folder.last_scan_at.as_deref() {
        Some(at) => format!("scanned {}", when(at)),
        None => "not scanned yet".into(),
    };
    let every = match folder.scan_every_minutes {
        Some(m) => format!(", and every {m} minutes"),
        None => ", and when you ask".into(),
    };
    format!("Ingest folder {}: {last}{every}.", folder.root)
}

/// The folder's path, how long its items settle, and when it is scanned.
fn folder_facts(folder: &IngestFolder) -> AnyView {
    let schedule = match folder.scan_every_minutes {
        Some(m) => format!("Every {m} minutes, when you ask, and once arriving items could settle"),
        None => "When you ask, and once arriving items could settle".into(),
    };
    view! {
        <dl class="facts">
            <dt>"Folder"</dt>
            <dd>{format!("Ingest folder {}", folder.root)}</dd>
            <dt>"Path"</dt>
            <dd>
                <code class="path">{folder.path.clone()}</code>
            </dd>
            <dt>"Settles after"</dt>
            <dd>{format!("{} seconds unchanged", folder.settle_secs)}</dd>
            <dt>"Scans"</dt>
            <dd>{schedule}</dd>
            <dt>"Last scan"</dt>
            <dd>{folder.last_scan_at.as_deref().map(when).unwrap_or_else(|| "Never".into())}</dd>
            {folder.next_check_at.as_deref().map(|at| view! {
                <dt>"Next check"</dt>
                <dd>{format!("{}, for items still arriving", when(at))}</dd>
            })}
        </dl>
    }
    .into_any()
}

/// What is proposed for an assessed item.
fn proposal_label(proposal: &Proposal) -> String {
    match proposal {
        Proposal::SourceSet {
            source_set,
            game,
            need,
        } => format!("{}: {game} in {source_set}", capitalised(need.label())),
        Proposal::Addition {
            system: Some(system),
        } => {
            format!("A candidate addition for {system}")
        }
        Proposal::Addition { system: None } => {
            "A candidate addition; no registered system uses its extension".into()
        }
        Proposal::DatImport => "A DAT you may import".into(),
        Proposal::SupportFileImport => "A MAME support file you may import".into(),
    }
}

fn capitalised(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The Evidence an assessment found: each match with its ROMs and the members they came from, or the DAT found.
fn evidence(a: &Assessment) -> AnyView {
    let dat = a.dat.as_ref().map(|d| {
        let imported = if d.imported {
            ", already imported".to_string()
        } else if d.known {
            format!(", a revision of {}", d.dat)
        } else if d.provider.is_none() {
            format!(", a DAT you don't have yet; its header doesn't say which provider publishes it, so it is kept as {}", d.dat)
        } else {
            format!(", a DAT you don't have yet: {}", d.dat)
        };
        view! { <li>{format!("DAT {} version {}{imported}", d.name, shown_version(&d.version))}</li> }
    });
    let support = a.support_file.as_ref().map(|f| {
        let imported = if f.imported { ", already imported" } else { "" };
        view! {
            <li>
                {format!(
                    "MAME support file {} for MAME {}{imported}",
                    f.kind.file_name(),
                    f.mame_version,
                )}
            </li>
        }
    });
    let dats = (!a.matches.is_empty()).then(super::dats::use_catalogue);
    let matches = a
        .matches
        .iter()
        .map(|m| {
            let roms = m
                .roms
                .iter()
                .map(|r| match &r.member {
                    Some(member) => format!("{} (member {member})", r.rom),
                    None => r.rom.clone(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let mut notes = vec![m.need.label().to_string()];
            if !m.complete {
                notes.push("not every ROM the game needs".into());
            }
            if m.extra {
                notes.push("with other members".into());
            }
            let revision =
                dats.map(|dats| super::dats::revision_text(dats, m.dat_revision.clone(), None));
            view! {
                <li>
                    {format!("{} in {} (", m.game, m.source_set)}
                    {revision}
                    {format!("): {roms}; {}", notes.join(", "))}
                </li>
            }
        })
        .collect_view();
    let sha = crate::ingest_model::item_checksum(a)
        .map(|sha| view! { <li>"SHA-256 " <code class="hash">{sha.to_string()}</code></li> });
    view! { <ul class="plain">{sha} {dat} {support} {matches}</ul> }.into_any()
}

/// An item in the list, with its folder and the decision you picked for it.
#[derive(Debug, Clone)]
struct ItemRow {
    folder: String,
    item: IngestItem,
    status: IngestStatus,
    /// When an arriving item is next looked at, from [`ingest_model::arriving_note`].
    arriving: String,
    /// The decision you picked for it, and what you chose to add it as: the page's, not the row's.
    picks: RwSignal<BTreeMap<i64, Decision>>,
    edits: RwSignal<BTreeMap<i64, NewAddition>>,
}

impl PartialEq for ItemRow {
    fn eq(&self, other: &Self) -> bool {
        (&self.folder, &self.item, self.status, &self.arriving)
            == (&other.folder, &other.item, other.status, &other.arriving)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemCol {
    Status,
    Name,
    Folder,
    System,
    Proposed,
    Choice,
    Size,
}

impl ItemRow {
    /// What is proposed, or under way, in a few words.
    fn proposed(&self) -> String {
        ingest_model::proposed(self.status, &self.item, &self.arriving)
    }

    /// The decisions it offers now, given what you chose to add it as.
    fn offers(&self) -> Vec<Option<Decision>> {
        let choices = Choices {
            additions: self.edits.get_untracked(),
        };
        std::iter::once(None)
            .chain(
                Decision::ALL
                    .into_iter()
                    .filter(|d| ingest_model::applies(*d, &self.item, &choices))
                    .map(Some),
            )
            .collect()
    }

    /// The system it goes to, if one is known yet: tracked, so it follows what you choose to add it as.
    fn system(&self) -> String {
        let choices = Choices {
            additions: self.edits.get(),
        };
        ingest_model::system_of(&self.item, &choices).unwrap_or_default()
    }

    fn picked(&self) -> Option<Decision> {
        let id = self.item.id;
        self.picks.with_untracked(|p| p.get(&id).copied())
    }
}

/// A decision's name in the Choice control: none picked yet is "No decision".
fn choice_name(choice: Option<Decision>) -> &'static str {
    match choice {
        None => "No decision",
        Some(d) => d.single(),
    }
}

/// The Choice control of `row`: the decisions it offers, staged until you plan them.
fn choice_control(row: &ItemRow) -> AnyView {
    let (id, picks) = (row.item.id, row.picks);
    let now = Signal::derive(move || picks.with(|p| p.get(&id).copied()));
    plan::choice_select(
        format!("Your choice for {}", row.item.name),
        row.offers(),
        None,
        now,
        choice_name,
        Signal::stored(false),
        Callback::new(move |choice: Option<Decision>| {
            picks.update(|p| match choice {
                Some(d) => {
                    p.insert(id, d);
                }
                None => {
                    p.remove(&id);
                }
            })
        }),
    )
}

impl ListRow for ItemRow {
    type Col = ItemCol;
    const COLUMNS: &'static [ItemCol] = &[
        ItemCol::Status,
        ItemCol::Name,
        ItemCol::Folder,
        ItemCol::System,
        ItemCol::Proposed,
        ItemCol::Choice,
        ItemCol::Size,
    ];

    fn column(col: ItemCol) -> Column {
        match col {
            ItemCol::Status => Column::new("status", "Status", Width::Fixed(3.5))
                .sortable()
                .hint("What the item is, and whether it's being moved"),
            ItemCol::Name => Column::new(
                "name",
                "Item",
                Width::Flex {
                    min: 11.0,
                    share: 3,
                },
            )
            .sortable(),
            ItemCol::Folder => Column::new("folder", "Folder", Width::Flex { min: 6.0, share: 1 })
                .sortable()
                .hint("The ingest folder it arrived in"),
            ItemCol::System => Column::new("system", "System", Width::Flex { min: 8.0, share: 2 })
                .sortable()
                .hint("The source set it fills, or the system you add it to"),
            ItemCol::Proposed => Column::new(
                "proposed",
                "Proposed",
                Width::Flex {
                    min: 10.0,
                    share: 3,
                },
            )
            .sortable(),
            ItemCol::Choice => Column::new("choice", "Your choice", Width::Fixed(11.0))
                .hint("The decision you picked for it, made when you plan your decisions"),
            ItemCol::Size => Column::new("size", "Size", Width::Fixed(6.5))
                .sortable()
                .numeric(),
        }
    }

    fn key(&self) -> String {
        self.item.id.to_string()
    }

    fn title(&self) -> String {
        self.item.name.clone()
    }

    fn search(&self) -> String {
        // A DAT's version as recorded too, such as `0.289 (mame0289)`, which the row shows shortened.
        let recorded = self
            .item
            .assessment
            .dat
            .as_ref()
            .map(|d| d.version.as_str());
        format!(
            "{} {} {} {} {} {}",
            self.item.name,
            self.folder,
            self.system(),
            self.status.look().label,
            self.proposed(),
            recorded.unwrap_or_default()
        )
    }

    fn cell(&self, col: ItemCol) -> AnyView {
        match col {
            ItemCol::Status => {
                view! { <StatusIcon status=self.status tab_stop=false /> }.into_any()
            }
            ItemCol::Name => view! { <Clip text=self.item.name.clone() /> }.into_any(),
            ItemCol::Folder => view! { <Clip text=self.folder.clone() /> }.into_any(),
            ItemCol::System => view! { <Clip text=self.system() /> }.into_any(),
            ItemCol::Proposed => view! { <Clip text=self.proposed() /> }.into_any(),
            ItemCol::Choice if self.offers().len() > 1 => choice_control(self),
            ItemCol::Choice => ().into_any(),
            ItemCol::Size => ingest_model::size(self.item.file.size).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: ItemCol) -> Ordering {
        match col {
            ItemCol::Status => self.status.rank().cmp(&other.status.rank()),
            ItemCol::Name => self.item.name.cmp(&other.item.name),
            ItemCol::Folder => self.folder.cmp(&other.folder),
            ItemCol::System => self.system().cmp(&other.system()),
            ItemCol::Proposed => self.proposed().cmp(&other.proposed()),
            ItemCol::Choice => choice_name(self.picked()).cmp(choice_name(other.picked())),
            ItemCol::Size => self.item.file.size.cmp(&other.item.file.size),
        }
    }
}

/// The `status` URL value: the one status the list shows, if you chose one.
const STATUS: &str = "status";

/// The items of the folders shown: a strip of how many show each status, with the decisions you can apply to all of
/// them; the list, with decisions on the items you check and a choice per item; and "Plan N decisions", which makes
/// at most one plan per folder at a time, opening it when it makes one alone.
#[component]
fn Items(
    latest: Memo<Option<Loaded>>,
    folder: Memo<Option<String>>,
    refresh: RwSignal<u64>,
    edits: RwSignal<BTreeMap<i64, NewAddition>>,
    picks: RwSignal<BTreeMap<i64, Decision>>,
) -> impl IntoView {
    let all: Memo<Vec<FolderItem>> = Memo::new(move |_| {
        latest.with(|l| {
            l.as_ref()
                .map(|l| ingest_model::merged(&l.items, folder.get().as_deref()))
                .unwrap_or_default()
        })
    });
    let notes = Memo::new(move |_| {
        latest.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.folders
                        .iter()
                        .map(|f| (f.root.clone(), ingest_model::arriving_note(f)))
                        .collect::<BTreeMap<_, _>>()
                })
                .unwrap_or_default()
        })
    });
    let rows: Signal<Arc<Vec<ItemRow>>> = Signal::derive(move || {
        let notes = notes.get();
        Arc::new(
            all.get()
                .into_iter()
                .filter_map(|r| {
                    ingest_model::status(&r.item).map(|status| ItemRow {
                        arriving: notes.get(&r.folder).cloned().unwrap_or_default(),
                        folder: r.folder,
                        item: r.item,
                        status,
                        picks,
                        edits,
                    })
                })
                .collect(),
        )
    });
    let items =
        Memo::new(move |_| all.with(|a| a.iter().map(|r| r.item.clone()).collect::<Vec<_>>()));
    let choices = move || Choices {
        additions: edits.get(),
    };
    let strip = Memo::new(move |_| items.with(|i| ingest_model::strip(i, &choices())));

    let query = use_query_map();
    let only = Memo::new(move |_| {
        query
            .read()
            .get(STATUS)
            .and_then(|v| ingest_model::parse_slug(&v))
    });
    let edit = use_query_edit();
    let show_only = Callback::new(move |status: Option<IngestStatus>| {
        edit.run(vec![
            (STATUS, status.map(|s| ingest_model::slug(s).into())),
            ("row", None),
            ("sel", None),
            ("all", None),
        ])
    });
    let keep: Signal<Keep<ItemRow>> = Signal::derive(move || {
        let only = only.get();
        Some(
            Arc::new(move |row: &ItemRow| ingest_model::shown(only, row.status))
                as Arc<dyn Fn(&ItemRow) -> bool + Send + Sync>,
        )
    });
    let statuses = Signal::derive(move || present(rows.get().iter().map(|r| r.status)));

    // Deciding: every request a set of decisions makes, one after another, each folder's apart.
    let said = RwSignal::new(None::<String>);
    let made = RwSignal::new(Vec::<Made>::new());
    let deciding = RwSignal::new(String::new());
    let go = navigator();
    // Each request's items by name, so a refusal names them.
    let decide = Action::new_local(move |(asked, named): &(Asked, BTreeMap<i64, String>)| {
        let (asked, named) = (asked.clone(), named.clone());
        async move {
            let mut done = Vec::new();
            for a in asked.asks {
                let ids = a.items().to_vec();
                let base = format!("/ingest-folders/{}", api::segment(&a.folder));
                let result = match a.ask {
                    Ask::Plan(body) => api::post::<_, IngestPlan>(&format!("{base}/plans"), &body)
                        .await
                        .map(|plan| Made::Planned {
                            folder: a.folder.clone(),
                            plan: plan.id,
                            line: ingest_model::plan_line(
                                plan.content.action,
                                plan.content.items.len(),
                            ),
                        }),
                    Ask::Dismiss(items) => api::post::<_, Vec<IngestItem>>(
                        &format!("{base}/dismissals"),
                        &DismissIngestItems { items },
                    )
                    .await
                    .map(|d| Made::Dismissed {
                        folder: a.folder.clone(),
                        items: d.len(),
                    }),
                };
                done.push(result.unwrap_or_else(|why| {
                    // A refused item keeps the decision, staged, for you to try again.
                    picks.update(|p| p.extend(ids.iter().map(|id| (*id, a.decision))));
                    Made::Refused {
                        folder: a.folder,
                        items: ids.iter().filter_map(|id| named.get(id).cloned()).collect(),
                        why,
                    }
                }));
            }
            refresh.update(|n| *n += 1);
            Ok::<_, String>(done)
        }
    });
    Effect::new(move || {
        if let Some(Ok(done)) = decide.value().get() {
            match done.as_slice() {
                [Made::Planned { folder, plan, .. }] => {
                    go.run(ingest_model::plan_href(folder, *plan));
                }
                _ => made.set(done),
            }
        }
    });
    // Decides `picks`, each an item and the decision on it, saying how many it leaves out.
    let run = Callback::new(move |chosen: Vec<(i64, Decision)>| {
        let rows = all.get_untracked();
        let choices = Choices {
            additions: edits.get_untracked(),
        };
        let asked = ingest_model::asks(&chosen, &rows, &choices);
        let notes: Vec<String> = asked
            .left_out
            .iter()
            .map(|(d, n)| d.left_out(*n))
            .chain(asked.held_note())
            .collect();
        said.set((!notes.is_empty()).then(|| notes.join(" ")));
        made.set(Vec::new());
        if asked.asks.is_empty() {
            return;
        }
        deciding.set(
            asked
                .asks
                .first()
                .map(|a| a.decision.pending())
                .unwrap_or_default()
                .into(),
        );
        // The picks acted on are done with; a held decision stays picked, to plan once this plan is settled.
        let held: Vec<(i64, Decision)> = (asked.held.iter())
            .flat_map(|(_, d, items)| items.iter().map(move |id| (*id, *d)))
            .collect();
        let acted: Vec<i64> = (chosen.iter())
            .map(|(id, _)| *id)
            .filter(|id| !held.iter().any(|(h, _)| h == id))
            .collect();
        picks.update(|p| {
            p.retain(|id, _| !acted.contains(id));
            p.extend(held.iter().copied());
        });
        let named = rows
            .iter()
            .filter(|r| acted.contains(&r.item.id))
            .map(|r| (r.item.id, r.item.name.clone()))
            .collect();
        decide.dispatch_local((asked, named));
    });
    let apply = Callback::new(move |(decision, asked): (Decision, Vec<i64>)| {
        run.run(asked.into_iter().map(|id| (id, decision)).collect())
    });
    // Your picks among the items you see, in the list's order: those the folder, status or text filter hides aren't
    // planned, and are counted apart.
    let (list_query, _) = use_list_query();
    let picks_seen = Memo::new(move |_| {
        let p = picks.get();
        let only = only.get();
        let needle = list_query.with(|q| list_model::needle(&q.filter));
        let seen: Vec<(i64, Decision)> = rows.with(|rows| {
            rows.iter()
                .filter(|r| {
                    ingest_model::shown(only, r.status)
                        && r.search().to_lowercase().contains(&needle)
                })
                .filter_map(|r| p.get(&r.item.id).map(|d| (r.item.id, *d)))
                .collect()
        });
        // Picks on items listed in any folder, the folder filter's hidden ones included: a gone item isn't listed.
        let listed = latest.with(|l| {
            l.as_ref().map_or(0, |l| {
                l.items
                    .iter()
                    .flat_map(|(_, items)| items)
                    .filter(|i| p.contains_key(&i.id) && ingest_model::status(i).is_some())
                    .count()
            })
        });
        let hidden = listed.saturating_sub(seen.len());
        (seen, hidden)
    });
    let picked = Memo::new(move |_| picks_seen.with(|(seen, _)| seen.clone()));
    let hidden_note = move || {
        let hidden = picks_seen.with(|(_, hidden)| *hidden);
        (hidden > 0).then(|| {
            let what = if hidden == 1 {
                "1 more item you picked a decision for is hidden by your filters, so it isn't planned.".to_string()
            } else {
                format!("{hidden} more items you picked a decision for are hidden by your filters, so they aren't planned.")
            };
            view! { <p class="note">{what}</p> }
        })
    };

    let actions = Decision::ALL
        .into_iter()
        .map(|decision| {
            ToolAction::checked(
                decision.glyph(),
                decision.verb(),
                move |chosen: Selected<ItemRow>| {
                    apply.run((
                        decision,
                        chosen.rows.into_iter().map(|r| r.item.id).collect(),
                    ))
                },
            )
            .refused_when(move |rows: &[ItemRow]| {
                let choices = Choices {
                    additions: edits.get_untracked(),
                };
                (!rows.is_empty()
                    && !rows
                        .iter()
                        .any(|r| ingest_model::applies(decision, &r.item, &choices)))
                .then(|| decision.left_out(rows.len()))
            })
            .held_while(decide.pending().into())
        })
        .collect::<Vec<_>>();
    let row_actions = Callback::new(move |row: ItemRow| {
        let item = &row.item;
        let mut actions = Vec::new();
        if let Some(m) = &item.last_move {
            if let Some(job) = m.job {
                actions.push(RowAction::go(
                    Glyph::Activity,
                    format!("Open job #{job}"),
                    job_href(job),
                ));
            }
            if let (Some(plan), Some(Proposal::SourceSet { source_set, .. })) =
                (m.repair, &item.assessment.proposal)
            {
                actions.push(RowAction::go(
                    Glyph::Wrench,
                    format!("Open repair #{plan}"),
                    format!(
                        "{}?plan={plan}",
                        crate::system_model::stage_href(
                            source_set,
                            crate::system_model::Stage::Repair
                        )
                    ),
                ));
            }
            if let Some(plan) = m.plan {
                actions.push(RowAction::go(
                    Glyph::ClipboardList,
                    format!("Review plan #{plan} of ingest folder {}", row.folder),
                    ingest_model::plan_href(&row.folder, plan),
                ));
            }
        }
        if let Some((label, href)) = ingest_model::repair_link(row.status, item) {
            actions.push(RowAction::go(Glyph::Wrench, label, href));
        }
        // Tracked, so the open item's detail offers a decision as soon as you fill in what it needs.
        let choices = Choices {
            additions: edits.get(),
        };
        for decision in Decision::ALL {
            if ingest_model::applies(decision, item, &choices) {
                let id = item.id;
                actions.push(RowAction::run(
                    decision.glyph(),
                    decision.single(),
                    move || apply.run((decision, vec![id])),
                ));
            }
        }
        actions
    });
    let detail = Callback::new(move |row: ItemRow| item_detail(row, edits));

    // Plans you approved that are still moving items, and plans waiting for your approval, of the folders shown.
    let plans = Memo::new(move |_| {
        let only = folder.get();
        latest.with(|l| {
            l.as_ref()
                .map(|l| {
                    l.plans
                        .iter()
                        .filter(|(f, _)| only.as_ref().is_none_or(|o| o == f))
                        .flat_map(|(f, plans)| plans.iter().map(move |p| (f.clone(), p.clone())))
                        .filter(|(_, p)| p.finished_at.is_none())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    let open_plans = move || {
        plans.get().into_iter().map(|(folder, plan)| {
            let id = plan.id;
            let n = plan.content.items.len();
            let what = ingest_model::items_text(n);
            let href = ingest_model::plan_href(&folder, id);
            let unfinished = ingest_model::unfinished(&plan);
            let stopped = matches!(unfinished, Some(ingest_model::Unfinished::Stopped(_)));
            let could_not_finish = matches!(
                unfinished,
                Some(ingest_model::Unfinished::Failed(_) | ingest_model::Unfinished::Stalled(_))
            );
            match plan.approval {
                Some(_) if stopped => view! {
                    <Message kind=MessageKind::NOTICE live=Live::Off>
                        {format!("Plan #{id} you approved is unfinished: the service stopped before it moved all {what} out of ingest folder {folder}. ")}
                        <A href=href>{format!("Review plan #{id}")}</A>
                    </Message>
                }
                .into_any(),
                Some(_) if could_not_finish => view! {
                    <Message kind=MessageKind::NOTICE live=Live::Off>
                        {format!("Plan #{id} you approved is unfinished: its job couldn't finish moving {what} out of ingest folder {folder}. ")}
                        <A href=href>{format!("Review plan #{id}")}</A>
                    </Message>
                }
                .into_any(),
                Some(_) => view! {
                    <p class="banner" role="status">
                        <span class="spinner" aria-hidden="true"></span>
                        <span>{format!("Plan #{id} you approved is moving {what} out of ingest folder {folder}.")}</span>
                        <A href=href>{format!("Review plan #{id}")}</A>
                    </p>
                }
                .into_any(),
                None => view! {
                    <Message kind=MessageKind::NOTICE>
                        {format!("Plan #{id} of ingest folder {folder} waits for your approval: {}. ", ingest_model::plan_line(plan.content.action, n))}
                        <A href=href>{format!("Review plan #{id}")}</A>
                    </Message>
                }
                .into_any(),
            }
        }).collect_view()
    };
    let made_view = move || {
        let done = made.get();
        (!done.is_empty()).then(|| {
            let refused = done.iter().any(|m| matches!(m, Made::Refused { .. }));
            let kind = if refused { MessageKind::PROBLEM } else { MessageKind::DONE };
            view! {
                <Message kind>
                    <p>{ingest_model::made_summary(&done)}</p>
                    <ul class="plain">
                        {done.into_iter().map(|m| {
                            let line = m.line();
                            match m {
                                Made::Planned { folder, plan, .. } => view! {
                                    <li>
                                        {format!("{line} ")}
                                        <A href=ingest_model::plan_href(&folder, plan)>{format!("Review plan #{plan}")}</A>
                                    </li>
                                }.into_any(),
                                _ => view! { <li>{line}</li> }.into_any(),
                            }
                        }).collect_view()}
                    </ul>
                </Message>
            }
        })
    };
    let plan_label = move || match picked.with(Vec::len) {
        0 => "Plan your decisions".to_string(),
        1 => "Plan 1 decision".to_string(),
        n => format!("Plan {n} decisions"),
    };

    view! {
        <section aria-label="Items">
            {open_plans}
            <div class="actions">
                <Tooltip label=Signal::derive(move || {
                    if picked.with(Vec::is_empty) {
                        "Pick a decision for an item first, in its Your choice column".to_string()
                    } else {
                        "Plans the decisions you picked: one plan per folder at a time".to_string()
                    }
                })>
                    <button
                        type="button"
                        class:primary=move || picked.with(|p| !p.is_empty())
                        aria-disabled=move || (picked.with(Vec::is_empty) || decide.pending().get()).to_string()
                        on:click=move |_| {
                            if !picked.with_untracked(Vec::is_empty) && !decide.pending().get_untracked() {
                                run.run(picked.get_untracked())
                            }
                        }
                    >
                        {plan_label}
                    </button>
                </Tooltip>
            </div>
            {hidden_note}
            <ActionPending action=decide status=deciding>
                <Strip strip only apply show_only />
            </ActionPending>
            <p class="note" role="status">
                {move || said.get()}
            </p>
            {made_view}
            <List
                id="ingest-items"
                label="Items"
                rows
                empty="Nothing has arrived in the ingest folders yet. Items appear here after a scan."
                placeholder="Filter by name, folder, system, status or proposal"
                actions
                row_actions
                quick=2
                detail
                keep
                checks="items"
                legend=move || view! { <Legend statuses list="ingest-items" /> }
            />
        </section>
    }
}

/// How many items show each status, each a filter, with the decisions you can apply to all of them beside it.
#[component]
fn Strip(
    strip: Memo<Vec<Count>>,
    only: Memo<Option<IngestStatus>>,
    apply: Callback<(Decision, Vec<i64>)>,
    show_only: Callback<Option<IngestStatus>>,
) -> impl IntoView {
    let counts = Signal::derive(move || {
        strip.with(|s| s.iter().map(|c| (c.status, c.items)).collect::<Vec<_>>())
    });
    // Tracked apart from the counts, so a decision follows what you fill in without the strip being drawn again.
    let decisions = Callback::new(move |status: IngestStatus| {
        (move || {
            strip
                .with(|s| {
                    s.iter()
                        .find(|c| c.status == status)
                        .map(|c| c.decisions.clone())
                        .unwrap_or_default()
                })
                .into_iter()
                .map(|(decision, bulk)| {
                    let label = decision.label(bulk.items.len());
                    let ids = bulk.items;
                    view! {
                        <button type="button" on:click=move |_| apply.run((decision, ids.clone()))>
                            <LabelledIcon glyph=decision.glyph() label=label />
                        </button>
                    }
                })
                .collect_view()
        })
        .into_any()
    });
    view! {
        <KindCounts
            counts
            active=only
            on_filter=show_only
            apply=decisions
            label="Items by status"
        />
    }
}

fn item_detail(row: ItemRow, edits: RwSignal<BTreeMap<i64, NewAddition>>) -> AnyView {
    let item = row.item.clone();
    let id = item.id;
    let moving = ingest_model::moving(&item);
    let proposal = item.assessment.proposal.as_ref().map(proposal_label);
    let last_move = item.last_move.clone().map(|m| {
        let what = match (m.under_way, &m.error, &m.note) {
            (true, _, _) => "Under way".to_string(),
            (false, Some(e), _) => format!("Failed: {e}"),
            (false, None, Some(note)) => capitalised(note),
            (false, None, None) => "Ended".to_string(),
        };
        let by = match (m.plan, m.repair) {
            (Some(plan), _) => format!("Plan #{plan}"),
            (None, Some(repair)) => format!("Repair #{repair}"),
            (None, None) => "A plan".to_string(),
        };
        let at = m
            .finished_at
            .as_deref()
            .map(|at| format!(", {}", when(at)))
            .unwrap_or_default();
        view! {
            <dt>"Last move"</dt>
            <dd>
                {format!("{by}: {what}{at}")}
                {m.job.map(|job| view! {
                    " · " <A href=job_href(job)>{format!("Job #{job}")}</A>
                })}
            </dd>
        }
    });
    let addable = match &item.assessment.proposal {
        Some(Proposal::Addition { system }) if item.assessment.payloads.len() == 1 && !moving => {
            let initial = edits
                .with_untracked(|e| e.get(&id).cloned())
                .unwrap_or_else(|| new_addition(&item.name, system.as_deref()));
            let value = RwSignal::new(initial);
            Effect::new(move || {
                let v = value.get();
                edits.update(|e| {
                    if e.get(&id) != Some(&v) {
                        e.insert(id, v);
                    }
                });
            });
            Some(view! {
                <div class="form">
                    <AdditionFields value />
                </div>
            })
        }
        _ => None,
    };
    let choice = (row.offers().len() > 1).then(|| {
        view! {
            <dt>"Your choice"</dt>
            <dd>{choice_control(&row)}</dd>
        }
    });
    view! {
        <dl class="facts">
            <dt>"Status"</dt>
            <dd>
                <StatusBadge status=row.status />
            </dd>
            <dt>"Folder"</dt>
            <dd>{format!("Ingest folder {}", row.folder)}</dd>
            {proposal.map(|p| view! {
                <dt>"Proposed"</dt>
                <dd>{p}</dd>
            })}
            {choice}
            {item.reason.clone().map(|r| view! {
                <dt>"Why"</dt>
                <dd>{r}</dd>
            })}
            {(row.status == IngestStatus::Arriving).then(|| view! {
                <dt>"Assessed"</dt>
                <dd>{row.proposed()}</dd>
            })}
            {last_move}
            <dt>"Size"</dt>
            <dd>{format!("{} ({} bytes)", ingest_model::size(item.file.size), item.file.size)}</dd>
            <dt>"First seen"</dt>
            <dd>{when(&item.first_seen_at)}</dd>
            {item.assessed_at.clone().map(|at| view! {
                <dt>"Evidence"</dt>
                <dd>
                    {format!("Assessed {}", when(&at))}
                    {evidence(&item.assessment)}
                </dd>
            })}
        </dl>
        {addable}
    }
    .into_any()
}

/// The Additions lens: every addition as a managed list, filtered to one system's by the URL's `system`, then each
/// additions set shown, with its check, its kept files and its lifecycle.
#[component]
fn AdditionsLens() -> impl IntoView {
    let query = use_query_map();
    let wanted = Memo::new(move |_| query.with(|q| q.get(SYSTEM)));
    let live = use_live();
    let refresh = RwSignal::new(0u64);
    let sets = LocalResource::new(move || {
        live.settled.track();
        refresh.track();
        async { api::get::<Vec<AdditionsSet>>("/additions-sets").await }
    });
    let systems = Memo::new(move |_| {
        sets.get()
            .and_then(Result::ok)
            .map(|s| s.into_iter().map(|s| s.system).collect::<Vec<_>>())
            .unwrap_or_default()
    });
    let additions = last_good_rows(move || {
        let wanted = wanted.get();
        sets.get().map(|r| {
            r.map(|sets| {
                sets.into_iter()
                    .flat_map(|s| s.additions)
                    .filter(|a| in_system(wanted.as_deref(), &a.system))
                    .collect()
            })
        })
    });
    let edit = use_query_edit();
    let filter = move || {
        view! {
            <label>
                "System"
                <select on:change=move |ev| {
                    let v = event_target_value(&ev);
                    edit.run(vec![(SYSTEM, (!v.is_empty()).then_some(v)), ("row", None), ("sel", None), ("all", None)]);
                }>
                    <option value="" selected=move || wanted.with(Option::is_none)>"Every system"</option>
                    {move || systems.get().into_iter().map(|s| {
                        let value = s.clone();
                        view! {
                            <option value=value.clone() selected=move || wanted.with(|w| w.as_deref() == Some(value.as_str()))>
                                {s}
                            </option>
                        }
                    }).collect_view()}
                </select>
            </label>
        }
    };
    view! {
        {move || match sets.get() {
            None => view! { <Loading what="the additions sets" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <p class="lede">
            "Files no DAT knows that you chose to keep, in an additions set for each system. "
            {move || {
                sets.get()
                    .is_some_and(|r| r.is_ok())
                    .then(|| additions.with(|a| format!("{}.", crate::additions_model::head(a))))
            }}
        </p>
        <div class="filters">{filter}</div>
        <AdditionsList additions refresh />
        <Help summary="Files no DAT knows that you chose to keep, in an additions set per system">
            <p>
                "Each addition is known by its own hashes and a name you give it. A selection profile that opts in \
                for a system builds them alongside the source set. Add one from an ingest folder, a repair of a \
                source set or a cleanup of a library folder. An additions job publishes each one after you approve \
                it, and moves the file of one you retire into the additions set's kept files."
            </p>
        </Help>
        {move || {
            sets.get()
                .and_then(Result::ok)
                .map(|sets| {
                    let wanted = wanted.get();
                    sets.into_iter()
                        .filter(|set| in_system(wanted.as_deref(), &set.system))
                        .map(|set| view! { <SetView set refresh /> })
                        .collect_view()
                })
        }}
    }
}
