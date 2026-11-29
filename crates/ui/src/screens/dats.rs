use std::cmp::Ordering;
use std::collections::BTreeMap;

use leptos::html::Form;
use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::support::SupportFileImport;
use stage_select_api::{
    AuditSummary, CuePackImport, CuePackRecord, Dat, DatRevisionRecord, DeletedDatRevision,
    DeletionBlocker, DeletionBlockerKind, ImportOutcome, ImportedDatRevision, RemovedCuePack,
    SourceSetRecord,
};

use std::sync::Arc;

use leptos_router::hooks::use_query_map;

use crate::api;
use crate::app::Loading;
use crate::dats_model::{
    self as model, CueRow, DAT, DatsTab, cue_packs_href, origin_label, removal_consequences,
    removed_message, sheets,
};
use crate::events::use_live;
use crate::model::{imported_message, revision_named, when};
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, present};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Message, MessageKind, Problem};
use crate::parts::overlay::Drawer;
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::plan_model::kind_counts;
use crate::parts::status::{CuePackStatus, DatFileStatus, Status, StatusBadge, StatusIcon};
use crate::parts::tabs::{Tab, Tabs, use_tab};
use crate::parts::url_state::use_query_edit;

/// An Audit that refers to a DAT Revision.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UsedBy {
    audit: i64,
    source_set: String,
    pruned: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RevisionItem {
    revision: DatRevisionRecord,
    used_by: Vec<UsedBy>,
    /// The cue packs imported for its DAT.
    cue_packs: Vec<CuePackRecord>,
    /// The Source Sets bound to its DAT, by name.
    source_sets: Vec<String>,
    /// How many revisions its DAT has, this one included.
    revision_count: usize,
}

impl RevisionItem {
    fn file_status(&self) -> DatFileStatus {
        if self.revision.blob_present {
            DatFileStatus::Kept
        } else {
            DatFileStatus::Deleted
        }
    }

    /// The Audits that refer to it, newest first.
    fn audits_newest_first(&self) -> Vec<&UsedBy> {
        let mut audits: Vec<&UsedBy> = self.used_by.iter().collect();
        audits.sort_by_key(|a| std::cmp::Reverse(a.audit));
        audits
    }
}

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

/// The names of the Source Sets, given as `(name, dat)`, bound to `dat`.
fn using<'a>(dat: &str, sets: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    sets.into_iter()
        .filter(|&(_, d)| d == dat)
        .map(|(name, _)| name.to_string())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevisionCol {
    File,
    Name,
    Provider,
    Version,
    Date,
    SourceSets,
}

impl ListRow for RevisionItem {
    type Col = RevisionCol;
    const COLUMNS: &'static [RevisionCol] = &[
        RevisionCol::File,
        RevisionCol::Name,
        RevisionCol::Provider,
        RevisionCol::Version,
        RevisionCol::Date,
        RevisionCol::SourceSets,
    ];

    fn column(col: RevisionCol) -> Column {
        match col {
            RevisionCol::File => Column::new("file", "File", Width::Fixed(3.5))
                .sortable()
                .hint("Whether the store still keeps its DAT file"),
            RevisionCol::Name => Column::new(
                "name",
                "DAT",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable()
            .hint("The name the DAT gives itself"),
            RevisionCol::Provider => {
                Column::new("provider", "Provider", Width::Flex { min: 7.0, share: 1 })
                    .sortable()
                    .hint("Who publishes the DAT, when its header shows it")
            }
            RevisionCol::Version => {
                Column::new("version", "Version", Width::Flex { min: 7.0, share: 1 }).sortable()
            }
            RevisionCol::Date => Column::new("date", "Date", Width::Flex { min: 6.5, share: 1 })
                .sortable()
                .hint("The date its header gives"),
            RevisionCol::SourceSets => Column::new("source-sets", "Source sets", Width::Fixed(6.5))
                .sortable()
                .numeric()
                .hint("How many source sets use its DAT"),
        }
    }

    fn key(&self) -> String {
        self.revision.sha256.clone()
    }

    fn title(&self) -> String {
        let r = &self.revision;
        if r.version.is_empty() {
            r.name.clone()
        } else {
            format!("{} {}", r.name, r.version)
        }
    }

    fn search(&self) -> String {
        let r = &self.revision;
        format!("{} {} {} {}", r.name, provider_label(r), r.version, r.file)
    }

    fn cell(&self, col: RevisionCol) -> AnyView {
        let r = &self.revision;
        match col {
            RevisionCol::File => {
                view! { <StatusIcon status=self.file_status() tab_stop=false /> }.into_any()
            }
            RevisionCol::Name => view! { <Clip text=r.name.clone() /> }.into_any(),
            RevisionCol::Provider => {
                view! { <Clip text=provider_label(r).to_string() /> }.into_any()
            }
            RevisionCol::Version => {
                view! { <Clip text=given(&r.version).to_string() /> }.into_any()
            }
            RevisionCol::Date => {
                view! { <Clip text=given_or(r.date.as_deref()).to_string() /> }.into_any()
            }
            RevisionCol::SourceSets => self.source_sets.len().to_string().into_any(),
        }
    }

    fn compare(&self, other: &Self, col: RevisionCol) -> Ordering {
        let (a, b) = (&self.revision, &other.revision);
        match col {
            RevisionCol::File => a.blob_present.cmp(&b.blob_present),
            RevisionCol::Name => a.name.cmp(&b.name),
            RevisionCol::Provider => a.provider.cmp(&b.provider),
            RevisionCol::Version => a.version.cmp(&b.version),
            RevisionCol::Date => a.date.cmp(&b.date),
            RevisionCol::SourceSets => self.source_sets.len().cmp(&other.source_sets.len()),
        }
    }
}

