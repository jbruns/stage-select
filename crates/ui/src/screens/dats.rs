//! The DATs screen: one page with two views, kept in the URL's `tab`. Revisions lists each DAT with its revisions,
//! where fetching it stands and its cue packs, then what each provider fetches that is no DAT you have; Cue packs lists
//! every cue pack and each DAT that needs one. Both are managed lists: deleting DAT Revisions and removing cue packs
//! open a review (`parts::review`) of exactly the rows you checked, and only then does the Service act on each.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::sync::Arc;

use leptos::html::Form;
use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::use_query_map;
use stage_select_api::fetch::FetchProvider;
use stage_select_api::support::SupportFileImport;
use stage_select_api::{
    AuditSummary, CuePackImport, CuePackRecord, Dat, DatRevisionRecord, DeletedDatRevision,
    DeletionBlocker, DeletionBlockerKind, ImportOutcome, ImportedDatRevision, RemovedCuePack,
    SourceSetRecord,
};

use super::fetching::{Fetching, fetch_actions, fetch_detail};
use crate::api;
use crate::app::Loading;
use crate::dats_model::{
    self as model, CueRow, DAT, DatItem, DatRow, DatsTab, Deleting, DeletionItem, REVISION, UsedBy,
    cue_packs_href, deletion, deletion_refused, needed_sheets, origin_label, removal,
    removal_consequences, removal_refused, sentence, sheets,
};
use crate::events::use_live;
use crate::model::{imported_message, revision_label, revision_named, when};
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, LegendStrip, present, present_looks};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Message, MessageKind, Problem};
use crate::parts::overlay::Drawer;
use crate::parts::pending::ActionPending;
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::plan_model::kind_counts;
use crate::parts::review::direct_review;
use crate::parts::review_model::DirectError;
use crate::parts::status::{CuePackStatus, FetchState, Status, StatusBadge, StatusIcon};
use crate::parts::tabs::{Tab, Tabs, use_tab};
use crate::parts::url_state::use_query_edit;

const NOT_GIVEN: &str = "Not given";

/// Its DAT Provider, or "Unknown": never its author or format.
fn provider_label(r: &DatRevisionRecord) -> &str {
    r.provider.as_deref().unwrap_or("Unknown")
}

/// A header claim the DAT may leave empty.
fn given(text: &str) -> &str {
    if text.is_empty() { NOT_GIVEN } else { text }
}

/// A header claim the DAT may leave out.
fn given_or(text: Option<&str>) -> &str {
    given(text.unwrap_or_default())
}

/// A revision as its Newest revision cell says it: its version, a MAME build by its version alone, else its date.
fn version_or_date(r: &DatRevisionRecord) -> &str {
    match r.shown_version() {
        "" => given_or(r.date.as_deref()),
        version => version,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatCol {
    Name,
    Provider,
    Newest,
    Revisions,
    SourceSets,
    Cue,
    Fetching,
}

impl DatRow {
    /// Its name: the DAT's, or what a provider fetches.
    fn name(&self) -> String {
        match self {
            DatRow::Dat(item) => item.dat.name.clone(),
            DatRow::Fetch(f) => f.what().to_string(),
        }
    }

    fn provider(&self) -> String {
        match self {
            DatRow::Dat(item) => item.newest().map_or("Unknown", provider_label).to_string(),
            DatRow::Fetch(f) => f.provider.name().to_string(),
        }
    }

    fn newest_text(&self) -> String {
        self.item()
            .and_then(DatItem::newest)
            .map(|r| version_or_date(r).to_string())
            .unwrap_or_default()
    }

    fn revision_count(&self) -> usize {
        self.item().map_or(0, |i| i.dat.revisions.len())
    }

    fn set_count(&self) -> usize {
        match self {
            DatRow::Dat(item) => item.source_sets.len(),
            DatRow::Fetch(f) => f.source_sets().len(),
        }
    }

    fn cue(&self) -> Option<CuePackStatus> {
        self.item().and_then(DatItem::cue)
    }

    fn fetch_state(&self) -> Option<FetchState> {
        self.fetch().map(|f| f.state())
    }
}

impl ListRow for DatRow {
    type Col = DatCol;
    const COLUMNS: &'static [DatCol] = &[
        DatCol::Name,
        DatCol::Provider,
        DatCol::Newest,
        DatCol::Revisions,
        DatCol::SourceSets,
        DatCol::Cue,
        DatCol::Fetching,
    ];

    fn column(col: DatCol) -> Column {
        match col {
            DatCol::Name => Column::new(
                "name",
                "DAT",
                Width::Flex {
                    min: 11.0,
                    share: 3,
                },
            )
            .sortable()
            .hint("The name the DAT gives itself, or what a provider fetches"),
            DatCol::Provider => {
                Column::new("provider", "Provider", Width::Flex { min: 5.5, share: 1 })
                    .sortable()
                    .hint("Who publishes the DAT, when its header shows it")
            }
            DatCol::Newest => Column::new("newest", "Newest", Width::Flex { min: 7.0, share: 1 })
                .sortable()
                .hint("Its newest revision's version, or its date when it has none"),
            DatCol::Revisions => Column::new("revisions", "Revisions", Width::Fixed(5.5))
                .sortable()
                .numeric()
                .hint("How many revisions of it the store has"),
            DatCol::SourceSets => Column::new("source-sets", "Source sets", Width::Fixed(6.5))
                .sortable()
                .numeric()
                .hint("How many source sets use it"),
            DatCol::Cue => Column::new("cue", "Cue pack", Width::Fixed(4.5))
                .sortable()
                .hint("Whether it needs a cue pack, or has one whose file is kept"),
            DatCol::Fetching => Column::new("fetching", "Fetching", Width::Fixed(4.5))
                .sortable()
                .hint("Where fetching it stands"),
        }
    }

    fn key(&self) -> String {
        DatRow::key(self)
    }

    fn title(&self) -> String {
        match self {
            DatRow::Dat(item) => item.dat.name.clone(),
            DatRow::Fetch(f) => format!("{}: {}", f.provider.name(), f.what()),
        }
    }

    fn search(&self) -> String {
        match self {
            DatRow::Dat(item) => {
                let revisions: Vec<String> = (item.dat.revisions.iter())
                    .map(|r| format!("{} {}", r.version, r.file))
                    .collect();
                format!(
                    "{} {} {} {}",
                    item.dat.name,
                    self.provider(),
                    revisions.join(" "),
                    item.source_sets.join(" ")
                )
            }
            DatRow::Fetch(f) => format!(
                "{} {} {} {}",
                f.provider.name(),
                f.what(),
                f.fetches(),
                f.source_sets().join(" ")
            ),
        }
    }

    fn cell(&self, col: DatCol) -> AnyView {
        match col {
            DatCol::Name => view! { <Clip text=self.name() /> }.into_any(),
            DatCol::Provider => view! { <Clip text=self.provider() /> }.into_any(),
            DatCol::Newest => view! { <Clip text=self.newest_text() /> }.into_any(),
            DatCol::Revisions => match self {
                DatRow::Dat(_) => self.revision_count().to_string().into_any(),
                DatRow::Fetch(_) => ().into_any(),
            },
            DatCol::SourceSets => self.set_count().to_string().into_any(),
            DatCol::Cue => self
                .cue()
                .map(|status| view! { <StatusIcon status tab_stop=false /> })
                .into_any(),
            DatCol::Fetching => self
                .fetch_state()
                .map(|status| view! { <StatusIcon status tab_stop=false /> })
                .into_any(),
        }
    }

    fn compare(&self, other: &Self, col: DatCol) -> Ordering {
        match col {
            DatCol::Name => self.name().cmp(&other.name()),
            DatCol::Provider => self.provider().cmp(&other.provider()),
            DatCol::Newest => self.newest_text().cmp(&other.newest_text()),
            DatCol::Revisions => self.revision_count().cmp(&other.revision_count()),
            DatCol::SourceSets => self.set_count().cmp(&other.set_count()),
            DatCol::Cue => (self.cue().map(Status::rank)).cmp(&other.cue().map(Status::rank)),
            DatCol::Fetching => {
                (self.fetch_state().map(Status::rank)).cmp(&other.fetch_state().map(Status::rank))
            }
        }
    }
}

/// What the Revisions list reads besides fetching: every DAT, the Source Sets and their DATs, the cue packs, and the
/// Audits of every Source Set's history by the revision each used.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DatBase {
    dats: Vec<Dat>,
    sets: Vec<(String, String)>,
    packs: Vec<CuePackRecord>,
    used_by: BTreeMap<String, Vec<UsedBy>>,
}

