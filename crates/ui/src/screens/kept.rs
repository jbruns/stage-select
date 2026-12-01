//! The one kept-files view, wherever kept files are shown: a Library Folder's, an Ingest Folder's, a Source Set's and
//! an Additions Set's, each with deleting the ones you check through a deletion you approve, and every folder's at once
//! on Activity, which links each file to its folder. A Source Set's and an Ingest Folder's kept files can also be
//! restored, each back where it was, through a restore you approve. The pure logic is in `kept_model`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_query_map};
use stage_select_api::SourceSetRecord;
use stage_select_api::additions::AdditionsSet;
use stage_select_api::build::{
    ApproveKeptDeletion, ApproveKeptRestore, KeptDeletion, KeptFile, LibraryFolder,
    PlanKeptDeletion, PlanKeptRestore,
};
use stage_select_api::ingest::{IngestFolder, IngestKeptFile};
use stage_select_api::repair::{SourceKeptDeletion, SourceKeptFile, SourceKeptRestore};

use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::ingest_model::size;
use crate::kept_model::{
    AGE_KEY, AGES, BY_KEY, ByFilter, DELETING_KEY, Deletion, DeletionRow, Deletions, KeptFilter,
    KeptPlace, KeptRow, PLACE_KEY, PlaceDeletion, PlaceFilter, PlaceKind, PlacedDeletionRow,
    Restore, RestoreRow, SetAsideBy, deleting, deleting_all, deletions_by_place, files,
    newest_first, one_place, parse_age, parse_deletions, places, restoring, space, summary, tally,
};
use crate::library_model::location;
use crate::model::{short_sha, when};
use crate::parts::help::Help;
use crate::parts::icon::{Glyph, LabelledIcon};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::pending::ActionPending;
use crate::parts::plan::{self, ApproveBar, PlanReview, PlanRow};
use crate::parts::plan_model::{Approval, PlanBlocker};
use crate::parts::status::{
    ItemOutcome, KeptDeletionKind, KeptRestoreKind, Status, StatusBadge, StatusIcon,
};
use crate::parts::url_state::{intern, scoped, use_query_edit};

/// What one place's kept files say about themselves, under the count.
fn about(place: &KeptPlace) -> &'static str {
    match place {
        KeptPlace::LibraryFolder { .. } => {
            "Files builds moved aside instead of deleting: removed, replaced, or conflicts you chose to set aside."
        }
        KeptPlace::IngestFolder(_) => {
            "Items you discarded, DATs you imported and the originals of repacks, set aside in the folder."
        }
        KeptPlace::SourceSet(_) => {
            "What repairs replaced or set aside, kept in the source set. Audits don't read them."
        }
        KeptPlace::AdditionsSet(_) => {
            "Files of additions you retired, kept in the additions set. Builds and checks don't read them. Restore an \
             addition to move its file back."
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeptCol {
    Name,
    Folder,
    Size,
    Kept,
    SetAsideBy,
}

fn kept_column(col: KeptCol) -> Column {
    match col {
        KeptCol::Name => Column::new(
            "name",
            "File",
            Width::Flex {
                min: 10.0,
                share: 3,
            },
        )
        .sortable(),
        KeptCol::Folder => Column::new("folder", "Kept in", Width::Flex { min: 8.0, share: 2 })
            .sortable()
            .hint("The folder it is kept in"),
        KeptCol::Size => Column::new("size", "Size", Width::Fixed(7.0))
            .sortable()
            .numeric(),
        KeptCol::Kept => Column::new("kept", "Kept", Width::Fixed(12.0)).sortable(),
        KeptCol::SetAsideBy => Column::new("by", "Set aside by", Width::Fixed(10.0))
            .sortable()
            .hint("The build, repair, plan or retired addition that set it aside"),
    }
}

fn kept_cell(row: &KeptRow, col: KeptCol) -> AnyView {
    match col {
        KeptCol::Name => view! { <Clip text=row.name.clone() /> }.into_any(),
        KeptCol::Folder => view! { <Clip text=row.place.name() /> }.into_any(),
        KeptCol::Size => size(row.size).into_any(),
        KeptCol::Kept => view! { <Clip text=when(&row.kept_at) /> }.into_any(),
        // Not a tab stop of its own: the row's action and its detail carry the same link for the keyboard.
        KeptCol::SetAsideBy => match &row.set_aside_by {
            Some(by) => {
                let (href, label) = (by.href(), by.label());
                view! {
                    <A href=href attr:tabindex="-1">
                        {label}
                    </A>
                }
                .into_any()
            }
            None => "".into_any(),
        },
    }
}

fn kept_compare(a: &KeptRow, b: &KeptRow, col: KeptCol) -> Ordering {
    match col {
        KeptCol::Name => a.name.cmp(&b.name),
        KeptCol::Folder => a.place.name().cmp(&b.place.name()),
        KeptCol::Size => a.size.cmp(&b.size),
        KeptCol::Kept => a.kept_at.cmp(&b.kept_at),
        KeptCol::SetAsideBy => by_order(&a.set_aside_by).cmp(&by_order(&b.set_aside_by)),
    }
}

fn by_order(by: &Option<SetAsideBy>) -> (String, i64) {
    match by {
        None => (String::new(), 0),
        Some(by @ (SetAsideBy::Build(n) | SetAsideBy::Retired(n))) => (kind_word(by), *n),
        Some(by @ (SetAsideBy::Repair { plan, .. } | SetAsideBy::IngestPlan { plan, .. })) => {
            (kind_word(by), *plan)
        }
    }
}

fn kind_word(by: &SetAsideBy) -> String {
    by.label().split(' ').next().unwrap_or_default().to_string()
}

fn search(row: &KeptRow) -> String {
    row.search_text()
}

/// The link to what set a file aside, as a row action.
fn set_aside_action(row: &KeptRow) -> Option<RowAction> {
    row.set_aside_by.as_ref().map(|by| {
        let glyph = match by {
            SetAsideBy::Build(_) => Glyph::Package,
            SetAsideBy::Repair { .. } => Glyph::Wrench,
            SetAsideBy::Retired(_) => Glyph::CirclePlus,
            SetAsideBy::IngestPlan { .. } => Glyph::FolderInput,
        };
        RowAction::go(glyph, format!("Open {}", by.label()), by.href())
    })
}

/// A kept file of the folder whose page this is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept(KeptRow);

impl ListRow for Kept {
    type Col = KeptCol;
    const COLUMNS: &'static [KeptCol] = &[
        KeptCol::Name,
        KeptCol::Size,
        KeptCol::Kept,
        KeptCol::SetAsideBy,
    ];

    fn column(col: KeptCol) -> Column {
        kept_column(col)
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        search(&self.0)
    }

    fn cell(&self, col: KeptCol) -> AnyView {
        kept_cell(&self.0, col)
    }

    fn compare(&self, other: &Self, col: KeptCol) -> Ordering {
        kept_compare(&self.0, &other.0, col)
    }
}

/// A kept file of any folder, on Activity.
#[derive(Debug, Clone, PartialEq, Eq)]
struct KeptAnywhere(KeptRow);

impl ListRow for KeptAnywhere {
    type Col = KeptCol;
    const COLUMNS: &'static [KeptCol] = &[
        KeptCol::Name,
        KeptCol::Folder,
        KeptCol::Size,
        KeptCol::Kept,
        KeptCol::SetAsideBy,
    ];

    fn column(col: KeptCol) -> Column {
        kept_column(col)
    }

    fn key(&self) -> String {
        self.0.key()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        search(&self.0)
    }

    fn cell(&self, col: KeptCol) -> AnyView {
        kept_cell(&self.0, col)
    }

    fn compare(&self, other: &Self, col: KeptCol) -> Ordering {
        kept_compare(&self.0, &other.0, col)
    }
}