/// Every DAT Revision, with the Source Sets bound to its DAT and the Audits of every Source Set's history that refer
/// to it.
async fn revisions() -> Result<Vec<RevisionItem>, String> {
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
    Ok(dats
        .into_iter()
        .flat_map(|dat| {
            let count = dat.revisions.len();
            dat.revisions.into_iter().rev().map(move |r| (r, count))
        })
        .map(|(revision, revision_count)| RevisionItem {
            revision_count,
            used_by: used_by.remove(&revision.sha256).unwrap_or_default(),
            cue_packs: packs
                .iter()
                .filter(|p| p.dat == revision.dat)
                .cloned()
                .collect(),
            source_sets: using(
                &revision.dat,
                sets.iter().map(|s| (s.name.as_str(), s.dat.as_str())),
            ),
            revision,
        })
        .collect())
}

/// The actions on one DAT Revision: open its newest Audit, download its kept file, open its other Audits, then delete
/// it, which `ask_delete` asks you to confirm.
fn revision_actions(item: &RevisionItem, ask_delete: Callback<RevisionItem>) -> Vec<RowAction> {
    let audits = item.audits_newest_first();
    let mut actions = Vec::new();
    if let Some(latest) = audits.first() {
        actions.push(RowAction::go(
            Glyph::ClipboardList,
            format!("Open its latest audit, #{}", latest.audit),
            format!("/audits/{}", latest.audit),
        ));
    }
    actions.push(download_action(&item.revision));
    actions.extend(audits.iter().skip(1).map(|u| {
        RowAction::go(
            Glyph::ClipboardList,
            format!("Open audit #{} of {}", u.audit, u.source_set),
            format!("/audits/{}", u.audit),
        )
    }));
    let target = item.clone();
    actions.push(RowAction::destructive(
        Glyph::Trash2,
        "Delete revision",
        move || ask_delete.run(target.clone()),
    ));
    actions
}

/// Downloads the DAT Revision's kept file, or says it can't because the file is no longer kept.
fn download_action(r: &DatRevisionRecord) -> RowAction {
    if r.blob_present {
        RowAction::download(
            Glyph::Download,
            "Download DAT",
            api::url(&format!("/dat-revisions/{}/file", r.sha256)),
        )
    } else {
        RowAction::unavailable(Glyph::Download, "Can't download DAT: its file was deleted")
    }
}

/// Every DAT and its DAT Revisions, to name a DAT Revision by.
pub fn dats_resource() -> LocalResource<Result<Vec<Dat>, String>> {
    LocalResource::new(|| api::get::<Vec<Dat>>("/dats"))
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

/// A DAT Revision, named by its DAT and version.
#[component]
pub fn RevisionName(
    #[prop(into)] sha256: String,
    #[prop(optional, into)] version: Option<String>,
) -> impl IntoView {
    revision_text(dats_resource(), sha256, version)
}

/// The DATs screen: its tabs, the DAT Revisions and the cue packs, each in the URL's `tab`.
#[component]
pub fn DatRevisions() -> impl IntoView {
    let live = use_live();
    let changed = RwSignal::new(0u32);
    let cues = LocalResource::new(move || {
        live.settled.track();
        changed.track();
        cue_rows()
    });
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
            DatsTab::Revisions => view! { <RevisionsTab /> }.into_any(),
            DatsTab::CuePacks => view! { <CuePacksTab rows=cues changed /> }.into_any(),
        }}
    }
}

