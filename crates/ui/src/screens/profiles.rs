use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::{use_params_map, use_query_map};
use stage_select_api::arcade::same_name;
use stage_select_api::selection::{
    Category, Compilations, Outcome, SelectionOptions, SelectionProfile, SystemSettings,
};
use stage_select_api::{
    Preview, PreviewRequest, ProfileCheck, ProfileFolder, ProfileRecord, ProfileVersion,
    SavedProfile, SelectionRecord, SourceSetRecord, SourceSetSystem, Vocabulary,
};

use crate::api;
use crate::app::{Loading, navigator};
use crate::arcade_model::{stray_arcade_problem, use_global_arcade};
use crate::events::use_live;
use crate::model::{revision_label, short_sha, when};
use crate::parts::choice::Choice;
use crate::parts::help::Help;
use crate::parts::list::{Clip, Column, List, ListRow, Width, last_good_rows};
use crate::parts::message::{Message, MessageKind, Problem};
use crate::parts::outcome::JobOutcome;
use crate::parts::overlay::Drawer;
use crate::parts::pending::Pending;
use crate::parts::status::{GroupStatus, StatusCount};
use crate::parts::tabs::{Tab, Tabs, use_tab_keyed};
use crate::parts::url_state::use_query_edit;
use crate::parts::url_state::{query_string, use_list_query};
use crate::profiles_model::{
    DEFAULTS_LABEL, Draft, Drafts, NEW_NAME, PROFILE_SORTS, PreviewShown, SCOPE_KEY, Scope,
    comparison_line, draft_notice, preview_shown, profile_href, profile_line, profile_rows,
    reset_scope, save_label, save_request, saved_line, saved_on, scope_systems, sort_label,
    system_is_arcade, unsaved_changes, unsaved_line, uses_line, versions_line,
};
use crate::screens::arcade_settings::ArcadeSettingsForm;
use crate::screens::selection::{ChangesTable, ReleasesPanel, SelectionForm};
use crate::selection_model::{
    SelectionIndex, Setting, Source, add_item, group_counts, lines, move_item, preview_set,
    use_global_settings,
};

/// How long the editor waits after an edit before checking it and previewing it.
const DEBOUNCE: Duration = Duration::from_millis(500);
/// A preview slower than this switches its source set to the Preview button.
const SLOW_PREVIEW_MS: u64 = 2000;

pub fn category_label(category: Category) -> &'static str {
    match category {
        Category::AddOns => "Add-ons",
        Category::Aftermarket => "Aftermarket",
        Category::Applications => "Applications",
        Category::Audio => "Audio",
        Category::BadDumps => "Bad dumps",
        Category::Bios => "BIOS",
        Category::BonusDiscs => "Bonus discs",
        Category::Coverdiscs => "Coverdiscs",
        Category::Demos => "Demos, kiosks and samples",
        Category::Educational => "Educational",
        Category::Games => "Games",
        Category::Manuals => "Manuals",
        Category::Mia => "Missing in action",
        Category::Multimedia => "Multimedia",
        Category::Pirate => "Pirate",
        Category::Preproduction => "Preproduction",
        Category::Promotional => "Promotional",
        Category::Unlicensed => "Unlicensed",
        Category::Video => "Video",
    }
}

/// The page's head: its title, and the open profile's save, discard and count of unsaved changes beside "New
/// profile".
#[component]
fn ProfilesHead(#[prop(optional, into)] actions: Option<ViewFn>) -> impl IntoView {
    view! {
        <header class="page-head top">
            <div class="page-title">
                <h1>"Selection profiles"</h1>
            </div>
            <div class="page-actions">
                {actions.map(|a| a.run())}
                <A href="/new-profile" attr:class="button">"New profile"</A>
            </div>
        </header>
    }
}

thread_local! {
    /// Your unsaved changes per profile while the workbench is open, so that opening another profile, or a new one,
    /// and coming back keeps them. Gone on a reload.
    static DRAFTS: ArcRwSignal<Drafts> = ArcRwSignal::new(Drafts::default());
}

fn drafts() -> ArcRwSignal<Drafts> {
    DRAFTS.with(Clone::clone)
}