/// Narrows Activity's list to the row's place, as a row action.
fn place_filter_link(place: &KeptPlace) -> RowAction {
    let glyph = match place {
        KeptPlace::LibraryFolder { .. } => Glyph::Library,
        KeptPlace::IngestFolder(_) => Glyph::FolderInput,
        KeptPlace::SourceSet(_) => Glyph::Database,
        KeptPlace::AdditionsSet(_) => Glyph::CirclePlus,
    };
    RowAction::go(
        glyph,
        format!("Show only the kept files of {}", place.label()),
        place.kept_href(),
    )
}

/// A kept file's reason, where it is, and the SHA-256 it was kept with: the detail pane, never a cell.
fn kept_detail(row: KeptRow, anywhere: bool) -> AnyView {
    let folder = anywhere.then(|| {
        let (href, name) = (row.place.href(), row.place.name());
        view! {
            <dt>"Kept in"</dt>
            <dd>
                <A href=href>{name}</A>
            </dd>
        }
    });
    let by = row.set_aside_by.as_ref().map(|by| {
        let (href, label) = (by.href(), by.label());
        view! {
            <dt>"Set aside by"</dt>
            <dd>
                <A href=href>{label}</A>
            </dd>
        }
    });
    view! {
        <dl class="facts">
            {folder}
            <dt>"Why"</dt>
            <dd>{row.reason.clone()}</dd>
            {by}
            <dt>"Kept as"</dt>
            <dd>
                <code class="path">{row.kept_path()}</code>
            </dd>
            {row.game.clone().map(|g| view! {
                <dt>"Game"</dt>
                <dd>{g}</dd>
            })}
            <dt>"Size"</dt>
            <dd class="data">
                {size(row.size)}
                {row.directory.then_some(", a directory kept whole")}
            </dd>
            <dt>"Kept"</dt>
            <dd>{when(&row.kept_at)}</dd>
            {row.sha256.clone().map(|sha| view! {
                <dt>"SHA-256"</dt>
                <dd>
                    <code class="hash">{sha}</code>
                </dd>
            })}
        </dl>
    }
    .into_any()
}

/// The kept files of `place`.
async fn kept_files(place: KeptPlace) -> Result<Vec<KeptRow>, String> {
    let path = place.files_path();
    let rows = match &place {
        KeptPlace::LibraryFolder { id, path: folder } => api::get::<Vec<KeptFile>>(&path)
            .await?
            .into_iter()
            .map(|f| KeptRow::library(*id, folder, f))
            .collect(),
        KeptPlace::IngestFolder(root) => api::get::<Vec<IngestKeptFile>>(&path)
            .await?
            .into_iter()
            .map(|f| KeptRow::ingest(root, f))
            .collect(),
        KeptPlace::SourceSet(name) => api::get::<Vec<SourceKeptFile>>(&path)
            .await?
            .into_iter()
            .map(|f| KeptRow::source(name, f))
            .collect(),
        KeptPlace::AdditionsSet(system) => api::get::<Vec<SourceKeptFile>>(&path)
            .await?
            .into_iter()
            .map(|f| KeptRow::additions(system, f))
            .collect(),
    };
    Ok(rows)
}

/// The kept files of every Library Folder, Ingest Folder, Source Set and Additions Set.
async fn every_kept_file() -> Result<Vec<KeptRow>, String> {
    let mut rows = Vec::new();
    let folders: Vec<LibraryFolder> = api::get("/libraries").await?;
    for folder in folders {
        rows.extend(
            kept_files(KeptPlace::LibraryFolder {
                id: folder.id,
                path: location(&folder),
            })
            .await?,
        );
    }
    let ingest: Vec<IngestFolder> = api::get("/ingest-folders").await?;
    for folder in ingest.into_iter().filter(|f| f.id.is_some()) {
        rows.extend(kept_files(KeptPlace::IngestFolder(folder.root)).await?);
    }
    let sets: Vec<SourceSetRecord> = api::get("/source-sets").await?;
    for set in sets {
        rows.extend(kept_files(KeptPlace::SourceSet(set.name)).await?);
    }
    let additions: Vec<AdditionsSet> = api::get("/additions-sets").await?;
    for set in additions {
        rows.extend(
            set.kept
                .into_iter()
                .map(|f| KeptRow::additions(&set.system, f)),
        );
    }
    Ok(newest_first(rows))
}

/// Plans deleting `body`'s kept files of `place`.
async fn plan_deletion(place: KeptPlace, body: PlanKeptDeletion) -> Result<Deletion, String> {
    let path = place.plan_path();
    Ok(match place {
        KeptPlace::LibraryFolder { .. } => api::post::<_, KeptDeletion>(&path, &body).await?.into(),
        _ => api::post::<_, SourceKeptDeletion>(&path, &body)
            .await?
            .into(),
    })
}

async fn load_deletion(place: KeptPlace, id: i64) -> Result<Deletion, String> {
    let path = place.deletion_path(id);
    Ok(match place {
        KeptPlace::LibraryFolder { .. } => api::get::<KeptDeletion>(&path).await?.into(),
        _ => api::get::<SourceKeptDeletion>(&path).await?.into(),
    })
}

/// Approves deletion `id` as the kept files of `owner`, the folder or set you reviewed it under, by its id.
async fn approve_deletion(
    place: KeptPlace,
    id: i64,
    owner: i64,
    digest: String,
) -> Result<Deletion, String> {
    let path = place.approval_path(id);
    let body = ApproveKeptDeletion { digest, owner };
    Ok(match place {
        KeptPlace::LibraryFolder { .. } => api::post::<_, KeptDeletion>(&path, &body).await?.into(),
        _ => api::post::<_, SourceKeptDeletion>(&path, &body)
            .await?
            .into(),
    })
}

/// Plans restoring `body`'s kept files of `place`, which only a source set and an ingest folder offer.
async fn plan_restore(place: KeptPlace, body: PlanKeptRestore) -> Result<Restore, String> {
    let path = place
        .restore_plan_path()
        .ok_or("these kept files can't be restored here")?;
    Ok(api::post::<_, SourceKeptRestore>(&path, &body)
        .await?
        .into())
}

async fn load_restore(place: KeptPlace, id: i64) -> Result<Restore, String> {
    Ok(api::get::<SourceKeptRestore>(&place.restore_path(id))
        .await?
        .into())
}

/// Approves restore `id` as the kept files of `owner`, the source set or ingest folder you reviewed it under, by its
/// id.
async fn approve_restore(
    place: KeptPlace,
    id: i64,
    owner: i64,
    digest: String,
) -> Result<Restore, String> {
    let body = ApproveKeptRestore { digest, owner };
    Ok(
        api::post::<_, SourceKeptRestore>(&place.restore_approval_path(id), &body)
            .await?
            .into(),
    )
}

/// What restoring `place`'s kept files does, for its list's help: none where kept files aren't restored.
fn restore_help(place: &KeptPlace) -> Option<&'static str> {
    match place {
        KeptPlace::SourceSet(_) => Some(
            "To undo a repair, check the files to restore and plan restoring them. Each goes back where it was, \
             beside what the repair wrote, but only while that name is free. The source set is then stale until \
             your next audit reads what came back.",
        ),
        KeptPlace::IngestFolder(_) => Some(
            "To put kept items back into the ingest folder, check them and plan restoring them. Each goes back \
             where it was, but only while that name is free. Your next scan then assesses it again.",
        ),
        KeptPlace::LibraryFolder { .. } | KeptPlace::AdditionsSet(_) => None,
    }
}