/// The DATs and their DAT Revisions, with their provenance, and the forms to import a DAT or a support file.
#[component]
fn RevisionsTab() -> impl IntoView {
    let live = use_live();
    let uploaded = RwSignal::new(0u32);
    let items = LocalResource::new(move || {
        live.settled.track();
        uploaded.track();
        revisions()
    });
    let rows = last_good_rows(move || items.get());
    let statuses =
        Signal::derive(move || present(rows.get().iter().map(RevisionItem::file_status)));
    let importing = RwSignal::new(false);
    let importing_support = RwSignal::new(false);
    let deleting = RwSignal::new(None::<RevisionItem>);
    let confirming = RwSignal::new(false);
    let ask_delete = Callback::new(move |item: RevisionItem| {
        deleting.set(Some(item));
        confirming.set(true);
    });
    let actions = vec![
        ToolAction::page(Glyph::Upload, "Import", move || importing.set(true)),
        ToolAction::page(Glyph::Upload, "Import support file", move || {
            importing_support.set(true)
        }),
    ];

    view! {
        <p class="lede">"Each import of a DAT file is a DAT revision, newest first within each DAT."</p>
        {move || match items.get() {
            None => view! { <Loading what="the DAT revisions" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <List
            id="dat-revisions"
            label="DATs"
            rows
            empty="No DAT revisions yet. Choose Import to add a DAT."
            placeholder="Filter by DAT, provider, version or file"
            actions
            row_actions=Callback::new(move |item: RevisionItem| revision_actions(&item, ask_delete))
            detail=Callback::new(revision_detail)
            legend=move || view! { <Legend statuses list="dat-revisions" /> }
        />
        <Help summary="About DAT revisions">
            <p>
                "Each revision is shown as its header describes it. When the header doesn't show who publishes the \
                 DAT, its provider is unknown."
            </p>
            <p>"Cue packs for a disc system's DAT are on the Cue packs tab."</p>
        </Help>
        <super::fetching::Fetching />
        <Drawer open=importing title="Import a DAT">
            <Upload on_done=Callback::new(move |_| uploaded.update(|n| *n += 1)) />
        </Drawer>
        <Drawer open=importing_support title="Import a MAME support file">
            <SupportFileUpload />
        </Drawer>
        <Drawer open=confirming title="Delete revision">
            {move || {
                deleting
                    .get()
                    .map(|item| {
                        view! {
                            <DeleteRevision
                                item
                                on_done=Callback::new(move |_| uploaded.update(|n| *n += 1))
                            />
                        }
                    })
            }}
        </Drawer>
    }
}

/// Every cue pack, and each DAT that lists cue sheets with no cue pack whose file is kept, as the Cue packs tab lists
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueCol {
    Status,
    Dat,
    File,
    Sheets,
    Origin,
    Imported,
}

impl ListRow for CueRow {
    type Col = CueCol;
    const COLUMNS: &'static [CueCol] = &[
        CueCol::Status,
        CueCol::Dat,
        CueCol::File,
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
            CueCol::File => Column::new(
                "file",
                "Cue pack",
                Width::Flex {
                    min: 9.0,
                    share: 2,
                },
            )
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
            CueRow::Pack { pack, .. } => format!(
                "{} {} {}",
                pack.dat,
                pack.file,
                origin_label(pack.origin)
            ),
            CueRow::Needs { dat, .. } => format!("{dat} {}", self.status().look().label),
        }
    }

    fn cell(&self, col: CueCol) -> AnyView {
        let pack = match self {
            CueRow::Pack { pack, .. } => Some(pack),
            CueRow::Needs { .. } => None,
        };
        match col {
            CueCol::Status => {
                view! { <StatusIcon status=self.status() tab_stop=false /> }.into_any()
            }
            CueCol::Dat => view! { <Clip text=self.dat().to_string() /> }.into_any(),
            CueCol::File => pack
                .map(|p| view! { <Clip text=p.file.clone() /> }.into_any())
                .unwrap_or_else(|| ().into_any()),
            CueCol::Sheets => pack.map(|p| p.cues.to_string()).unwrap_or_default().into_any(),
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
        let pack = |r: &CueRow| match r {
            CueRow::Pack { pack, .. } => Some(pack.clone()),
            CueRow::Needs { .. } => None,
        };
        let (a, b) = (pack(self), pack(other));
        match col {
            CueCol::Status => self.status().rank().cmp(&other.status().rank()),
            CueCol::Dat => self.dat().cmp(other.dat()),
            CueCol::File => a.map(|p| p.file).cmp(&b.map(|p| p.file)),
            CueCol::Sheets => a.map(|p| p.cues).cmp(&b.map(|p| p.cues)),
            CueCol::Origin => a
                .map(|p| origin_label(p.origin))
                .cmp(&b.map(|p| origin_label(p.origin))),
            CueCol::Imported => a.map(|p| p.imported_at).cmp(&b.map(|p| p.imported_at)),
        }
    }
}

/// The actions on a Cue packs row: importing a cue pack for a DAT that needs one, or removing a cue pack, which
/// `ask_remove` asks you to confirm.
fn cue_actions(
    row: &CueRow,
    ask_import: Callback<Option<String>>,
    ask_remove: Callback<CueRow>,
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
            let target = row.clone();
            let dat = pack.dat.clone();
            vec![
                RowAction::run(
                    Glyph::Upload,
                    format!("Import another cue pack for {dat}"),
                    move || ask_import.run(Some(dat.clone())),
                ),
                RowAction::destructive(Glyph::Trash2, "Remove cue pack", move || {
                    ask_remove.run(target.clone())
                }),
            ]
        }
    }
}

