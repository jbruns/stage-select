//! The one kept-files view: Activity's list of every place's kept files (a Library Folder's, an Ingest Folder's, a
//! Source Set's and an Additions Set's), filtered, with deleting and restoring the ones you check planned one plan per
//! place, reviewed together and approved as one Job you follow, with its meter and cancel. A place's own Kept tab is a
//! link into that list, filtered to the place. The pure logic is in `kept_model`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_query_map};
use stage_select_api::additions::AdditionsSet;
use stage_select_api::build::{KeptDeletion, KeptFile, LibraryFolder, Plan};
use stage_select_api::ingest::{IngestFolder, IngestKeptFile};
use stage_select_api::kept::{ApproveKept, KeptApproval, KeptOperation, KeptPlanning, PlanKept};
use stage_select_api::repair::{SourceKeptDeletion, SourceKeptFile, SourceKeptRestore};
use stage_select_api::{Job, SourceSetRecord};

use crate::api;
use crate::app::{Loading, navigator};
use crate::events::use_live;
use crate::ingest_model::size;
use crate::kept_model::{
    AGE_KEY, AGES, APPROVAL_KEY, BY_KEY, ByFilter, DELETING_KEY, Deletion, Elsewhere, FILES_KEY,
    KeptFilter, KeptPlace, KeptPlan, KeptPlans, KeptRow, PLACE_KEY, PlaceFilter, PlaceKind,
    PlacePlan, PlacedFile, RESTORING_KEY, Restore, SetAsideBy, Split, cancel_label, deleting_every,
    files, files_token, made, named_files, newest_first, one_place, parse_age, parse_plans, places,
    restore_refusal, review_key, reviewed, space, split, summary, tally, unnamed,
};
use crate::library_model::{location, plan_href};
use crate::model::when;
use crate::parts::help::Help;
use crate::parts::icon::{Glyph, LabelledIcon};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::outcome::JobOutcome;
use crate::parts::pending::ActionPending;
use crate::parts::plan::{self, ApproveBar, PlanReview, PlanRow};
use crate::parts::plan_model::{Approval, PlanPart};
use crate::parts::status::{ItemOutcome, KeptFileKind, Status, StatusBadge, StatusIcon};
use crate::parts::url_state::{scoped, use_query_edit};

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