/// The profiles, in the page's first column: each a link to its editor, the open one marked current, filtered and
/// sorted by the URL's `q` and `sort`, which its links keep. It reads them again after every write, so that a save
/// shows its new version here.
#[component]
fn ProfileNav(#[prop(into)] current: Option<String>) -> impl IntoView {
    let writes = api::writes();
    let profiles = LocalResource::new(move || {
        writes.track();
        api::get::<Vec<ProfileRecord>>("/profiles")
    });
    let loaded = last_good_rows(move || profiles.get());
    let current = StoredValue::new(current);
    let (query, set_query) = use_list_query();
    let kept = drafts();
    let shown = Memo::new(move |_| {
        let q = query.get();
        loaded.with(|all| profile_rows(all, &q.filter, q.sort.as_ref()))
    });
    // What a link to a profile keeps of the list: its filter and sort.
    let keep = Memo::new(move |_| {
        let q = query.get();
        let pairs: Vec<(String, String)> = q
            .to_pairs()
            .into_iter()
            .filter(|(k, _)| matches!(*k, "q" | "sort"))
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        query_string(&pairs)
    });
    let sort_value = Memo::new(move |_| {
        query.with(|q| {
            q.sort
                .as_ref()
                .map(|s| format!("{}{}", if s.descending { "-" } else { "" }, s.column))
                .unwrap_or_default()
        })
    });
    let set_filter = move |text: String| {
        let mut q = query.get_untracked();
        q.filter = text;
        set_query.run(q);
    };
    let set_sort = move |value: String| {
        let mut q = query.get_untracked();
        q.sort = crate::parts::url_state::ListQuery::from_pairs([("sort", value.as_str())]).sort;
        set_query.run(q);
    };
    view! {
        <nav class="pane plist" aria-labelledby="plist-title">
            <div class="pane-head">
                <h2 id="plist-title">"Profiles"</h2>
            </div>
            <div class="plist-tools">
                <label>
                    <span class="visually-hidden">"Filter profiles"</span>
                    <input
                        type="search"
                        placeholder="Filter by name or saver"
                        prop:value=move || query.with(|q| q.filter.clone())
                        on:input=move |ev| set_filter(event_target_value(&ev))
                    />
                </label>
                <label>
                    <span class="visually-hidden">"Sort profiles"</span>
                    <select
                        prop:value=sort_value
                        on:change=move |ev| set_sort(event_target_value(&ev))
                    >
                        {move || {
                            let now = sort_value.get();
                            let known = PROFILE_SORTS.iter().any(|(k, _)| *k == now);
                            (!known)
                                .then(|| view! { <option value=now.clone() selected=true>{sort_label(&now)}</option> })
                        }}
                        {PROFILE_SORTS
                            .iter()
                            .map(|(value, label)| {
                                let value = *value;
                                view! {
                                    <option value=value selected=move || sort_value.with(|s| s == value)>
                                        {*label}
                                    </option>
                                }
                            })
                            .collect_view()}
                    </select>
                </label>
            </div>
            {move || match profiles.get() {
                None => view! { <Loading what="the selection profiles" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <ul>
                {move || {
                    let keep = keep.get();
                    shown
                        .get()
                        .into_iter()
                        .map(|record| {
                            let here = current.with_value(|c| c.as_deref() == Some(record.name.as_str()));
                            let retired = record
                                .retired_at
                                .is_some()
                                .then(|| view! { " " <span class="tag">"Retired"</span> });
                            let name = record.name.clone();
                            let kept = kept.clone();
                            let unsaved = move || {
                                kept.with(|d| d.has(Some(&name)))
                                    .then(|| view! { " " <span class="tag">"Unsaved"</span> })
                            };
                            view! {
                                <li>
                                    <A
                                        href=format!("{}{keep}", profile_href(&record.name))
                                        attr:aria-current=here.then_some("page")
                                    >
                                        <span class="plist-name">{record.name.clone()} {retired} {unsaved}</span>
                                        <small class="data">{profile_line(&record)}</small>
                                        {saved_on(&record).map(|s| view! { <small class="data">{s}</small> })}
                                    </A>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
            {move || {
                (shown.with(Vec::is_empty) && loaded.with(|l| !l.is_empty()))
                    .then(|| view! { <p class="note">"No profile matches the filter."</p> })
            }}
            {move || {
                profiles
                    .get()
                    .and_then(Result::ok)
                    .filter(Vec::is_empty)
                    .map(|_| view! { <p class="note">"No selection profiles yet."</p> })
            }}
        </nav>
    }
}

/// The help every Profiles page ends with.
#[component]
fn ProfileHelp() -> impl IntoView {
    view! {
        <Help summary="What a selection profile is">
            <p>
                "A selection profile holds your settings for choosing one version per game, and your choices where \
                you want something else. Its defaults apply to every system; a system's own settings replace them \
                there. Every save is kept as a new version. A library folder built with an older version isn't on \
                the newest until you plan and run its next build."
            </p>
        </Help>
    }
}

/// The profiles, with none open. An old link to the list with a profile open (`?row=<name>`) opens that profile.
#[component]
pub fn Profiles() -> impl IntoView {
    let query = use_query_map();
    let go = navigator();
    Effect::new(move || {
        if let Some(row) = query.with(|q| q.get("row")).filter(|r| !r.is_empty()) {
            go.run(profile_href(&row));
        }
    });
    view! {
        <ProfilesHead />
        <div class="profiles-work none-open">
            <ProfileNav current=None />
            <section class="pane" aria-labelledby="none-open-title">
                <div class="pane-head">
                    <h2 id="none-open-title">"No profile open"</h2>
                </div>
                <div class="pane-body">
                    <p class="note">
                        "Choose a profile to edit its settings and preview what it selects. To make a new one, \
                        choose New profile: it starts from the defaults, and you preview what they select, change \
                        anything you like, then confirm."
                    </p>
                </div>
            </section>
        </div>
        <ProfileHelp />
    }
}

/// The first run: an unsaved draft with no settings, which means the defaults.
#[component]
pub fn NewProfile() -> impl IntoView {
    view! {
        <Editor name=None initial=None />
        <ProfileHelp />
    }
}

/// One selection profile: its editor on the newest version and its preview, then what uses it and retiring it.
#[component]
pub fn ProfileScreen() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let name = Memo::new(move |_| params.read().get("name").unwrap_or_default());
    let refresh = RwSignal::new(0u64);
    let record = LocalResource::new(move || {
        refresh.track();
        let name = name.get();
        async move { api::get::<ProfileRecord>(&profile_href(&name)).await }
    });
    // A memo, so that a tab opening (a change to the query) leaves the editor and its draft in place.
    let just_saved = Memo::new(move |_| {
        let q = query.read();
        let version = q.get("saved")?.parse::<u32>().ok()?;
        Some((version, q.get("job").and_then(|j| j.parse::<i64>().ok())))
    });
    let retiring = RwSignal::new(false);
    move || match record.get() {
        None => view! {
            <ProfilesHead />
            <Loading what="the selection profile" />
        }
        .into_any(),
        Some(Err(message)) => view! {
            <ProfilesHead />
            <div class="profiles-work none-open">
                <ProfileNav current=Some(name.get_untracked()) />
                <section class="pane">
                    <Problem message />
                </section>
            </div>
        }
        .into_any(),
        Some(Ok(record)) => {
            let live = live_record(record.clone());
            view! {
            <Editor
                name=Some(record.name.clone())
                initial=record.latest.clone()
                record=live
                on_retire=Callback::new(move |()| {
                    retiring.set(true);
                    request_animation_frame(|| {
                        if let Some(fold) = document().get_element_by_id("retire") {
                            fold.scroll_into_view();
                        }
                    });
                })
                saved_before=Signal::derive(move || just_saved.get())
            />
            <Uses record=live />
            <Retirement record refresh open=retiring />
            <ProfileHelp />
            }
            .into_any()
        }
    }
}

/// The profile as the Service has it now, read again after every write and settled job from `record` on, so that a
/// save or a build shows in what uses it; the editor, which owns the draft, is left alone.
fn live_record(record: ProfileRecord) -> Signal<ProfileRecord> {
    let name = record.name.clone();
    let writes = api::writes();
    let settled = use_live().settled;
    let fetched = LocalResource::new(move || {
        writes.track();
        settled.track();
        let path = profile_href(&name);
        async move { api::get::<ProfileRecord>(&path).await.ok() }
    });
    Memo::new(move |prev: Option<&ProfileRecord>| {
        fetched
            .get()
            .flatten()
            .or_else(|| prev.cloned())
            .unwrap_or_else(|| record.clone())
    })
    .into()
}

/// What uses the profile, in tabs under its editor: the library folders bound to it, its previews and its versions.
/// The tabs live in the URL's `uses`, so that opening one leaves the editor's scope and its draft in place.
#[component]
fn Uses(record: Signal<ProfileRecord>) -> impl IntoView {
    let uses = use_tab_keyed("uses");
    let open = Memo::new(move |_| uses.current());
    let tabs = Signal::derive(move || {
        let open = open.get();
        let folders = record.with(|r| r.library_folders.len());
        [
            (None, format!("Library folders ({folders})")),
            (Some("previews"), "Previews".to_string()),
            (Some("versions"), "Versions".to_string()),
        ]
        .into_iter()
        .map(|(key, label)| Tab::new(uses.href(key), label, open.as_deref() == key))
        .collect::<Vec<_>>()
    });
    view! {
        <section class="uses" id="uses" aria-label="What uses this profile">
            <Tabs label="What uses this profile" tabs />
            {move || {
                let name = record.with_untracked(|r| r.name.clone());
                match open.get().as_deref() {
                    Some("previews") => view! { <Previews name /> }.into_any(),
                    Some("versions") => view! { <Versions name /> }.into_any(),
                    _ => view! { <Folders record /> }.into_any(),
                }
            }}
        </section>
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCol {
    Folder,
    Built,
}

/// A library folder bound to the profile, and the profile's newest version.
#[derive(Clone, PartialEq)]
struct FolderRow(ProfileFolder, Option<u32>);

impl ListRow for FolderRow {
    type Col = FolderCol;
    const COLUMNS: &'static [FolderCol] = &[FolderCol::Folder, FolderCol::Built];

    fn column(col: FolderCol) -> Column {
        match col {
            FolderCol::Folder => Column::new(
                "folder",
                "Library folder",
                Width::Flex {
                    min: 14.0,
                    share: 3,
                },
            )
            .sortable(),
            FolderCol::Built => Column::new("built", "Built with", Width::Fixed(8.0))
                .sortable()
                .hint("The version of this profile its current build used"),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        folder_location(&self.0)
    }

    fn search(&self) -> String {
        folder_location(&self.0)
    }

    fn cell(&self, col: FolderCol) -> AnyView {
        match col {
            FolderCol::Folder => view! { <Clip text=folder_location(&self.0) /> }.into_any(),
            FolderCol::Built => built_with(self.0.built_version, self.1).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FolderCol) -> std::cmp::Ordering {
        match col {
            FolderCol::Folder => folder_location(&self.0).cmp(&folder_location(&other.0)),
            FolderCol::Built => self.0.built_version.cmp(&other.0.built_version),
        }
    }

    fn href(&self) -> Option<String> {
        Some(crate::system_model::build::folder_link(self.0.id))
    }
}

fn folder_location(f: &ProfileFolder) -> String {
    format!("{}: {}", f.root, f.path)
}

/// The version a folder's current build used, terse, saying when it is the newest.
fn built_with(built: Option<u32>, newest: Option<u32>) -> String {
    match built {
        None => "Not built".to_string(),
        Some(v) if Some(v) == newest => format!("{v}, newest"),
        Some(v) => format!("Version {v}"),
    }
}

fn folder_detail(row: FolderRow) -> AnyView {
    let (f, newest) = (row.0, row.1);
    let note = match (f.built_version, newest) {
        (None, _) => {
            "Not built yet: plan a build from the folder to build this profile's selection."
                .to_string()
        }
        (Some(v), Some(n)) if v < n => format!(
            "Built with version {v}. Version {n} is newer: the folder says whether it changes its games, and you can plan a build from there."
        ),
        (Some(v), _) => format!("Built with version {v}, the newest."),
    };
    view! { <p>{note}</p> }.into_any()
}

/// The library folders bound to the profile, each against its newest version.
fn folder_rows(record: &ProfileRecord) -> Vec<FolderRow> {
    let newest = record.latest.as_ref().map(|v| v.version);
    record
        .library_folders
        .iter()
        .map(|f| FolderRow(f.clone(), newest))
        .collect()
}

/// The library folders bound to the profile.
#[component]
fn Folders(record: Signal<ProfileRecord>) -> impl IntoView {
    let rows = Signal::derive(move || Arc::new(record.with(folder_rows)));
    view! {
        <List
            id="profile-folders"
            label="Library folders"
            rows
            empty="No library folder uses this profile yet. Make one from a selection or a source set."
            placeholder="Filter by library folder"
            detail=Callback::new(folder_detail)
            scope="folders"
        />
    }
}

/// Retiring the profile, which hides it from new choices and keeps its versions for the selections that used them,
/// or restoring it.
#[component]
fn Retirement(
    record: ProfileRecord,
    refresh: RwSignal<u64>,
    open: RwSignal<bool>,
) -> impl IntoView {
    let problem = RwSignal::new(None::<String>);
    let retired = record.retired_at.clone();
    let path = format!(
        "{}/{}",
        profile_href(&record.name),
        if retired.is_some() {
            "restoration"
        } else {
            "retirement"
        }
    );
    let act = move |_| {
        let path = path.clone();
        leptos::task::spawn_local(async move {
            match api::post::<_, ProfileRecord>(&path, &()).await {
                Ok(_) => refresh.update(|n| *n += 1),
                Err(message) => problem.set(Some(message)),
            }
        });
    };
    let (lede, label) = match &retired {
        Some(at) => (
            format!(
                "You retired this profile {}. It isn't offered for new selections or library folders; its versions \
                stay for the selections that used them. Restore it to offer it again.",
                when(at)
            ),
            "Restore",
        ),
        None => (
            "Retiring hides the profile from new selections and library folders. Its versions stay for the \
            selections that used them, and you can restore it later."
                .to_string(),
            "Retire",
        ),
    };
    view! {
        <details
            class="lifecycle"
            id="retire"
            prop:open=open
            on:toggle=move |ev| {
                use wasm_bindgen::JsCast;
                if let Some(d) = ev
                    .target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                {
                    open.set(d.has_attribute("open"));
                }
            }
        >
            <summary>{label}</summary>
            <p>{lede}</p>
            <button type="button" on:click=act>{label}</button>
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </details>
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewCol {
    Selection,
    SourceSet,
    Version,
    Made,
    Kept,
    Review,
}

/// A selection of the profile that no library folder uses.
#[derive(Clone, PartialEq)]
struct PreviewRow(SelectionRecord);

impl ListRow for PreviewRow {
    type Col = PreviewCol;
    const COLUMNS: &'static [PreviewCol] = &[
        PreviewCol::Selection,
        PreviewCol::SourceSet,
        PreviewCol::Version,
        PreviewCol::Made,
        PreviewCol::Kept,
        PreviewCol::Review,
    ];

    fn column(col: PreviewCol) -> Column {
        match col {
            PreviewCol::Selection => Column::new("selection", "Selection", Width::Fixed(7.0))
                .numeric()
                .sortable(),
            PreviewCol::SourceSet => Column::new(
                "source-set",
                "Source set",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            PreviewCol::Version => Column::new("version", "Version", Width::Fixed(5.5))
                .numeric()
                .sortable()
                .hint("The profile version it selected with"),
            PreviewCol::Made => Column::new("made", "Made", Width::Fixed(11.0)).sortable(),
            PreviewCol::Kept => Column::new("kept", "Kept", Width::Fixed(5.5))
                .numeric()
                .sortable()
                .hint("Games it keeps"),
            PreviewCol::Review => Column::new("review", "To review", Width::Fixed(6.5))
                .numeric()
                .sortable()
                .hint("Game groups that need a decision from you"),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        format!("Selection #{}", self.0.id)
    }

    fn search(&self) -> String {
        format!("#{} {}", self.0.id, self.0.source_set)
    }

    fn cell(&self, col: PreviewCol) -> AnyView {
        let s = &self.0;
        match col {
            PreviewCol::Selection => format!("#{}", s.id).into_any(),
            PreviewCol::SourceSet => view! { <Clip text=s.source_set.clone() /> }.into_any(),
            PreviewCol::Version => s.profile.version.to_string().into_any(),
            PreviewCol::Made => view! { <Clip text=when(&s.created_at) /> }.into_any(),
            PreviewCol::Kept => s.summary.kept.to_string().into_any(),
            PreviewCol::Review => s.summary.needs_review().to_string().into_any(),
        }
    }

    fn compare(&self, other: &Self, col: PreviewCol) -> std::cmp::Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            PreviewCol::Selection => a.id.cmp(&b.id),
            PreviewCol::SourceSet => a.source_set.cmp(&b.source_set),
            PreviewCol::Version => a.profile.version.cmp(&b.profile.version),
            PreviewCol::Made => a.created_at.cmp(&b.created_at),
            PreviewCol::Kept => a.summary.kept.cmp(&b.summary.kept),
            PreviewCol::Review => a.summary.needs_review().cmp(&b.summary.needs_review()),
        }
    }

    fn href(&self) -> Option<String> {
        Some(format!("/selections/{}", self.0.id))
    }
}

fn preview_detail(row: PreviewRow) -> AnyView {
    let s = row.0;
    view! {
        <dl class="facts">
            <dt>"Source set"</dt>
            <dd>{s.source_set.clone()}</dd>
            <dt>"Profile version"</dt>
            <dd>{s.profile.version}</dd>
            <dt>"Made"</dt>
            <dd>{when(&s.created_at)}</dd>
            <dt>"Kept"</dt>
            <dd>{s.summary.kept}</dd>
            <dt>"To review"</dt>
            <dd>{s.summary.needs_review()}</dd>
        </dl>
    }
    .into_any()
}

/// The profile's previews: its Selections no Library Folder uses. A Source Set's page lists only the Selections
/// its Library Folders use.
#[component]
fn Previews(name: String) -> impl IntoView {
    let live = use_live();
    let path = format!("/selections?profile={}", api::segment(&name));
    let selections = LocalResource::new(move || {
        live.settled.track();
        let path = path.clone();
        async move { api::get::<Vec<SelectionRecord>>(&path).await }
    });
    let all = last_good_rows(move || selections.get());
    let rows = Signal::derive(move || {
        all.with(|all| {
            Arc::new(
                all.iter()
                    .filter(|s| s.library_folders.is_empty() && !s.pruned)
                    .cloned()
                    .map(PreviewRow)
                    .collect::<Vec<_>>(),
            )
        })
    });
    let previewing = RwSignal::new(false);
    view! {
        <section aria-label="Previews">
            <div class="actions">
                <button type="button" on:click=move |_| previewing.set(true)>
                    "Preview a selection"
                </button>
            </div>
            {move || match selections.get() {
                None => view! { <Loading what="the previews" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <List
                id="previews"
                label="Previews"
                rows
                empty="None yet."
                placeholder="Filter by selection or source set"
                detail=Callback::new(preview_detail)
                scope="previews"
            />
            <Help summary="What a preview is">
                <p>
                    "Selections of this profile that no library folder uses: previews of what it would keep from a \
                    source set. Open one to review it, or to create a library folder from it."
                </p>
            </Help>
            <Drawer open=previewing title="Preview a selection">
                <SelectionForm profile=Some(name.clone()) source_set=None />
            </Drawer>
        </section>
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VersionCol {
    Version,
    Saved,
    SavedBy,
    Sha,
}

#[derive(Clone, PartialEq)]
struct VersionRow(ProfileVersion);

impl ListRow for VersionRow {
    type Col = VersionCol;
    const COLUMNS: &'static [VersionCol] = &[
        VersionCol::Version,
        VersionCol::Saved,
        VersionCol::SavedBy,
        VersionCol::Sha,
    ];

    fn column(col: VersionCol) -> Column {
        match col {
            VersionCol::Version => Column::new("version", "Version", Width::Fixed(5.5))
                .numeric()
                .sortable(),
            VersionCol::Saved => Column::new("saved", "Saved", Width::Fixed(11.0)).sortable(),
            VersionCol::SavedBy => {
                Column::new("saved-by", "Saved by", Width::Flex { min: 8.0, share: 2 }).sortable()
            }
            VersionCol::Sha => {
                Column::new("sha256", "SHA-256", Width::Fixed(9.0)).hint("The start of its SHA-256")
            }
        }
    }

    fn key(&self) -> String {
        self.0.version.to_string()
    }

    fn title(&self) -> String {
        format!("Version {}", self.0.version)
    }

    fn search(&self) -> String {
        format!("{} {} {}", self.0.version, self.0.saved_by, self.0.sha256)
    }

    fn cell(&self, col: VersionCol) -> AnyView {
        let v = &self.0;
        match col {
            VersionCol::Version => v.version.to_string().into_any(),
            VersionCol::Saved => view! { <Clip text=when(&v.saved_at) /> }.into_any(),
            VersionCol::SavedBy => view! { <Clip text=v.saved_by.clone() /> }.into_any(),
            VersionCol::Sha => {
                view! { <code class="hash small">{short_sha(&v.sha256).to_string()}</code> }
                    .into_any()
            }
        }
    }

    fn compare(&self, other: &Self, col: VersionCol) -> std::cmp::Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            VersionCol::Version => a.version.cmp(&b.version),
            VersionCol::Saved => a.saved_at.cmp(&b.saved_at),
            VersionCol::SavedBy => a.saved_by.cmp(&b.saved_by),
            VersionCol::Sha => a.sha256.cmp(&b.sha256),
        }
    }
}

fn version_detail(row: VersionRow) -> AnyView {
    let v = row.0;
    view! {
        <dl class="facts">
            <dt>"Saved"</dt>
            <dd>{format!("{} by {}", when(&v.saved_at), v.saved_by)}</dd>
            <dt>"SHA-256"</dt>
            <dd>
                <code class="hash">{v.sha256.clone()}</code>
            </dd>
        </dl>
    }
    .into_any()
}

#[component]
fn Versions(name: String) -> impl IntoView {
    let path = format!("{}/versions", profile_href(&name));
    let writes = api::writes();
    let versions = LocalResource::new(move || {
        // Again after a save, which makes a version.
        writes.track();
        let path = path.clone();
        async move { api::get::<Vec<ProfileVersion>>(&path).await }
    });
    let loaded = last_good_rows(move || versions.get());
    let rows = Signal::derive(move || {
        loaded.with(|v| Arc::new(v.iter().cloned().map(VersionRow).collect::<Vec<_>>()))
    });
    view! {
        <section aria-label="Versions">
            {move || match versions.get() {
                None => view! { <Loading what="the versions" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <List
                id="versions"
                label="Versions"
                rows
                empty="No versions saved yet."
                placeholder="Filter by version, who saved it or SHA-256"
                detail=Callback::new(version_detail)
                scope="versions"
            />
            <Help summary="Newest first. Versions are never changed or deleted.">
                <p>
                    "Every save is kept as a new version. A selection names the version it was made with, so \
                    you can always see which settings chose it."
                </p>
            </Help>
        </section>
    }
}

/// A new profile's first save, from the URL: the version it made, and the selection job it queued.
type JustSaved = (u32, Option<i64>);

/// Runs `f` once edits have paused for [`DEBOUNCE`], unless the editor is gone by then.
fn debouncer(f: impl Fn() + Clone + 'static) -> impl Fn() + Clone + 'static {
    let pending = StoredValue::new(None::<TimeoutHandle>);
    on_cleanup(move || {
        if let Some(Some(handle)) = pending.try_get_value() {
            handle.clear();
        }
    });
    move || {
        if let Some(handle) = pending.get_value() {
            handle.clear();
        }
        pending.set_value(set_timeout_with_handle(f.clone(), DEBOUNCE).ok());
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PreviewMode {
    Live,
    /// Previews of this source set were slow, so they run on the Preview button.
    Button,
}

/// The editor: the page's head with Save, the profiles, the open profile's settings for the scope in the URL (its
/// defaults or one system's), and a live preview of the unsaved changes against a source set you pick.
#[component]
fn Editor(
    name: Option<String>,
    initial: Option<ProfileVersion>,
    /// The saved profile as the Service has it now, for what its editor's foot says uses it; none for a new one.
    #[prop(optional)]
    record: Option<Signal<ProfileRecord>>,
    /// Opens the fold that retires the profile.
    #[prop(optional)]
    on_retire: Option<Callback<()>>,
    /// The version a new profile's first save made, and the selection job it queued, from the URL.
    #[prop(optional)]
    saved_before: Option<Signal<Option<JustSaved>>>,
) -> impl IntoView {
    let go = navigator();
    let existing = name.is_some();
    let current = name.clone();
    // Your changes from when you last left this profile, if you left any unsaved.
    let kept = drafts().with_untracked(|d| d.get(current.as_deref()).cloned());
    let name = RwSignal::new(match &kept {
        Some(d) if !existing => d.name.clone(),
        _ => name.unwrap_or_else(|| NEW_NAME.to_string()),
    });
    let latest = RwSignal::new(initial.clone());
    let newest_profile = initial.map(|v| v.profile).unwrap_or_default();
    let base = RwSignal::new(match &kept {
        Some(d) => d.base,
        None => latest.with_untracked(|l| l.as_ref().map(|v| v.version)),
    });
    let saved = RwSignal::new(
        kept.as_ref()
            .map_or(newest_profile.clone(), |d| d.saved.clone()),
    );
    let profile = RwSignal::new(kept.map_or(newest_profile, |d| d.profile));
    {
        let key = current.clone();
        Effect::new(move || {
            let draft = Draft {
                base: base.get(),
                saved: saved.get(),
                profile: profile.get(),
                name: name.get(),
            };
            drafts().update(|d| d.keep(key.as_deref(), draft));
        });
    }
    // Back to the newest version, dropping your changes.
    let discard = move || {
        let newest = latest.get_untracked();
        base.set(newest.as_ref().map(|v| v.version));
        let p = newest.map(|v| v.profile).unwrap_or_default();
        saved.set(p.clone());
        profile.set(p);
    };
    let stale_draft = Memo::new(move |_| {
        draft_notice(base.get(), latest.with(|l| l.as_ref().map(|v| v.version)))
    });
    let changes = Memo::new(move |_| profile.with(|p| saved.with(|s| unsaved_changes(s, p))));
    let dirty = Memo::new(move |_| changes.get() > 0);
    let vocabulary = LocalResource::new(|| api::get::<Vocabulary>("/vocabulary"));
    let sets = LocalResource::new(|| api::get::<Vec<SourceSetRecord>>("/source-sets"));
    // The system of every registered source set, so that each is a scope before anything was previewed. Without
    // the engine there are none, and the preview says why.
    let registered = LocalResource::new(|| api::get::<Vec<SourceSetSystem>>("/systems"));
    let set = RwSignal::new(String::new());

    let problems = RwSignal::new(Vec::<String>::new());
    let check = debouncer(move || {
        let request = profile.get_untracked();
        leptos::task::spawn_local(async move {
            match api::post::<_, ProfileCheck>("/check", &request).await {
                Ok(check) => problems.set(check.problems),
                Err(message) => problems.set(vec![message]),
            }
        });
    });
    Effect::new(move || {
        profile.track();
        check();
    });

    // The last preview, with the source set and the settings it was made of.
    let preview = RwSignal::new(None::<(String, SelectionProfile, Result<Arc<Preview>, String>)>);
    let running = RwSignal::new(false);
    let slow = RwSignal::new(BTreeSet::<String>::new());
    let mode = Memo::new(move |_| {
        if set.with(|s| slow.with(|slow| slow.contains(s))) {
            PreviewMode::Button
        } else {
            PreviewMode::Live
        }
    });
    let sequence = StoredValue::new(0u64);
    // The request in flight, aborted when a newer preview starts or the editor goes, so that the Service stops
    // the engine run instead of finishing it for nobody.
    let in_flight = StoredValue::new_local(None::<web_sys::AbortController>);
    let abort = move || {
        if let Some(Some(controller)) = in_flight.try_update_value(Option::take) {
            controller.abort();
        }
    };
    on_cleanup(abort);
    let run_preview = move || {
        let source_set = set.get_untracked();
        if source_set.is_empty() {
            return;
        }
        let made_of = profile.get_untracked();
        let request = PreviewRequest {
            source_set: source_set.clone(),
            revision: None,
            profile: made_of.clone(),
        };
        let n = sequence.get_value() + 1;
        sequence.set_value(n);
        running.set(true);
        abort();
        let controller = web_sys::AbortController::new().ok();
        let signal = controller.as_ref().map(web_sys::AbortController::signal);
        in_flight.set_value(controller);
        leptos::task::spawn_local(async move {
            let result = api::post_until::<_, Preview>("/preview", &request, signal.as_ref()).await;
            // A newer preview superseded this one, or the editor is gone.
            if sequence.try_get_value() != Some(n) {
                return;
            }
            running.set(false);
            if let Ok(p) = &result
                && p.elapsed_ms > SLOW_PREVIEW_MS
            {
                slow.update(|s| {
                    s.insert(source_set.clone());
                });
            }
            preview.set(Some((source_set, made_of, result.map(Arc::new))));
        });
    };
    let live_preview = debouncer(run_preview);
    Effect::new(move || {
        profile.track();
        set.track();
        if mode.get_untracked() == PreviewMode::Live {
            live_preview();
        }
    });

    // The scope lives in the URL's `system`, so that a link can open one system's settings and a reload keeps it.
    let query = use_query_map();
    let edit_query = use_query_edit();
    let scope = Memo::new(move |_| {
        query.with(|q| Scope::from_query(q.latest_values().map(|(k, v)| (k.as_ref(), v))))
    });
    let choose_scope = move |next: Scope| {
        edit_query.run(vec![
            (SCOPE_KEY, next.system().map(str::to_owned)),
            ("tab", None),
        ]);
    };

    // How the last preview stands against the source set and the settings in view now.
    let shown = Memo::new(move |_| {
        preview.with(|p| {
            p.as_ref().map(|(made_set, made_of, _)| {
                set.with(|s| profile.with(|now| preview_shown(made_set, made_of, s, now)))
            })
        })
    });
    // The System the last preview was of, and whether it was an Arcade DAT's.
    let previewed = Memo::new(move |_| {
        preview.with(|p| match p {
            Some((_, _, Ok(p))) => Some((
                p.selection.system.clone(),
                p.selection.pins.arcade.is_some(),
            )),
            _ => None,
        })
    });
    let previewed_system = Memo::new(move |_| previewed.get().map(|(s, _)| s));
    let systems_loaded = registered;
    let registered = Memo::new(move |_| registered.get().and_then(Result::ok).unwrap_or_default());
    // Whether the registered source sets' systems are known: loaded, or failed, which leaves only the profile and
    // the preview to tell an arcade system.
    let known = Memo::new(move |_| systems_loaded.with(Option::is_some));
    let systems = Memo::new(move |_| {
        let previewed = previewed_system.get();
        let scope = scope.get();
        registered.with(|r| {
            profile.with(|p| {
                scope_systems(
                    p,
                    r.iter().filter_map(|s| s.system.as_deref()),
                    previewed.as_deref(),
                    &scope,
                )
            })
        })
    });
    // Whether the open system takes arcade settings, the arcade selector's; none until that is known, so that its
    // form and its reset never guess.
    let arcade = Memo::new(move |_| {
        let scope = scope.get();
        let system = scope.system()?;
        let previewed = previewed.get();
        let loaded = known.get();
        registered.with(|r| {
            profile.with(|p| {
                system_is_arcade(
                    system,
                    loaded.then_some(r.as_slice()),
                    previewed.as_ref().map(|(s, a)| (s.as_str(), *a)),
                    p,
                )
            })
        })
    });
    // A system's settings preview against its source set, once the systems are known; otherwise the first source
    // set.
    Effect::new(move || {
        let scope = scope.get();
        let first = sets.with(|s| match s {
            Some(Ok(sets)) => sets.first().map(|s| s.name.clone()),
            _ => None,
        });
        let known = systems_loaded.with(|r| match r {
            Some(Ok(r)) => Some(r.clone()),
            _ => None,
        });
        let next = set.with_untracked(|current| {
            preview_set(current, scope.system(), known.as_deref(), first.as_deref())
        });
        if let Some(next) = next {
            set.set(next);
        }
    });

    let queue = RwSignal::new(true);
    let outcome = RwSignal::new(None::<Result<SavedProfile, String>>);
    let saving = RwSignal::new(false);
    let save = move |_| {
        let target = name.get_untracked().trim().to_string();
        let then_select = queue.get_untracked().then(|| set.get_untracked());
        let request = save_request(
            profile.get_untracked(),
            base.get_untracked(),
            then_select.as_deref(),
        );
        let path = format!("{}/versions", profile_href(&target));
        saving.set(true);
        leptos::task::spawn_local(async move {
            let result = api::post::<_, SavedProfile>(&path, &request).await;
            saving.set(false);
            match result {
                Ok(done) if !existing => {
                    drafts().update(|d| d.forget(None));
                    let job = done
                        .jobs
                        .first()
                        .map(|j| format!("&job={}", j.id))
                        .unwrap_or_default();
                    go.run(format!(
                        "{}?saved={}{job}",
                        profile_href(&target),
                        done.version.version
                    ));
                }
                Ok(done) => {
                    base.set(Some(done.version.version));
                    latest.set(Some(done.version.clone()));
                    saved.set(done.version.profile.clone());
                    outcome.set(Some(Ok(done)));
                }
                // A refusal, such as another version saved meanwhile, keeps your changes in the editor.
                Err(message) => outcome.set(Some(Err(message))),
            }
        });
    };
    let can_save = move || {
        !saving.get()
            && problems.with(Vec::is_empty)
            && !name.with(|n| n.trim().is_empty())
            && (base.get().is_none() || dirty.get())
    };
    // Held while the open system's type is unknown, so it never resets to the other type's defaults.
    let reset_held = move || scope.with(|s| s.system().is_some()) && arcade.get().is_none();
    let reset = move |_| {
        let scope = scope.get_untracked();
        let Some(is_arcade) = arcade
            .get_untracked()
            .or(scope.system().is_none().then_some(false))
        else {
            return;
        };
        profile.update(|p| reset_scope(p, &scope, is_arcade));
    };

    let head_actions = ViewFn::from(move || {
        view! {
            <span class="note" aria-live="polite">
                {move || unsaved_line(changes.get())}
            </span>
            <button type="button" class="primary" disabled=move || !can_save() on:click=save>
                {move || save_label(base.get())}
            </button>
            <button
                type="button"
                disabled=move || !dirty.get() && stale_draft.with(Option::is_none)
                on:click=move |_| discard()
            >
                "Discard changes"
            </button>
        }
    });

    view! {
        <ProfilesHead actions=head_actions />
        {move || stale_draft.get().map(|line| view! { <Message kind=MessageKind::NOTICE>{line}</Message> })}
        {move || {
            saved_before
                .and_then(|s| s.get())
                .map(|(version, job)| {
                    view! {
                        <Message kind=MessageKind::DONE>{format!("Saved version {version}.")}</Message>
                        {job.map(|job| view! { <JobOutcome job /> })}
                    }
                })
        }}
        {move || {
            outcome
                .get()
                .map(|outcome| match outcome {
                    Ok(done) => {
                        let line = saved_line(&done);
                        view! {
                            <Message kind=MessageKind::DONE>{line}</Message>
                            {done
                                .jobs
                                .into_iter()
                                .map(|job| view! { <JobOutcome job=job.id seed=job /> })
                                .collect_view()}
                        }
                            .into_any()
                    }
                    Err(message) => view! { <Problem message /> }.into_any(),
                })
        }}
        <div class="profiles-work">
            <ProfileNav current=current />
            <section class="pane profile-editor" aria-labelledby="editor-title">
                <div class="pane-head">
                    {if existing {
                        view! { <h2 id="editor-title">{move || name.get()}</h2> }.into_any()
                    } else {
                        view! {
                            <h2 id="editor-title">"New profile"</h2>
                            <label class="name-field">
                                "Name"
                                <input
                                    type="text"
                                    prop:value=name
                                    on:input=move |ev| name.set(event_target_value(&ev))
                                    maxlength="100"
                                />
                            </label>
                        }
                            .into_any()
                    }}
                    <span class="sum">
                        {move || match base.get() {
                            None => {
                                "An unsaved draft with no settings, so the defaults apply.".to_string()
                            }
                            Some(v) if dirty.get() => format!("Editing version {v}."),
                            Some(v) => {
                                latest
                                    .with(|l| {
                                        l.as_ref()
                                            .map(|l| {
                                                format!(
                                                    "Version {v}, the newest, saved {} by {}.",
                                                    when(&l.saved_at),
                                                    l.saved_by,
                                                )
                                            })
                                    })
                                    .unwrap_or_else(|| format!("Version {v}, the newest."))
                            }
                        }}
                    </span>
                    <div class="right">
                        <label for="scope">"Settings for"</label>
                        <select
                            id="scope"
                            prop:value=move || {
                                // Again once the options are in, so that the scope stays chosen.
                                systems.track();
                                scope.with(Scope::choice)
                            }
                            on:change=move |ev| choose_scope(Scope::from_choice(&event_target_value(&ev)))
                        >
                            <option value="" selected=move || scope.with(|c| *c == Scope::Defaults)>
                                {DEFAULTS_LABEL}
                            </option>
                            {move || {
                                systems
                                    .get()
                                    .into_iter()
                                    .map(|s| {
                                        let chosen = s.clone();
                                        view! {
                                            <option
                                                value=s.clone()
                                                selected=move || scope.with(|c| c.system() == Some(chosen.as_str()))
                                            >
                                                {s.clone()}
                                            </option>
                                        }
                                    })
                                    .collect_view()
                            }}
                        </select>
                        <button type="button" class="small" disabled=reset_held on:click=reset>
                            "Reset to defaults"
                        </button>
                    </div>
                </div>
                {move || {
                    let problems = problems.get();
                    (!problems.is_empty())
                        .then(|| {
                            view! {
                                <Message kind=MessageKind::PROBLEM>
                                    <p>"These settings can't be used yet:"</p>
                                    <ul>{problems.into_iter().map(|p| view! { <li>{p}</li> }).collect_view()}</ul>
                                </Message>
                            }
                        })
                }}
                <div class="pane-body">
                    {move || {
                        let vocabulary = vocabulary.get().and_then(Result::ok);
                        match (scope.get(), vocabulary) {
                            (_, None) => view! { <Loading what="the names you can use" /> }.into_any(),
                            (Scope::Defaults, Some(vocabulary)) => {
                                view! { <GlobalSettings profile vocabulary=Arc::new(vocabulary) /> }.into_any()
                            }
                            (Scope::System(system), Some(vocabulary)) => match arcade.get() {
                                None => view! { <Loading what="the system's settings" /> }.into_any(),
                                Some(true) => view! { <ArcadeSettingsForm profile system /> }.into_any(),
                                Some(false) => {
                                    view! {
                                        <SystemSettingsForm profile system vocabulary=Arc::new(vocabulary) />
                                    }
                                        .into_any()
                                }
                            },
                        }
                    }}
                </div>
                {record
                    .map(|record| {
                        let uses = use_tab_keyed("uses");
                        view! {
                            <p class="pane-foot">
                                <a href=move || format!("{}#uses", uses.href(None))>
                                    {move || record.with(uses_line)}
                                </a>
                                <a href=move || format!("{}#uses", uses.href(Some("versions")))>
                                    {move || record.with(versions_line)}
                                </a>
                                <span>{move || record.with(|r| format!("Created {}", when(&r.created_at)))}</span>
                                {on_retire
                                    .map(|retire| {
                                        let label = move || if record.with(|r| r.retired_at.is_some()) {
                                            "Restore this profile…"
                                        } else {
                                            "Retire this profile…"
                                        };
                                        view! {
                                            <button
                                                type="button"
                                                class="link-button"
                                                on:click=move |_| retire.run(())
                                            >
                                                {label}
                                            </button>
                                        }
                                    })}
                            </p>
                        }
                    })}
            </section>
            <section class="pane profile-preview" aria-labelledby="preview-title">
                <form
                    class="pane-head"
                    on:submit=move |ev| {
                        ev.prevent_default();
                        run_preview();
                    }
                >
                    <h2 id="preview-title">"Preview"</h2>
                    <div class="right">
                        <label for="against">"Against"</label>
                        <select id="against" prop:value=set on:change=move |ev| set.set(event_target_value(&ev))>
                            {move || {
                                sets.get()
                                    .and_then(Result::ok)
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|s| {
                                        let name = s.name;
                                        view! { <option value=name.clone()>{name.clone()}</option> }
                                    })
                                    .collect_view()
                            }}
                        </select>
                        <button type="submit" class="small" disabled=move || set.with(String::is_empty)>
                            "Preview"
                        </button>
                    </div>
                </form>
                <div class="pane-body">
                    <p class="note small">
                        {move || {
                            if mode.get() == PreviewMode::Button {
                                "Previews of this source set take more than 2 seconds, so they run when you press \
                                Preview. A preview saves nothing."
                            } else {
                                "The preview follows your unsaved changes. It saves nothing and changes no selection."
                            }
                        }}
                    </p>
                    <Choice
                        checked=queue
                        on_change=Callback::new(move |on| queue.set(on))
                        disabled=Signal::derive(move || set.with(String::is_empty))
                    >
                        {move || {
                            let s = set.get();
                            if s.is_empty() {
                                "When you save, make a selection (register a source set first)".to_string()
                            } else {
                                format!("When you save, make a selection of {s}")
                            }
                        }}
                    </Choice>
                    <Pending
                        pending=running
                        status=Signal::derive(move || format!("Previewing what this profile keeps from {}…", set.get()))
                        problem=Signal::derive(move || {
                            if shown.get() == Some(PreviewShown::Hidden) {
                                return None;
                            }
                            preview.with(|p| p.as_ref().and_then(|(_, _, r)| r.as_ref().err().cloned()))
                        })
                    >
                        {move || match (shown.get(), preview.with(|p| p.as_ref().map(|(_, _, r)| r.clone()))) {
                            (None | Some(PreviewShown::Hidden), _) | (_, None) => {
                                sets.get()
                                    .and_then(Result::ok)
                                    .filter(Vec::is_empty)
                                    .map(|_| {
                                        view! { <p class="note">"Register a source set to preview what this profile selects."</p> }
                                    })
                                    .into_any()
                            }
                            (_, Some(Err(_))) => ().into_any(),
                            (Some(state), Some(Ok(p))) => {
                                let this = existing.then(|| name.get_untracked());
                                let stale = (state == PreviewShown::Stale).then(|| {
                                    let line = if mode.get_untracked() == PreviewMode::Button {
                                        "Out of date: these are from before your latest change. Press Preview to \
                                        see what your changes select."
                                    } else {
                                        "Out of date: these are from before your latest change."
                                    };
                                    view! { <Message kind=MessageKind::NOTICE>{line}</Message> }
                                });
                                view! {
                                    {stale}
                                    <div class:stale=state == PreviewShown::Stale>
                                        <PreviewView preview=p source_set=set.get_untracked() this />
                                    </div>
                                }
                                    .into_any()
                            }
                        }}
                    </Pending>
                    {move || {
                        (existing && !set.with(String::is_empty))
                            .then(|| {
                                let href = format!(
                                    "/selections/new?profile={}&source_set={}",
                                    api::segment(&name.get()),
                                    api::segment(&set.get()),
                                );
                                view! {
                                    <p class="note small">
                                        "To keep this preview and review it one game group at a time, save, then "
                                        <A href=href>"preview a selection"</A>
                                        "."
                                    </p>
                                }
                            })
                    }}
                </div>
            </section>
        </div>
    }
}

/// What a preview selects, and what changed from the latest saved selection for its DAT revision, whichever profile
/// made that. `source_set` is the one it previewed, `this` the profile in the editor, none for a new one.
#[component]
fn PreviewView(preview: Arc<Preview>, source_set: String, this: Option<String>) -> impl IntoView {
    let selection = &preview.selection;
    let summary = selection.summary;
    let groups = group_counts(&selection.groups);
    let (to_review, unresolved, yours) = (
        groups.get(GroupStatus::ChoiceToReview),
        groups.get(GroupStatus::Unresolved),
        groups.get(GroupStatus::YourChoice),
    );
    let index = Arc::new(SelectionIndex::new(
        selection.clone(),
        &Default::default(),
        &Default::default(),
    ));
    let changes = preview.diff.clone();
    let count = changes.len();
    let against = preview.against;
    // Which profile made the selection compared with, since it may not be this one.
    let made_with = LocalResource::new(move || async move {
        match against {
            Some(id) => api::get::<SelectionRecord>(&format!("/selections/{id}"))
                .await
                .ok()
                .map(|s| s.profile),
            None => None,
        }
    });
    let this = StoredValue::new(this);
    let revision = revision_label(&preview.dat_revision);
    let system = format!(
        "{} · {}",
        selection.system,
        if selection.system_settings {
            "its own settings apply"
        } else {
            "only your defaults apply"
        }
    );
    let took = format!("{:.1} s", preview.elapsed_ms as f64 / 1000.0);
    view! {
        <ul class="counts">
            <StatusCount status=Outcome::Kept>{summary.kept}</StatusCount>
            <StatusCount status=Outcome::Clone what="Clones">{summary.clones}</StatusCount>
            <StatusCount status=Outcome::LeftOut>{summary.left_out}</StatusCount>
            <StatusCount status=GroupStatus::Unresolved>{unresolved}</StatusCount>
            <StatusCount status=GroupStatus::ChoiceToReview what="Choices to review">
                {to_review}
            </StatusCount>
            <StatusCount status=GroupStatus::YourChoice what="Your choices">
                {yours}
            </StatusCount>
            <li class="count">
                <span class="n">{summary.groups}</span>
                <span class="what">"Game groups"</span>
            </li>
        </ul>
        <p class="note comparison">
            {move || {
                let made = made_with.get().flatten();
                this.with_value(|this| {
                    comparison_line(&source_set, against, made.as_ref(), this.as_deref(), count)
                })
            }}
            {against
                .map(|id| {
                    view! {
                        " "
                        <A href=format!("/selections/{id}")>{format!("Open selection #{id}")}</A>
                    }
                })}
        </p>
        {(count > 0).then(|| view! { <ChangesTable id="preview-changes" changes /> })}
        <h3>"What it selects"</h3>
        <ReleasesPanel index audited=false />
        <Help summary="What this preview ran">
            <dl class="facts">
                <dt>"DAT revision"</dt>
                <dd>{revision}</dd>
                <dt>"System"</dt>
                <dd>{system}</dd>
                <dt>"Took"</dt>
                <dd>{took}</dd>
            </dl>
        </Help>
    }
}

/// A setting's editor in a system tab: where it comes from, and the way to change that.
#[component]
fn SystemSetting(
    profile: RwSignal<SelectionProfile>,
    system: StoredValue<String>,
    setting: Setting,
    label: &'static str,
    /// The global value, in words.
    global: Signal<String>,
    /// The order the global value stands for, when it is an empty order that means the default one.
    #[prop(optional)]
    global_default: Option<Signal<Option<Vec<String>>>>,
    children: ChildrenFn,
) -> impl IntoView {
    let source = Memo::new(move |_| {
        profile.with(|p| {
            setting.source(
                p.systems
                    .get(&system.get_value())
                    .unwrap_or(&SystemSettings::default()),
            )
        })
    });
    view! {
        <fieldset class="setting">
            <legend>{label}</legend>
            <p class="source">
                <span class="tag">{move || source.get().label()}</span>
                " "
                {move || match source.get() {
                    Source::Global => {
                        view! {
                            {move || {
                                global_default
                                    .is_none_or(|d| d.with(Option::is_none))
                                    .then(|| view! { <span>{global}</span> " " })
                            }}
                            <button
                                type="button"
                                on:click=move |_| profile.update(|p| setting.set_for_system(p, &system.get_value()))
                            >
                                "Set for this system"
                            </button>
                        }
                            .into_any()
                    }
                    Source::System => {
                        view! {
                            <button
                                type="button"
                                on:click=move |_| profile.update(|p| setting.use_global(p, &system.get_value()))
                            >
                                "Use the default"
                            </button>
                        }
                            .into_any()
                    }
                }}
            </p>
            {move || {
                (source.get() == Source::Global)
                    .then(|| global_default.and_then(|d| d.get()))
                    .flatten()
                    .map(|order| view! { <DefaultOrder order /> })
            }}
            {move || (source.get() == Source::System).then(|| children())}
        </fieldset>
    }
}

/// The order an empty region or video order stands for, listed in full, with a link to how the defaults work.
#[component]
fn DefaultOrder(order: Vec<String>) -> impl IntoView {
    view! {
        <details class="default-order note small">
            <summary>"The default order, which suits English speakers."</summary>
            <ol class="default-list">
                {order.into_iter().map(|name| view! { <li>{name}</li> }).collect_view()}
            </ol>
            <p>
                <A href=DEFAULT_ORDERS_HREF>"How the default orders work"</A>
            </p>
        </details>
    }
}

/// Where the About page explains the default orders.
const DEFAULT_ORDERS_HREF: &str = "/settings/about#default-orders";

fn order_text(list: &[String], empty: &str) -> String {
    if list.is_empty() {
        empty.to_string()
    } else {
        list.join(", ")
    }
}

const REGIONS_EMPTY: &str = "The default order.";
const LANGUAGES_EMPTY: &str = "The languages of your region order.";
const LOCALIZATION_EMPTY: &str = "No local names.";
const VIDEO_EMPTY: &str = "The default order.";

/// The profile's defaults, which every system uses unless it sets its own.
#[component]
fn GlobalSettings(
    profile: RwSignal<SelectionProfile>,
    vocabulary: Arc<Vocabulary>,
) -> impl IntoView {
    let choices = move || profile.with(|p| p.choices.values().map(|c| c.len()).sum::<usize>());
    view! {
        <div class="settings" role="region" aria-label="Your defaults">
            <div class="actions">
                <button
                    type="button"
                    disabled=move || choices() == 0
                    on:click=move |_| profile.update(|p| p.reset_all_choices())
                >
                    {move || format!("Reset to default choices for the whole profile ({})", choices())}
                </button>
            </div>
            <OrderedList
                id="g-regions"
                label="Regions, in order of preference"
                note="A region left out is not selected."
                empty=REGIONS_EMPTY
                options=vocabulary.regions.clone()
                default=vocabulary.default_region_order.clone()
                items=Signal::derive(move || profile.with(|p| p.region_order.clone()))
                on_change=Callback::new(move |v| profile.update(|p| p.region_order = v))
            />
            <OrderedList
                id="g-languages"
                label="Languages, in order of preference"
                note=""
                empty=LANGUAGES_EMPTY
                options=vocabulary.languages.clone()
                items=Signal::derive(move || profile.with(|p| p.language_order.clone()))
                on_change=Callback::new(move |v| profile.update(|p| p.language_order = v))
            />
            <OrderedList
                id="g-video"
                label="Video standards, in order of preference"
                note=""
                empty=VIDEO_EMPTY
                options=vocabulary.videos.clone()
                default=vocabulary.default_video_order.clone()
                items=Signal::derive(move || profile.with(|p| p.video_order.clone()))
                on_change=Callback::new(move |v| profile.update(|p| p.video_order = v))
            />
            <OrderedList
                id="g-local"
                label="Languages for local names"
                note="Used only to rename games; it doesn't change what is selected."
                empty=LOCALIZATION_EMPTY
                options=vocabulary.languages.clone()
                items=Signal::derive(move || profile.with(|p| p.localization_order.clone()))
                on_change=Callback::new(move |v| profile.update(|p| p.localization_order = v))
            />
            <fieldset class="setting">
                <legend>"Leave out"</legend>
                <Exclusions
                    id="g-exclude"
                    value=Signal::derive(move || profile.with(|p| p.exclude.clone()))
                    on_change=Callback::new(move |v| profile.update(|p| p.exclude = v))
                />
            </fieldset>
            <fieldset class="setting">
                <legend>"Options"</legend>
                <Options
                    id="g-options"
                    value=Signal::derive(move || profile.with(|p| p.options.clone()))
                    on_change=Callback::new(move |v| profile.update(|p| p.options = v))
                />
            </fieldset>
            <fieldset class="setting">
                <legend>"Overrides"</legend>
                <OverrideHelp />
                <LineEditor
                    id="g-include"
                    label="Always include"
                    items=Signal::derive(move || profile.with(|p| p.overrides.include.clone()))
                    on_change=Callback::new(move |v| profile.update(|p| p.overrides.include = v))
                />
                <LineEditor
                    id="g-exclude-lines"
                    label="Always exclude"
                    items=Signal::derive(move || profile.with(|p| p.overrides.exclude.clone()))
                    on_change=Callback::new(move |v| profile.update(|p| p.overrides.exclude = v))
                />
            </fieldset>
            <fieldset class="setting">
                <legend>"Post filters"</legend>
                <p class="note small">"A selected game must match one of these to stay selected."</p>
                <LineEditor
                    id="g-post"
                    label="Keep only games matching"
                    items=Signal::derive(move || profile.with(|p| p.post_filters.clone()))
                    on_change=Callback::new(move |v| profile.update(|p| p.post_filters = v))
                />
            </fieldset>
        </div>
    }
}

#[component]
fn OverrideHelp() -> impl IntoView {
    view! {
        <p class="note small">
            "One per line. Plain text matches part of a name, "
            <code>"|"</code>
            " then a full name matches exactly, and "
            <code>"/"</code>
            " then a regular expression matches by pattern. Wrap one in "
            <code>"<…>"</code>
            " to match related games too."
        </p>
    }
}

/// Reads one system's settings from the Profile, defaulting each to the global one.
fn own(p: &SelectionProfile, system: &str) -> SystemSettings {
    p.systems.get(system).cloned().unwrap_or_default()
}

fn update_own(
    profile: RwSignal<SelectionProfile>,
    system: &str,
    f: impl FnOnce(&mut SystemSettings),
) {
    let system = system.to_owned();
    profile.update(|p| {
        f(p.systems.entry(system.clone()).or_default());
        if p.systems.get(&system).is_some_and(SystemSettings::is_empty) {
            p.systems.remove(&system);
        }
    });
}

/// Whether builds of a system also read its Additions Set: a system setting whichever selector the system's DAT
/// takes.
#[component]
pub(crate) fn AdditionsCheck(
    profile: RwSignal<SelectionProfile>,
    system: StoredValue<String>,
) -> impl IntoView {
    view! {
        <label class="inline">
            <input
                type="checkbox"
                prop:checked=move || profile.with(|p| own(p, &system.get_value()).additions)
                on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    update_own(profile, &system.get_value(), |o| o.additions = on)
                }
            />
            " Builds of this system also read its additions set: the additions you added for it, \
            each built under its own name alongside the selected games"
        </label>
    }
}

/// A system tab: each setting from the global settings or set for this system.
#[component]
fn SystemSettingsForm(
    profile: RwSignal<SelectionProfile>,
    system: String,
    vocabulary: Arc<Vocabulary>,
) -> impl IntoView {
    let s = StoredValue::new(system.clone());
    let has_own = move || profile.with(|p| p.systems.contains_key(&s.get_value()));
    let choices = move || profile.with(|p| p.choices.get(&s.get_value()).map_or(0, |c| c.len()));
    let global = move |f: fn(&SelectionProfile) -> String| Signal::derive(move || profile.with(f));
    let global_default = move |f: fn(&SelectionProfile) -> &Vec<String>, order: Vec<String>| {
        Signal::derive(move || profile.with(|p| f(p).is_empty().then(|| order.clone())))
    };
    // Arcade settings on a system whose DATs aren't Arcade DATs never apply, and the check refuses them.
    let stray_arcade = move || {
        profile.with(|p| {
            p.systems
                .get(&s.get_value())
                .is_some_and(|o| o.arcade.is_some())
        })
    };
    let v = StoredValue::new(vocabulary);
    view! {
        <div class="settings" role="region" aria-label=format!("System settings for {system}")>
            <p class="lede">
                {move || {
                    if has_own() {
                        "Some settings are set for this system; the rest come from your defaults."
                    } else {
                        "Every setting comes from your defaults. Set one for this system to change it here only."
                    }
                }}
            </p>
            {move || {
                stray_arcade()
                    .then(|| {
                        view! {
                            <Problem message=stray_arcade_problem(&s.get_value()) />
                            <div class="actions">
                                <button
                                    type="button"
                                    on:click=move |_| {
                                        profile.update(|p| use_global_arcade(p, &s.get_value()))
                                    }
                                >
                                    "Remove arcade settings"
                                </button>
                            </div>
                        }
                    })
            }}
            <div class="actions">
                <button
                    type="button"
                    disabled=move || !has_own()
                    on:click=move |_| profile.update(|p| use_global_settings(p, &s.get_value()))
                >
                    "Use your defaults for this system"
                </button>
                <button
                    type="button"
                    disabled=move || choices() == 0
                    on:click=move |_| profile.update(|p| p.reset_choices(&s.get_value(), None))
                >
                    {move || format!("Reset to default choices for this system ({})", choices())}
                </button>
            </div>
            <p class="note small">
                "Reset to defaults sets every setting for this system to the defaults, whatever your own defaults say. Your default overrides still apply, and your choices stay."
            </p>
            <AdditionsCheck profile system=s />
            <SystemSetting
                profile
                system=s
                setting=Setting::RegionOrder
                label="Regions, in order of preference"
                global=global(|p| order_text(&p.region_order, REGIONS_EMPTY))
                global_default=global_default(|p| &p.region_order, v.with_value(|v| v.default_region_order.clone()))
            >
                <OrderedList
                    id="s-regions"
                    label="Regions for this system"
                    note=""
                    empty=REGIONS_EMPTY
                    options=v.with_value(|v| v.regions.clone())
                    default=v.with_value(|v| v.default_region_order.clone())
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).region_order.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.region_order = Some(v)))
                />
            </SystemSetting>
            <SystemSetting
                profile
                system=s
                setting=Setting::LanguageOrder
                label="Languages, in order of preference"
                global=global(|p| order_text(&p.language_order, LANGUAGES_EMPTY))
            >
                <OrderedList
                    id="s-languages"
                    label="Languages for this system"
                    note=""
                    empty=LANGUAGES_EMPTY
                    options=v.with_value(|v| v.languages.clone())
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).language_order.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.language_order = Some(v)))
                />
            </SystemSetting>
            <SystemSetting
                profile
                system=s
                setting=Setting::VideoOrder
                label="Video standards, in order of preference"
                global=global(|p| order_text(&p.video_order, VIDEO_EMPTY))
                global_default=global_default(|p| &p.video_order, v.with_value(|v| v.default_video_order.clone()))
            >
                <OrderedList
                    id="s-video"
                    label="Video standards for this system"
                    note=""
                    empty=VIDEO_EMPTY
                    options=v.with_value(|v| v.videos.clone())
                    default=v.with_value(|v| v.default_video_order.clone())
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).video_order.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.video_order = Some(v)))
                />
            </SystemSetting>
            <SystemSetting
                profile
                system=s
                setting=Setting::LocalizationOrder
                label="Languages for local names"
                global=global(|p| order_text(&p.localization_order, LOCALIZATION_EMPTY))
            >
                <OrderedList
                    id="s-local"
                    label="Languages for local names on this system"
                    note=""
                    empty=LOCALIZATION_EMPTY
                    options=v.with_value(|v| v.languages.clone())
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).localization_order.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.localization_order = Some(v)))
                />
            </SystemSetting>
            <SystemSetting
                profile
                system=s
                setting=Setting::Exclude
                label="Leave out"
                global=global(|p| {
                    if p.exclude.is_empty() {
                        "Nothing.".to_string()
                    } else {
                        p.exclude.iter().map(|c| category_label(*c)).collect::<Vec<_>>().join(", ")
                    }
                })
            >
                <Exclusions
                    id="s-exclude"
                    value=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).exclude.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.exclude = Some(v)))
                />
            </SystemSetting>
            <SystemSetting
                profile
                system=s
                setting=Setting::Options
                label="Options"
                global=global(|p| options_text(&p.options))
            >
                <Options
                    id="s-options"
                    value=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).options.unwrap_or_default()))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.options = Some(v)))
                />
            </SystemSetting>
            <fieldset class="setting">
                <legend>"Overrides for this system"</legend>
                <p class="source">
                    <span class="tag">"Added to your defaults"</span>
                </p>
                <OverrideHelp />
                <LineEditor
                    id="s-include"
                    label="Always include"
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).overrides.include))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.overrides.include = v))
                />
                <LineEditor
                    id="s-exclude-lines"
                    label="Always exclude"
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).overrides.exclude))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.overrides.exclude = v))
                />
            </fieldset>
            <fieldset class="setting">
                <legend>"Post filters for this system"</legend>
                <p class="source">
                    <span class="tag">
                        {move || {
                            if profile.with(|p| own(p, &s.get_value()).replace_post_filters) {
                                "Replaces your defaults"
                            } else {
                                "Added to your defaults"
                            }
                        }}
                    </span>
                </p>
                <label class="inline">
                    <input
                        type="checkbox"
                        prop:checked=move || profile.with(|p| own(p, &s.get_value()).replace_post_filters)
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            update_own(profile, &s.get_value(), |o| o.replace_post_filters = on)
                        }
                    />
                    "Use only these, not your default post filters"
                </label>
                <LineEditor
                    id="s-post"
                    label="Keep only games matching"
                    items=Signal::derive(move || profile.with(|p| own(p, &s.get_value()).post_filters))
                    on_change=Callback::new(move |v| update_own(profile, &s.get_value(), |o| o.post_filters = v))
                />
            </fieldset>
        </div>
    }
}