/// The kept-files view. Without a `place`, Activity's one list of every place's kept files: filtered by place, by what
/// set a file aside and by age, with the space kept per kind of place and in total, and deleting the files you check,
/// or every file of the place you filter to, as one deletion per place, reviewed and approved together while the URL's
/// `deleting` names them. With a `place`, a link into that list filtered to the place; a place whose kept files can be
/// restored (a source set's or an ingest folder's) keeps its own list too, with deleting and restoring through a plan you review there, until
/// restoring moves to Activity's list.
#[component]
pub fn KeptFiles(
    #[prop(optional)] place: Option<KeptPlace>,
    /// For a view beside another list on its page: the prefix of its URL keys, such as `kept-3` for `kept-3-q`.
    #[prop(optional, into)]
    scope: Option<String>,
    /// While the folder is busy with a Job, which a deletion would wait for.
    #[prop(optional, into)]
    busy: Option<Signal<bool>>,
    /// The page's own counter, bumped once a deletion is carried out.
    #[prop(optional)]
    refresh: Option<RwSignal<u64>>,
) -> impl IntoView {
    match place {
        Some(place) if place.restore_plan_path().is_some() => {
            view! { <FolderKept place scope busy refresh /> }.into_any()
        }
        Some(place) => view! { <PlaceLink place scope /> }.into_any(),
        None => view! { <EveryKept /> }.into_any(),
    }
}