/// The kept files of `place`, whose id is `owner`.
async fn kept_files(place: KeptPlace, owner: i64) -> Result<Vec<KeptRow>, String> {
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
            .map(|f| KeptRow::ingest(root, owner, f))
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
            kept_files(
                KeptPlace::LibraryFolder {
                    id: folder.id,
                    path: location(&folder),
                },
                folder.id,
            )
            .await?,
        );
    }
    let ingest: Vec<IngestFolder> = api::get("/ingest-folders").await?;
    for folder in ingest {
        if let Some(id) = folder.id {
            rows.extend(kept_files(KeptPlace::IngestFolder(folder.root), id).await?);
        }
    }
    let sets: Vec<SourceSetRecord> = api::get("/source-sets").await?;
    for set in sets {
        let may_change = set.repairs_may_change;
        let of = kept_files(KeptPlace::SourceSet(set.name), 0).await?;
        rows.extend(of.into_iter().map(|row| KeptRow { may_change, ..row }));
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

/// Makes one plan per place `request` picks, as the Service does in the background, and waits until they are made.
async fn plan_kept(request: &PlanKept) -> Result<KeptPlanning, String> {
    let mut planning: KeptPlanning = api::post("/kept-plannings", request).await?;
    // Read once more when it reads as cancelled: nothing here cancels it, and a planning read the moment its last
    // plan lands can read so before that plan shows.
    let mut again = true;
    // Ten minutes at most: the Service forgets a planning ten minutes after it ends.
    for _ in 0..2_000 {
        if planning.ended && !(planning.cancelled && std::mem::take(&mut again)) {
            return Ok(planning);
        }
        api::sleep(300).await;
        planning = api::get(&format!("/kept-plannings/{}", planning.id)).await?;
    }
    Err(
        "The plans are taking too long to make. Look at the kept files again in a while."
            .to_string(),
    )
}

/// The plan of `kind` doing `op`, `id`, as it now stands.
async fn load_plan(op: KeptOperation, kind: PlaceKind, id: i64) -> Result<KeptPlan, String> {
    let path = kind
        .plan_path(op, id)
        .ok_or("this kind of place's kept files aren't restored here")?;
    Ok(match (op, kind) {
        (KeptOperation::Restore, _) => {
            KeptPlan::from(Restore::from(api::get::<SourceKeptRestore>(&path).await?))
        }
        (KeptOperation::Delete, PlaceKind::LibraryFolder) => {
            KeptPlan::from(Deletion::from(api::get::<KeptDeletion>(&path).await?))
        }
        (KeptOperation::Delete, _) => {
            KeptPlan::from(Deletion::from(api::get::<SourceKeptDeletion>(&path).await?))
        }
    })
}

/// The kept-files view. Without a `place`, Activity's one list of every place's kept files: filtered by place, by what
/// set a file aside and by age, with the space kept per kind of place and in total, and deleting or restoring the files
/// you check, or deleting every file of the place you filter to, as one plan per place, reviewed together while the
/// URL's `deleting` or `restoring` names them, and approved as one job. With a `place`, a link into that list filtered
/// to the place.
#[component]
pub fn KeptFiles(
    #[prop(optional)] place: Option<KeptPlace>,
    /// For a view beside another list on its page: the prefix its URL keys had, such as `kept-3` for `kept-3-deletion`.
    #[prop(optional, into)]
    scope: Option<String>,
) -> impl IntoView {
    match place {
        Some(place) => view! { <PlaceLink place scope /> }.into_any(),
        None => view! { <EveryKept /> }.into_any(),
    }
}

/// A place's kept files as a link into Activity's list, filtered to the place, with how many there are. An old link to
/// the place's own review of a deletion or a restore (`kept-deletion` and `kept-restore`, or `{scope}-…`) goes on to
/// that review in Activity.
#[component]
fn PlaceLink(place: KeptPlace, scope: Option<String>) -> impl IntoView {
    let live = use_live();
    let place = StoredValue::new(place);
    let scope = Some(scope.as_deref().unwrap_or("kept"));
    let (deletion_key, restore_key) = (scoped(scope, "deletion"), scoped(scope, "restore"));
    let query = use_query_map();
    let navigate = use_navigate();
    Effect::new(move || {
        let plan = |key: &str| query.with(|q| q.get(key).and_then(|v| v.parse::<i64>().ok()));
        let old = match (plan(deletion_key), plan(restore_key)) {
            (Some(d), _) => Some(place.with_value(|p| p.deletion_href(d))),
            (None, Some(r)) => Some(place.with_value(|p| p.restore_href(r))),
            (None, None) => None,
        };
        if let Some(href) = old {
            navigate(
                &href,
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        }
    });
    // Only how many files and how large: the link names no plan, so the place's id goes unused.
    let files = LocalResource::new(move || {
        live.settled.track();
        kept_files(place.get_value(), 0)
    });
    let lead = move || match files.get() {
        Some(Ok(rows)) => summary(&rows),
        _ => String::new(),
    };
    let about = place.with_value(about);
    let does = place.with_value(KeptPlace::restore_does);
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
        <Help summary="You review, delete and restore kept files in Activity, with every other place's.">
            <p>{about}</p>
            <p>{format!("Restoring them: {does}")}</p>
            <p>
                "The link opens Activity's kept files showing only this place's. Check the files to delete or \
                restore, and you review the plan before anything changes."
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
    let all_rows =
        Memo::new(move |_| rows.with(|r| r.iter().map(|k| k.0.clone()).collect::<Vec<_>>()));
    let all_places = Memo::new(move |_| all_rows.with(|r| places(r)));

    // Which review is open, by the URL: the plans it names, and what they do.
    let review = Memo::new(move |_| {
        query.with(|q| {
            (q.get(DELETING_KEY).map(|t| (KeptOperation::Delete, t)))
                .or_else(|| q.get(RESTORING_KEY).map(|t| (KeptOperation::Restore, t)))
        })
    });
    // A review's files no plan covers go in its `files`, so the review rebuilds them when you come back to it.
    let open = move |shown: Option<(KeptOperation, String, String)>| {
        let mut changes: Vec<(&'static str, Option<String>)> = vec![
            (DELETING_KEY, None),
            (RESTORING_KEY, None),
            (APPROVAL_KEY, None),
            (FILES_KEY, None),
        ];
        if let Some((op, tokens, files)) = shown {
            changes[usize::from(op == KeptOperation::Restore)].1 = Some(tokens);
            changes[3].1 = (!files.is_empty()).then_some(files);
        }
        changes.extend(LIST_KEYS.iter().map(|k| (*k, None)));
        for key in [DELETING_KEY, RESTORING_KEY] {
            changes.extend(
                ["q", "sort", "kind", "outcome", "row", "sel", "all"]
                    .map(|k| (scoped(Some(key), k), None)),
            );
        }
        edit.run(changes);
    };
    // What planning made no plan for, and the places whose files go back their own way: the URL can't name them, so
    // they're kept here for the review.
    let extra = RwSignal::new(Extra::default());
    let planning = Action::new_local(move |(op, split): &(KeptOperation, Split)| {
        let (op, split) = (*op, split.clone());
        async move {
            let mut refused = split.refused.clone();
            let mut tokens = String::new();
            if !split.picks.is_empty() {
                let planning = plan_kept(&split.request()).await?;
                let (made_tokens, unmade) = made(op, &split.picks, &planning);
                tokens = made_tokens;
                refused.extend(unmade);
            }
            // A review with no plan to name still opens, to say why of each file.
            let tokens = if tokens.is_empty() {
                NO_PLANS.to_string()
            } else {
                tokens
            };
            let files = files_token(&refused, &split.elsewhere);
            extra.set(Extra {
                review: Some((op, tokens.clone())),
                unplanned: refused,
                elsewhere: split.elsewhere,
            });
            open(Some((op, tokens, files)));
            Ok::<(), String>(())
        }
    });
    let plan = move |op: KeptOperation, rows: Vec<KeptRow>| {
        // Exactly the rows checked as you clicked: nothing checked, nothing planned.
        let split = split(op, &rows);
        if !split.is_empty() {
            planning.dispatch_local((op, split));
        }
    };
    let actions = vec![
        ToolAction::checked(
            Glyph::Undo2,
            "Restore…",
            move |chosen: Selected<KeptAnywhere>| {
                plan(
                    KeptOperation::Restore,
                    chosen.rows.into_iter().map(|k| k.0).collect(),
                );
            },
        )
        .refused_when(|rows: &[KeptAnywhere]| {
            restore_refusal(&rows.iter().map(|k| k.0.clone()).collect::<Vec<_>>())
        })
        .held_while(planning.pending().into()),
        ToolAction::checked(
            Glyph::Trash2,
            "Delete…",
            move |chosen: Selected<KeptAnywhere>| {
                plan(
                    KeptOperation::Delete,
                    chosen.rows.into_iter().map(|k| k.0).collect(),
                );
            },
        )
        .held_while(planning.pending().into()),
        ToolAction::page(Glyph::Trash2, "Delete every kept file here…", move || {
            let every = all_rows.with_untracked(|rows| {
                one_place(
                    &filter.get_untracked(),
                    &text.get_untracked(),
                    &places(rows),
                )
                .ok()
                .and_then(|place| deleting_every(&place, rows))
            });
            if let Some(pick) = every {
                let split = Split {
                    picks: vec![pick],
                    ..Split::default()
                };
                planning.dispatch_local((KeptOperation::Delete, split));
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
            <Help summary="Nothing here is deleted or restored until you approve it.">
                <p>
                    "Each place keeps the files it set aside until you approve deleting or restoring them. Check the \
                    files, from any places, and you review one plan for each place, approved together as one job. \
                    To delete every kept file of one place, choose it under Kept in."
                </p>
                <p>
                    "Restoring puts a file back where it was, only while that name is free: a source set's in place \
                    of what the repair wrote, an ingest folder's to be assessed again. A library folder's goes back \
                    through its cleanup, and an additions set's by restoring its addition."
                </p>
            </Help>
            {move || match files.get() {
                None => view! { <Loading what="the kept files" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <ActionPending action=planning status="Planning…">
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
                        let (one, two) = (row.0.clone(), row.0.clone());
                        let restore = match row.0.restore_refusal() {
                            Some(why) => RowAction::unavailable(Glyph::Undo2, format!("Restore: {why}")),
                            None => RowAction::run(Glyph::Undo2, "Restore…", move || {
                                plan(KeptOperation::Restore, vec![one.clone()]);
                            }),
                        };
                        std::iter::once(place_filter_link(&row.0.place))
                            .chain(set_aside_action(&row.0))
                            .chain([
                                restore,
                                RowAction::destructive(Glyph::Trash2, "Delete…", move || {
                                    plan(KeptOperation::Delete, vec![two.clone()]);
                                }),
                            ])
                            .collect()
                    })
                    detail=Callback::new(|row: KeptAnywhere| kept_detail(row.0, true))
                />
            </ActionPending>
        }
        .into_any()
    };
    let back = Callback::new(move |()| {
        extra.set(Default::default());
        open(None);
    });
    let after = Callback::new(move |()| reloaded.update(|n| *n += 1));
    // A review planning opened here shows what planning said of the files it made no plan for. Come back to it, or
    // open its link, and those files are rebuilt from its `files` and the files still kept: a place's reason from
    // planning is gone, and a file restored since is no longer there to hand off.
    let checked = Memo::new(move |_| {
        let files = query.with(|q| q.get(FILES_KEY)).unwrap_or_default();
        all_rows.with(|rows| named_files(&files, rows))
    });
    let shown = Signal::derive(move || {
        let Some((op, tokens)) = review.get() else {
            return Extra::default();
        };
        let ours = extra.with(|e| e.review.as_ref() == Some(&(op, tokens.clone())));
        if ours {
            return extra.get();
        }
        let (unplanned, elsewhere) = checked.with(|rows| unnamed(op, rows));
        Extra {
            review: Some((op, tokens)),
            unplanned,
            elsewhere,
        }
    });
    // Activity's row for a kept files job links to its `approval` alone: its report names the plans to review.
    let rebuilt = LocalResource::new(move || {
        let job = query.with(|q| {
            (q.get(DELETING_KEY).is_none() && q.get(RESTORING_KEY).is_none())
                .then(|| q.get(APPROVAL_KEY).and_then(|v| v.parse::<i64>().ok()))
                .flatten()
        });
        async move {
            match job {
                Some(id) => Some(api::get::<KeptApproval>(&format!("/kept-approvals/{id}")).await),
                None => None,
            }
        }
    });
    Effect::new(move || {
        if let Some(Some(Ok(report))) = rebuilt.get()
            && let Some((op, tokens)) = reviewed(&report)
        {
            edit.run(vec![(review_key(op), Some(tokens))]);
        }
    });
    let unrebuilt = move || match rebuilt.get() {
        Some(Some(Err(message))) => Some(view! {
            <Problem message=format!("Couldn't open the results of that job: {message}") />
        }),
        _ => None,
    };
    move || match review.get() {
        Some((op, tokens)) => view! { <PlansReview op tokens extra=shown after back /> }.into_any(),
        None => view! {
            {unrebuilt}
            {list()}
        }
        .into_any(),
    }
}

/// The URL's `deleting` or `restoring` when planning made no plan: the review still opens, to say why of each file.
const NO_PLANS: &str = "none";

/// What planning made no plan for, and the places whose files go back their own way, for the review it opened: the
/// URL can't name them.
#[derive(Debug, Clone, Default)]
struct Extra {
    review: Option<(KeptOperation, String)>,
    unplanned: Vec<PlacePlan>,
    elsewhere: Vec<Elsewhere>,
}

/// A kept file a review across places covers: under its place, with its plan.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PlacedItem(PlacedFile);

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
    type Kind = KeptFileKind;
    fn part(col: PlacedCol) -> PlanPart {
        match col {
            PlacedCol::Kind => PlanPart::Kind,
            PlacedCol::Place | PlacedCol::Plan | PlacedCol::Name => PlanPart::Change,
            PlacedCol::Size => PlanPart::Fact,
            PlacedCol::Outcome => PlanPart::Outcome,
        }
    }

    fn kind(&self) -> KeptFileKind {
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
                .hint("What its place's plan does with the file, or did"),
            PlacedCol::Place => Column::new("place", "Kept in", Width::Flex { min: 8.0, share: 2 })
                .sortable()
                .hint("The place it is kept in, whose own plan covers it"),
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
            PlacedCol::Plan => self
                .0
                .plan
                .map(|p| format!("#{p}"))
                .unwrap_or_default()
                .into_any(),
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
    let PlacedFile { place, plan, row } = item.0;
    let restoring = matches!(row.kind, KeptFileKind::Restore(_));
    let (href, label, does) = (place.href(), place.label(), place.restore_does());
    view! {
        <dl class="facts">
            <dt>"Kept in"</dt>
            <dd>
                <A href=href>{label}</A>
            </dd>
            {plan.map(|plan| view! {
                <dt>"Plan"</dt>
                <dd class="data">{format!("#{plan}")}</dd>
            })}
            <dt>"Does"</dt>
            <dd>
                <StatusBadge status=row.kind />
            </dd>
            {row.detail.clone().map(|d| view! {
                <dt>"Why"</dt>
                <dd>{d}</dd>
            })}
            {restoring.then(|| view! {
                <dt>"Restoring"</dt>
                <dd>{does}</dd>
                <dt>"Goes back to"</dt>
                <dd>
                    <code class="path">{row.name.clone()}</code>
                </dd>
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

/// "Library folder play: atari": a place's label to lead its line.
fn capitalised(text: String) -> String {
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect::<String>())
        .unwrap_or_default()
}

/// A place whose files go back their own way, in the review: what that does, and where you do it.
#[component]
fn ElsewhereLine(elsewhere: Elsewhere) -> impl IntoView {
    let go = navigator();
    let problem = RwSignal::new(None::<String>);
    let head = capitalised(elsewhere.place.label());
    let line = elsewhere.line();
    let cleanup = elsewhere.cleanup().map(|(folder, body)| {
        let body = StoredValue::new(body);
        let planning = Action::new_local(move |_: &()| async move {
            let planned =
                api::post::<_, Plan>(&format!("/libraries/{folder}/cleanups"), &body.get_value())
                    .await;
            match planned {
                Ok(plan) => {
                    problem.set(None);
                    go.run(plan_href(folder, plan.id));
                }
                Err(message) => problem.set(Some(message)),
            }
        });
        view! {
            " "
            <button
                type="button"
                disabled=move || planning.pending().get()
                on:click=move |_| {
                    planning.dispatch_local(());
                }
            >
                "Plan the cleanup"
            </button>
        }
    });
    let additions = elsewhere
        .additions()
        .into_iter()
        .map(|id| {
            let by = SetAsideBy::Retired(id);
            view! {
                " "
                <A href=by.href()>{format!("Open addition #{id}")}</A>
            }
        })
        .collect_view();
    view! {
        <li>
            <strong>{head}</strong>
            ": "
            {line}
            {cleanup}
            {additions}
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </li>
    }
}

/// Deleting or restoring kept files of several places: one plan per place, named by the URL's `deleting` or
/// `restoring`, in the plan shape. It says what each place's plan does (for a restore, what restoring does there),
/// each file refused with why, and what can't be undone; approving starts one job that approves each place's plan in
/// turn, which you follow and can cancel, its job in the URL's `approval`; then each file's outcome shows under its
/// place.
#[component]
fn PlansReview(
    op: KeptOperation,
    tokens: String,
    /// What planning made no plan for, and the places whose files go back their own way, which the URL's plans don't
    /// name.
    extra: Signal<Extra>,
    after: Callback<()>,
    back: Callback<()>,
) -> impl IntoView {
    let live = use_live();
    let query = use_query_map();
    let edit = use_query_edit();
    let job =
        Memo::new(move |_| query.with(|q| q.get(APPROVAL_KEY).and_then(|v| v.parse::<i64>().ok())));
    // The job's state: each change reads the plans and the job's report again. Not each file it settles, which its
    // meter shows: a large job settles thousands.
    let stage = Memo::new(move |_| {
        job.get()
            .and_then(|id| live.book.with(|b| b.get(id).map(|l| l.job.state)))
    });
    let named = StoredValue::new(parse_plans(&tokens));
    let loaded = LocalResource::new(move || {
        live.settled.track();
        stage.track();
        let job = job.get();
        async move {
            // A library folder is named by its root and path, from the folder inventory: two roots may hold one path,
            // and its kept files may all be gone.
            let paths: BTreeMap<i64, String> = api::get::<Vec<LibraryFolder>>("/libraries")
                .await
                .map(|folders| folders.iter().map(|f| (f.id, location(f))).collect())
                .unwrap_or_default();
            let mut parts = Vec::new();
            for (kind, id) in named.get_value() {
                // One plan failing to load leaves the others to review and approve.
                parts.push(match load_plan(op, kind, id).await {
                    Ok(plan) => PlacePlan::loaded(kind, plan, |id| paths.get(&id).cloned()),
                    Err(why) => PlacePlan::unloaded(op, kind, id, why),
                });
            }
            let report = match job {
                Some(id) => {
                    let ended = api::get::<Job>(&format!("/jobs/{id}"))
                        .await?
                        .state
                        .is_final();
                    Some((
                        api::get::<KeptApproval>(&format!("/kept-approvals/{id}")).await?,
                        ended,
                    ))
                }
                None => None,
            };
            Ok::<_, String>((parts, report))
        }
    });
    let latest = Memo::new(move |prev: Option<&Option<_>>| match loaded.get() {
        Some(Ok(parts)) => Some(parts),
        _ => prev.cloned().flatten(),
    });
    let plans = Memo::new(move |_| {
        let (mut parts, report) = latest.get().unwrap_or_default();
        let Extra {
            unplanned,
            elsewhere,
            ..
        } = extra.get();
        parts.extend(unplanned);
        let mut plans = KeptPlans {
            op,
            places: parts,
            elsewhere,
        };
        if let Some((report, ended)) = report {
            plans.reported(&report, ended);
        }
        plans
    });
    let started = RwSignal::new(None::<Job>);
    let approving = Action::new_local(move |request: &ApproveKept| {
        let request = request.clone();
        async move {
            let job: Job = api::post("/kept-approvals", &request).await?;
            started.set(Some(job.clone()));
            edit.run(vec![(APPROVAL_KEY, Some(job.id.to_string()))]);
            after.run(());
            Ok::<(), String>(())
        }
    });
    let rows = last_good_rows::<_, String>(move || {
        Some(Ok(
            plans.with(|a| a.rows().into_iter().map(PlacedItem).collect())
        ))
    });
    let summary = Signal::derive(move || plans.with(KeptPlans::summary));
    let title = Signal::derive(move || plans.with(KeptPlans::title));
    let blockers = Signal::derive(move || {
        if latest.with(Option::is_some) && job.get().is_none() {
            plans.with(KeptPlans::blockers)
        } else {
            Vec::new()
        }
    });
    let places = move || {
        plans.with(|a| {
            let planned = a.places.iter().map(|p| {
                let head = capitalised(p.place.label());
                let line = p.line();
                let recovery = (p.plan.as_ref())
                    .and_then(|d| d.recovery_error.clone())
                    .map(|message| view! { <Problem message live=Live::Off /> });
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
                            {recovery}
                        </li>
                    }
                    .into_any(),
                }
            });
            let elsewhere = (a.elsewhere.iter().cloned())
                .map(|elsewhere| view! { <ElsewhereLine elsewhere /> }.into_any());
            planned.chain(elsewhere).collect_view()
        })
    };
    let note = match op {
        KeptOperation::Delete => "A deleted kept file is gone for good: nothing can bring it back.",
        KeptOperation::Restore => {
            "Nothing is overwritten: a file goes back only while its name is free, and one that can't stays kept."
        }
    };
    let approve = move || {
        let request = plans.with(KeptPlans::to_approve);
        let bar = (job.get().is_none() && !request.plans.is_empty()).then(|| {
            let request = StoredValue::new(request);
            view! {
                <ApproveBar
                    label=plans.with(KeptPlans::approve_label)
                    approval=Approval {
                        blocked: false,
                        ..Approval::default()
                    }
                    on_approve=Callback::new(move |()| {
                        approving.dispatch_local(request.get_value());
                    })
                    busy=approving.pending()
                    note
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
    let job_outcome = move || {
        job.get()
            .map(|id| match started.get_untracked().filter(|j| j.id == id) {
                Some(seed) => {
                    view! { <JobOutcome job=id seed cancel=true cancel_label=cancel_label(op) /> }
                        .into_any()
                }
                None => view! { <JobOutcome job=id cancel=true cancel_label=cancel_label(op) /> }
                    .into_any(),
            })
    };
    let help = move || {
        view! {
            <p>
                "Each place keeps its own plan, with its own approval: approving here starts one job that approves \
                each in turn, a place that refuses saying why without stopping the others. Each plan binds its files \
                as they read when it was made: a file changes only while it still reads so. One that changed since is \
                left kept, and its row says why."
            </p>
            <p>
                "Cancelling the job stops it between files: what it did stays done, and every file it hadn't reached \
                stays kept."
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
                view! { <Loading what="the plans" /> }.into_any()
            }
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ => ().into_any(),
        }}
        <PlanReview
            id=review_key(op)
            label=match op {
                KeptOperation::Delete => "Deleting kept files",
                KeptOperation::Restore => "Restoring kept files",
            }
            rows
            empty="The plans cover no files."
            placeholder="Filter by file, place or outcome"
            detail=Callback::new(placed_detail)
            summary
            blockers
            approve=move || view! {
                <ActionPending action=approving status="Starting the job…">
                    // In Approve's place once approved, mounted once per job, outside what reloads with the plans,
                    // so it sees the job end.
                    {job_outcome}
                    {approve}
                </ActionPending>
            }
            help=help
            scope=review_key(op)
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_deletion_or_restore_reads_kind_place_change_size_outcome() {
        assert!(plan::columns_in_order::<PlacedItem>());
    }
}