fn options_text(options: &SelectionOptions) -> String {
    let on: Vec<&str> = OPTIONS
        .iter()
        .filter(|(_, get, _)| get(options))
        .map(|(label, _, _)| *label)
        .collect();
    let mut text = if on.is_empty() {
        "None set.".to_string()
    } else {
        on.join("; ")
    };
    if options.compilations != Compilations::Default {
        text.push_str(&format!(
            "; compilations: {}",
            compilations_label(options.compilations)
        ));
    }
    text
}

type Flag = (
    &'static str,
    fn(&SelectionOptions) -> bool,
    fn(&mut SelectionOptions, bool),
);

const OPTIONS: &[Flag] = &[
    (
        "Prefer versions that support RetroAchievements",
        |o| o.prefer_retroachievements,
        |o, v| o.prefer_retroachievements = v,
    ),
    (
        "Prefer the oldest production versions",
        |o| o.prefer_oldest,
        |o, v| o.prefer_oldest = v,
    ),
    (
        "Follow the region order strictly, even over a preferred language",
        |o| o.prefer_regions,
        |o, v| o.prefer_regions = v,
    ),
    (
        "Prefer licensed versions",
        |o| o.prefer_licensed,
        |o, v| o.prefer_licensed = v,
    ),
    (
        "Prefer versions ripped from modern rereleases",
        |o| o.prefer_modern_rips,
        |o, v| o.prefer_modern_rips = v,
    ),
    (
        "Leave out versions in none of your languages",
        |o| o.filter_languages,
        |o, v| o.filter_languages = v,
    ),
    (
        "Keep every version, not one per game",
        |o| o.disable_1g1r,
        |o, v| o.disable_1g1r = v,
    ),
];