/// Every cue pack with its DAT, file, cue sheets, origin and whether its file is kept, and the DATs that need one,
/// with a strip of counts by status that filters the list, and `dat` in the URL narrowing it to one DAT.
#[component]
fn CuePacksTab(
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
    let removing = RwSignal::new(None::<CueRow>);
    let confirming = RwSignal::new(false);
    let ask_remove = Callback::new(move |row: CueRow| {
        removing.set(Some(row));
        confirming.set(true);
    });
    let actions = vec![ToolAction::page(Glyph::Upload, "Import cue pack", move || {
        ask_import.run(only_dat.get_untracked())
    })];
    let dats = Signal::derive(move || {
        let mut dats: Vec<String> = all.get().iter().map(|r| r.dat().to_string()).collect();
        dats.sort();
        dats.dedup();
        dats
    });
    let done = Callback::new(move |_| changed.update(|n| *n += 1));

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
            empty="No cue packs yet, and no DAT you imported lists cue sheets. Choose Import cue pack to add one."
            placeholder="Filter by DAT, file or origin"
            actions
            row_actions=Callback::new(move |row: CueRow| cue_actions(&row, ask_import, ask_remove))
            detail=Callback::new(cue_detail)
            filters=move || view! { <DatFilter dats /> }
            keep
            legend=move || view! { <Legend statuses list="cue-packs" /> }
        />
        <Help summary="About cue packs">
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
                "You can remove a cue pack no repair plan refers to. A DAT needs a cue pack when its newest revision \
                 lists cue sheets and no cue pack for it keeps its file."
            </p>
        </Help>
        <Drawer open=importing title="Import a cue pack">
            {move || {
                importing
                    .get()
                    .then(|| view! { <CuePackUpload dat=import_for.get_untracked() on_done=done /> })
            }}
        </Drawer>
        <Drawer open=confirming title="Remove cue pack">
            {move || {
                removing
                    .get()
                    .map(|row| view! { <RemoveCuePack row on_done=done /> })
            }}
        </Drawer>
    }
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
            source_sets,
        } => view! {
            <dl class="facts">
                <dt>"DAT"</dt>
                <dd>{dat}</dd>
                <dt>"Status"</dt>
                <dd><StatusBadge status /></dd>
                <dt>"Cue sheets"</dt>
                <dd>{format!("Its newest revision lists {}", sheets(cue_sheets))}</dd>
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
                    let href = model::set_href(&name);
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

/// Removing a cue pack after you confirm, or why the service refused.
#[component]
fn RemoveCuePack(row: CueRow, on_done: Callback<()>) -> impl IntoView {
    let CueRow::Pack {
        pack,
        newest,
        others_kept,
    } = row
    else {
        return ().into_any();
    };
    let said = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let sha = pack.sha256.clone();
    let remove = Action::new_local(move |_: &()| {
        let sha = sha.clone();
        async move { api::delete::<RemovedCuePack>(&format!("/cue-packs/{sha}")).await }
    });
    Effect::new(move || match remove.value().get() {
        Some(Ok(removed)) => {
            said.set(Some(removed_message(&removed)));
            on_done.run(());
        }
        Some(Err(message)) => problem.set(Some(message)),
        None => {}
    });
    let explain = removal_consequences(&pack, newest, others_kept);
    view! {
        <section aria-label="Remove cue pack">
            <p>{explain}</p>
            <div class="form">
                <button
                    type="button"
                    class="primary"
                    disabled=move || {
                        remove.pending().get() || said.with(Option::is_some)
                            || problem.with(Option::is_some)
                    }
                    on:click=move |_| {
                        remove.dispatch_local(());
                    }
                >
                    "Remove cue pack"
                </button>
            </div>
            {move || said.get().map(|said| view! { <Message kind=MessageKind::DONE>{said}</Message> })}
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </section>
    }
    .into_any()
}

/// What you're told deleting a DAT Revision does, before you confirm.
fn deletion_consequences(item: &RevisionItem) -> String {
    let r = &item.revision;
    let last = if item.revision_count <= 1 {
        format!(
            " It's the last revision of {}, so the DAT leaves this list too.",
            r.dat
        )
    } else {
        String::new()
    };
    format!(
        "Delete {}? It leaves this list and the store deletes its copy of the DAT file. No game file is \
         touched.{last} Importing the same file again adds it back.",
        item.title()
    )
}

/// Deleting a DAT Revision after you confirm, or why you can't yet.
#[component]
fn DeleteRevision(item: RevisionItem, on_done: Callback<()>) -> impl IntoView {
    let said = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);
    let sha = item.revision.sha256.clone();
    let delete = Action::new_local(move |_: &()| {
        let sha = sha.clone();
        async move { api::delete::<DeletedDatRevision>(&format!("/dat-revisions/{sha}")).await }
    });
    Effect::new(move || match delete.value().get() {
        Some(Ok(d)) => {
            let removed = if d.dat_removed {
                format!(
                    " {} has no revisions left, so it's gone from this list.",
                    d.dat
                )
            } else {
                String::new()
            };
            said.set(Some(format!("Deleted the revision.{removed}")));
            on_done.run(());
        }
        Some(Err(message)) => problem.set(Some(message)),
        None => {}
    });
    let blockers = item.revision.blockers.clone().unwrap_or_default();
    let explain = deletion_consequences(&item);
    view! {
        <section aria-label="Delete revision">
            {if blockers.is_empty() {
                view! {
                    <p>{explain}</p>
                    <div class="form">
                        <button
                            type="button"
                            class="primary"
                            disabled=move || delete.pending().get() || said.with(Option::is_some)
                            on:click=move |_| {
                                delete.dispatch_local(());
                            }
                        >
                            "Delete revision"
                        </button>
                    </div>
                }
                    .into_any()
            } else {
                view! {
                    <p>"You can't delete it yet. Nothing was changed."</p>
                    <Blockers blockers />
                }
                    .into_any()
            }}
            {move || said.get().map(|said| view! { <Message kind=MessageKind::DONE>{said}</Message> })}
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </section>
    }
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
                                let href = format!("/source-sets/{}", api::segment(&name));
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

/// `clause` as a sentence: its first letter capitalized, ending in a full stop.
fn sentence(clause: &str) -> String {
    let mut chars = clause.chars();
    match chars.next() {
        Some(first) => format!("{}{}.", first.to_uppercase(), chars.as_str()),
        None => String::new(),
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
    let dats = dats_resource();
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
                on_done.run(());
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
                            dats.get()
                                .and_then(Result::ok)
                                .unwrap_or_default()
                                .into_iter()
                                .map(|d| {
                                    let chosen = dat.as_deref() == Some(d.dat.as_str());
                                    view! {
                                        <option value=d.dat.clone() selected=chosen>
                                            {d.dat.clone()}
                                        </option>
                                    }
                                })
                                .collect_view()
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

fn revision_detail(item: RevisionItem) -> AnyView {
    let r = item.revision;
    let claim = |text: Option<String>| match text {
        Some(text) if !text.is_empty() => text.into_any(),
        _ => NOT_GIVEN.into_any(),
    };
    let link = |text: Option<String>| match text {
        Some(text) if !text.is_empty() => view! { <code class="path">{text}</code> }.into_any(),
        _ => NOT_GIVEN.into_any(),
    };
    view! {
        <dl class="facts">
            <dt>"DAT"</dt>
            <dd>{r.name.clone()}</dd>
            <dt>"Description"</dt>
            <dd>{claim(r.description.clone())}</dd>
            <dt>"Provider"</dt>
            <dd>{provider_label(&r).to_string()}</dd>
            <dt>"Author"</dt>
            <dd>{claim(r.author.clone())}</dd>
            <dt>"Version"</dt>
            <dd>{given(&r.version).to_string()}</dd>
            <dt>"Date"</dt>
            <dd>{given_or(r.date.as_deref()).to_string()}</dd>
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
            <dd>
                {if r.blob_present {
                    "Kept in the store"
                } else {
                    "Deleted from the store; the DAT revision is still recorded, and importing the same file again restores it"
                }}
            </dd>
            <dt>"Source sets"</dt>
            <dd>
                {if item.source_sets.is_empty() {
                    view! { "No source set uses this DAT" }.into_any()
                } else {
                    view! {
                        <ul>
                            {item
                                .source_sets
                                .into_iter()
                                .map(|name| {
                                    let href = format!("/source-sets/{}", api::segment(&name));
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
                }}
            </dd>
            <dt>"Audits"</dt>
            <dd>
                {if item.used_by.is_empty() {
                    view! { "No audit refers to it" }.into_any()
                } else {
                    view! {
                        <ul>
                            {item
                                .used_by
                                .into_iter()
                                .map(|u| {
                                    view! {
                                        <li>
                                            <A href=format!("/audits/{}", u.audit)>{format!("Audit #{}", u.audit)}</A>
                                            {format!(
                                                " of {}{}",
                                                u.source_set,
                                                if u.pruned { ", pruned" } else { "" },
                                            )}
                                        </li>
                                    }
                                })
                                .collect_view()}
                        </ul>
                    }
                        .into_any()
                }}
            </dd>
            {r
                .blockers
                .clone()
                .map(|blockers| {
                    view! {
                        <dt>"Deletion"</dt>
                        <dd>
                            {if blockers.is_empty() {
                                view! { "Nothing depends on it, so you can delete it" }.into_any()
                            } else {
                                view! { <Blockers blockers /> }.into_any()
                            }}
                        </dd>
                    }
                })}
            <dt>"Cue packs"</dt>
            <dd>
                {
                    let kept = item.cue_packs.iter().filter(|p| p.blob_present).count();
                    let text = match (item.cue_packs.len(), kept) {
                        (0, _) => "None for this DAT".to_string(),
                        (n, k) => format!("{n} for this DAT, {k} with its file kept"),
                    };
                    view! {
                        {text}
                        " "
                        <A href=cue_packs_href(Some(&r.dat))>"Open its cue packs"</A>
                    }
                }
            </dd>
        </dl>
    }
    .into_any()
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
                on_done.run(());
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

    fn revision(
        name: &str,
        provider: Option<&str>,
        version: &str,
        date: Option<&str>,
    ) -> RevisionItem {
        RevisionItem {
            revision: DatRevisionRecord {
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
                blockers: None,
            },
            used_by: Vec::new(),
            cue_packs: Vec::new(),
            source_sets: Vec::new(),
            revision_count: 1,
        }
    }

    #[test]
    fn search_matches_name_provider_version_and_file_but_not_the_sha256() {
        let item = revision(
            "Nintendo - Game Boy",
            Some("No-Intro"),
            "20261101-101010",
            None,
        );
        let text = item.search().to_lowercase();
        for word in [
            "game boy",
            "no-intro",
            "20261101-101010",
            "(20261101-101010).dat",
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
    fn an_unknown_provider_and_missing_date_and_version_say_so() {
        let item = revision("Homebrew", None, "", None);
        assert_eq!(provider_label(&item.revision), "Unknown");
        assert_eq!(given(&item.revision.version), "Not given");
        assert_eq!(given_or(item.revision.date.as_deref()), "Not given");
        assert!(item.search().to_lowercase().contains("unknown"));
        assert_eq!(item.title(), "Homebrew");

        let dated = revision(
            "Sony - PlayStation",
            Some("Redump"),
            "2026-11-01",
            Some("2026-11-01"),
        );
        assert_eq!(provider_label(&dated.revision), "Redump");
        assert_eq!(given_or(dated.revision.date.as_deref()), "2026-11-01");
        assert_eq!(dated.title(), "Sony - PlayStation 2026-11-01");
    }

    #[test]
    fn columns_sort_by_name_provider_date_and_source_sets() {
        let a = revision("A", Some("Redump"), "1", Some("2026-01-01"));
        let mut b = revision("B", None, "2", None);
        b.source_sets = vec!["gb".into(), "gbc".into()];
        assert_eq!(a.compare(&b, RevisionCol::Name), Ordering::Less);
        assert_eq!(a.compare(&b, RevisionCol::Provider), Ordering::Greater);
        assert_eq!(a.compare(&b, RevisionCol::Date), Ordering::Greater);
        assert_eq!(a.compare(&b, RevisionCol::SourceSets), Ordering::Less);
    }

    #[test]
    fn the_columns_fit_the_list_budget() {
        let widths: Vec<Width> = RevisionItem::COLUMNS
            .iter()
            .map(|&c| RevisionItem::column(c).width)
            .collect();
        let (_, min) = crate::parts::list_model::template(2.5, &widths, 2.25);
        assert!(min <= 50.0, "{min}rem");
    }

    #[test]
    fn the_cue_pack_columns_fit_the_list_budget() {
        let widths: Vec<Width> = CueRow::COLUMNS
            .iter()
            .map(|&c| CueRow::column(c).width)
            .collect();
        let (_, min) = crate::parts::list_model::template(2.5, &widths, 2.25);
        assert!(min <= 50.0, "{min}rem");
    }

    #[test]
    fn confirming_a_deletion_says_when_the_dat_leaves_with_its_last_revision() {
        let mut item = revision("Homebrew", Some("Mine"), "2", None);
        let last = deletion_consequences(&item);
        assert!(last.starts_with("Delete Homebrew 2?"), "{last}");
        assert!(last.contains("last revision of Mine/Homebrew"), "{last}");
        assert!(last.contains("No game file is touched"), "{last}");
        item.revision_count = 2;
        assert!(!deletion_consequences(&item).contains("last revision"));
    }

    #[test]
    fn a_blocker_reads_as_a_sentence() {
        assert_eq!(sentence("1 job is queued"), "1 job is queued.");
        assert_eq!(
            sentence("its DAT has an additions set"),
            "Its DAT has an additions set."
        );
    }

    #[test]
    fn the_source_sets_using_a_dat_are_those_bound_to_it() {
        let sets = [
            ("gb", "No-Intro/Nintendo - Game Boy"),
            ("psx", "Redump/Sony - PlayStation"),
            ("gb2", "No-Intro/Nintendo - Game Boy"),
        ];
        assert_eq!(
            using(
                "No-Intro/Nintendo - Game Boy",
                sets.iter().map(|&(n, d)| (n, d))
            ),
            vec!["gb".to_string(), "gb2".to_string()]
        );
    }

    #[test]
    fn a_kept_file_downloads_from_the_api_after_the_latest_audit_and_a_deleted_one_says_why_not() {
        let mut item = revision("Nintendo - Game Boy", Some("No-Intro"), "1", None);
        item.used_by = vec![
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
        ];
        let actions = revision_actions(&item, Callback::new(|_| {}));
        let labels: Vec<&str> = actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Open its latest audit, #7",
                "Download DAT",
                "Open audit #3 of gb",
                "Delete revision"
            ]
        );
        assert!(
            matches!(&actions[1].act, crate::parts::list::Act::Download(url)
                if url == "/api/v1/dat-revisions/254e0123456789abcdef/file"),
        );

        item.revision.blob_present = false;
        let actions = revision_actions(&item, Callback::new(|_| {}));
        assert_eq!(actions[1].label, "Can't download DAT: its file was deleted");
        assert!(matches!(
            actions[1].act,
            crate::parts::list::Act::Unavailable
        ));
    }
}