async fn dat_base() -> Result<DatBase, String> {
    let dats: Vec<Dat> = api::get("/dats").await?;
    let sets: Vec<SourceSetRecord> = api::get("/source-sets").await?;
    let packs: Vec<CuePackRecord> = api::get("/cue-packs").await?;
    let mut used_by: BTreeMap<String, Vec<UsedBy>> = BTreeMap::new();
    for set in &sets {
        let history: Vec<AuditSummary> =
            api::get(&format!("/source-sets/{}/history", api::segment(&set.name))).await?;
        for audit in history {
            used_by
                .entry(audit.dat_revision_sha256)
                .or_default()
                .push(UsedBy {
                    audit: audit.id,
                    source_set: audit.source_set,
                    pruned: audit.pruned,
                });
        }
    }
    Ok(DatBase {
        dats,
        sets: sets.into_iter().map(|s| (s.name, s.dat)).collect(),
        packs,
        used_by,
    })
}

/// Downloads `r`'s kept file, `what` naming it ("its newest revision, 2"), or says it can't because the file is no
/// longer kept.
fn download_action(r: &DatRevisionRecord, what: &str) -> RowAction {
    if r.blob_present {
        RowAction::download(
            Glyph::Download,
            format!("Download {what}"),
            api::url(&format!("/dat-revisions/{}/file", r.sha256)),
        )
    } else {
        RowAction::unavailable(
            Glyph::Download,
            format!("Can't download {what}: its file was deleted"),
        )
    }
}

/// A deletion of `deleting` from `row` alone: a destructive action that opens its review, or, when it would delete
/// nothing, an action that can't be taken and says why.
fn deletion_action(
    row: &DatRow,
    deleting: Deleting,
    ask: Callback<(Deleting, Vec<DatRow>)>,
) -> RowAction {
    let label = deleting.label();
    let rows = vec![row.clone()];
    match deletion_refused(&deleting, &rows) {
        Some(why) => RowAction::unavailable(Glyph::Trash2, deleting.refused(&why)),
        None => RowAction::destructive(Glyph::Trash2, label, move || {
            ask.run((deleting.clone(), rows.clone()))
        }),
    }
}

/// The actions on a Revisions row: download a DAT's newest revision, fetch from its provider now, open its latest
/// audit, then delete its older revisions or the whole DAT, each opening a review; or, for what a provider fetches
/// that is no DAT, fetching now.
fn dat_actions(
    row: &DatRow,
    fetch: Action<String, Result<stage_select_api::fetch::FetchStatus, String>>,
    ask: Callback<(Deleting, Vec<DatRow>)>,
) -> Vec<RowAction> {
    let DatRow::Dat(item) = row else {
        return row
            .fetch()
            .map(|f| fetch_actions(f, fetch))
            .unwrap_or_default();
    };
    let mut actions = Vec::new();
    if let Some(newest) = item.newest() {
        actions.push(download_action(
            newest,
            &format!("its newest revision, {}", version_or_date(newest)),
        ));
        if let Some(latest) = item.audits_of(&newest.sha256).first() {
            actions.push(RowAction::go(
                Glyph::ClipboardList,
                format!("Open its latest audit, #{}", latest.audit),
                format!("/audits/{}", latest.audit),
            ));
        }
    }
    if let Some(f) = &item.fetch {
        actions.extend(fetch_actions(f, fetch));
    }
    actions.push(deletion_action(row, Deleting::Older, ask));
    actions.push(deletion_action(row, Deleting::Whole, ask));
    actions
}