fn compilations_label(c: Compilations) -> &'static str {
    match c {
        Compilations::Default => "the default: individual games unless a compilation ranks higher",
        Compilations::Individual => "always prefer individual games",
        Compilations::Keep => "keep individual games and compilations",
        Compilations::Optimize => "least duplication (experimental)",
    }
}

const COMPILATIONS: [(Compilations, &str); 4] = [
    (Compilations::Default, "default"),
    (Compilations::Individual, "individual"),
    (Compilations::Keep, "keep"),
    (Compilations::Optimize, "optimize"),
];

#[component]
fn Options(
    id: &'static str,
    value: Signal<SelectionOptions>,
    on_change: Callback<SelectionOptions>,
) -> impl IntoView {
    view! {
        <ul class="checks">
            {OPTIONS
                .iter()
                .enumerate()
                .map(|(i, (label, get, set))| {
                    let (get, set) = (*get, *set);
                    view! {
                        <li>
                            <label class="inline">
                                <input
                                    type="checkbox"
                                    id=format!("{id}-{i}")
                                    prop:checked=move || value.with(get)
                                    on:change=move |ev| {
                                        let mut o = value.get_untracked();
                                        set(&mut o, event_target_checked(&ev));
                                        on_change.run(o);
                                    }
                                />
                                {*label}
                            </label>
                        </li>
                    }
                })
                .collect_view()}
        </ul>
        <label class="stacked">
            "Compilations"
            <select
                prop:value=move || {
                    let c = value.with(|o| o.compilations);
                    COMPILATIONS.iter().find(|(k, _)| *k == c).map_or("default", |(_, key)| *key)
                }
                on:change=move |ev| {
                    let key = event_target_value(&ev);
                    if let Some((c, _)) = COMPILATIONS.iter().find(|(_, k)| *k == key) {
                        let mut o = value.get_untracked();
                        o.compilations = *c;
                        on_change.run(o);
                    }
                }
            >
                {COMPILATIONS
                    .iter()
                    .map(|(c, key)| view! { <option value=*key>{compilations_label(*c)}</option> })
                    .collect_view()}
            </select>
        </label>
    }
}