/// A place's kept files as a link into Activity's list, filtered to the place, with how many there are. An old link to
/// the place's own review of a deletion (`kept-deletion`, or `{scope}-deletion`) goes on to that review in Activity.
#[component]
fn PlaceLink(place: KeptPlace, scope: Option<String>) -> impl IntoView {
    let live = use_live();
    let place = StoredValue::new(place);
    let old_key = scoped(Some(scope.as_deref().unwrap_or("kept")), "deletion");
    let query = use_query_map();
    let navigate = use_navigate();
    Effect::new(move || {
        let plan = query.with(|q| q.get(old_key).and_then(|v| v.parse::<i64>().ok()));
        if let Some(plan) = plan {
            navigate(
                &place.with_value(|p| p.deletion_href(plan)),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    let files = LocalResource::new(move || {
        live.settled.track();
        kept_files(place.get_value())
    });
    let lead = move || match files.get() {
        Some(Ok(rows)) => summary(&rows),
        _ => String::new(),
    };
    let about = place.with_value(about);
    view! {
        <p class="lede">{lead}</p>
        {move || match files.get() {
            None => view! { <Loading what="the kept files" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <p>
            <A href=place.with_value(KeptPlace::kept_href) attr:class="button primary">
                <LabelledIcon glyph=Glyph::ArrowRight label="Open these in Activity's kept files" />
            </A>
        </p>
        <Help summary="You review and delete kept files in Activity, with every other place's.">
            <p>{about}</p>
            <p>
                "The link opens Activity's kept files showing only this place's. Check the files to delete, or delete \
                every one, and you review the plan before anything is deleted."
            </p>
        </Help>
    }
}

/// The URL keys Activity's list keeps its checked and open rows in, cleared when a review opens or closes.
const LIST_KEYS: [&str; 3] = ["row", "sel", "all"];

/// Activity's "Kept in", "Set aside by" and "Older than" filters, each kept in the URL.
fn kept_filters(places: Signal<Vec<KeptPlace>>) -> impl IntoView {
    let query = use_query_map();
    let edit = use_query_edit();
    let set = move |key: &'static str, value: String| {
        edit.run(vec![(key, (!value.is_empty()).then_some(value))]);
    };
    let place = Memo::new(move |_| query.with(|q| q.get(PLACE_KEY).unwrap_or_default()));
    let by = Memo::new(move |_| query.with(|q| q.get(BY_KEY).unwrap_or_default()));
    let age = Memo::new(move |_| query.with(|q| q.get(AGE_KEY).unwrap_or_default()));
    let place_options = move || {
        let chosen = place.get();
        let kinds = PlaceKind::ALL.map(|k| {
            let value = k.slug();
            let on = chosen == value;
            view! { <option value=value selected=on>{format!("Every {}", k.one())}</option> }
        });
        let mut ones = places.get();
        // A place filtered to stays a choice once its files are gone, so the filter can be seen and cleared.
        if let PlaceFilter::One(slug) = PlaceFilter::parse(Some(&chosen))
            && !ones.iter().any(|p| p.slug() == slug)
        {
            ones.clear();
            let text = slug
                .split_once(':')
                .map_or(slug.clone(), |(_, n)| n.to_string());
            return view! {
                <option value="" selected=false>"Every place"</option>
                {kinds.into_iter().collect_view()}
                <option value=slug.clone() selected=true>{text}</option>
            }
            .into_any();
        }
        let ones = ones
            .into_iter()
            .map(|p| {
                let value = p.slug();
                let on = chosen == value;
                view! { <option value=value selected=on>{p.label()}</option> }
            })
            .collect_view();
        view! {
            <option value="" selected=chosen.is_empty()>"Every place"</option>
            {kinds.into_iter().collect_view()}
            {ones}
        }
        .into_any()
    };
    view! {
        <label>
            "Kept in"
            <select on:change=move |ev| set(PLACE_KEY, event_target_value(&ev))>{place_options}</select>
        </label>
        <label>
            "Set aside by"
            <select on:change=move |ev| set(BY_KEY, event_target_value(&ev))>
                {ByFilter::ALL
                    .map(|b| {
                        view! {
                            <option value=b.slug() selected=move || by.get() == b.slug()>
                                {b.label()}
                            </option>
                        }
                    })
                    .into_iter()
                    .collect_view()}
            </select>
        </label>
        <label>
            "Older than"
            <select on:change=move |ev| set(AGE_KEY, event_target_value(&ev))>
                <option value="" selected=move || age.with(String::is_empty)>
                    "Any age"
                </option>
                {AGES
                    .map(|d| {
                        let value = d.to_string();
                        let on = value.clone();
                        view! {
                            <option value=value selected=move || age.get() == on>
                                {format!("{d} days")}
                            </option>
                        }
                    })
                    .into_iter()
                    .collect_view()}
            </select>
        </label>
    }
}

/// The moment `days` days ago, as the Service writes timestamps.
fn days_ago(days: u32) -> String {
    let then = js_sys::Date::now() - f64::from(days) * 86_400_000.0;
    js_sys::Date::new(&then.into())
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}

/// The space kept in each kind of place, and in all: the line above the list.
fn space_strip(rows: Signal<Arc<Vec<KeptAnywhere>>>) -> impl IntoView {
    move || {
        rows.with(|r| {
            let rows: Vec<KeptRow> = r.iter().map(|k| k.0.clone()).collect();
            let each = space(&rows)
                .into_iter()
                .map(|(kind, _, bytes)| {
                    view! {
                        <span>
                            {kind.many()} " " <span class="data">{size(bytes)}</span>
                        </span>
                    }
                })
                .collect_view();
            let total = rows.iter().map(|r| r.size).sum();
            (!rows.is_empty()).then(|| {
                view! {
                    <p class="kept-space">
                        {each}
                        <span>
                            "Kept in all " <span class="data">{size(total)}</span> {format!(", {}", files(rows.len()))}
                        </span>
                    </p>
                }
            })
        })
    }
}

#[component]
fn EveryKept() -> impl IntoView {
    let live = use_live();
    let reloaded = RwSignal::new(0u64);
    let files = LocalResource::new(move || {
        live.settled.track();
        reloaded.track();
        every_kept_file()
    });
    let rows = last_good_rows(move || {
        files
            .get()
            .map(|r| r.map(|rows| rows.into_iter().map(KeptAnywhere).collect()))
    });
    let query = use_query_map();
    let edit = use_query_edit();
    let place = Memo::new(move |_| query.with(|q| PlaceFilter::parse(q.get(PLACE_KEY).as_deref())));
    let by = Memo::new(move |_| query.with(|q| ByFilter::parse(q.get(BY_KEY).as_deref())));
    let age = Memo::new(move |_| query.with(|q| parse_age(q.get(AGE_KEY).as_deref())));
    let filter = Memo::new(move |_| KeptFilter {
        place: place.get(),
        by: by.get(),
        before: age.get().map(days_ago),
    });
    // The list's own filter text, which "Delete every kept file here…" and the lead heed as the grid does.
    let text = Memo::new(move |_| query.with(|q| q.get("q").unwrap_or_default()));
    let keep = Signal::derive(move || -> Keep<KeptAnywhere> {
        let f = filter.get();
        (!f.is_every()).then(|| {
            let keep: Arc<dyn Fn(&KeptAnywhere) -> bool + Send + Sync> =
                Arc::new(move |r: &KeptAnywhere| f.keeps(&r.0));
            keep
        })
    });
    let all_places = Memo::new(move |_| {
        rows.with(|r| places(&r.iter().map(|k| k.0.clone()).collect::<Vec<_>>()))
    });

    let deleting = Memo::new(move |_| query.with(|q| q.get(DELETING_KEY)));
    let open = move |tokens: Option<String>| {
        let mut changes: Vec<(&'static str, Option<String>)> = vec![(DELETING_KEY, tokens)];
        changes.extend(LIST_KEYS.iter().map(|k| (*k, None)));
        changes.extend(
            ["q", "sort", "kind", "outcome", "row", "sel", "all"]
                .map(|k| (scoped(Some(DELETING_KEY), k), None)),
        );
        edit.run(changes);
    };
    // Places that refused planning: they have no plan for the URL to name, so they're kept here for the review.
    let refused = RwSignal::new(Vec::<PlaceDeletion>::new());
    let planning = Action::new_local(move |parts: &Vec<(KeptPlace, PlanKeptDeletion)>| {
        let parts = parts.clone();
        async move {
            let mut across = Vec::new();
            for (place, body) in parts {
                across.push(match plan_deletion(place.clone(), body).await {
                    Ok(d) => PlaceDeletion::planned(place, d),
                    Err(why) => PlaceDeletion::refused(place, why),
                });
            }
            let across = Deletions(across);
            refused.set(
                across
                    .0
                    .iter()
                    .filter(|p| p.deletion.is_none())
                    .cloned()
                    .collect(),
            );
            let tokens = across.tokens();
            if tokens.is_empty() {
                Err(across
                    .0
                    .iter()
                    .map(|p| format!("{}: {}", p.place.label(), p.line()))
                    .collect::<Vec<_>>()
                    .join(" "))
            } else {
                open(Some(tokens));
                Ok(())
            }
        }
    });
    let actions = vec![
        ToolAction::checked(
            Glyph::Trash2,
            "Delete…",
            move |chosen: Selected<KeptAnywhere>| {
                let rows: Vec<KeptRow> = chosen.rows.into_iter().map(|k| k.0).collect();
                // Exactly the rows checked as you clicked: nothing checked, nothing planned.
                if !rows.is_empty() {
                    planning.dispatch_local(deletions_by_place(&rows));
                }
            },
        )
        .held_while(planning.pending().into()),
        ToolAction::page(Glyph::Trash2, "Delete every kept file here…", move || {
            if let Ok(place) = all_places
                .with_untracked(|p| one_place(&filter.get_untracked(), &text.get_untracked(), p))
            {
                planning.dispatch_local(vec![(place, deleting_all())]);
            }
        })
        .refused_when(move |_| {
            all_places
                .with(|p| one_place(&filter.get(), &text.get(), p))
                .err()
        })
        .held_while(planning.pending().into()),
    ];
    let actions = StoredValue::new(actions);
    let lead = move || {
        rows.with(|r| {
            let text = text.get();
            let shown: Vec<KeptRow> = filter.with(|f| {
                r.iter()
                    .filter(|k| f.shows(&k.0, &text))
                    .map(|k| k.0.clone())
                    .collect()
            });
            if filter.with(KeptFilter::is_every) && text.trim().is_empty() {
                String::new()
            } else {
                format!("Shown: {}", summary(&shown))
            }
        })
    };
    let list = move || {
        view! {
            {space_strip(rows)}
            <p class="lede">{lead}</p>
            <Help summary="Nothing here is deleted until you approve deleting it.">
                <p>
                    "Each place keeps the files it set aside until you approve deleting them. Check the files to \
                    delete, from any places, and you review one plan for each place, approved together. To delete \
                    every kept file of one place, choose it under Kept in."
                </p>
                <p>
                    "A source set's and an ingest folder's kept files can also be restored, from their own kept \
                    files. A library folder's file goes back through its cleanup, and an addition's by restoring the \
                    addition."
                </p>
            </Help>
            {move || match files.get() {
                None => view! { <Loading what="the kept files" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <ActionPending action=planning status="Planning the deletions…">
                <List
                    id="kept-files"
                    label="Kept files"
                    rows
                    empty="No files are set aside in any place."
                    placeholder="Filter by file, place, reason or what set it aside"
                    checks="kept files"
                    tally=Callback::new(|rows: Vec<KeptAnywhere>| {
                        tally(&rows.into_iter().map(|k| k.0).collect::<Vec<_>>())
                    })
                    actions=actions.get_value()
                    keep
                    filters=move || kept_filters(all_places.into())
                    row_actions=Callback::new(move |row: KeptAnywhere| {
                        let one = row.0.clone();
                        std::iter::once(place_filter_link(&row.0.place))
                            .chain(set_aside_action(&row.0))
                            .chain(std::iter::once(RowAction::destructive(
                                Glyph::Trash2,
                                "Delete…",
                                move || {
                                    planning.dispatch_local(deletions_by_place(std::slice::from_ref(&one)));
                                },
                            )))
                            .collect()
                    })
                    detail=Callback::new(|row: KeptAnywhere| kept_detail(row.0, true))
                />
            </ActionPending>
        }
        .into_any()
    };
    let back = Callback::new(move |()| {
        refused.set(Vec::new());
        open(None);
    });
    let after = Callback::new(move |()| reloaded.update(|n| *n += 1));
    move || match deleting.get() {
        Some(tokens) => view! {
            <DeletionsReview tokens refused after back />
        }
        .into_any(),
        None => list(),
    }
}

/// A kept file a deletion across places covers, in its review: under its place, with its plan.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlacedItem(PlacedDeletionRow);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlacedCol {
    Kind,
    Place,
    Plan,
    Name,
    Size,
    Outcome,
}

impl PlanRow for PlacedItem {
    type Kind = KeptDeletionKind;
    fn kind(&self) -> KeptDeletionKind {
        self.0.row.kind
    }
    fn outcome(&self) -> Option<ItemOutcome> {
        self.0.row.outcome()
    }
}

impl ListRow for PlacedItem {
    type Col = PlacedCol;
    const COLUMNS: &'static [PlacedCol] = &[
        PlacedCol::Kind,
        PlacedCol::Place,
        PlacedCol::Plan,
        PlacedCol::Name,
        PlacedCol::Size,
        PlacedCol::Outcome,
    ];

    fn column(col: PlacedCol) -> Column {
        match col {
            PlacedCol::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("What the deletion does with the file, or did"),
            PlacedCol::Place => Column::new("place", "Kept in", Width::Flex { min: 8.0, share: 2 })
                .sortable()
                .hint("The place it is kept in, whose plan deletes it"),
            PlacedCol::Plan => Column::new("plan", "Plan", Width::Fixed(4.5))
                .sortable()
                .numeric()
                .hint("Each place's own plan"),
            PlacedCol::Name => Column::new(
                "name",
                "File",
                Width::Flex {
                    min: 10.0,
                    share: 3,
                },
            )
            .sortable(),
            PlacedCol::Size => Column::new("size", "Size", Width::Fixed(7.0))
                .sortable()
                .numeric(),
            PlacedCol::Outcome => plan::outcome_column(),
        }
    }

    fn key(&self) -> String {
        self.0.key()
    }

    fn title(&self) -> String {
        self.0.row.name.clone()
    }

    fn search(&self) -> String {
        format!(
            "{} {} {} {}",
            self.0.row.name,
            self.0.place.name(),
            self.0.row.kind.look().label,
            self.0.row.detail.as_deref().unwrap_or_default()
        )
    }

    fn cell(&self, col: PlacedCol) -> AnyView {
        match col {
            PlacedCol::Kind => {
                view! { <StatusIcon status=self.0.row.kind tab_stop=false /> }.into_any()
            }
            PlacedCol::Place => view! { <Clip text=self.0.place.name() /> }.into_any(),
            PlacedCol::Plan => format!("#{}", self.0.plan).into_any(),
            PlacedCol::Name => view! { <Clip text=self.0.row.name.clone() /> }.into_any(),
            PlacedCol::Size => size(self.0.row.size).into_any(),
            PlacedCol::Outcome => plan::outcome_cell(self.outcome()),
        }
    }

    fn compare(&self, other: &Self, col: PlacedCol) -> Ordering {
        match col {
            PlacedCol::Kind => self.0.row.kind.rank().cmp(&other.0.row.kind.rank()),
            PlacedCol::Place => self.0.place.name().cmp(&other.0.place.name()),
            PlacedCol::Plan => self.0.plan.cmp(&other.0.plan),
            PlacedCol::Name => self.0.row.name.cmp(&other.0.row.name),
            PlacedCol::Size => self.0.row.size.cmp(&other.0.row.size),
            PlacedCol::Outcome => plan::compare_outcome(self.outcome(), other.outcome()),
        }
    }
}

fn placed_detail(item: PlacedItem) -> AnyView {
    let PlacedDeletionRow { place, plan, row } = item.0;
    let href = place.href();
    view! {
        <dl class="facts">
            <dt>"Kept in"</dt>
            <dd>
                <A href=href>{place.label()}</A>
            </dd>
            <dt>"Plan"</dt>
            <dd class="data">{format!("#{plan}")}</dd>
        </dl>
        {deletion_detail(DeletionItem(row))}
    }
    .into_any()
}

/// Deleting kept files of several places: one deletion per place, named by the URL's `deleting`, in the plan shape.
/// It says what each place's plan deletes, and that a deleted file is gone for good; approving approves each place's
/// plan in turn, a place that refuses saying why without stopping the others; then each file's outcome shows under
/// its place.
#[component]
fn DeletionsReview(
    tokens: String,
    /// Places that refused planning, which the URL can't name.
    refused: RwSignal<Vec<PlaceDeletion>>,
    after: Callback<()>,
    back: Callback<()>,
) -> impl IntoView {
    let live = use_live();
    let reloaded = RwSignal::new(0u64);
    let named = StoredValue::new(parse_deletions(&tokens));
    let loaded = LocalResource::new(move || {
        live.settled.track();
        reloaded.track();
        async move {
            // A library folder is named by its root and path, from the folder inventory: two roots may hold one path,
            // and its kept files may all be gone.
            let paths: BTreeMap<i64, String> = api::get::<Vec<LibraryFolder>>("/libraries")
                .await
                .map(|folders| folders.iter().map(|f| (f.id, location(f))).collect())
                .unwrap_or_default();
            let mut parts = Vec::new();
            for (kind, id) in named.get_value() {
                let d: Result<Deletion, String> = match kind {
                    PlaceKind::LibraryFolder => api::get::<KeptDeletion>(&kind.deletion_path(id))
                        .await
                        .map(Into::into),
                    _ => api::get::<SourceKeptDeletion>(&kind.deletion_path(id))
                        .await
                        .map(Into::into),
                };
                // One plan failing to load leaves the others to review and approve.
                parts.push(match d {
                    Ok(d) => PlaceDeletion::loaded(kind, d, |id| paths.get(&id).cloned()),
                    Err(why) => PlaceDeletion::unloaded(kind, id, why),
                });
            }
            Ok::<_, String>(parts)
        }
    });
    // Why a place refused approving, by its slug: kept over reloads, which know only its plan.
    let refusals = RwSignal::new(BTreeMap::<String, String>::new());
    let latest = Memo::new(
        move |prev: Option<&Option<Vec<PlaceDeletion>>>| match loaded.get() {
            Some(Ok(parts)) => Some(parts),
            _ => prev.cloned().flatten(),
        },
    );
    let across = Memo::new(move |_| {
        let mut parts = latest.get().unwrap_or_default();
        refusals.with(|r| {
            for part in &mut parts {
                if let Some(why) = r.get(&part.place.slug()) {
                    part.refuse(why.clone());
                }
            }
        });
        parts.extend(refused.get());
        Deletions(parts)
    });
    let approving = Action::new_local(move |going: &Vec<(KeptPlace, Deletion)>| {
        let going = going.clone();
        async move {
            for (place, d) in going {
                let done =
                    approve_deletion(place.clone(), d.id, d.owner_id(), d.digest.clone()).await;
                if let Err(why) = done {
                    refusals.update(|r| {
                        r.insert(place.slug(), why);
                    });
                }
            }
            reloaded.update(|n| *n += 1);
            after.run(());
            Ok::<(), String>(())
        }
    });
    let rows = last_good_rows::<_, String>(move || {
        Some(Ok(
            across.with(|a| a.rows().into_iter().map(PlacedItem).collect())
        ))
    });
    let summary = Signal::derive(move || across.with(Deletions::summary));
    let title = Signal::derive(move || across.with(Deletions::title));
    let blockers = Signal::derive(move || {
        across.with(|a| {
            if latest.with(Option::is_some) && a.rows().is_empty() {
                vec![PlanBlocker {
                    what: "Nothing to delete".to_string(),
                    item: None,
                    why: "every place refused, and each says why".to_string(),
                    fix: "Go back to the kept files and check others.".to_string(),
                    link: None,
                }]
            } else {
                Vec::new()
            }
        })
    });
    let places = move || {
        across.with(|a| {
            a.0.iter()
                .map(|p| {
                    let head = p.place.label();
                    let head = {
                        let mut c = head.chars();
                        c.next()
                            .map(|f| f.to_uppercase().chain(c).collect::<String>())
                            .unwrap_or_default()
                    };
                    let line = p.line();
                    match &p.refused {
                        Some(_) => view! {
                            <li>
                                <Message kind=MessageKind::PROBLEM live=Live::Off>
                                    <strong>{head}</strong>
                                    ": "
                                    {line}
                                </Message>
                            </li>
                        }
                        .into_any(),
                        None => view! {
                            <li>
                                <strong>{head}</strong>
                                ": "
                                {line}
                            </li>
                        }
                        .into_any(),
                    }
                })
                .collect_view()
        })
    };
    let approve = move || {
        let a = across.get();
        let going = a.to_approve();
        let bar = (!going.is_empty()).then(|| {
            let going = StoredValue::new(going);
            view! {
                <ApproveBar
                    label=a.approve_label()
                    approval=Approval {
                        blocked: false,
                        ..Approval::default()
                    }
                    on_approve=Callback::new(move |()| {
                        approving.dispatch_local(going.get_value());
                    })
                    busy=approving.pending()
                    note="A deleted kept file is gone for good: nothing can bring it back."
                />
            }
        });
        view! {
            {bar}
            <ul class="plain place-lines" aria-label="Each place's plan">
                {places}
            </ul>
        }
    };
    let help = move || {
        view! {
            <p>
                "Each place keeps its own plan, with its own approval: approving here approves each in turn. Each \
                plan binds its files as they read when it was made: a file deleted only while it still reads so. \
                One that changed since is left kept, and its row says why."
            </p>
        }
    };
    view! {
        <h3>{title}</h3>
        <div class="form">
            <button type="button" on:click=move |_| back.run(())>
                "Back to the kept files"
            </button>
        </div>
        {move || match loaded.get() {
            None if latest.with(Option::is_none) => {
                view! { <Loading what="the deletions" /> }.into_any()
            }
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ => ().into_any(),
        }}
        <PlanReview
            id="kept-deletions"
            label="Deleting kept files"
            rows
            empty="The plans cover no files."
            placeholder="Filter by file, place or outcome"
            detail=Callback::new(placed_detail)
            summary
            blockers
            approve=move || view! {
                <ActionPending action=approving status="Deleting the kept files…">
                    {approve}
                </ActionPending>
            }
            help=help
            scope=DELETING_KEY
        />
    }
}

#[component]
fn FolderKept(
    place: KeptPlace,
    scope: Option<String>,
    busy: Option<Signal<bool>>,
    refresh: Option<RwSignal<u64>>,
) -> impl IntoView {
    let live = use_live();
    let busy = busy.unwrap_or_else(|| Signal::stored(false));
    let reloaded = RwSignal::new(0u64);
    let place = StoredValue::new(place);
    // Scoped even alone on its page, so its review's keys never meet another list's.
    let scope = scope.unwrap_or_else(|| "kept".to_string());
    let list_id = intern(scope.clone());
    let review_scope = format!("{scope}-deletion");
    let review_id = intern(review_scope.clone());
    let shown_key = scoped(Some(&scope), "deletion");
    let list_keys = ["row", "sel", "all"].map(|k| scoped(Some(&scope), k));
    let review_keys =
        ["q", "sort", "row", "sel", "all", "kind"].map(|k| scoped(Some(&review_scope), k));
    let restore_scope = format!("{scope}-restore");
    let restore_id = intern(restore_scope.clone());
    let restore_key = scoped(Some(&scope), "restore");
    let restore_keys =
        ["q", "sort", "row", "sel", "all", "kind"].map(|k| scoped(Some(&restore_scope), k));
    let restorable = place.with_value(|p| p.restore_plan_path().is_some());

    let query = use_query_map();
    let shown =
        Memo::new(move |_| query.with(|q| q.get(shown_key).and_then(|v| v.parse::<i64>().ok())));
    let shown_restore =
        Memo::new(move |_| query.with(|q| q.get(restore_key).and_then(|v| v.parse::<i64>().ok())));
    let edit = use_query_edit();
    // One review at a time: showing a deletion or a restore, or neither, clears the other's keys and the list's.
    let show_plan = move |deletion: Option<i64>, restore: Option<i64>| {
        let mut changes: Vec<(&'static str, Option<String>)> = vec![
            (shown_key, deletion.map(|d| d.to_string())),
            (restore_key, restore.map(|r| r.to_string())),
        ];
        changes.extend(list_keys.iter().map(|k| (*k, None)));
        changes.extend(review_keys.iter().map(|k| (*k, None)));
        changes.extend(restore_keys.iter().map(|k| (*k, None)));
        edit.run(changes);
    };
    let show = move |deletion: Option<i64>| show_plan(deletion, None);

    let files = LocalResource::new(move || {
        live.settled.track();
        reloaded.track();
        refresh.inspect(|r| r.track());
        kept_files(place.get_value())
    });
    let rows = last_good_rows(move || {
        files
            .get()
            .map(|r| r.map(|rows| rows.into_iter().map(Kept).collect()))
    });
    let lead = move || rows.with(|r| summary(&r.iter().map(|k| k.0.clone()).collect::<Vec<_>>()));

    let planning = Action::new_local(move |body: &PlanKeptDeletion| {
        let body = body.clone();
        async move {
            let planned = plan_deletion(place.get_value(), body).await;
            if let Ok(d) = &planned {
                show(Some(d.id));
            }
            planned
        }
    });
    let planning_restore = Action::new_local(move |body: &PlanKeptRestore| {
        let body = body.clone();
        async move {
            let planned = plan_restore(place.get_value(), body).await;
            if let Ok(r) = &planned {
                show_plan(None, Some(r.id));
            }
            planned
        }
    });
    let waiting = RwSignal::new(false);
    let plan = move |body: PlanKeptDeletion| {
        if busy.get_untracked() {
            waiting.set(true);
        } else {
            waiting.set(false);
            planning.dispatch_local(body);
        }
    };
    let plan_restoring = move |body: PlanKeptRestore| {
        if busy.get_untracked() {
            waiting.set(true);
        } else {
            waiting.set(false);
            planning_restore.dispatch_local(body);
        }
    };
    let restore_action = restorable.then(|| {
        ToolAction::checked(
            Glyph::Undo2,
            "Plan restoring",
            move |chosen: Selected<Kept>| {
                let rows: Vec<KeptRow> = chosen.rows.into_iter().map(|k| k.0).collect();
                plan_restoring(restoring(&rows));
            },
        )
    });
    let actions = vec![
        ToolAction::checked(
            Glyph::Trash2,
            "Plan deleting",
            move |chosen: Selected<Kept>| {
                let rows: Vec<KeptRow> = chosen.rows.into_iter().map(|k| k.0).collect();
                plan(deleting(&rows));
            },
        ),
        ToolAction::page(Glyph::Trash2, "Plan deleting every kept file", move || {
            plan(deleting_all())
        }),
    ]
    .into_iter()
    .chain(restore_action)
    .collect::<Vec<_>>();
    let about = place.with_value(about);
    let actions = StoredValue::new(actions);
    let scope = StoredValue::new(scope);
    let list = Callback::new(move |()| {
        view! {
            <p class="lede">{lead}</p>
            <Help summary="Nothing here is deleted until you approve deleting it.">
                <p>{about}</p>
                <p>
                    "Check the files to delete and plan deleting them, or plan deleting every kept file. You \
                    review the plan, then approve it."
                </p>
                {place.with_value(restore_help).map(|help| view! { <p>{help}</p> })}
            </Help>
            {move || match files.get() {
                None => view! { <Loading what="the kept files" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            {move || waiting.get().then(|| view! {
                <Message kind=MessageKind::NOTICE>
                    "The folder is busy with a job. Plan it once the job finishes."
                </Message>
            })}
            <ActionPending action=planning_restore status="Planning the restore…">
            <ActionPending action=planning status="Planning the deletion…">
                <List
                    id=list_id
                    label="Kept files"
                    rows
                    empty="No files are set aside."
                    placeholder="Filter by file, reason or what set it aside"
                    actions=actions.get_value()
                    row_actions=Callback::new(move |row: Kept| set_aside_action(&row.0).into_iter().collect())
                    detail=Callback::new(|row: Kept| kept_detail(row.0, false))
                    scope=scope.get_value()
                />
            </ActionPending>
            </ActionPending>
        }
        .into_any()
    });
    let after = Callback::new(move |()| {
        reloaded.update(|n| *n += 1);
        if let Some(r) = refresh {
            r.update(|n| *n += 1);
        }
    });
    let back = Callback::new(move |()| show(None));
    let review_scope = StoredValue::new(review_scope);
    let restore_scope = StoredValue::new(restore_scope);
    view! {
        {move || match (shown.get(), shown_restore.get()) {
            (None, Some(id)) => view! {
                <RestoreReview
                    place=place.get_value()
                    id
                    list_id=restore_id
                    scope=restore_scope.get_value()
                    busy
                    after
                    back
                />
            }
            .into_any(),
            (Some(id), _) => view! {
                <DeletionReview
                    place=place.get_value()
                    id
                    list_id=review_id
                    scope=review_scope.get_value()
                    busy
                    after
                    back
                />
            }
            .into_any(),
            (None, None) => list.run(()),
        }}
    }
}

/// A kept file a deletion covers, in its review.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeletionItem(DeletionRow);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeletionCol {
    Kind,
    Name,
    Size,
    Outcome,
}

impl PlanRow for DeletionItem {
    type Kind = KeptDeletionKind;
    fn kind(&self) -> KeptDeletionKind {
        self.0.kind
    }
    fn outcome(&self) -> Option<ItemOutcome> {
        self.0.outcome()
    }
}

impl ListRow for DeletionItem {
    type Col = DeletionCol;
    const COLUMNS: &'static [DeletionCol] = &[
        DeletionCol::Kind,
        DeletionCol::Name,
        DeletionCol::Size,
        DeletionCol::Outcome,
    ];

    fn column(col: DeletionCol) -> Column {
        match col {
            DeletionCol::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("What the deletion does with the file, or did"),
            DeletionCol::Name => Column::new(
                "name",
                "File",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            DeletionCol::Size => Column::new("size", "Size", Width::Fixed(7.0))
                .sortable()
                .numeric(),
            DeletionCol::Outcome => plan::outcome_column(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.0.name,
            self.0.kind.look().label,
            self.0.detail.as_deref().unwrap_or_default()
        )
    }

    fn cell(&self, col: DeletionCol) -> AnyView {
        match col {
            DeletionCol::Kind => {
                view! { <StatusIcon status=self.0.kind tab_stop=false /> }.into_any()
            }
            DeletionCol::Name => view! { <Clip text=self.0.name.clone() /> }.into_any(),
            DeletionCol::Size => size(self.0.size).into_any(),
            DeletionCol::Outcome => plan::outcome_cell(self.outcome()),
        }
    }

    fn compare(&self, other: &Self, col: DeletionCol) -> Ordering {
        match col {
            DeletionCol::Kind => self.0.kind.rank().cmp(&other.0.kind.rank()),
            DeletionCol::Name => self.0.name.cmp(&other.0.name),
            DeletionCol::Size => self.0.size.cmp(&other.0.size),
            DeletionCol::Outcome => plan::compare_outcome(self.outcome(), other.outcome()),
        }
    }
}

fn deletion_detail(row: DeletionItem) -> AnyView {
    let row = row.0;
    view! {
        <dl class="facts">
            <dt>"Does"</dt>
            <dd>
                <StatusBadge status=row.kind />
            </dd>
            {row.detail.clone().map(|d| view! {
                <dt>"Why"</dt>
                <dd>{d}</dd>
            })}
            <dt>"Kept as"</dt>
            <dd>
                <code class="path">{row.kept_path()}</code>
            </dd>
            <dt>"Size"</dt>
            <dd class="data">{size(row.size)}</dd>
            {row.reviewed.clone().map(|sha| view! {
                <dt>"SHA-256"</dt>
                <dd>
                    <code class="hash">{sha}</code>
                </dd>
            })}
        </dl>
    }
    .into_any()
}

/// A deletion of kept files, in the plan shape: what it deletes, approving it above its files, and, once carried out,
/// what it did, a file left kept first.
#[component]
fn DeletionReview(
    place: KeptPlace,
    id: i64,
    list_id: &'static str,
    scope: String,
    busy: Signal<bool>,
    after: Callback<()>,
    back: Callback<()>,
) -> impl IntoView {
    let live = use_live();
    let reloaded = RwSignal::new(0u64);
    let place = StoredValue::new(place);
    let loaded = LocalResource::new(move || {
        live.settled.track();
        reloaded.track();
        load_deletion(place.get_value(), id)
    });
    let latest = Memo::new(move |prev: Option<&Option<Deletion>>| match loaded.get() {
        Some(Ok(d)) => Some(d),
        _ => prev.cloned().flatten(),
    });
    let approving = Action::new_local(move |d: &Deletion| {
        let (id, owner, digest) = (d.id, d.owner_id(), d.digest.clone());
        async move {
            let done = approve_deletion(place.get_value(), id, owner, digest).await;
            if done.is_ok() {
                reloaded.update(|n| *n += 1);
                after.run(());
            }
            done
        }
    });
    let rows = last_good_rows(move || {
        loaded
            .get()
            .map(|d| d.map(|d| d.rows.into_iter().map(DeletionItem).collect()))
    });
    let summary = Signal::derive(move || {
        latest.with(|d| d.as_ref().map(Deletion::summary).unwrap_or_default())
    });
    let approve = move || {
        latest.get().map(|d| {
            let here = place.with_value(|p| d.belongs_to(p));
            let elsewhere = (!here).then(|| {
                let owner = place.with_value(|p| d.owner_href(p));
                view! {
                    <Message kind=MessageKind::PROBLEM>
                        "This plan deletes kept files of another folder, so you can't approve it here. "
                        {match owner {
                            Some(href) => view! { <A href>"Review it with its own kept files"</A> "." }.into_any(),
                            None => "That folder is unregistered: review its kept files under Unregistered.".into_any(),
                        }}
                    </Message>
                }
            });
            let approve = (!d.approved && here).then(|| {
                let shown = StoredValue::new(d.clone());
                view! {
                    <ApproveBar
                        label=d.approve_label()
                        approval=Approval::default()
                        on_approve=Callback::new(move |()| {
                            approving.dispatch_local(shown.get_value());
                        })
                        busy=Signal::derive(move || busy.get() || approving.pending().get())
                    />
                }
            });
            let recovery = d.recovery_error.clone().map(|message| view! { <Problem message /> });
            view! {
                {elsewhere}
                {recovery}
                {approve}
            }
        })
    };
    let help = move || {
        latest.get().map(|d| {
            view! {
                <p>
                    {format!(
                        "Digest {}: approving binds these files as they read now. ",
                        short_sha(&d.digest),
                    )}
                    "A file is deleted only while it still reads as it did when you planned this. One that \
                    changed since is left kept, and its row says why."
                </p>
                <p>
                    "Digest " <code class="hash">{d.digest.clone()}</code>
                </p>
            }
        })
    };
    view! {
        <h3>{format!("Deleting kept files, plan #{id}")}</h3>
        <div class="form">
            <button type="button" on:click=move |_| back.run(())>
                "Back to the kept files"
            </button>
        </div>
        {move || match loaded.get() {
            None if latest.with(Option::is_none) => {
                view! { <Loading what="the deletion" /> }.into_any()
            }
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ => ().into_any(),
        }}
        <PlanReview
            id=list_id
            label=format!("Deleting kept files, plan #{id}")
            rows
            empty="The deletion covers no files."
            placeholder="Filter by file or outcome"
            detail=Callback::new(deletion_detail)
            summary
            approve=move || view! {
                <ActionPending action=approving status="Deleting the kept files…">
                    {approve}
                </ActionPending>
            }
            help=help
            scope
        />
    }
}

/// A kept file a restore covers, in its review.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RestoreItem(RestoreRow);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestoreCol {
    Kind,
    Name,
    Size,
    Outcome,
}

impl PlanRow for RestoreItem {
    type Kind = KeptRestoreKind;
    fn kind(&self) -> KeptRestoreKind {
        self.0.kind
    }
    fn outcome(&self) -> Option<ItemOutcome> {
        self.0.outcome()
    }
}

impl ListRow for RestoreItem {
    type Col = RestoreCol;
    const COLUMNS: &'static [RestoreCol] = &[
        RestoreCol::Kind,
        RestoreCol::Name,
        RestoreCol::Size,
        RestoreCol::Outcome,
    ];

    fn column(col: RestoreCol) -> Column {
        match col {
            RestoreCol::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("What the restore does with the file, or did"),
            RestoreCol::Name => Column::new(
                "name",
                "Goes back to",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            RestoreCol::Size => Column::new("size", "Size", Width::Fixed(7.0))
                .sortable()
                .numeric(),
            RestoreCol::Outcome => plan::outcome_column(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.0.name,
            self.0.kind.look().label,
            self.0.detail.as_deref().unwrap_or_default()
        )
    }

    fn cell(&self, col: RestoreCol) -> AnyView {
        match col {
            RestoreCol::Kind => {
                view! { <StatusIcon status=self.0.kind tab_stop=false /> }.into_any()
            }
            RestoreCol::Name => view! { <Clip text=self.0.name.clone() /> }.into_any(),
            RestoreCol::Size => size(self.0.size).into_any(),
            RestoreCol::Outcome => plan::outcome_cell(self.outcome()),
        }
    }

    fn compare(&self, other: &Self, col: RestoreCol) -> Ordering {
        match col {
            RestoreCol::Kind => self.0.kind.rank().cmp(&other.0.kind.rank()),
            RestoreCol::Name => self.0.name.cmp(&other.0.name),
            RestoreCol::Size => self.0.size.cmp(&other.0.size),
            RestoreCol::Outcome => plan::compare_outcome(self.outcome(), other.outcome()),
        }
    }
}

fn restore_detail(row: RestoreItem) -> AnyView {
    let row = row.0;
    view! {
        <dl class="facts">
            <dt>"Does"</dt>
            <dd>
                <StatusBadge status=row.kind />
            </dd>
            {row.detail.clone().map(|d| view! {
                <dt>"Why"</dt>
                <dd>{d}</dd>
            })}
            <dt>"Goes back to"</dt>
            <dd>
                <code class="path">{row.name.clone()}</code>
            </dd>
            <dt>"Kept as"</dt>
            <dd>
                <code class="path">{row.kept_path()}</code>
            </dd>
            <dt>"Size"</dt>
            <dd class="data">{size(row.size)}</dd>
        </dl>
    }
    .into_any()
}

/// A restore of a source set's kept files, in the plan shape: what it puts back, approving it above its files, and,
/// once carried out, what it did, a file left kept first.
#[component]
fn RestoreReview(
    place: KeptPlace,
    id: i64,
    list_id: &'static str,
    scope: String,
    busy: Signal<bool>,
    after: Callback<()>,
    back: Callback<()>,
) -> impl IntoView {
    let live = use_live();
    let reloaded = RwSignal::new(0u64);
    let place = StoredValue::new(place);
    let loaded = LocalResource::new(move || {
        live.settled.track();
        reloaded.track();
        load_restore(place.get_value(), id)
    });
    let latest = Memo::new(move |prev: Option<&Option<Restore>>| match loaded.get() {
        Some(Ok(r)) => Some(r),
        _ => prev.cloned().flatten(),
    });
    let approving = Action::new_local(move |r: &Restore| {
        let (id, owner, digest) = (r.id, r.owner_id, r.digest.clone());
        async move {
            let done = approve_restore(place.get_value(), id, owner, digest).await;
            if done.is_ok() {
                reloaded.update(|n| *n += 1);
                after.run(());
            }
            done
        }
    });
    let rows = last_good_rows(move || {
        loaded
            .get()
            .map(|r| r.map(|r| r.rows.into_iter().map(RestoreItem).collect()))
    });
    let summary = Signal::derive(move || {
        latest.with(|r| r.as_ref().map(Restore::summary).unwrap_or_default())
    });
    let approve = move || {
        latest.get().map(|r| {
            let here = place.with_value(|p| r.belongs_to(p));
            let owner = place.with_value(|p| r.owner_href(p));
            let what = place.with_value(KeptPlace::what);
            let elsewhere = (!here).then(|| {
                view! {
                    <Message kind=MessageKind::PROBLEM>
                        {format!(
                            "This plan restores kept files of another {what}, so you can't approve it here. "
                        )}
                        {match owner {
                            Some(href) => view! { <A href>"Review it with its own kept files"</A> "." }.into_any(),
                            None => format!("That {what} is unregistered.").into_any(),
                        }}
                    </Message>
                }
            });
            let approve = (!r.approved && here).then(|| {
                let shown = StoredValue::new(r.clone());
                view! {
                    <ApproveBar
                        label=r.approve_label()
                        approval=Approval { blocked: r.restorable() == 0, ..Approval::default() }
                        on_approve=Callback::new(move |()| {
                            approving.dispatch_local(shown.get_value());
                        })
                        busy=Signal::derive(move || busy.get() || approving.pending().get())
                    />
                }
            });
            let recovery = r.recovery_error.clone().map(|message| view! { <Problem message /> });
            view! {
                {elsewhere}
                {recovery}
                {approve}
            }
        })
    };
    let help = move || {
        latest.get().map(|r| {
            view! {
                <p>
                    {format!(
                        "Digest {}: approving binds these files as they are now. ",
                        short_sha(&r.digest),
                    )}
                    "A file goes back only while the name it goes back to is free and it is unchanged since you \
                    planned this. One whose name was taken, or that couldn't go back, when you planned this is \
                    refused; one that changed since is left kept. Either row says why. "
                    {place.with_value(KeptPlace::restored_then)}
                </p>
                <p>
                    "Digest " <code class="hash">{r.digest.clone()}</code>
                </p>
            }
        })
    };
    view! {
        <h3>{format!("Restoring kept files, plan #{id}")}</h3>
        <div class="form">
            <button type="button" on:click=move |_| back.run(())>
                "Back to the kept files"
            </button>
        </div>
        {move || match loaded.get() {
            None if latest.with(Option::is_none) => {
                view! { <Loading what="the restore" /> }.into_any()
            }
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ => ().into_any(),
        }}
        <PlanReview
            id=list_id
            label=format!("Restoring kept files, plan #{id}")
            rows
            empty="The restore covers no files."
            placeholder="Filter by file or outcome"
            detail=Callback::new(restore_detail)
            summary
            blockers=Signal::derive(move || {
                latest.with(|r| r.as_ref().map(Restore::blockers).unwrap_or_default())
            })
            approve=move || view! {
                <ActionPending action=approving status="Restoring the kept files…">
                    {approve}
                </ActionPending>
            }
            help=help
            scope
        />
    }
}