/// The list's state in the URL (filter text, sort, open and checked rows, its counts' filter `filter`, and a review's
/// own), cleared as a review opens or closes, so the review shows every row it covers and the list starts afresh.
fn fresh_list(edit: Callback<Vec<(&'static str, Option<String>)>>, filter: &'static str) {
    edit.run(
        [
            "q", "sort", "row", "sel", "all", "kind", "outcome", REVISION, filter,
        ]
        .into_iter()
        .map(|k| (k, None))
        .collect(),
    );
}

/// The DATs screen: its two views, Revisions and Cue packs, in the URL's `tab`. Fetching lives with the page, so a
/// fetch's pending status outlives a change of view, and what a fetch brings reloads both.
#[component]
pub fn DatRevisions() -> impl IntoView {
    let live = use_live();
    let changed = RwSignal::new(0u32);
    let cues = LocalResource::new(move || {
        live.settled.track();
        changed.track();
        cue_rows()
    });
    let fetching = Fetching::new(changed);
    let url_tab = use_tab();
    let open = Memo::new(move |_| DatsTab::parse(url_tab.current().as_deref()));
    let tabs = Signal::derive(move || {
        let needed = cues
            .get()
            .and_then(Result::ok)
            .is_some_and(|rows| rows.iter().any(|r| r.status() == CuePackStatus::Needed))
            .then_some(CuePackStatus::Needed);
        DatsTab::ALL
            .into_iter()
            .map(|t| {
                let status = (t == DatsTab::CuePacks).then_some(needed).flatten();
                Tab::new(url_tab.href(t.key()), t.label(), t == open.get()).status(status)
            })
            .collect::<Vec<_>>()
    });
    view! {
        <h1>"DATs"</h1>
        <Tabs label="DATs" tabs />
        {move || match open.get() {
            DatsTab::Revisions => view! { <RevisionsView fetching changed /> }.into_any(),
            DatsTab::CuePacks => view! { <CuePacksView rows=cues changed /> }.into_any(),
        }}
    }
}

/// Every DAT, with its revisions, where fetching it stands and its cue packs, then what each provider fetches that is
/// no DAT you have, with a strip of counts by fetching state that filters the list. Its rows' and bar's deletions open
/// a review in the list's place; going back bumps `changed`, which reloads both views.
#[component]
fn RevisionsView(fetching: Fetching, changed: RwSignal<u32>) -> impl IntoView {
    let live = use_live();
    let Fetching { fetch, status } = fetching;
    let base = LocalResource::new(move || {
        live.settled.track();
        changed.track();
        dat_base()
    });
    let rows = last_good_rows(move || {
        let fetched = status.get().and_then(Result::ok);
        base.get().map(|r| {
            r.map(|b| model::dat_rows(b.dats, &b.sets, &b.packs, b.used_by, fetched.as_ref()))
        })
    });
    let (only, show_only) = use_status_filter::<FetchState>("state");
    let counts = Signal::derive(move || {
        rows.with(|r| kind_counts(r.iter().filter_map(DatRow::fetch_state)))
    });
    let looks = Signal::derive(move || {
        rows.with(|r| {
            let mut looks = present_looks(r.iter().filter_map(DatRow::cue));
            looks.extend(present_looks(r.iter().filter_map(DatRow::fetch_state)));
            looks
        })
    });
    let keep = Signal::derive(move || -> Keep<DatRow> {
        only.get().map(|state| {
            let keep: Arc<dyn Fn(&DatRow) -> bool + Send + Sync> =
                Arc::new(move |r: &DatRow| r.fetch_state() == Some(state));
            keep
        })
    });
    let importing = RwSignal::new(false);
    let importing_support = RwSignal::new(false);
    let reviewing = RwSignal::new(None::<(Deleting, Vec<DatRow>)>);
    let edit = use_query_edit();
    let ask = Callback::new(move |asked: (Deleting, Vec<DatRow>)| {
        // Exactly the rows you checked, or the one you acted on: nothing else is reviewed.
        if !asked.1.is_empty() {
            fresh_list(edit, "state");
            reviewing.set(Some(asked));
        }
    });
    // A link to a DAT revision names it by its SHA-256 (`?row=<sha256>`): open its DAT's row, showing that revision.
    let query = use_query_map();
    Effect::new(move |_| {
        let Some(key) = query.with(|q| q.get("row")) else {
            return;
        };
        if let Some((dat, sha256)) = rows.with(|r| model::resolve_row(r, &key)) {
            edit.run(vec![("row", Some(dat)), (REVISION, Some(sha256))]);
        }
    });
    let shown = Signal::derive(move || query.with(|q| q.get(REVISION)));
    let bump = Callback::new(move |_: ()| changed.update(|n| *n += 1));
    let back = Callback::new(move |()| {
        fresh_list(edit, "state");
        reviewing.set(None);
        changed.update(|n| *n += 1);
    });
    let mut actions = vec![
        ToolAction::page(Glyph::Upload, "Import a DAT", move || importing.set(true)),
        ToolAction::page(Glyph::Upload, "Import a support file", move || {
            importing_support.set(true)
        }),
    ];
    actions.extend(FetchProvider::ALL.into_iter().map(|provider| {
        let why = Signal::derive(move || {
            if fetch.pending().get() {
                return Some("a fetch is under way".to_string());
            }
            rows.with(|r| {
                match r
                    .iter()
                    .filter_map(DatRow::fetch)
                    .find(|f| f.provider.provider == provider)
                {
                    Some(f) => f.fetch_now().err(),
                    None => Some("where fetching stands hasn't loaded".to_string()),
                }
            })
        });
        ToolAction::page(
            Glyph::RefreshCw,
            format!("Fetch from {} now", provider.dat_provider()),
            move || {
                if why.get_untracked().is_none() {
                    fetch.dispatch_local(provider.as_str().to_string());
                }
            },
        )
        .refused_when(move |_| why.get())
    }));
    for deleting in [Deleting::Older, Deleting::Whole] {
        let refusing = deleting.clone();
        actions.push(
            ToolAction::checked(
                Glyph::Trash2,
                deleting.label(),
                move |chosen: Selected<DatRow>| ask.run((deleting.clone(), chosen.rows)),
            )
            .refused_when(move |rows| deletion_refused(&refusing, rows)),
        );
    }
    let actions = StoredValue::new(actions);

    let list = move || {
        view! {
            <KindCounts counts active=only on_filter=show_only label="DATs by fetching state" />
            {move || match base.get() {
                None => view! { <Loading what="the DATs" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            {move || match status.get() {
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                _ => ().into_any(),
            }}
            <ActionPending action=fetch status="Fetching…".to_string()>
                <List
                    id="dats"
                    label="DATs"
                    rows
                    empty="No DATs yet. Choose Import a DAT to add one."
                    placeholder="Filter by DAT, provider, version, file or source set"
                    checks="DATs"
                    actions=actions.get_value()
                    row_actions=Callback::new(move |row: DatRow| dat_actions(&row, fetch, ask))
                    detail=Callback::new(move |row: DatRow| dat_detail(row, shown.get_untracked(), fetch, ask))
                    keep
                    legend=move || view! { <LegendStrip looks list="dats" /> }
                />
            </ActionPending>
            <Help summary="Each import of a DAT file is a DAT revision. Fetching from Redump and MAME is turned on under Settings, then Fetching DATs.">
                <p>
                    "Each DAT shows its newest revision; open it to see every revision, newest first, with what its \
                     header says. When the header doesn't show who publishes the DAT, its provider is unknown."
                </p>
                <p>
                    "Delete older revisions keeps each checked DAT's newest revision; Delete the DAT deletes every \
                     revision, and the DAT leaves this list. Both show what goes and what is refused, and why, before \
                     you approve. A source set using a DAT keeps every revision of it, and an audit that isn't pruned \
                     keeps the revision it used."
                </p>
                <p>
                    "Turn fetching from each provider on or off under "
                    <A href=super::fetching::FETCHING_SETTING>"Settings, then Fetching DATs"</A>
                    ". Choose what is fetched by following a source set's DAT on its page, under "
                    <A href=super::fetching::FOLLOWING>"Systems"</A> "."
                </p>
                <p>
                    "For the systems your source sets follow, the service can fetch newer DAT revisions from Redump and from MAME's releases, and Redump's cue and SBI packs. Each provider is off until you turn it on. Each system is fetched at most once a day, even when you fetch by hand. A fetch that fails keeps the last good DAT revision. A newer DAT revision makes the following source sets stale; fetching never starts an audit."
                </p>
                <p>
                    "With MAME on, the service also fetches catver.ini, languages.ini and bestgames.ini from progetto-SNAPS, for selecting arcade machines: when a source set first has a MAME ListXML DAT revision, and whenever a newer one arrives. A fetch that fails keeps the last good files. You can also import them yourself with Import a support file, or drop them into an ingest folder."
                </p>
                <p>
                    "No-Intro DATs are never fetched: download them yourself and drop them into an ingest folder, or import them here."
                </p>
            </Help>
        }
        .into_any()
    };
    view! {
        {move || match reviewing.get() {
            Some((deleting, rows)) => deletion_review(deleting, rows, back).into_any(),
            None => list(),
        }}
        <Drawer open=importing title="Import a DAT">
            <Upload on_done=bump />
        </Drawer>
        <Drawer open=importing_support title="Import a MAME support file">
            <SupportFileUpload />
        </Drawer>
    }
}

/// A row of a deletion's review: a DAT Revision, or a checked row it deletes nothing of.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeletionRow(DeletionItem);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeletionCol {
    Name,
}

impl ListRow for DeletionRow {
    type Col = DeletionCol;
    const COLUMNS: &'static [DeletionCol] = &[DeletionCol::Name];

    fn column(_: DeletionCol) -> Column {
        Column::new(
            "name",
            "Name",
            Width::Flex {
                min: 12.0,
                share: 3,
            },
        )
        .sortable()
    }

    fn key(&self) -> String {
        self.0.key.clone()
    }

    fn title(&self) -> String {
        self.0.title.clone()
    }

    fn search(&self) -> String {
        format!("{} {}", self.0.title, self.0.dat)
    }

    fn cell(&self, _: DeletionCol) -> AnyView {
        view! { <Clip text=self.0.title.clone() /> }.into_any()
    }

    fn compare(&self, other: &Self, _: DeletionCol) -> Ordering {
        self.0.title.cmp(&other.0.title)
    }
}

/// What a deletion's review says of one revision, under whether it goes ahead and why not.
fn deletion_detail(row: DeletionRow) -> AnyView {
    let Some(r) = row.0.revision else {
        return ().into_any();
    };
    view! {
        <dl class="facts">
            <dt>"DAT"</dt>
            <dd>{r.dat.clone()}</dd>
            <dt>"File"</dt>
            <dd>
                <code class="path">{r.file.clone()}</code>
            </dd>
            <dt>"Imported"</dt>
            <dd>{when(&r.imported_at)}</dd>
            <dt>"File kept"</dt>
            <dd>{if r.blob_present { "Kept in the store" } else { "Already deleted from the store" }}</dd>
        </dl>
    }
    .into_any()
}

/// The review of `deleting` over `rows`: each revision it deletes or refuses to, and why, then on approval
/// `DELETE /dat-revisions/{sha256}` for each that goes ahead, one after another, each row then showing its outcome.
fn deletion_review(deleting: Deleting, rows: Vec<DatRow>, back: Callback<()>) -> impl IntoView {
    let (review, items) = deletion(&deleting, &rows);
    direct_review(
        "dat-deletion",
        deleting.title().to_string(),
        review,
        items.into_iter().map(DeletionRow).collect(),
        Callback::new(deletion_detail),
        |row: DeletionRow| async move {
            match row.0.revision {
                Some(r) => api::delete_refusable::<DeletedDatRevision>(&format!(
                    "/dat-revisions/{}",
                    r.sha256
                ))
                .await
                .map(drop),
                // A row with no revision is refused in the review, so it is never acted on.
                None => Err(DirectError::Refused(model::NOTHING_TO_DELETE.to_string())),
            }
        },
        Some(
            "A deleted DAT revision is gone from the store. Importing the same file again adds it back; no game file is touched."
                .to_string(),
        ),
        back,
        Some(ViewFn::from(|| {
            view! {
                <Help summary="Deleting a DAT's last revision takes the DAT off the list.">
                    <p>
                        "Each revision is deleted on its own, oldest first, and the store deletes its copy of the DAT \
                         file. One the service refuses as you approve, because something came to depend on it, stays \
                         as it is and says why."
                    </p>
                </Help>
            }
        })),
    )
}

/// The open Revisions row: a DAT's facts, where fetching it stands, and each revision, newest first, with what its
/// header says, the audits that use it, whether you can delete it, and its download and delete; or where a provider's
/// fetching of something that is no DAT stands.
fn dat_detail(
    row: DatRow,
    shown: Option<String>,
    fetch: Action<String, Result<stage_select_api::fetch::FetchStatus, String>>,
    ask: Callback<(Deleting, Vec<DatRow>)>,
) -> AnyView {
    let item = match &row {
        DatRow::Fetch(f) => return fetch_detail(f.clone(), fetch),
        DatRow::Dat(item) => item.as_ref().clone(),
    };
    let fetching = item.fetch.clone().map(|f| {
        view! {
            <h3>"Fetching"</h3>
            {fetch_detail(f, fetch)}
        }
    });
    let kept = item.cue_packs.iter().filter(|p| p.blob_present).count();
    let cue_text = match (item.cue_packs.len(), kept) {
        (0, _) => "None for this DAT".to_string(),
        (n, k) => format!("{n} for this DAT, {k} with its file kept"),
    };
    let format = item
        .newest()
        .map_or(String::new(), |r| r.format.label().to_string());
    let revisions = item
        .newest_first()
        .map(|r| revision_section(&item, r, shown.as_deref() == Some(&r.sha256), &row, ask))
        .collect_view();
    // The revision a link named may be far down a DAT of many: bring it into view once it is drawn.
    if let Some(sha256) = shown.filter(|s| item.dat.revisions.iter().any(|r| &r.sha256 == s)) {
        request_animation_frame(move || {
            if let Some(element) = document().get_element_by_id(&revision_id(&sha256)) {
                element.scroll_into_view();
            }
        });
    }
    view! {
        <dl class="facts">
            <dt>"DAT"</dt>
            <dd>
                <code class="path">{item.dat.dat.clone()}</code>
            </dd>
            <dt>"Provider"</dt>
            <dd>{row.provider()}</dd>
            <dt>"Format"</dt>
            <dd>{format}</dd>
            <dt>"Source sets"</dt>
            <dd>{set_links(item.source_sets.clone())}</dd>
            <dt>"Cue packs"</dt>
            <dd>
                {cue_text}
                " "
                <A href=cue_packs_href(Some(&item.dat.dat))>"Open its cue packs"</A>
            </dd>
        </dl>
        {fetching}
        <h3>"Revisions"</h3>
        {revisions}
    }
    .into_any()
}

/// The element id of a revision's section in its DAT's detail.
fn revision_id(sha256: &str) -> String {
    format!("revision-{sha256}")
}

/// One revision in its DAT's detail: what its header says, where it came from, the audits that use it, whether you
/// can delete it, and its download and delete.
fn revision_section(
    item: &DatItem,
    r: &DatRevisionRecord,
    shown: bool,
    row: &DatRow,
    ask: Callback<(Deleting, Vec<DatRow>)>,
) -> AnyView {
    let r = r.clone();
    let title = revision_label(&r);
    let claim = |text: Option<String>| match text {
        Some(text) if !text.is_empty() => text.into_any(),
        _ => NOT_GIVEN.into_any(),
    };
    let link = |text: Option<String>| match text {
        Some(text) if !text.is_empty() => view! { <code class="path">{text}</code> }.into_any(),
        _ => NOT_GIVEN.into_any(),
    };
    let audits = item
        .audits_of(&r.sha256)
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let audits = if audits.is_empty() {
        view! { "No audit refers to it" }.into_any()
    } else {
        view! {
            <ul>
                {audits
                    .into_iter()
                    .map(|u| {
                        view! {
                            <li>
                                <A href=format!("/audits/{}", u.audit)>{format!("Audit #{}", u.audit)}</A>
                                {format!(" of {}{}", u.source_set, if u.pruned { ", pruned" } else { "" })}
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        }
        .into_any()
    };
    let blockers = r.blockers.clone();
    let deletable = blockers.as_ref().is_some_and(Vec::is_empty);
    let deletion = match blockers {
        Some(b) if b.is_empty() => {
            view! { "Nothing depends on it, so you can delete it" }.into_any()
        }
        Some(b) => view! { <Blockers blockers=b /> }.into_any(),
        None => "Not known".into_any(),
    };
    let download = if r.blob_present {
        view! {
            <a class="button small" href=api::url(&format!("/dat-revisions/{}/file", r.sha256)) download="">
                "Download"
            </a>
        }
        .into_any()
    } else {
        ().into_any()
    };
    let delete = deletable.then(|| {
        let one = (Deleting::One(r.sha256.clone()), vec![row.clone()]);
        view! {
            <button type="button" class="small" on:click=move |_| ask.run(one.clone())>
                "Delete…"
            </button>
        }
    });
    let file_kept = if r.blob_present {
        "Kept in the store"
    } else {
        "Deleted from the store; the DAT revision is still recorded, and importing the same file again restores it"
    };
    view! {
        <section
            class="revision"
            class:named=shown
            id=revision_id(&r.sha256)
            aria-label=title.clone()
            aria-current=shown.then_some("true")
        >
            <h4>{version_or_date(&r).to_string()}</h4>
            {shown.then(|| view! { <p class="note">"The revision your link opened."</p> })}
            <dl class="facts">
                <dt>"Version"</dt>
                <dd>{given(r.shown_version()).to_string()}</dd>
                {r.recorded_version().map(|recorded| view! {
                    <dt>"Recorded version"</dt>
                    <dd>{recorded.to_string()}</dd>
                })}
                <dt>"Date"</dt>
                <dd>{given_or(r.date.as_deref()).to_string()}</dd>
                <dt>"Description"</dt>
                <dd>{claim(r.description.clone())}</dd>
                <dt>"Author"</dt>
                <dd>{claim(r.author.clone())}</dd>
                <dt>"Homepage"</dt>
                <dd>{claim(r.homepage.clone())}</dd>
                <dt>"URL in the DAT"</dt>
                <dd>{link(r.header_url.clone())}</dd>
                <dt>"Format"</dt>
                <dd>{r.format.label()}</dd>
                <dt>"File"</dt>
                <dd>
                    <code class="path">{r.file.clone()}</code>
                </dd>
                <dt>"Source URL"</dt>
                <dd>
                    {match r.source_url.clone() {
                        Some(url) => view! { <code class="path">{url}</code> }.into_any(),
                        None => "Not recorded".into_any(),
                    }}
                </dd>
                <dt>"Imported"</dt>
                <dd>{when(&r.imported_at)}</dd>
                <dt>"File kept"</dt>
                <dd>{file_kept}</dd>
                <dt>"Audits"</dt>
                <dd>{audits}</dd>
                <dt>"Deletion"</dt>
                <dd>{deletion}</dd>
            </dl>
            <div class="actions">{download} {delete}</div>
        </section>
    }
    .into_any()
}

/// Every cue pack, and each DAT that lists cue sheets with no cue pack whose file is kept, as the Cue packs view lists
/// them.
async fn cue_rows() -> Result<Vec<CueRow>, String> {
    let dats: Vec<Dat> = api::get("/dats").await?;
    let packs: Vec<CuePackRecord> = api::get("/cue-packs").await?;
    let sets: Vec<SourceSetRecord> = api::get("/source-sets").await?;
    Ok(model::cue_rows(
        &dats,
        &packs,
        sets.iter().map(|s| (s.name.as_str(), s.dat.as_str())),
    ))
}

/// The text naming the DAT Revision `sha256` once `dats` loads: its DAT and version, never its SHA-256. `version` is
/// what a record gave with it, shown until then or if it can't be found.
pub fn revision_text(
    dats: LocalResource<Result<Vec<Dat>, String>>,
    sha256: String,
    version: Option<String>,
) -> impl Fn() -> String + Send + Sync + 'static {
    move || match dats.get() {
        Some(Ok(dats)) => revision_named(Some(&dats), &sha256, version.as_deref()),
        Some(Err(_)) if version.as_deref().is_none_or(str::is_empty) => {
            "a DAT revision".to_string()
        }
        _ => revision_named(None, &sha256, version.as_deref()),
    }
}

/// How long after a failed fetch of the [`Catalogue`] a view that names a DAT Revision may ask for it again.
const CATALOGUE_RETRY_MS: f64 = 3000.0;

/// Every DAT and its DAT Revisions as the workbench names DAT Revisions by: fetched once for the whole workbench, and
/// again when a Job ends, the event stream resyncs, a write of yours is accepted (an upload or deletion is no Job) or
/// a fetch brings DATs ([`Catalogue::refresh`]). A view that names a DAT Revision reads this rather than fetching its
/// own, so a view redrawn on every progress event, as an open Job's detail is, sends no request each time (#549). A
/// failed fetch isn't kept: the next view that names a DAT Revision asks again, at most once every
/// [`CATALOGUE_RETRY_MS`], so a view redrawn on every event doesn't ask on each.
#[derive(Clone, Copy)]
pub struct Catalogue {
    dats: LocalResource<Result<Vec<Dat>, String>>,
    again: RwSignal<u64>,
    failed_at: StoredValue<Option<f64>>,
}

impl Catalogue {
    /// Fetches the catalogue again.
    pub fn refresh(self) {
        self.again.update(|n| *n += 1);
    }
}

/// Provides [`Catalogue`] to the app.
pub fn provide_catalogue() {
    let live = use_live();
    let writes = api::writes();
    let again = RwSignal::new(0u64);
    let failed_at = StoredValue::new(None);
    let dats = LocalResource::new(move || {
        live.settled.track();
        writes.track();
        again.track();
        async move {
            let dats = api::get::<Vec<Dat>>("/dats").await;
            failed_at.set_value(dats.is_err().then(js_sys::Date::now));
            dats
        }
    });
    provide_context(Catalogue {
        dats,
        again,
        failed_at,
    });
}

/// The workbench's [`Catalogue`], asked for again first if its last fetch failed long enough ago.
pub fn use_catalogue() -> LocalResource<Result<Vec<Dat>, String>> {
    let catalogue = expect_context::<Catalogue>();
    let failed = catalogue
        .failed_at
        .get_value()
        .is_some_and(|at| js_sys::Date::now() - at >= CATALOGUE_RETRY_MS);
    if failed {
        catalogue.failed_at.set_value(None);
        catalogue.refresh();
    }
    catalogue.dats
}

/// A DAT Revision, named by its DAT and version from the workbench's [`Catalogue`].
#[component]
pub fn RevisionName(
    #[prop(into)] sha256: String,
    #[prop(optional, into)] version: Option<String>,
) -> impl IntoView {
    revision_text(use_catalogue(), sha256, version)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueCol {
    Status,
    Dat,
    Pack,
    Sheets,
    Origin,
    Imported,
}

impl ListRow for CueRow {
    type Col = CueCol;
    const COLUMNS: &'static [CueCol] = &[
        CueCol::Status,
        CueCol::Dat,
        CueCol::Pack,
        CueCol::Sheets,
        CueCol::Origin,
        CueCol::Imported,
    ];

    fn column(col: CueCol) -> Column {
        match col {
            CueCol::Status => Column::new("status", "File", Width::Fixed(3.5))
                .sortable()
                .hint("Whether the store keeps the cue pack's file, or its DAT needs one"),
            CueCol::Dat => Column::new(
                "dat",
                "DAT",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable()
            .hint("The DAT its cue sheets are for"),
            CueCol::Pack => Column::new("file", "Cue pack", Width::Flex { min: 9.0, share: 2 })
                .sortable()
                .hint("The cue pack's original filename"),
            CueCol::Sheets => Column::new("sheets", "Cue sheets", Width::Fixed(6.0))
                .sortable()
                .numeric()
                .hint("How many cue sheets the cue pack holds"),
            CueCol::Origin => Column::new("origin", "Origin", Width::Fixed(6.0))
                .sortable()
                .hint("Whether you imported it or it was fetched"),
            CueCol::Imported => {
                Column::new("imported", "Imported", Width::Flex { min: 7.0, share: 1 }).sortable()
            }
        }
    }

    fn key(&self) -> String {
        match self {
            CueRow::Pack { pack, .. } => pack.sha256.clone(),
            CueRow::Needs { dat, .. } => format!("needs:{dat}"),
        }
    }

    fn title(&self) -> String {
        match self {
            CueRow::Pack { pack, .. } => pack.file.clone(),
            CueRow::Needs { dat, .. } => dat.clone(),
        }
    }

    fn search(&self) -> String {
        match self {
            CueRow::Pack { pack, .. } => {
                format!("{} {} {}", pack.dat, pack.file, origin_label(pack.origin))
            }
            CueRow::Needs { dat, .. } => format!("{dat} {}", self.status().look().label),
        }
    }

    fn cell(&self, col: CueCol) -> AnyView {
        let pack = self.pack();
        match col {
            CueCol::Status => {
                view! { <StatusIcon status=self.status() tab_stop=false /> }.into_any()
            }
            CueCol::Dat => view! { <Clip text=self.dat().to_string() /> }.into_any(),
            CueCol::Pack => pack
                .map(|p| view! { <Clip text=p.file.clone() /> }.into_any())
                .unwrap_or_else(|| ().into_any()),
            CueCol::Sheets => pack
                .map(|p| p.cues.to_string())
                .unwrap_or_default()
                .into_any(),
            CueCol::Origin => pack
                .map(|p| origin_label(p.origin))
                .unwrap_or_default()
                .into_any(),
            CueCol::Imported => pack
                .map(|p| view! { <Clip text=when(&p.imported_at) /> }.into_any())
                .unwrap_or_else(|| ().into_any()),
        }
    }

    fn compare(&self, other: &Self, col: CueCol) -> Ordering {
        let (a, b) = (self.pack(), other.pack());
        match col {
            CueCol::Status => self.status().rank().cmp(&other.status().rank()),
            CueCol::Dat => self.dat().cmp(other.dat()),
            CueCol::Pack => a.map(|p| &p.file).cmp(&b.map(|p| &p.file)),
            CueCol::Sheets => a.map(|p| p.cues).cmp(&b.map(|p| p.cues)),
            CueCol::Origin => a
                .map(|p| origin_label(p.origin))
                .cmp(&b.map(|p| origin_label(p.origin))),
            CueCol::Imported => a.map(|p| &p.imported_at).cmp(&b.map(|p| &p.imported_at)),
        }
    }
}

/// The actions on a Cue packs row: downloading a cue pack's kept file, importing another for its DAT, or removing it
/// through a review; or importing a cue pack for a DAT that needs one.
fn cue_actions(
    row: &CueRow,
    ask_import: Callback<Option<String>>,
    ask_remove: Callback<Vec<CueRow>>,
) -> Vec<RowAction> {
    match row {
        CueRow::Needs { dat, .. } => {
            let dat = dat.clone();
            vec![RowAction::run(
                Glyph::Upload,
                format!("Import a cue pack for {dat}"),
                move || ask_import.run(Some(dat.clone())),
            )]
        }
        CueRow::Pack { pack, .. } => {
            let target = vec![row.clone()];
            let dat = pack.dat.clone();
            let download = if pack.blob_present {
                RowAction::download(
                    Glyph::Download,
                    "Download cue pack",
                    api::url(&format!("/cue-packs/{}/file", pack.sha256)),
                )
            } else {
                RowAction::unavailable(
                    Glyph::Download,
                    "Can't download cue pack: its file was deleted",
                )
            };
            vec![
                download,
                RowAction::run(
                    Glyph::Upload,
                    format!("Import another cue pack for {dat}"),
                    move || ask_import.run(Some(dat.clone())),
                ),
                RowAction::destructive(Glyph::Trash2, "Remove…", move || {
                    ask_remove.run(target.clone())
                }),
            ]
        }
    }
}

/// Every cue pack with its DAT, file, cue sheets, origin and whether its file is kept, and the DATs that need one,
/// with a strip of counts by status that filters the list, and `dat` in the URL narrowing it to one DAT. Removing the
/// checked cue packs, or one from its row, opens a review in the list's place.
#[component]
fn CuePacksView(
    rows: LocalResource<Result<Vec<CueRow>, String>>,
    changed: RwSignal<u32>,
) -> impl IntoView {
    let all = last_good_rows(move || rows.get());
    let query = use_query_map();
    let only_dat = Memo::new(move |_| query.with(|q| q.get(DAT).filter(|d| !d.is_empty())));
    // The rows of the DAT the URL names, or every row: the counts, the legend and the list all follow it.
    let shown = Signal::derive(move || {
        let all = all.get();
        match only_dat.get() {
            Some(dat) => Arc::new(all.iter().filter(|r| r.dat() == dat).cloned().collect()),
            None => all,
        }
    });
    let (only, show_only) = use_status_filter::<CuePackStatus>("status");
    let counts = Signal::derive(move || shown.with(|r| kind_counts(r.iter().map(CueRow::status))));
    let statuses = Signal::derive(move || present(shown.get().iter().map(CueRow::status)));
    let keep = Signal::derive(move || -> Keep<CueRow> {
        only.get().map(|status| {
            let keep: Arc<dyn Fn(&CueRow) -> bool + Send + Sync> =
                Arc::new(move |r: &CueRow| r.status() == status);
            keep
        })
    });
    let importing = RwSignal::new(false);
    let import_for = RwSignal::new(None::<String>);
    let ask_import = Callback::new(move |dat: Option<String>| {
        import_for.set(dat);
        importing.set(true);
    });
    let reviewing = RwSignal::new(None::<Vec<CueRow>>);
    let edit = use_query_edit();
    let ask_remove = Callback::new(move |rows: Vec<CueRow>| {
        // Exactly the rows you checked, or the one you acted on: nothing else is reviewed.
        if !rows.is_empty() {
            fresh_list(edit, "status");
            reviewing.set(Some(rows));
        }
    });
    let actions = StoredValue::new(vec![
        ToolAction::page(Glyph::Upload, "Import a cue pack", move || {
            ask_import.run(only_dat.get_untracked())
        }),
        ToolAction::checked(
            Glyph::Trash2,
            "Remove…",
            move |chosen: Selected<CueRow>| ask_remove.run(chosen.rows),
        )
        .refused_when(removal_refused),
    ]);
    let dats = Signal::derive(move || {
        let mut dats: Vec<String> = all.get().iter().map(|r| r.dat().to_string()).collect();
        dats.sort();
        dats.dedup();
        dats
    });
    let done = Callback::new(move |_| changed.update(|n| *n += 1));
    let back = Callback::new(move |()| {
        fresh_list(edit, "status");
        reviewing.set(None);
        changed.update(|n| *n += 1);
    });

    let list = move || {
        view! {
            <KindCounts counts active=only on_filter=show_only label="Cue packs by status" />
            {move || match rows.get() {
                None => view! { <Loading what="the cue packs" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <List
                id="cue-packs"
                label="Cue packs"
                rows=shown
                empty="No cue packs yet, and no DAT you imported lists cue sheets. Choose Import a cue pack to add one."
                placeholder="Filter by DAT, file or origin"
                checks="cue packs"
                actions=actions.get_value()
                row_actions=Callback::new(move |row: CueRow| cue_actions(&row, ask_import, ask_remove))
                detail=Callback::new(cue_detail)
                filters=move || view! { <DatFilter dats /> }
                keep
                legend=move || view! { <Legend statuses list="cue-packs" /> }
            />
            <Help summary="A cue pack holds a disc system's cue sheets, so a repair can fill or replace one.">
                <p>
                    "A cue pack is a ZIP of a disc system's cue sheets, such as Redump publishes for each system. With one \
                     for its DAT, a repair can fill a missing cue sheet, or replace one that doesn't match, from it."
                </p>
                <p>
                    "The store keeps a cue pack's file while it's the newest you imported for its DAT, or, for a fetched \
                     one, the one the latest fetch brought, and while a repair plan refers to it. It deletes the file of \
                     any other, and the cue pack stays listed without it; importing the same file again restores it."
                </p>
                <p>
                    "You can remove a cue pack no repair plan refers to and no fetch is bringing. A DAT needs a cue pack \
                     when its newest revision lists a cue sheet that no cue pack whose file is kept holds, as a repair \
                     matches each by the DAT's checksums."
                </p>
            </Help>
        }
        .into_any()
    };
    view! {
        {move || match reviewing.get() {
            Some(rows) => removal_review(rows, back).into_any(),
            None => list(),
        }}
        <Drawer open=importing title="Import a cue pack">
            {move || {
                importing
                    .get()
                    .then(|| view! { <CuePackUpload dat=import_for.get_untracked() on_done=done /> })
            }}
        </Drawer>
    }
}

/// The review of removing the cue packs `rows`: each goes ahead, and a DAT that needs one is refused; on approval
/// `DELETE /cue-packs/{sha256}` for each, one after another. The Service refuses one a repair plan refers to or a fetch
/// is bringing, and that row then ends refused, saying why.
fn removal_review(rows: Vec<CueRow>, back: Callback<()>) -> impl IntoView {
    direct_review(
        "cue-removal",
        "Remove cue packs".to_string(),
        removal(&rows),
        rows,
        Callback::new(removal_detail),
        |row: CueRow| async move {
            match row {
                CueRow::Pack { pack, .. } => {
                    api::delete_refusable::<RemovedCuePack>(&format!("/cue-packs/{}", pack.sha256))
                        .await
                        .map(drop)
                }
                // A DAT that needs a cue pack is refused in the review, so it is never acted on.
                CueRow::Needs { .. } => Err(DirectError::Refused(model::NOT_A_PACK.to_string())),
            }
        },
        Some(
            "A removed cue pack is gone from the store. Importing the same file again adds it back; no game file is touched."
                .to_string(),
        ),
        back,
        Some(ViewFn::from(|| {
            view! {
                <Help summary="A cue pack a repair plan refers to, or a fetch is bringing, is refused as you approve.">
                    <p>
                        "Only the service knows which repair plans refer to a cue pack and which fetch is bringing \
                         one, so it says so as you approve: that cue pack stays as it is, and its row says why. The \
                         rest are removed."
                    </p>
                </Help>
            }
        })),
    )
}

/// What removing a Cue packs row does, under whether it goes ahead and why not: the row's own detail, and for a cue
/// pack, what a repair then uses and whether it comes back.
fn removal_detail(row: CueRow) -> AnyView {
    let consequences = match &row {
        CueRow::Pack {
            pack,
            newest,
            others_kept,
        } => Some(removal_consequences(pack, *newest, *others_kept)),
        CueRow::Needs { .. } => None,
    };
    view! {
        {consequences.map(|text| view! { <p>{text}</p> })}
        {cue_detail(row)}
    }
    .into_any()
}

/// A select narrowing the Cue packs list to one DAT, kept in the URL's `dat`.
#[component]
fn DatFilter(#[prop(into)] dats: Signal<Vec<String>>) -> impl IntoView {
    let query = use_query_map();
    let edit = use_query_edit();
    let current = Memo::new(move |_| query.with(|q| q.get(DAT).unwrap_or_default()));
    view! {
        <label>
            "DAT"
            <select on:change=move |ev| {
                let v = event_target_value(&ev);
                edit.run(vec![
                    (DAT, (!v.is_empty()).then_some(v)),
                    ("row", None),
                    ("sel", None),
                    ("all", None),
                ]);
            }>
                <option value="" selected=move || current.with(String::is_empty)>
                    "Any"
                </option>
                {move || {
                    let mut dats = dats.get();
                    // A DAT the URL names that isn't listed, such as one whose last cue pack you removed, stays chosen.
                    let named = current.get();
                    if !named.is_empty() && !dats.contains(&named) {
                        dats.push(named);
                    }
                    dats.into_iter()
                        .map(|dat| {
                            let value = dat.clone();
                            let shown = dat.clone();
                            view! {
                                <option
                                    value=dat
                                    selected=move || current.with(|c| *c == value)
                                >
                                    {shown}
                                </option>
                            }
                        })
                        .collect_view()
                }}
            </select>
        </label>
    }
}

/// The open Cue packs row: a cue pack's provenance and whether its file is kept, or why a DAT needs one and the source
/// sets it would serve.
fn cue_detail(row: CueRow) -> AnyView {
    let status = row.status();
    match row {
        CueRow::Needs {
            dat,
            cue_sheets,
            uncovered,
            source_sets,
        } => view! {
            <dl class="facts">
                <dt>"DAT"</dt>
                <dd>{dat}</dd>
                <dt>"Status"</dt>
                <dd><StatusBadge status /></dd>
                <dt>"Cue sheets"</dt>
                <dd>{needed_sheets(cue_sheets, uncovered)}</dd>
                <dt>"Source sets"</dt>
                <dd>{set_links(source_sets)}</dd>
            </dl>
        }
        .into_any(),
        CueRow::Pack { pack, newest, .. } => view! {
            <dl class="facts">
                <dt>"DAT"</dt>
                <dd>{pack.dat.clone()}</dd>
                <dt>"File"</dt>
                <dd>
                    <code class="path">{pack.file.clone()}</code>
                </dd>
                <dt>"Cue sheets"</dt>
                <dd>{sheets(pack.cues)}</dd>
                <dt>"Origin"</dt>
                <dd>{origin_label(pack.origin)}</dd>
                <dt>"Source URL"</dt>
                <dd>
                    {match pack.source_url.clone() {
                        Some(url) => view! { <code class="path">{url}</code> }.into_any(),
                        None => "Not recorded".into_any(),
                    }}
                </dd>
                <dt>"Imported"</dt>
                <dd>{when(&pack.imported_at)}</dd>
                <dt>"Newest"</dt>
                <dd>
                    {if newest {
                        "It's the newest cue pack for its DAT"
                    } else {
                        "A newer cue pack for its DAT was imported or fetched since"
                    }}
                </dd>
                <dt>"File kept"</dt>
                <dd><StatusBadge status /></dd>
                <dt>"SHA-256"</dt>
                <dd>
                    <code class="path">{pack.sha256.clone()}</code>
                </dd>
            </dl>
        }
        .into_any(),
    }
}

/// The source sets named, each a link to its page, or a line saying there are none.
fn set_links(names: Vec<String>) -> AnyView {
    if names.is_empty() {
        return view! { "No source set uses this DAT" }.into_any();
    }
    view! {
        <ul>
            {names
                .into_iter()
                .map(|name| {
                    let href = super::source_sets::set_href(&name);
                    view! {
                        <li>
                            <A href=href>{name}</A>
                        </li>
                    }
                })
                .collect_view()}
        </ul>
    }
    .into_any()
}

/// What still depends on a DAT Revision, each a line, the source sets using its DAT linked.
#[component]
fn Blockers(blockers: Vec<DeletionBlocker>) -> impl IntoView {
    view! {
        <ul>
            {blockers
                .into_iter()
                .map(|b| {
                    if b.kind == DeletionBlockerKind::SourceSet {
                        let (lead, then) = if b.count == 1 {
                            ("A source set uses its DAT: ", ". Unregister it to delete this revision.")
                        } else {
                            ("Source sets use its DAT: ", ". Unregister them to delete this revision.")
                        };
                        let n = b.names.len();
                        let links = b
                            .names
                            .into_iter()
                            .enumerate()
                            .map(|(i, name)| {
                                let href = format!("/systems/{}", api::segment(&name));
                                view! {
                                    <A href=href>{name}</A>
                                    {(i + 1 < n).then_some(", ")}
                                }
                            })
                            .collect_view();
                        view! { <li>{lead}{links}{then}</li> }
                            .into_any()
                    } else {
                        view! { <li>{sentence(&b.describe())}</li> }.into_any()
                    }
                })
                .collect_view()}
        </ul>
    }
}

/// The form to import catver.ini, languages.ini or bestgames.ini yourself, instead of fetching them from MAME.
#[component]
fn SupportFileUpload() -> impl IntoView {
    let form = NodeRef::<Form>::new();
    let outcome = RwSignal::new(None::<Result<SupportFileImport, String>>);
    let busy = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(el) = form.get_untracked() else {
            return;
        };
        let Ok(data) = web_sys::FormData::new_with_form(&el) else {
            return;
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let result = api::post_form::<SupportFileImport>("/support-files", data).await;
            busy.set(false);
            if result.is_ok() {
                el.reset();
            }
            outcome.set(Some(result));
        });
    };
    view! {
        <section aria-label="Import a MAME support file">
            <p>
                "Selecting arcade machines will read catver.ini, languages.ini and bestgames.ini from progetto-SNAPS. With fetching from MAME on, the service fetches them for you; import one here to use your own copy. Its header says which file it is and the MAME version it is for."
            </p>
            <form class="form" node_ref=form on:submit=submit>
                <label>
                    "Source URL"
                    <input type="url" name="source_url" placeholder="Where the file came from" />
                </label>
                <label>
                    "Support file"
                    <input type="file" name="file" required accept=".ini" />
                </label>
                <button type="submit" class="primary" disabled=busy>
                    {move || if busy.get() { "Importing…" } else { "Import" }}
                </button>
            </form>
            {move || {
                outcome
                    .get()
                    .map(|outcome| match outcome {
                        Ok(imported) => {
                            let f = imported.file;
                            let what = match imported.outcome {
                                ImportOutcome::Added => "Added",
                                ImportOutcome::AlreadyImported => "Already imported:",
                                ImportOutcome::Restored => "Restored the kept file of",
                            };
                            view! {
                                <Message kind=MessageKind::DONE>
                                    {format!(
                                        "{what} {} for MAME {}.",
                                        f.kind.file_name(),
                                        f.mame_version,
                                    )}
                                </Message>
                            }
                                .into_any()
                        }
                        Err(message) => view! { <Problem message /> }.into_any(),
                    })
            }}
        </section>
    }
}

/// The form to import a cue pack, for the DAT you choose; `dat`, if given, is chosen to begin with.
#[component]
fn CuePackUpload(dat: Option<String>, on_done: Callback<()>) -> impl IntoView {
    let form = NodeRef::<Form>::new();
    let outcome = RwSignal::new(None::<Result<CuePackImport, String>>);
    let busy = RwSignal::new(false);
    // Its own fetch, not the workbench's catalogue: the DATs to choose from as the form opens, one you just imported
    // among them.
    let dats = LocalResource::new(|| api::get::<Vec<Dat>>("/dats"));
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(el) = form.get_untracked() else {
            return;
        };
        let Ok(data) = web_sys::FormData::new_with_form(&el) else {
            return;
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let result = api::post_form::<CuePackImport>("/cue-packs", data).await;
            busy.set(false);
            if result.is_ok() {
                el.reset();
                // You may have left the page by now, which disposed of the callback.
                on_done.try_run(());
            }
            outcome.set(Some(result));
        });
    };
    view! {
        <section aria-label="Import a cue pack">
            <form class="form" node_ref=form on:submit=submit>
                <label>
                    "DAT"
                    <select name="dat" required>
                        {move || {
                            let dats = dats.get().and_then(Result::ok).unwrap_or_default();
                            // A DAT that isn't listed, such as one whose last revision you deleted, is never
                            // replaced by another: you choose one.
                            let chosen = model::chosen_dat(&dats, dat.as_deref()).map(str::to_owned);
                            let choose = view! {
                                <option value="" disabled selected=chosen.is_none()>
                                    "Choose a DAT"
                                </option>
                            };
                            let listed = dats
                                .into_iter()
                                .map(|d| {
                                    let selected = chosen.as_deref() == Some(d.dat.as_str());
                                    view! {
                                        <option value=d.dat.clone() selected=selected>
                                            {d.dat.clone()}
                                        </option>
                                    }
                                })
                                .collect_view();
                            (choose, listed)
                        }}
                    </select>
                </label>
                <label>
                    "Source URL"
                    <input type="url" name="source_url" placeholder="Where the cue pack came from" />
                </label>
                <label>
                    "Cue pack"
                    <input type="file" name="file" required accept=".zip" />
                </label>
                <button type="submit" class="primary" disabled=busy>
                    {move || if busy.get() { "Importing…" } else { "Import" }}
                </button>
            </form>
            {move || {
                outcome
                    .get()
                    .map(|outcome| match outcome {
                        Ok(imported) => {
                            let p = imported.pack;
                            let what = match imported.outcome {
                                ImportOutcome::Added => "Added cue pack",
                                ImportOutcome::AlreadyImported => "Already imported: cue pack",
                                ImportOutcome::Restored => "Restored the kept file of cue pack",
                            };
                            view! {
                                <Message kind=MessageKind::DONE>
                                    {format!("{what} {} for {} ({}).", p.file, p.dat, sheets(p.cues))}
                                </Message>
                            }
                                .into_any()
                        }
                        Err(message) => view! { <Problem message /> }.into_any(),
                    })
            }}
        </section>
    }
}

/// The form to import a DAT file.
#[component]
pub(crate) fn Upload(on_done: Callback<()>) -> impl IntoView {
    let form = NodeRef::<Form>::new();
    let outcome = RwSignal::new(None::<Result<ImportedDatRevision, String>>);
    let busy = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(el) = form.get_untracked() else {
            return;
        };
        let Ok(data) = web_sys::FormData::new_with_form(&el) else {
            return;
        };
        busy.set(true);
        leptos::task::spawn_local(async move {
            let result = api::post_form::<ImportedDatRevision>("/dat-revisions", data).await;
            busy.set(false);
            if result.is_ok() {
                el.reset();
                // You may have left the page by now, which disposed of the callback.
                on_done.try_run(());
            }
            outcome.set(Some(result));
        });
    };
    view! {
        <section aria-label="Import a DAT">
            <form class="form" node_ref=form on:submit=submit>
                <label>
                    "Source URL"
                    <input type="url" name="source_url" placeholder="Where the DAT came from" />
                </label>
                <label>
                    "DAT file"
                    <input type="file" name="file" required accept=".dat,.xml" />
                </label>
                <button type="submit" class="primary" disabled=busy>
                    {move || if busy.get() { "Importing…" } else { "Import" }}
                </button>
            </form>
            {move || {
                outcome
                    .get()
                    .map(|outcome| match outcome {
                        Ok(imported) => {
                            view! {
                                <Message kind=MessageKind::DONE>
                                    {imported_message(imported.outcome, &imported.dat_revision)}
                                </Message>
                            }
                                .into_any()
                        }
                        Err(message) => view! { <Problem message /> }.into_any(),
                    })
            }}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::DatFormat;

    use super::*;
    use crate::parts::list::Act;

    fn revision(
        name: &str,
        provider: Option<&str>,
        version: &str,
        date: Option<&str>,
    ) -> DatRevisionRecord {
        DatRevisionRecord {
            sha256: "254e0123456789abcdef".into(),
            dat: format!("{}/{name}", provider.unwrap_or("unknown-logiqx")),
            format: DatFormat::Logiqx,
            provider: provider.map(Into::into),
            name: name.into(),
            description: None,
            author: Some("Contributor".into()),
            homepage: None,
            header_url: None,
            version: version.into(),
            date: date.map(Into::into),
            file: format!("{name} ({version}).dat"),
            imported_at: "2026-11-01T10:00:00Z".into(),
            source_url: None,
            blob_present: true,
            cue_sheets: None,
            cue_sheets_uncovered: None,
            blockers: Some(Vec::new()),
        }
    }

    fn dat_row(revisions: Vec<DatRevisionRecord>, sets: &[&str]) -> DatRow {
        let r = &revisions[0];
        let dat = Dat {
            dat: r.dat.clone(),
            format: r.format,
            provider: r.provider.clone(),
            name: r.name.clone(),
            revisions,
        };
        let sets: Vec<(String, String)> = (sets.iter())
            .map(|s| (s.to_string(), dat.dat.clone()))
            .collect();
        model::dat_rows(vec![dat], &sets, &[], BTreeMap::new(), None).remove(0)
    }

    #[test]
    fn search_matches_name_provider_versions_files_and_source_sets_but_not_the_sha256() {
        let row = dat_row(
            vec![revision(
                "Nintendo - Game Boy",
                Some("No-Intro"),
                "20261101-101010",
                None,
            )],
            &["gb"],
        );
        let text = row.search().to_lowercase();
        for word in [
            "game boy",
            "no-intro",
            "20261101-101010",
            "(20261101-101010).dat",
            "gb",
        ] {
            assert!(text.contains(word), "{word} in {text}");
        }
        assert!(!text.contains("254e"), "{text}");
        assert!(
            !text.contains("contributor"),
            "the author is not the provider: {text}"
        );
    }

    #[test]
    fn an_unknown_provider_and_missing_version_say_so_and_the_newest_shows_its_date_instead() {
        let row = dat_row(vec![revision("Homebrew", None, "", None)], &[]);
        assert_eq!(row.provider(), "Unknown");
        assert_eq!(row.newest_text(), "Not given");
        assert!(row.search().to_lowercase().contains("unknown"));
        assert_eq!(ListRow::title(&row), "Homebrew");

        let dated = dat_row(
            vec![revision(
                "Sony - PlayStation",
                Some("Redump"),
                "",
                Some("2026-11-01"),
            )],
            &[],
        );
        assert_eq!(dated.newest_text(), "2026-11-01");
    }

    #[test]
    fn a_listxml_build_shows_as_its_version_and_keeps_the_build_as_recorded() {
        let listxml = DatRevisionRecord {
            format: DatFormat::Listxml,
            ..revision("MAME", Some("MAME"), "0.289 (unknown)", None)
        };
        let row = dat_row(vec![listxml.clone()], &[]);
        assert_eq!(row.newest_text(), "0.289");
        assert_eq!(version_or_date(&listxml), "0.289");
        assert_eq!(listxml.recorded_version(), Some("0.289 (unknown)"));
        // The recorded build stays searchable.
        assert!(row.search().contains("0.289 (unknown)"));
        // A version shown as recorded isn't repeated.
        let logiqx = revision("Atari - 2600", Some("No-Intro"), "20261101-101010", None);
        assert_eq!(logiqx.recorded_version(), None);
    }

    #[test]
    fn columns_sort_by_name_provider_revisions_and_source_sets() {
        let a = dat_row(vec![revision("A", Some("Redump"), "1", None)], &[]);
        let b = dat_row(
            vec![
                revision("B", None, "1", None),
                revision("B", None, "2", None),
            ],
            &["gb", "gbc"],
        );
        assert_eq!(a.compare(&b, DatCol::Name), Ordering::Less);
        assert_eq!(a.compare(&b, DatCol::Provider), Ordering::Less);
        assert_eq!(a.compare(&b, DatCol::Revisions), Ordering::Less);
        assert_eq!(a.compare(&b, DatCol::SourceSets), Ordering::Less);
        assert_eq!(
            b.newest_text(),
            "2",
            "the newest is the last the catalogue lists"
        );
    }

    #[test]
    fn the_columns_fit_the_list_budget() {
        for widths in [
            DatRow::COLUMNS
                .iter()
                .map(|&c| DatRow::column(c).width)
                .collect::<Vec<Width>>(),
            CueRow::COLUMNS
                .iter()
                .map(|&c| CueRow::column(c).width)
                .collect(),
        ] {
            let (_, min) = crate::parts::list_model::template(2.5, &widths, 2.25);
            assert!(min <= 50.0, "{min}rem");
        }
    }

    #[test]
    fn a_dat_downloads_its_newest_revision_opens_its_latest_audit_and_offers_its_deletions() {
        let older = revision("Nintendo - Game Boy", Some("No-Intro"), "1", None);
        let mut newest = revision("Nintendo - Game Boy", Some("No-Intro"), "2", None);
        newest.sha256 = "9".repeat(64);
        let mut row = dat_row(vec![older, newest], &[]);
        if let DatRow::Dat(item) = &mut row {
            item.used_by.insert(
                "9".repeat(64),
                vec![
                    UsedBy {
                        audit: 3,
                        source_set: "gb".into(),
                        pruned: false,
                    },
                    UsedBy {
                        audit: 7,
                        source_set: "gb".into(),
                        pruned: false,
                    },
                ],
            );
        }
        let owner = Owner::new();
        owner.set();
        let fetch = Action::new_local(|_: &String| async { Err::<_, String>(String::new()) });
        let ask = Callback::new(|_| {});

        let actions = dat_actions(&row, fetch, ask);

        let labels: Vec<&str> = actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Download its newest revision, 2",
                "Open its latest audit, #7",
                "Delete older revisions…",
                "Delete the DAT…",
            ]
        );
        assert!(matches!(&actions[0].act, Act::Download(url)
            if *url == format!("/api/v1/dat-revisions/{}/file", "9".repeat(64))));
        assert!(actions[2].destructive && actions[3].destructive);

        let lone = dat_row(vec![revision("Homebrew", Some("Mine"), "1", None)], &[]);
        let actions = dat_actions(&lone, fetch, ask);
        assert_eq!(
            actions[1].label,
            "Can't delete older revisions. It has only its newest revision, which this keeps."
        );
        assert!(matches!(actions[1].act, Act::Unavailable));
    }

    #[test]
    fn a_dat_whose_newest_file_was_deleted_says_why_it_cant_be_downloaded() {
        let mut r = revision("Homebrew", Some("Mine"), "1", None);
        r.blob_present = false;
        let action = download_action(&r, "its newest revision, 1");
        assert_eq!(
            action.label,
            "Can't download its newest revision, 1: its file was deleted"
        );
        assert!(matches!(action.act, Act::Unavailable));
    }

    #[test]
    fn a_kept_cue_pack_downloads_from_its_own_route_and_one_whose_file_was_deleted_says_why_not() {
        let pack = |kept| CueRow::Pack {
            pack: CuePackRecord {
                sha256: "c".repeat(64),
                dat: "Redump/Sony - PlayStation".into(),
                file: "cues.zip".into(),
                source_url: None,
                origin: stage_select_api::CuePackOrigin::Import,
                cues: 2,
                imported_at: "2026-11-02T10:00:00Z".into(),
                blob_present: kept,
            },
            newest: true,
            others_kept: 0,
        };
        let owner = Owner::new();
        owner.set();
        let (import, remove) = (Callback::new(|_| {}), Callback::new(|_| {}));

        let actions = cue_actions(&pack(true), import, remove);
        assert!(matches!(&actions[0].act, Act::Download(url)
            if *url == format!("/api/v1/cue-packs/{}/file", "c".repeat(64))));
        assert!(
            actions
                .last()
                .is_some_and(|a| a.destructive && a.label == "Remove…")
        );

        let actions = cue_actions(&pack(false), import, remove);
        assert_eq!(
            actions[0].label,
            "Can't download cue pack: its file was deleted"
        );
    }
}