#[component]
fn Exclusions(
    id: &'static str,
    value: Signal<BTreeSet<Category>>,
    on_change: Callback<BTreeSet<Category>>,
) -> impl IntoView {
    view! {
        <ul class="checks columns">
            {Category::ALL
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let c = *c;
                    view! {
                        <li>
                            <label class="inline">
                                <input
                                    type="checkbox"
                                    id=format!("{id}-{i}")
                                    prop:checked=move || value.with(|v| v.contains(&c))
                                    on:change=move |ev| {
                                        let mut v = value.get_untracked();
                                        if event_target_checked(&ev) {
                                            v.insert(c);
                                        } else {
                                            v.remove(&c);
                                        }
                                        on_change.run(v);
                                    }
                                />
                                {category_label(c)}
                            </label>
                        </li>
                    }
                })
                .collect_view()}
        </ul>
    }
}

/// One override or post filter per line, committed when you leave the box.
#[component]
pub(crate) fn LineEditor(
    id: &'static str,
    label: &'static str,
    items: Signal<Vec<String>>,
    on_change: Callback<Vec<String>>,
) -> impl IntoView {
    view! {
        <label class="stacked" for=id>
            {label}
        </label>
        <textarea
            id=id
            class="lines data"
            rows="4"
            spellcheck="false"
            prop:value=move || items.with(|i| i.join("\n"))
            on:change=move |ev| on_change.run(lines(&event_target_value(&ev)))
        ></textarea>
    }
}

/// An ordered list: drag an item, or use its up and down buttons, to reorder it.
#[component]
pub(crate) fn OrderedList(
    id: &'static str,
    label: &'static str,
    note: &'static str,
    /// Shown when the list is empty.
    empty: &'static str,
    options: Vec<String>,
    /// Whether you may type a name `options` doesn't hold; they are then suggestions.
    #[prop(optional)]
    open: bool,
    items: Signal<Vec<String>>,
    on_change: Callback<Vec<String>>,
    /// The order an empty list stands for, shown in full and offered as a starting point.
    #[prop(optional)]
    default: Option<Vec<String>>,
) -> impl IntoView {
    let default = StoredValue::new(default);
    let dragging = RwSignal::new(None::<usize>);
    let adding = RwSignal::new(String::new());
    let options = StoredValue::new(options);
    let moved = move |from: usize, to: usize, focus_on: String| {
        let mut list = items.get_untracked();
        move_item(&mut list, from, to);
        on_change.run(list);
        request_animation_frame(move || crate::screens::audit::focus(&focus_on));
    };
    let remaining = move || {
        let chosen = items.get();
        options
            .get_value()
            .into_iter()
            .filter(|o| !chosen.iter().any(|c| same_name(c, o)))
            .collect::<Vec<_>>()
    };
    view! {
        <fieldset class="setting ordered">
            <legend>{label}</legend>
            {(!note.is_empty()).then(|| view! { <p class="note small">{note}</p> })}
            <ol class="order">
                {move || {
                    let list = items.get();
                    let n = list.len();
                    list.into_iter()
                        .enumerate()
                        .map(|(i, item)| {
                            let up = format!("{id}-up-{i}");
                            let down = format!("{id}-down-{i}");
                            let to_up = format!("{id}-up-{}", i.saturating_sub(1));
                            let to_down = format!("{id}-down-{}", (i + 1).min(n.saturating_sub(1)));
                            let it = item.clone();
                            view! {
                                <li
                                    draggable="true"
                                    class:dragging=move || dragging.get() == Some(i)
                                    on:dragstart=move |ev: web_sys::DragEvent| {
                                        if let Some(data) = ev.data_transfer() {
                                            let _ = data.set_data("text/plain", &it);
                                        }
                                        dragging.set(Some(i));
                                    }
                                    on:dragover=|ev: web_sys::DragEvent| ev.prevent_default()
                                    on:drop=move |ev: web_sys::DragEvent| {
                                        ev.prevent_default();
                                        if let Some(from) = dragging.get_untracked() {
                                            moved(from, i, format!("{id}-up-{i}"));
                                        }
                                        dragging.set(None);
                                    }
                                    on:dragend=move |_| dragging.set(None)
                                >
                                    <span class="grip" aria-hidden="true">"⠿"</span>
                                    <span class="item">{item.clone()}</span>
                                    <button
                                        type="button"
                                        id=up
                                        class="small"
                                        aria-label=format!("Move {item} up")
                                        disabled=i == 0
                                        on:click={
                                            let to_up = to_up.clone();
                                            move |_| moved(i, i.saturating_sub(1), to_up.clone())
                                        }
                                    >
                                        "↑"
                                    </button>
                                    <button
                                        type="button"
                                        id=down
                                        class="small"
                                        aria-label=format!("Move {item} down")
                                        disabled=i + 1 == n
                                        on:click=move |_| moved(i, i + 1, to_down.clone())
                                    >
                                        "↓"
                                    </button>
                                    <button
                                        type="button"
                                        class="small"
                                        aria-label=format!("Remove {item}")
                                        on:click=move |_| {
                                            let mut list = items.get_untracked();
                                            list.remove(i);
                                            on_change.run(list);
                                        }
                                    >
                                        "Remove"
                                    </button>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ol>
            {move || match (items.with(Vec::is_empty), default.get_value()) {
                (false, Some(_)) => view! {
                    <div class="actions">
                        <button type="button" class="small" on:click=move |_| on_change.run(Vec::new())>
                            "Reset to the default order"
                        </button>
                    </div>
                }
                .into_any(),
                (false, None) => ().into_any(),
                (true, Some(order)) => view! {
                    <DefaultOrder order=order.clone() />
                    <div class="actions">
                        <button type="button" class="small" on:click=move |_| on_change.run(order.clone())>
                            "Start from the default order"
                        </button>
                    </div>
                }
                .into_any(),
                (true, None) => view! { <p class="note small">{empty}</p> }.into_any(),
            }}
            <div class="add">
                <label class="inline">
                    <span class="visually-hidden">{format!("Add to {}", label.to_lowercase())}</span>
                    {match open {
                        true => view! {
                            <input
                                type="text"
                                list=format!("{id}-names")
                                placeholder="Add, or type a name…"
                                spellcheck="false"
                                prop:value=adding
                                on:input=move |ev| adding.set(event_target_value(&ev))
                            />
                            <datalist id=format!("{id}-names")>
                                {move || {
                                    remaining()
                                        .into_iter()
                                        .map(|o| view! { <option value=o></option> })
                                        .collect_view()
                                }}
                            </datalist>
                        }
                        .into_any(),
                        false => view! {
                            <select prop:value=adding on:change=move |ev| adding.set(event_target_value(&ev))>
                                <option value="">"Add…"</option>
                                {move || {
                                    remaining()
                                        .into_iter()
                                        .map(|o| view! { <option value=o.clone()>{o.clone()}</option> })
                                        .collect_view()
                                }}
                            </select>
                        }
                        .into_any(),
                    }}
                </label>
                <button
                    type="button"
                    class="small"
                    disabled=move || adding.with(|a| a.trim().is_empty())
                    on:click=move |_| {
                        let mut list = items.get_untracked();
                        if add_item(&mut list, &adding.get_untracked()) {
                            on_change.run(list);
                        }
                        adding.set(String::new());
                    }
                >
                    "Add"
                </button>
            </div>
        </fieldset>
    }
}
