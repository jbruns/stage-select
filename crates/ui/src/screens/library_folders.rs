//! The Libraries pages: every Library Folder, with its status and quick actions; a new folder, from its Source Set
//! or one of its Selections; and a folder's page, in tabs. A folder's latest plan shows in its Plan tab through
//! `library_plan`.

use std::cmp::Ordering;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::{A, Outlet};
use leptos_router::hooks::{use_params_map, use_query_map};
use stage_select_api::build::{
    AddLibraryFolder, BuildDetail, BuildItem, BuildState, BuildSummary, BuiltFile,
    ChangeLibraryFolder, FileOutcome, FolderCheck, Incomplete, IncompleteCounts, IncompleteReason,
    ItemState, LibraryFolder, PlacedFile, Plan, PlanBuild, PlanChoices, RemoveAction, RemoveGames,
    RemovedGame, RestoreGames, UnfinishedBuild,
};
use stage_select_api::planning::PlanningKind;
use stage_select_api::{
    Dat, ErrorBody, Job, JobKind, JobState, PathTemplateDefaults, ProfileRecord, Root,
    SelectionRecord, SourceSetRecord, SourceSetSystem, StartSelection,
};

use crate::api;
use crate::app::{Loading, navigator};
use crate::build_model::{
    available_line, build_files, build_state_label, drift_kind_label, folders_for,
    incomplete_counts, incomplete_reason_label, not_in_source_set, troubles, unfinished_label,
};
use crate::events::{Live, use_live};
use crate::kept_model::KeptPlace;
use crate::library_model::{
    BUILT_FOR_NOTE, ChosenGames, FolderTab, PLAN_KEY, Pick, ROMM_AFTER_SETTING,
    ROMM_BEFORE_SETTING, ROMM_PER_PLATFORM, Replan, Replans, built_for, checked_in, drifted,
    folder_problem_line, fresh, is_generated_playlist, live_status, location, no_coverage, pick,
    plan_state, removal_label, removal_refusal, removal_result, removed_label, romm_exclusions,
    selection_under_way, shown_plan, stale_label,
};
use crate::model::{age, earlier, when};
use crate::parts::choice::Choice;
use crate::parts::folder_picker::{FolderPicker, Within};
use crate::parts::help::Help;
use crate::parts::icon::{Glyph, LabelledIcon};
use crate::parts::layout::Crumbs;
use crate::parts::legend::{Legend, LegendStrip, present, present_looks};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, RowAction, Selected, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Live as MessageLive, Message, MessageKind, Problem};
use crate::parts::outcome::{JobOutcome, Reports, ShowReports, job_href};
use crate::parts::overlay::Drawer;
use crate::parts::pending::{ActionPending, Pending, action_problem};
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::plan_model::kind_counts;
use crate::parts::planning::{MakingPlan, Turn};
use crate::parts::status::{
    BuildKind, CheckFlag, LibraryStatus, Placement, Status, StatusBadge, StatusCount, StatusIcon,
};
use crate::parts::tabs::{Tab, Tabs, tab_link, use_tab};
use crate::placement_model::{Fresh, OnlyCopies, READING_ONLY_COPIES, marked, only_copies_unknown};
use crate::registration;
use crate::screens::coverage::InheritedCoverage;
use crate::screens::kept::KeptFiles;
use crate::screens::library_plan::{CleanupDraft, LibraryPlan, provide_staging};
use crate::screens::library_romm::RommTab;
use crate::screens::lifecycle::{
    LifecycleSection, MoveFolderAction, Paths, PlanAction, UnregisterAction,
};
use crate::screens::permissions::{PermissionsTab, Place};
use crate::screens::recreate::RecreateFolder;
use crate::selection_model::capitalised;

fn folder_href(id: i64) -> String {
    format!("/libraries/{id}")
}

fn current_build(build: &Option<BuildSummary>) -> AnyView {
    match build {
        Some(b) => view! {
            <A href=format!("/builds/{}", b.id)>{format!("#{}", b.id)}</A>
            {format!(", generation {} · {}", b.generation, when(b.finished_at.as_deref().unwrap_or(&b.started_at)))}
        }
        .into_any(),
        None => "Never built".into_any(),
    }
}

/// The time now in milliseconds, ticking while the screen is open so that ages stay current without refetching.
#[derive(Clone, Copy)]
struct Now(ReadSignal<f64>);

const NOW_TICK: std::time::Duration = std::time::Duration::from_secs(30);

fn provide_now() {
    let (now, set_now) = signal(js_sys::Date::now());
    if let Ok(handle) = set_interval_with_handle(move || set_now.set(js_sys::Date::now()), NOW_TICK)
    {
        on_cleanup(move || handle.clear());
    }
    provide_context(Now(now));
}

/// When the folder was last checked, how long ago, and whether a build has changed it since. `full` shows the time
/// as well as the age.
fn last_checked(folder: &LibraryFolder, full: bool) -> AnyView {
    let Some(check) = &folder.check else {
        return "Never checked".into_any();
    };
    let at = when(&check.at);
    let checked = js_sys::Date::parse(&check.at);
    let now = use_context::<Now>();
    let title = at.clone();
    let text = move || {
        let elapsed = now.map_or_else(js_sys::Date::now, |n| n.0.get()) - checked;
        match (elapsed.is_nan(), full) {
            (true, _) => at.clone(),
            (false, true) => format!("{at} ({})", age(elapsed)),
            (false, false) => age(elapsed),
        }
    };
    let stale = folder
        .build
        .as_ref()
        .and_then(|b| b.finished_at.as_deref())
        .is_some_and(|built| earlier(&check.at, built));
    view! {
        <span title=title>{text}</span>
        {stale.then(|| view! { " " <StatusBadge status=CheckFlag::BeforeBuild /> })}
    }
    .into_any()
}

pub fn tab_href(id: i64, tab: FolderTab) -> String {
    tab_link(&format!("/libraries/{id}"), Some(tab.key()), &[])
}

fn set_href(name: &str) -> String {
    format!("/systems/{}", api::segment(name))
}

/// Why the folder has its status, beyond its status alone: one line each. `full` adds what it lacks, by reason, and
/// how its unfinished build ended, where no list or outcome of them is beside.
fn reasons(folder: &LibraryFolder, full: bool) -> AnyView {
    let notice = crate::screens::source_sets::folder_notice(folder_problem_line(folder));
    let mut lines: Vec<String> = Vec::new();
    if folder.plan_open {
        lines.push("A plan waits on your approval.".into());
    }
    if drifted(folder) {
        lines.push("Its latest check found files that differ from its build.".into());
    }
    if let Some(counts) = folder.incomplete.as_ref().filter(|_| full) {
        if counts.makes_incomplete() {
            lines.push(format!("Incomplete: {}.", incomplete_counts(counts)));
        }
        lines.extend(not_in_source_set(counts).map(|n| format!("{n}.")));
    }
    if let Some(u) = folder.unfinished.as_ref().filter(|_| full) {
        lines.push(format!("{}.", unfinished_label(u)));
    }
    lines.extend(folder.stale.iter().map(stale_label));
    if lines.is_empty() {
        return notice.into_any();
    }
    view! {
        {notice}
        <ul class="plain reasons">
            {lines.into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
        </ul>
    }
    .into_any()
}

/// A request to plan a build of a folder: of `selection`, or else of the newest fresh selection, made first when there
/// is none.
#[derive(Debug, Clone)]
struct MakePlan {
    /// Which request it is, to tell its answer from one a later request superseded.
    replan: Replan,
    /// Its turn to show its status and progress, taken as it was asked for.
    turn: Turn,
    folder: i64,
    selection: Option<i64>,
    choices: PlanChoices,
}

/// Says what a plan asked for is doing, while it is the latest asked for.
#[derive(Clone, Copy)]
struct Say {
    status: RwSignal<String>,
    making: MakingPlan,
    turn: Turn,
}

impl Say {
    fn set(self, text: String) {
        if self.making.is_latest(self.turn) == Some(true) {
            self.status.set(text);
        }
    }
}

/// Makes build plans for the Libraries pages, so that a plan started from the list or a new folder shows as under way
/// in the folder's Plan tab.
#[derive(Clone, Copy)]
pub struct Planner {
    action: Action<MakePlan, Result<Plan, String>>,
    status: RwSignal<String>,
    /// How far the plan being made has got, once the Service is making it.
    making: MakingPlan,
    folder: RwSignal<Option<i64>>,
    /// An older selection the last plan could build instead, offered once making a fresh one failed.
    older: RwSignal<Option<OlderSelection>>,
    replans: StoredValue<Replans>,
    /// Bumped when the answer to a superseded request lands, so that the pages show the plan as the server holds it.
    dropped: RwSignal<u64>,
}

/// A selection of a folder made before its profile's newest version or its source set's latest DAT revision, which
/// the Operator may choose to plan from when a fresh one can't be made.
#[derive(Debug, Clone, PartialEq)]
struct OlderSelection {
    folder: i64,
    selection: i64,
    label: String,
}

impl OlderSelection {
    fn of(folder: i64, s: &SelectionRecord) -> Self {
        let made = if s.profile.version < s.latest_profile_version {
            format!(
                "profile version {} (the profile is at version {})",
                s.profile.version, s.latest_profile_version
            )
        } else {
            format!(
                "DAT revision {}, not the latest audited",
                s.dat_revision_version
            )
        };
        OlderSelection {
            folder,
            selection: s.id,
            label: format!(
                "Plan from older selection #{} instead, made with {made}",
                s.id
            ),
        }
    }
}

impl Planner {
    fn new() -> Self {
        let status = RwSignal::new(String::new());
        let older = RwSignal::new(None);
        let replans = StoredValue::new(Replans::default());
        let dropped = RwSignal::new(0);
        let making = MakingPlan::new(PlanningKind::Build);
        // The action keeps only the answer to the latest request; the pages reload when it drops one.
        let action = Action::new_local(move |request: &MakePlan| {
            let request = request.clone();
            async move {
                let replan = request.replan;
                let say = Say {
                    status,
                    making,
                    turn: request.turn,
                };
                let made = make_plan(request, say, older, making).await;
                if !replans.with_value(|r| r.is_latest(replan)) {
                    dropped.update(|n| *n += 1);
                }
                made
            }
        });
        Planner {
            action,
            status,
            making,
            folder: RwSignal::new(None),
            older,
            replans,
            dropped,
        }
    }

    pub(crate) fn start(self, folder: i64, selection: Option<i64>, choices: PlanChoices) {
        self.folder.set(Some(folder));
        self.older.set(None);
        self.status.set("Making plan…".into());
        let turn = self.making.take_turn();
        let replan = self
            .replans
            .try_update_value(Replans::ask)
            .unwrap_or_default();
        self.action.dispatch(MakePlan {
            replan,
            turn,
            folder,
            selection,
            choices,
        });
    }

    /// Subscribes to the plans made, and to answers dropped for a later request's.
    pub fn track(self) {
        self.action.version().track();
        self.dropped.track();
    }

    /// What the plan under way is doing now.
    fn status(self) -> Signal<String> {
        self.making.status(self.status)
    }

    pub(crate) fn pending(self, folder: i64) -> Signal<bool> {
        Signal::derive(move || self.action.pending().get() && self.folder.get() == Some(folder))
    }

    /// The older selection offered for the folder once its plan failed for want of a fresh one.
    fn older(self, folder: i64) -> Signal<Option<OlderSelection>> {
        Signal::derive(move || {
            self.older
                .get()
                .filter(|o| o.folder == folder && !self.action.pending().get())
        })
    }

    fn problem(self, folder: i64) -> Signal<Option<String>> {
        let problem = action_problem(self.action);
        Signal::derive(move || {
            if self.folder.get() == Some(folder) {
                problem.get()
            } else {
                None
            }
        })
    }
}

/// Provides the `Planner` for the whole workbench, so that a plan under way outlives the page that started it.
pub fn provide_planner() {
    provide_context(Planner::new());
}

pub fn use_planner() -> Planner {
    expect_context::<Planner>()
}

async fn make_plan(
    request: MakePlan,
    status: Say,
    older: RwSignal<Option<OlderSelection>>,
    making: MakingPlan,
) -> Result<Plan, String> {
    let selection = match request.selection {
        Some(selection) => selection,
        None => {
            status.set("Finding a selection…".into());
            let folder: LibraryFolder = api::get(&format!("/libraries/{}", request.folder)).await?;
            fresh_selection(&folder, status, older).await?
        }
    };
    status.set("Making plan…".into());
    let body = PlanBuild {
        selection,
        choices: request.choices,
    };
    let id = making
        .make_in(
            request.turn,
            &format!("/libraries/{}/plannings", request.folder),
            &body,
        )
        .await?;
    api::get(&format!("/plans/{id}")).await
}

/// The folder's newest fresh selection, made now when there is none. When making one fails, or makes one that isn't
/// fresh after all, the newest older one is offered in `older`, never taken silently.
async fn fresh_selection(
    folder: &LibraryFolder,
    status: Say,
    older: RwSignal<Option<OlderSelection>>,
) -> Result<i64, String> {
    let set = api::segment(&folder.source_set);
    let selections: Vec<SelectionRecord> =
        api::get(&format!("/selections?source_set={set}")).await?;
    let record: SourceSetRecord = api::get(&format!("/source-sets/{set}")).await?;
    let verified = record
        .last_verified_against
        .as_ref()
        .map(|v| v.sha256.as_str());
    let fallback = match pick(&selections, folder, verified) {
        Pick::Fresh(id) => return Ok(id),
        Pick::Older(id) => selections
            .iter()
            .find(|s| s.id == id)
            .map(|s| OlderSelection::of(folder.id, s)),
        Pick::None => None,
    };
    let profile: ProfileRecord =
        api::get(&format!("/profiles/{}", api::segment(&folder.profile))).await?;
    let newest = profile.latest.map(|v| v.version);
    let made = match make_selection(folder, status, newest, verified).await {
        Ok(id) => api::get::<SelectionRecord>(&format!("/selections/{id}")).await,
        Err(message) => Err(message),
    };
    match made {
        Ok(s) if fresh(&s, folder, verified) => Ok(s.id),
        Ok(s) => {
            older.set(Some(OlderSelection::of(folder.id, &s)));
            Err(format!(
                "Selection #{} isn't of the profile's newest version on the latest audited DAT revision.",
                s.id
            ))
        }
        Err(message) => {
            older.set(fallback);
            Err(message)
        }
    }
}

/// A selection of the folder's source set with its profile's `newest` version on the `verified` DAT revision: the one a
/// selection job already queued or running for them makes, or else a new job's. Its caller checks it is fresh, since
/// the job the Service names when it refuses a new one may run something older.
async fn make_selection(
    folder: &LibraryFolder,
    status: Say,
    newest: Option<u32>,
    verified: Option<&str>,
) -> Result<i64, String> {
    let wait = |job: i64| {
        status.set(format!("Waiting for selection job #{job}…"));
        follow(job)
    };
    let jobs: Vec<Job> = api::get("/jobs").await?;
    if let Some(job) = selection_under_way(&jobs, folder, newest, verified) {
        return wait(job).await;
    }
    status.set("Making selection…".into());
    let start = StartSelection {
        source_set: folder.source_set.clone(),
        revision: None,
        profile: folder.profile.clone(),
        version: None,
    };
    match api::post_refusable::<_, Job>("/selections", &start).await {
        Ok(job) => wait(job.id).await,
        Err(ErrorBody {
            error,
            job: Some(job),
            ..
        }) => match api::get::<Job>(&format!("/jobs/{job}")).await {
            Ok(j) if j.kind == JobKind::Selection => wait(job).await,
            _ => Err(format!("Couldn't make a fresh selection: {error}")),
        },
        Err(ErrorBody {
            error, job: None, ..
        }) => Err(format!("Couldn't make a fresh selection: {error}")),
    }
}

/// The selection a selection job made, once it ends.
async fn follow(job: i64) -> Result<i64, String> {
    loop {
        api::sleep(1000).await;
        let j: Job = api::get(&format!("/jobs/{job}")).await?;
        if j.state.is_final() {
            return match (j.state, j.selection) {
                (JobState::Succeeded, Some(id)) => Ok(id),
                _ => Err(j.error.unwrap_or_else(|| {
                    format!("Selection job #{job} ended {}.", j.state.as_str())
                })),
            };
        }
    }
}

/// Starts a check of the folder, and reports the job or its refusal.
fn check(folder: i64, what: String, reports: Reports) {
    leptos::task::spawn_local(async move {
        let started = api::post::<_, Job>(&format!("/libraries/{folder}/checks"), &()).await;
        reports.started(started, &format!("Couldn't check {what}"));
    });
}

/// The jobs the live job book holds, so a folder shows Running as soon as a job for it starts, wherever it was started.
pub(crate) fn live_jobs(live: Live) -> Vec<Job> {
    live.book
        .with(|b| b.newest_first().into_iter().map(|l| l.job).collect())
}

/// The Libraries pages share one clock.
#[component]
pub fn LibrariesPages() -> impl IntoView {
    provide_now();
    view! { <Outlet /> }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FolderCol {
    Status,
    Library,
    SourceSet,
    Profile,
    Build,
    Files,
}

#[derive(Clone, PartialEq)]
struct FolderRow(LibraryFolder, LibraryStatus);

impl ListRow for FolderRow {
    type Col = FolderCol;
    const COLUMNS: &'static [FolderCol] = &[
        FolderCol::Status,
        FolderCol::Library,
        FolderCol::SourceSet,
        FolderCol::Profile,
        FolderCol::Build,
        FolderCol::Files,
    ];

    fn column(col: FolderCol) -> Column {
        match col {
            FolderCol::Status => Column::new("status", "Status", Width::Fixed(4.0))
                .sortable()
                .hint("Where the folder stands"),
            FolderCol::Library => Column::new(
                "library",
                "Library folder",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            FolderCol::SourceSet => Column::new(
                "source-set",
                "Source set",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            FolderCol::Profile => {
                Column::new("profile", "Profile", Width::Flex { min: 8.0, share: 1 }).sortable()
            }
            FolderCol::Build => Column::new("build", "Build", Width::Fixed(6.0))
                .sortable()
                .hint("Its current build"),
            FolderCol::Files => Column::new("files", "Files", Width::Fixed(5.0))
                .sortable()
                .numeric(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        location(&self.0)
    }

    fn search(&self) -> String {
        let f = &self.0;
        format!(
            "{} {} {} {}",
            location(f),
            f.system,
            f.source_set,
            f.profile
        )
    }

    fn cell(&self, col: FolderCol) -> AnyView {
        let f = &self.0;
        match col {
            FolderCol::Status => view! { <StatusIcon status=self.1 tab_stop=false /> }.into_any(),
            FolderCol::Library => view! { <Clip text=location(f) /> }.into_any(),
            FolderCol::SourceSet => view! { <Clip text=f.source_set.clone() /> }.into_any(),
            FolderCol::Profile => view! { <Clip text=f.profile.clone() /> }.into_any(),
            FolderCol::Build => match &f.build {
                Some(b) => format!("#{}", b.id).into_any(),
                None => "".into_any(),
            },
            FolderCol::Files => f.files.to_string().into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FolderCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            FolderCol::Status => self.1.rank().cmp(&other.1.rank()),
            FolderCol::Library => location(a).cmp(&location(b)),
            FolderCol::SourceSet => a.source_set.cmp(&b.source_set),
            FolderCol::Profile => a.profile.cmp(&b.profile),
            FolderCol::Build => a
                .build
                .as_ref()
                .map(|b| b.id)
                .cmp(&b.build.as_ref().map(|b| b.id)),
            FolderCol::Files => a.files.cmp(&b.files),
        }
    }

    fn href(&self) -> Option<String> {
        Some(folder_href(self.0.id))
    }
}

/// The Coverage a Library Folder inherits from `source_set`, or, for an Arcade DAT's Source Set, why it has none.
#[component]
fn FolderCoverage(source_set: String) -> impl IntoView {
    let systems = LocalResource::new(|| api::get::<Vec<SourceSetSystem>>("/systems"));
    move || match systems.get() {
        None => "Loading…".into_any(),
        Some(Ok(systems)) => match no_coverage(&systems, &source_set) {
            Some(why) => why.into_any(),
            None => view! { <InheritedCoverage name=source_set.clone() /> }.into_any(),
        },
        Some(Err(problem)) => {
            format!("Couldn't load its source set's coverage: {problem}").into_any()
        }
    }
}

/// What the folder is bound to and where it stands; `current` adds its current build, where nothing else shows it.
fn folder_facts(f: &LibraryFolder, current: bool) -> AnyView {
    let writable = if f.writable {
        ", writable"
    } else {
        ", not writable now"
    };
    let checked = last_checked(f, true);
    let (set, profile) = (f.source_set.clone(), f.profile.clone());
    let profile_href = format!("/profiles/{}", api::segment(&profile));
    view! {
        <dl class="facts">
            <dt>"System"</dt>
            <dd>{f.system.clone()}</dd>
            <dt>"Source set"</dt>
            <dd>
                <A href=set_href(&set)>{set.clone()}</A>
            </dd>
            <dt>"Selection profile"</dt>
            <dd>
                <A href=profile_href>{profile}</A>
            </dd>
            <dt>"Coverage"</dt>
            <dd>
                <FolderCoverage source_set=f.source_set.clone() />
            </dd>
            <dt>"Root"</dt>
            <dd>
                {f.root.clone()}
                {writable}
            </dd>
            {current.then(|| view! {
                <dt>"Current build"</dt>
                <dd>{current_build(&f.build)}</dd>
            })}
            {f.built_for.as_deref().map(|build| view! {
                <dt>"Built for"</dt>
                <dd>
                    {built_for(build)}
                    <p class="note small">{BUILT_FOR_NOTE}</p>
                </dd>
            })}
            <dt>"Last checked"</dt>
            <dd>{checked}</dd>
            <dt>"Files"</dt>
            <dd>{f.files}</dd>
        </dl>
    }
    .into_any()
}

fn folder_detail(row: FolderRow) -> AnyView {
    let (f, now) = (row.0, row.1);
    view! {
        <p>
            <StatusBadge status=now />
        </p>
        {reasons(&f, true)}
        {folder_facts(&f, true)}
    }
    .into_any()
}

/// Every library folder, with its status and its quick actions.
#[component]
pub fn Libraries() -> impl IntoView {
    let live = use_live();
    let planner = use_planner();
    let folders = LocalResource::new(move || {
        live.settled.track();
        planner.track();
        api::get::<Vec<LibraryFolder>>("/libraries")
    });
    let jobs = Memo::new(move |_| live_jobs(live));
    let rows = last_good_rows(move || {
        let jobs = jobs.get();
        folders.get().map(|r| {
            r.map(|f| {
                checked_in(&f, &jobs)
                    .into_iter()
                    .map(|(now, f)| FolderRow(f, now))
                    .collect::<Vec<_>>()
            })
        })
    });
    let statuses = Signal::derive(move || present(rows.get().iter().map(|r| r.1)));
    let (only, show_only) = use_status_filter::<LibraryStatus>("status");
    let counts = Signal::derive(move || rows.with(|r| kind_counts(r.iter().map(|r| r.1))));
    let keep = Signal::derive(move || -> Keep<FolderRow> {
        only.get().map(|status| {
            let keep: Arc<dyn Fn(&FolderRow) -> bool + Send + Sync> =
                Arc::new(move |r: &FolderRow| r.1 == status);
            keep
        })
    });
    let said = Reports::new();
    let go = navigator();
    let creating = RwSignal::new(false);
    let actions = vec![
        ToolAction::page(Glyph::Plus, "New library folder", move || {
            creating.set(true)
        }),
        ToolAction::checked(
            Glyph::FileCheck,
            "Check",
            move |chosen: Selected<FolderRow>| {
                said.clear();
                for row in chosen.rows {
                    check(row.0.id, location(&row.0), said);
                }
            },
        ),
    ];
    let row_actions = Callback::new(move |row: FolderRow| {
        let (id, what) = (row.0.id, location(&row.0));
        vec![
            RowAction::run(Glyph::FileCheck, "Check", move || {
                said.clear();
                check(id, what.clone(), said)
            }),
            RowAction::run(Glyph::ClipboardList, "Plan build", move || {
                planner.start(id, None, PlanChoices::default());
                go.run(tab_href(id, FolderTab::Plan));
            }),
        ]
    });

    view! {
        <h1>"Library folders"</h1>
        <KindCounts counts active=only on_filter=show_only label="Library folders by status" />
        {move || match folders.get() {
            None => view! { <Loading what="the library folders" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <ShowReports reports=said />
        <List
            id="libraries"
            label="Library folders"
            rows
            empty="No library folders yet. Choose New library folder to make one."
            placeholder="Filter by folder, system, source set or profile"
            actions
            row_actions
            quick=2
            detail=Callback::new(folder_detail)
            keep
            legend=move || view! { <Legend statuses list="libraries" /> }
        />
        <Help summary="What a library folder is">
            <p>
                "A library folder is where you build a source set's selections, for your front end to play from. \
                The list shows those that need a look first, then the rest by where they are; choose a column to \
                sort by it instead."
            </p>
        </Help>
        <Drawer open=creating title="New library folder">
            <LibraryFolderForm source_set=None selection=None />
        </Drawer>
    }
}

/// A new library folder: of a source set, or of one of its selections, with a profile and a library root you pick and
/// the path the template proposes. Once made, its first build plan is made.
#[component]
pub fn NewLibraryFolder() -> impl IntoView {
    let query = use_query_map();
    let from_set = query.with_untracked(|q| q.get("source_set"));
    let from_selection =
        query.with_untracked(|q| q.get("selection").and_then(|s| s.parse::<i64>().ok()));
    let trail = match &from_set {
        Some(name) => vec![
            ("/systems".to_string(), "Systems".to_string()),
            (set_href(name), name.clone()),
        ],
        None => vec![("/libraries".to_string(), "Library folders".to_string())],
    };
    view! {
        <Crumbs trail here="New library folder" />
        <h1>"New library folder"</h1>
        <LibraryFolderForm source_set=from_set selection=from_selection />
    }
}

/// The form that makes a library folder, of `source_set` or of the selection `selection` when given, then plans its
/// first build and opens the plan. In a drawer, or on its page.
#[component]
pub fn LibraryFolderForm(source_set: Option<String>, selection: Option<i64>) -> impl IntoView {
    let (from_set, from_selection) = (source_set, selection);
    let planner = use_planner();
    let go = navigator();
    let chosen = LocalResource::new(move || async move {
        match from_selection {
            Some(id) => api::get::<SelectionRecord>(&format!("/selections/{id}"))
                .await
                .map(Some),
            None => Ok(None),
        }
    });
    let roots = LocalResource::new(|| api::get::<Vec<Root>>("/roots"));
    let sets = LocalResource::new(|| api::get::<Vec<SourceSetRecord>>("/source-sets"));
    let dats = LocalResource::new(|| api::get::<Vec<Dat>>("/dats"));
    let profiles = LocalResource::new(|| api::get::<Vec<ProfileRecord>>("/profiles"));
    let defaults = LocalResource::new(|| api::get::<PathTemplateDefaults>("/path-templates"));
    let writable = move || {
        roots
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(crate::registration::holds_library_folders)
            .collect::<Vec<_>>()
    };
    let existing = LocalResource::new(|| api::get::<Vec<LibraryFolder>>("/libraries"));
    let saved = move || {
        profiles
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| p.latest.is_some() && p.retired_at.is_none())
            .collect::<Vec<_>>()
    };
    let fixed = from_set.is_some() || from_selection.is_some();
    let root = RwSignal::new(String::new());
    let set = RwSignal::new(from_set.clone().unwrap_or_default());
    let profile = RwSignal::new(String::new());
    let template = RwSignal::new(None::<String>);
    let typed = RwSignal::new(None::<String>);
    let problem = RwSignal::new(None::<String>);

    let proposal = Memo::new(move |_| {
        let Some(template) = template.get() else {
            return Err("Loading the path template…".to_string());
        };
        let set = set.get();
        let sets = sets.get().and_then(Result::ok).unwrap_or_default();
        let Some(record) = sets.into_iter().find(|s| s.name == set) else {
            return Err("Choose a source set to propose a path.".to_string());
        };
        let dats = dats.get().and_then(Result::ok).unwrap_or_default();
        match dats.iter().find(|d| d.dat == record.dat) {
            Some(d) => registration::propose(&template, d),
            None => Err("Loading the source set's DAT…".to_string()),
        }
    });
    let path = Memo::new(move |_| {
        registration::chosen_path(typed.get().as_deref(), &proposal.get()).unwrap_or_default()
    });
    let within = Signal::derive(move || {
        writable()
            .into_iter()
            .find(|r| r.name == root.get())
            .map(|r| Within::new(r.path, r.name))
    });
    let preview = move || {
        let root_path = writable()
            .into_iter()
            .find(|r| r.name == root.get())
            .map(|r| r.path)
            .unwrap_or_default();
        match (typed.get(), &proposal.get()) {
            (None, Err(reason)) => Err(reason.clone()),
            _ => registration::preview(&root_path, &path.get()),
        }
    };

    // The root your library folders are already in, else the first library root.
    Effect::new(move || {
        let Some(Ok(folders)) = existing.get() else {
            return;
        };
        let roots = writable();
        if root.get_untracked().is_empty()
            && let Some(first) = roots.iter().max_by_key(|r| {
                (
                    folders.iter().filter(|f| f.root == r.name).count(),
                    std::cmp::Reverse(r.name.clone()),
                )
            })
        {
            root.set(first.name.clone());
        }
    });
    Effect::new(move || {
        if let Some(Ok(Some(selection))) = chosen.get() {
            set.set(selection.source_set);
            profile.set(selection.profile.name);
        }
    });
    Effect::new(move || {
        if let Some(Ok(sets)) = sets.get()
            && set.get_untracked().is_empty()
            && let Some(first) = sets.first()
        {
            set.set(first.name.clone());
        }
    });
    Effect::new(move || {
        if profile.get_untracked().is_empty()
            && from_selection.is_none()
            && let Some(first) = saved().into_iter().next()
        {
            profile.set(first.name);
        }
    });
    Effect::new(move || {
        if let Some(Ok(defaults)) = defaults.get()
            && template.get_untracked().is_none()
        {
            template.set(Some(defaults.library_folder));
        }
    });

    let create = Action::new_local(move |request: &AddLibraryFolder| {
        let request = request.clone();
        async move { api::post::<_, LibraryFolder>("/libraries", &request).await }
    });
    Effect::new(move || {
        if let Some(Ok(folder)) = create.value().get() {
            planner.start(folder.id, from_selection, PlanChoices::default());
            go.run(tab_href(folder.id, FolderTab::Plan));
        }
    });
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let chosen = path.get_untracked();
        if chosen.trim().is_empty() {
            problem.set(Some(
                "Type a path, or change the template so it proposes one.".into(),
            ));
            return;
        }
        problem.set(None);
        create.dispatch(AddLibraryFolder {
            root: root.get_untracked(),
            path: Some(chosen),
            template: None,
            source_set: set.get_untracked(),
            profile: profile.get_untracked(),
        });
    };

    view! {
        {move || match roots.get() {
            Some(Ok(_)) if writable().is_empty() => view! {
                <p class="note">
                    "None of your roots is of kind play library. To build into your front end's folders, register a \
                    play library root for them in "<A href="/settings/roots">"roots"</A>"."
                </p>
            }
            .into_any(),
            _ => ().into_any(),
        }}
        {move || match chosen.get() {
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(Some(s))) => view! {
                <p class="note">
                    "It builds selection "
                    <A href=format!("/selections/{}", s.id)>{format!("#{}", s.id)}</A>
                    {format!(" of {}, with {} version {}.", s.source_set, s.profile.name, s.profile.version)}
                </p>
            }
            .into_any(),
            _ => ().into_any(),
        }}
        <ActionPending action=create status="Making the folder…">
            <form class="form" on:submit=submit>
                {(!fixed).then(|| view! {
                    <label>
                        "Source set"
                        <select required prop:value=set on:change=move |ev| set.set(event_target_value(&ev))>
                            {move || {
                                sets.get()
                                    .and_then(Result::ok)
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(|s| {
                                        let label = format!("{} ({})", s.name, s.dat);
                                        view! { <option value=s.name>{label}</option> }
                                    })
                                    .collect_view()
                            }}
                        </select>
                    </label>
                })}
                {fixed.then(|| view! {
                    <p class="field">"Source set " <strong>{move || set.get()}</strong></p>
                })}
                <label>
                    "Selection profile"
                    <select
                        required
                        disabled=from_selection.is_some()
                        prop:value=profile
                        on:change=move |ev| profile.set(event_target_value(&ev))
                    >
                        {move || {
                            let mut names: Vec<String> = saved().into_iter().map(|p| p.name).collect();
                            let current = profile.get();
                            if !current.is_empty() && !names.contains(&current) {
                                names.push(current);
                            }
                            names
                                .into_iter()
                                .map(|n| view! { <option value=n.clone()>{n.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <label>
                    "Writable root"
                    <select required prop:value=root on:change=move |ev| root.set(event_target_value(&ev))>
                        {move || {
                            writable()
                                .into_iter()
                                .map(|r| view! { <option value=r.name.clone()>{r.name.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <div class="path-group">
                    <label for="library-path">"Path in the root"</label>
                    <div class="path-field">
                        <input
                            id="library-path"
                            type="text"
                            class="data"
                            placeholder="Type a path"
                            prop:value=path
                            on:input=move |ev| typed.set(Some(event_target_value(&ev)))
                        />
                        <FolderPicker
                            field="the library folder's path"
                            value=path
                            within=within
                            disabled=Signal::derive(move || within.with(Option::is_none))
                            on_choose=move |chosen: String| typed.set(Some(chosen))
                        />
                    </div>
                </div>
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
                <button
                    type="submit"
                    class="primary"
                    disabled=move || {
                        create.pending().get() || root.with(String::is_empty) || profile.with(String::is_empty)
                            || set.with(String::is_empty)
                    }
                >
                    "Create and plan a build"
                </button>
            </form>
        </ActionPending>
        <p class="note" aria-live="polite">
            {move || match preview() {
                Ok(folder) => view! { "Creates " <code>{folder}</code> }.into_any(),
                Err(reason) => reason.into_any(),
            }}
        </p>
        {move || {
            (profiles.get().is_some_and(|p| p.is_ok()) && saved().is_empty() && from_selection.is_none())
                .then(|| view! {
                    <p class="note">
                        "None of your selection profiles is saved yet. "
                        <A href="/profiles">"Save one"</A>
                        " to build with it."
                    </p>
                })
        }}
        <details class="help">
            <summary>"About the path"</summary>
            <p class="note small">
                "The path template proposes the path; you can type over it. The folder must be empty or missing: \
                making it creates it with a marker file that ties it to this store. Several library folders may \
                hold the same system, each with its own selection profile."
            </p>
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
        </details>
        {move || problem.get().map(|message| view! { <Problem message /> })}
    }
}

/// One library folder's page, in tabs.
#[component]
pub fn LibraryFolderScreen() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let id = move || {
        params
            .read()
            .get("id")
            .and_then(|id| id.parse::<i64>().ok())
    };
    let tab = Memo::new(move |_| query.with(|q| FolderTab::parse(q.get("tab").as_deref())));
    let live = use_live();
    let planner = use_planner();
    let refresh = RwSignal::new(0u64);
    // What checks you started say, kept here: the page below is made again each time a job settles.
    let (said, checks) = (Reports::new(), Reports::new());
    // And your choices on its plans, until you plan or approve them.
    provide_staging(refresh);
    Effect::new(move |shown: Option<Option<i64>>| {
        let now = id();
        if shown.is_some_and(|shown| shown != now) {
            said.clear();
            checks.clear();
        }
        now
    });
    let folder = LocalResource::new(move || {
        live.settled.track();
        refresh.track();
        planner.track();
        let id = id();
        async move {
            match id {
                Some(id) => api::get::<LibraryFolder>(&format!("/libraries/{id}")).await,
                None => Err("That isn't a library folder number.".into()),
            }
        }
    });
    move || match folder.get() {
        None => view! { <Loading what="the library folder" /> }.into_any(),
        Some(Err(message)) => view! {
            <h1>"Library folder"</h1>
            <Problem message />
        }
        .into_any(),
        Some(Ok(folder)) => view! { <FolderPage folder tab refresh said checks /> }.into_any(),
    }
}

#[component]
fn FolderPage(
    folder: LibraryFolder,
    tab: Memo<FolderTab>,
    refresh: RwSignal<u64>,
    said: Reports,
    checks: Reports,
) -> impl IntoView {
    let id = folder.id;
    let planner = use_planner();
    let go = navigator();
    let live = use_live();
    let now = {
        let folder = folder.clone();
        Memo::new(move |_| live_status(&folder, &live_jobs(live)))
    };
    let busy = Signal::derive(move || now.get() == LibraryStatus::Running);
    let title = location(&folder);
    let what = title.clone();
    let start_check = move |_| {
        said.clear();
        check(id, what.clone(), said)
    };
    let plan = move |_| {
        planner.start(id, None, PlanChoices::default());
        go.run(tab_href(id, FolderTab::Plan));
    };
    let planning = planner.pending(id);
    let trail = vec![("/libraries".to_string(), "Library folders".to_string())];
    let (building, plan_open) = (folder.active_job.is_some(), folder.plan_open);
    let url_tab = use_tab();
    let folder_tabs = Signal::derive(move || {
        let open = tab.get();
        let state = plan_state(planning.get(), building, plan_open);
        FolderTab::ALL
            .into_iter()
            .map(|t| {
                let key = (t != FolderTab::Overview).then_some(t.key());
                let status = (t == FolderTab::Plan).then_some(state).flatten();
                Tab::new(url_tab.href(key), t.label(), t == open).status(status)
            })
            .collect::<Vec<_>>()
    });
    // A plan you just asked for elsewhere, as Activity's kept files does for a cleanup, or else the latest.
    let latest = use_query_map()
        .with_untracked(|q| shown_plan(q.get(PLAN_KEY).as_deref(), folder.latest_plan));
    let folder = StoredValue::new(folder);
    view! {
        <Crumbs trail here=title.clone() />
        <header class="page-head">
            <div class="page-title">
                <h1>{title}</h1>
                {move || view! { <StatusBadge status=now.get() /> }}
            </div>
            <div class="page-actions">
                <button type="button" disabled=move || busy.get() on:click=start_check>
                    <LabelledIcon glyph=Glyph::FileCheck label="Check" />
                </button>
                {if plan_open {
                    view! {
                        <A href=tab_href(id, FolderTab::Plan) attr:class="button primary">
                            <LabelledIcon glyph=Glyph::ClipboardList label="Review plan" />
                        </A>
                    }
                    .into_any()
                } else {
                    view! {
                        <button type="button" class="primary" disabled=move || busy.get() || planning.get() on:click=plan>
                            <LabelledIcon glyph=Glyph::ClipboardList label="Plan build" />
                        </button>
                    }
                    .into_any()
                }}
            </div>
        </header>
        <ShowReports reports=said />
        <Tabs label="Library folder" tabs=folder_tabs />
        {move || match tab.get() {
            FolderTab::Overview => view! {
                <Overview folder=folder.get_value() busy refresh />
                <FolderLifecycle folder=folder.get_value() refresh />
            }
            .into_any(),
            FolderTab::Selection => view! {
                <SelectionTab folder=folder.get_value() refresh />
            }
            .into_any(),
            FolderTab::Plan => view! { <PlanTab folder=id latest refresh /> }.into_any(),
            FolderTab::Builds => view! { <Builds folder=id /> }.into_any(),
            FolderTab::Drift => {
                view! {
                    <CheckPanel folder=id busy refresh reports=checks />
                    <CleanupStart folder=id busy refresh />
                }
                .into_any()
            }
            FolderTab::Kept => {
                let path = folder.with_value(crate::library_model::location);
                view! { <KeptFiles place=KeptPlace::LibraryFolder { id, path } /> }.into_any()
            }
            FolderTab::Romm => view! { <RommTab folder=id /> }.into_any(),
            FolderTab::Permissions => view! {
                <PermissionsTab
                    place=Place::Library(id)
                />
            }
            .into_any(),
        }}
    }
}

/// Where the folder stands and why, its last build's outcome, what it lacks and the files built into it; what it's
/// bound to behind help, and its disk folders collapsed.
#[component]
fn Overview(folder: LibraryFolder, busy: Signal<bool>, refresh: RwSignal<u64>) -> impl IntoView {
    let id = folder.id;
    let removed = folder.removed.clone();
    // The latest build's outcome: an unfinished one when it stopped after the current build, which the facts then
    // name instead.
    let unfinished = folder.unfinished.clone();
    let failed_shown = unfinished.is_none() && folder.build.as_ref().is_some_and(|b| b.failed > 0);
    let facts = folder_facts(&folder, unfinished.is_some());
    let disk_folders = folder.disk_folders.clone();
    let latest = match unfinished {
        Some(u) => Some(view! { <UnfinishedOutcome unfinished=u /> }.into_any()),
        None => folder
            .build
            .clone()
            .map(|b| view! { <LastBuild summary=b /> }.into_any()),
    };
    let recreate = folder
        .gone
        .map(|gone| view! { <RecreateFolder folder=id gone refresh /> });
    view! {
        {folder.active_job.map(|job| view! { <JobOutcome job cancel=true /> })}
        {reasons(&folder, false)}
        {recreate}
        {latest}
        {folder.incomplete.clone().map(|counts| {
            let set = folder.source_set.clone();
            view! { <IncompleteItems folder=id set counts failed_shown /> }
        })}
        <BuiltFiles folder=id busy refresh />
        {(!removed.is_empty()).then(|| view! { <RemovedGames folder=id removed busy refresh /> })}
        <Help summary="About this library folder">{facts}</Help>
        {(!disk_folders.is_empty()).then(|| view! { <DiskFolders folders=disk_folders /> })}
    }
}

/// The folder's latest build: its outcome, which links to it, how many of its files failed or are uncertain, each
/// linking to them, and how many it set aside.
#[component]
fn LastBuild(summary: BuildSummary, #[prop(optional)] kept: u64) -> impl IntoView {
    let troubles = troubles(&summary).into_iter().map(|t| {
        view! {
            <p class="failures">
                <StatusIcon status=t.state tab_stop=false />
                " "
                <A href=t.href>{t.text}</A>
            </p>
        }
    });
    let folder = summary.folder;
    let kept = (kept > 0).then(|| {
        let text = format!(
            "{kept} {} set aside",
            if kept == 1 { "file" } else { "files" }
        );
        view! {
            <p>
                <A href=tab_href(folder, FolderTab::Kept)>{text}</A>
            </p>
        }
    });
    view! {
        <section class="last-build" aria-label="Last build">
            <JobOutcome job=summary.job />
            {troubles.collect_view()}
            {kept}
        </section>
    }
}

/// A build that stopped after the folder's current build: its outcome, read from the build, or until then how it
/// ended.
#[component]
fn UnfinishedOutcome(unfinished: UnfinishedBuild) -> impl IntoView {
    let id = unfinished.build;
    let detail = LocalResource::new(move || async move {
        api::get::<BuildDetail>(&format!("/builds/{id}")).await
    });
    let kept = unfinished.kept;
    let label = format!("{}.", unfinished_label(&unfinished));
    move || match detail.get() {
        Some(Ok(d)) => view! { <LastBuild summary=d.build kept /> }.into_any(),
        Some(Err(message)) => {
            let label = label.clone();
            view! {
                <p>
                    <A href=format!("/builds/{id}")>{label}</A>
                </p>
                <Problem message />
            }
            .into_any()
        }
        None => view! { <p>{label.clone()}</p> }.into_any(),
    }
}

/// The folders a build made for its games' disks, and how to keep RomM from listing each as a game of its own.
#[component]
fn DiskFolders(folders: Vec<String>) -> impl IntoView {
    let exclusions = romm_exclusions(&folders);
    let summary = format!("Disk folders ({})", folders.len());
    view! {
        <details class="lifecycle">
            <summary>{summary}</summary>
            <p>
                {match folders.len() {
                    1 => "1 folder holds the CHDs of the game it is named for. MAME finds them there.".to_owned(),
                    n => format!("{n} folders: each holds the CHDs of the game it is named for. MAME finds them there."),
                }}
            </p>
            <Help summary="Using RomM? Leave these folders out">
                <p>
                    {ROMM_BEFORE_SETTING} " " <code>"exclude.roms.multi_file.names"</code> " " {ROMM_AFTER_SETTING}
                </p>
                <pre>{exclusions}</pre>
                <p>
                    "RomM may take a list for each platform later: "
                    <a href=ROMM_PER_PLATFORM>"rommapp/romm#5696"</a>
                    "."
                </p>
            </Help>
        </details>
    }
}

/// Removing the folder's built files, deleting it, moving it, or unregistering it.
#[component]
fn FolderLifecycle(folder: LibraryFolder, refresh: RwSignal<u64>) -> impl IntoView {
    let id = folder.id;
    let base = format!("/libraries/{id}");
    view! {
        <LifecycleSection title="Unregister, delete, set aside or move">
            <PlanAction
                label="Remove built files"
                explain="This plans to move every file the folder's builds wrote into its kept files, renamed in \
                    place, and to return each game placed here under single copy to your source set. You review the \
                    plan before anything moves; then unregister the folder, or delete the kept files from its Kept \
                    tab."
                    .to_string()
                path=format!("{base}/removals")
                href=Callback::new(move |_| tab_href(id, FolderTab::Plan))
                refresh
            />
            <PlanAction
                label="Delete library folder"
                explain="This plans to return each game placed here under single copy to your source set, delete \
                    every other file Stage Select wrote here, including the folder's kept files, then remove the \
                    folder and unregister it. If the folder holds files Stage Select didn't write, they stay and so \
                    does the folder: the plan lists them. You review the plan before anything is deleted."
                    .to_string()
                path=format!("{base}/folder-deletions")
                href=Callback::new(move |_| tab_href(id, FolderTab::Plan))
                refresh
            />
            <MoveFolderAction folder=id from=location(&folder) refresh />
            <UnregisterAction
                what=format!("the library folder {}", location(&folder))
                paths=Paths {
                    holds: format!("{base}/holds"),
                    unregister: format!("{base}/unregistration"),
                }
                left="Its built files stay where they are, no longer managed."
            />
        </LifecycleSection>
    }
}

/// The selection the folder's current build built, a plan of another, and what the folder is bound to.
#[component]
fn SelectionTab(folder: LibraryFolder, refresh: RwSignal<u64>) -> impl IntoView {
    let built = folder.build.as_ref().map(|b| b.selection);
    view! {
        <dl class="facts">
            <dt>"Built from"</dt>
            <dd>
                {match built {
                    Some(s) => view! { <A href=format!("/selections/{s}")>{format!("Selection #{s}")}</A> }.into_any(),
                    None => "Never built".into_any(),
                }}
            </dd>
        </dl>
        <PlanForm folder=folder.clone() />
        <ChangeBinding folder refresh />
    }
}

/// The folder's latest plan, or the one being made for it.
#[component]
fn PlanTab(folder: i64, latest: Option<i64>, refresh: RwSignal<u64>) -> impl IntoView {
    let planner = use_planner();
    view! {
        <Pending
            pending=planner.pending(folder)
            status=planner.status()
            percent=planner.making.percent()
            problem=planner.problem(folder)
        >
            {move || {
                planner
                    .older(folder)
                    .get()
                    .map(|older| {
                        view! {
                            <p class="choices">
                                <button
                                    type="button"
                                    on:click=move |_| {
                                        planner.start(folder, Some(older.selection), PlanChoices::default())
                                    }
                                >
                                    {older.label.clone()}
                                </button>
                            </p>
                        }
                    })
            }}
            {match latest {
                Some(plan) => view! { <LibraryPlan plan folder refresh /> }.into_any(),
                None => view! { <p class="note">"No plan yet. Choose Plan build to make one."</p> }.into_any(),
            }}
        </Pending>
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IncompleteCol {
    Reason,
    Game,
    Target,
}

/// A selected game's file the folder lacks, and why.
#[derive(Clone, PartialEq)]
struct IncompleteRow(stage_select_api::build::IncompleteItem);

impl ListRow for IncompleteRow {
    type Col = IncompleteCol;
    const COLUMNS: &'static [IncompleteCol] = &[
        IncompleteCol::Reason,
        IncompleteCol::Game,
        IncompleteCol::Target,
    ];

    fn column(col: IncompleteCol) -> Column {
        match col {
            IncompleteCol::Reason => Column::new("reason", "Why", Width::Fixed(10.0)).sortable(),
            IncompleteCol::Game => Column::new(
                "game",
                "Game",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            IncompleteCol::Target => Column::new(
                "file",
                "File",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
        }
    }

    fn key(&self) -> String {
        format!(
            "{}:{}",
            incomplete_reason_label(self.0.reason),
            self.0.target
        )
    }

    fn title(&self) -> String {
        self.0.target.clone()
    }

    fn search(&self) -> String {
        format!("{} {} {}", self.0.target, self.0.game, self.0.group)
    }

    fn cell(&self, col: IncompleteCol) -> AnyView {
        let i = &self.0;
        match col {
            IncompleteCol::Reason => capitalised(incomplete_reason_label(i.reason)).into_any(),
            IncompleteCol::Game => view! { <Clip text=i.game.clone() /> }.into_any(),
            IncompleteCol::Target => view! { <Clip text=i.target.clone() /> }.into_any(),
        }
    }

    fn compare(&self, other: &Self, col: IncompleteCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            IncompleteCol::Reason => a.reason.cmp(&b.reason),
            IncompleteCol::Game => a.game.cmp(&b.game),
            IncompleteCol::Target => a.target.cmp(&b.target),
        }
    }
}

fn incomplete_detail(row: IncompleteRow) -> AnyView {
    let i = row.0;
    let failed = i.reason == stage_select_api::build::IncompleteReason::Failed;
    view! {
        <p>{capitalised(incomplete_reason_label(i.reason))}</p>
        {i.detail.map(|d| {
            if failed {
                view! { <Problem message=d live=MessageLive::Off /> }.into_any()
            } else {
                view! { <p>{d}</p> }.into_any()
            }
        })}
        <dl class="facts">
            <dt>"Game"</dt>
            <dd>{i.game}</dd>
            <dt>"Game group"</dt>
            <dd>{i.group}</dd>
        </dl>
    }
    .into_any()
}

/// What the folder lacks of its current build's selection, and why: what makes it incomplete, then the games your
/// source set has no file for, which don't. `failed_shown` leaves out the files that failed, when the build's failure
/// count beside links to them.
#[component]
fn IncompleteItems(
    folder: i64,
    set: String,
    counts: IncompleteCounts,
    failed_shown: bool,
) -> impl IntoView {
    let live = use_live();
    let loaded = LocalResource::new(move || {
        live.settled.track();
        async move { api::get::<Incomplete>(&format!("/libraries/{folder}/incomplete")).await }
    });
    let items = last_good_rows(move || loaded.get().map(|r| r.map(|i| i.items)));
    let state = move |what: &'static str| {
        move || match loaded.get() {
            None => view! { <Loading what /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }
    };
    let rows = Signal::derive(move || {
        items.with(|items| {
            Arc::new(
                items
                    .iter()
                    .filter(|i| i.reason.makes_incomplete())
                    .filter(|i| !(failed_shown && i.reason == IncompleteReason::Failed))
                    .cloned()
                    .map(IncompleteRow)
                    .collect::<Vec<_>>(),
            )
        })
    });
    let lacked = Signal::derive(move || {
        items.with(|items| {
            Arc::new(
                items
                    .iter()
                    .filter(|i| !i.reason.makes_incomplete())
                    .cloned()
                    .map(LackedRow)
                    .collect::<Vec<_>>(),
            )
        })
    });
    let missing = tab_link(&set_href(&set), Some("games"), &[("status", "missing")]);
    view! {
        {counts.makes_incomplete().then(|| view! {
            <section aria-labelledby="incomplete-title">
                <h2 id="incomplete-title">"Incomplete"</h2>
                {state("what the folder lacks")}
                <List
                    id="incomplete"
                    label="Incomplete"
                    rows
                    empty="The folder lacks nothing."
                    placeholder="Filter by file, game or game group"
                    detail=Callback::new(incomplete_detail)
                    scope="incomplete"
                />
                <Help summary="Why a game is missing">
                    <p>
                        "The folder lacks these selected games. Fix what stops them, then plan again; open a file to \
                        see why it's missing."
                    </p>
                </Help>
            </section>
        })}
        {not_in_source_set(&counts).map(|line| view! {
            <section aria-labelledby="no-source-title">
                <h2 id="no-source-title">"Not in your source set"</h2>
                <p>
                    {format!("{line}. ")}
                    <A href=missing>"Open your source set's missing games"</A>
                </p>
                {state("the games your source set lacks")}
                <List
                    id="no-source"
                    label="Not in your source set"
                    rows=lacked
                    empty="Your source set has every selected game."
                    placeholder="Filter by file, game or game group"
                    detail=Callback::new(lacked_detail)
                    scope="no-source"
                />
                <Help summary="Why these games aren't built">
                    <p>
                        "Your source set has no file for these selected games, so the build skipped them. They don't \
                        make the folder incomplete: the folder holds every game its build could place, and your \
                        source set's audit lists these as missing. Add them to your source set and audit it, or \
                        choose a game you have in the same game group in the selection, then plan again."
                    </p>
                </Help>
            </section>
        })}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LackedCol {
    Game,
    Available,
    Target,
}

/// A selected game the folder lacks because the source set has no file for it.
#[derive(Clone, PartialEq)]
struct LackedRow(stage_select_api::build::IncompleteItem);

impl ListRow for LackedRow {
    type Col = LackedCol;
    const COLUMNS: &'static [LackedCol] =
        &[LackedCol::Game, LackedCol::Available, LackedCol::Target];

    fn column(col: LackedCol) -> Column {
        let flex = |share| Width::Flex { min: 10.0, share };
        match col {
            LackedCol::Game => Column::new("game", "Game", flex(2)).sortable(),
            LackedCol::Available => Column::new("available", "You have", flex(2))
                .sortable()
                .hint("A game in the same game group that your source set has a file for"),
            LackedCol::Target => Column::new("file", "File", flex(3)).sortable(),
        }
    }

    fn key(&self) -> String {
        self.0.target.clone()
    }

    fn title(&self) -> String {
        self.0.game.clone()
    }

    fn search(&self) -> String {
        let available = self.0.available.as_deref().unwrap_or_default();
        format!(
            "{} {} {} {available}",
            self.0.target, self.0.game, self.0.group
        )
    }

    fn cell(&self, col: LackedCol) -> AnyView {
        let i = &self.0;
        match col {
            LackedCol::Game => view! { <Clip text=i.game.clone() /> }.into_any(),
            LackedCol::Available => match &i.available {
                Some(game) => view! { <Clip text=game.clone() /> }.into_any(),
                None => ().into_any(),
            },
            LackedCol::Target => view! { <Clip text=i.target.clone() /> }.into_any(),
        }
    }

    fn compare(&self, other: &Self, col: LackedCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            LackedCol::Game => a.game.cmp(&b.game),
            LackedCol::Available => a.available.cmp(&b.available),
            LackedCol::Target => a.target.cmp(&b.target),
        }
    }
}

fn lacked_detail(row: LackedRow) -> AnyView {
    let i = row.0;
    view! {
        {i.available.map(|game| view! { <p>{available_line(&game)}</p> })}
        {i.detail.map(|d| view! { <p>{capitalised(&d)}"."</p> })}
        <dl class="facts">
            <dt>"Game"</dt>
            <dd>{i.game}</dd>
            <dt>"Game group"</dt>
            <dd>{i.group}</dd>
            <dt>"File"</dt>
            <dd>{i.target}</dd>
        </dl>
    }
    .into_any()
}

/// Starts a read-only check of the folder, and shows the latest one.
#[component]
fn CheckPanel(
    folder: i64,
    busy: Signal<bool>,
    refresh: RwSignal<u64>,
    reports: Reports,
) -> impl IntoView {
    let live = use_live();
    let loaded = LocalResource::new(move || {
        live.settled.track();
        refresh.track();
        async move {
            api::get::<FolderCheck>(&format!("/libraries/{folder}/check"))
                .await
                .ok()
        }
    });
    let start = move |_| {
        reports.clear();
        leptos::task::spawn_local(async move {
            let started = api::post::<_, Job>(&format!("/libraries/{folder}/checks"), &()).await;
            if started.is_ok() {
                refresh.update(|n| *n += 1);
            }
            reports.started(started, "Couldn't check the folder");
        });
    };
    view! {
        <section aria-labelledby="check-title">
            <h2 id="check-title">"Check the folder"</h2>
            <p class="lede">
                "A check compares the folder with what was built into it, and lists everything else in it. It reads \
                only the files whose size or modification time changed, and never changes the folder."
            </p>
            <div class="form">
                <button type="button" disabled=move || busy.get() on:click=start>"Check the folder"</button>
            </div>
            <ShowReports reports />
            {move || loaded.get().flatten().map(check_view)}
        </section>
    }
}

fn check_view(check: FolderCheck) -> impl IntoView {
    let s = &check.summary;
    let by = match s.job {
        Some(job) => format!("Checked by job #{job} · {}", when(&s.at)),
        None => format!("Checked with a plan · {}", when(&s.at)),
    };
    let outcomes = [
        (FileOutcome::Unchanged, s.unchanged + s.refreshed, None),
        (
            FileOutcome::Repacked,
            s.repacked,
            Some("Same ROMs, another ZIP"),
        ),
        (FileOutcome::Conflict, s.conflict, None),
        (FileOutcome::Missing, s.missing, None),
        (FileOutcome::Unreadable, s.unreadable, None),
    ];
    let others = [("Not built here", s.drift), ("Read", s.hashed)];
    let marker = s.marker.clone();
    let folder_problem = s.folder_problem.clone();
    let files: Vec<_> = check
        .files
        .iter()
        .filter(|f| f.outcome != FileOutcome::Unchanged || !f.torrentzip)
        .cloned()
        .collect();
    view! {
        <p class="note">{by}</p>
        {marker.map(|m| view! { <Message kind=MessageKind::NOTICE live=MessageLive::Off><p>{format!("The marker does not match: {m}")}</p></Message> })}
        {folder_problem.map(|why| view! { <Message kind=MessageKind::NOTICE live=MessageLive::Off><p>{format!("The folder can't be used: {why}.")}</p></Message> })}
        <ul class="counts">
            {outcomes
                .into_iter()
                .map(|(status, n, what)| view! { {
                    let what = what.unwrap_or(status.look().label);
                    view! { <StatusCount status what>{n}</StatusCount> }
                } })
                .collect_view()}
            {others
                .into_iter()
                .map(|(what, n)| view! {
                    <li class="count"><span class="n">{n}</span><span class="what">{what}</span></li>
                })
                .collect_view()}
        </ul>
        {(!files.is_empty()).then(|| {
            let rows = Signal::stored(Arc::new(files.into_iter().map(CheckedRow).collect::<Vec<_>>()));
            let looks = Signal::derive(move || rows.with(|rows| present_looks(rows.iter().map(|r| r.0.outcome))));
            view! {
                <h3>"Built files that changed"</h3>
                <List
                    id="changed-files"
                    label="Built files that changed"
                    rows
                    empty="No built file changed."
                    placeholder="Filter by file or game"
                    detail=Callback::new(checked_detail)
                    legend=move || view! { <LegendStrip looks list="changed-files" /> }
                    scope="changed"
                />
            }
        })}
        {(!check.drift.is_empty()).then(|| {
            let rows = Signal::stored(Arc::new(check.drift.into_iter().map(DriftRow).collect::<Vec<_>>()));
            view! {
                <h3>"Not built here"</h3>
                <p class="note small">
                    "Entries Stage Select did not build. They are left as they are; only one at a selected game's file \
                    makes the folder incomplete."
                </p>
                <List
                    id="drift"
                    label="Not built here"
                    rows
                    empty="Nothing here that Stage Select did not build."
                    placeholder="Filter by name or game"
                    detail=Callback::new(drift_detail)
                    scope="drift"
                />
            }
        })}
        {(!check.acknowledged.is_empty()).then(|| {
            let rows = Signal::stored(Arc::new(check.acknowledged.into_iter().map(DriftRow).collect::<Vec<_>>()));
            view! {
                <h3>"Acknowledged"</h3>
                <p class="note small">
                    "Entries you acknowledged. They are not reported as drift again until they change."
                </p>
                <List
                    id="acknowledged"
                    label="Acknowledged"
                    rows
                    empty="You acknowledged nothing."
                    placeholder="Filter by name or game"
                    detail=Callback::new(drift_detail)
                    scope="acknowledged"
                />
            }
        })}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckedCol {
    Outcome,
    Target,
    Game,
    TorrentZip,
}

/// A built file a check found changed, or not TorrentZip.
#[derive(Clone, PartialEq)]
struct CheckedRow(stage_select_api::build::CheckedFile);

impl ListRow for CheckedRow {
    type Col = CheckedCol;
    const COLUMNS: &'static [CheckedCol] = &[
        CheckedCol::Outcome,
        CheckedCol::Target,
        CheckedCol::Game,
        CheckedCol::TorrentZip,
    ];

    fn column(col: CheckedCol) -> Column {
        match col {
            CheckedCol::Outcome => Column::new("outcome", "Found", Width::Fixed(4.5))
                .sortable()
                .hint("What the check found"),
            CheckedCol::Target => Column::new(
                "file",
                "File",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            CheckedCol::Game => Column::new(
                "game",
                "Game",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            CheckedCol::TorrentZip => {
                Column::new("torrentzip", "TorrentZip", Width::Fixed(7.0)).sortable()
            }
        }
    }

    fn key(&self) -> String {
        self.0.target.clone()
    }

    fn title(&self) -> String {
        self.0.target.clone()
    }

    fn search(&self) -> String {
        format!("{} {}", self.0.target, self.0.game)
    }

    fn cell(&self, col: CheckedCol) -> AnyView {
        let f = &self.0;
        match col {
            CheckedCol::Outcome => {
                view! { <StatusIcon status=f.outcome tab_stop=false /> }.into_any()
            }
            CheckedCol::Target => view! { <Clip text=f.target.clone() /> }.into_any(),
            CheckedCol::Game => view! { <Clip text=f.game.clone() /> }.into_any(),
            CheckedCol::TorrentZip => (if f.torrentzip { "Yes" } else { "No" }).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: CheckedCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            CheckedCol::Outcome => a.outcome.rank().cmp(&b.outcome.rank()),
            CheckedCol::Target => a.target.cmp(&b.target),
            CheckedCol::Game => a.game.cmp(&b.game),
            CheckedCol::TorrentZip => a.torrentzip.cmp(&b.torrentzip),
        }
    }
}

fn checked_detail(row: CheckedRow) -> AnyView {
    let f = row.0;
    view! {
        <p>
            <StatusBadge status=f.outcome />
        </p>
        <p>{f.outcome.look().hint}</p>
        {(!f.torrentzip).then(|| view! { <p>"It isn't TorrentZip."</p> })}
        {f.detail.filter(|d| d != "not TorrentZip").map(|d| view! { <p>{d}</p> })}
        <dl class="facts">
            <dt>"Game"</dt>
            <dd>{f.game}</dd>
        </dl>
    }
    .into_any()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriftCol {
    Kind,
    Name,
    Game,
}

/// An entry in the folder that Stage Select did not build.
#[derive(Clone, PartialEq)]
struct DriftRow(stage_select_api::build::DriftEntry);

impl ListRow for DriftRow {
    type Col = DriftCol;
    const COLUMNS: &'static [DriftCol] = &[DriftCol::Kind, DriftCol::Name, DriftCol::Game];

    fn column(col: DriftCol) -> Column {
        match col {
            DriftCol::Kind => Column::new(
                "kind",
                "What it is",
                Width::Flex {
                    min: 12.0,
                    share: 1,
                },
            )
            .sortable(),
            DriftCol::Name => Column::new(
                "name",
                "Name",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            DriftCol::Game => Column::new(
                "game",
                "Game",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
        }
    }

    fn key(&self) -> String {
        self.0.name.clone()
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        format!(
            "{} {}",
            self.0.name,
            self.0.game.as_deref().unwrap_or_default()
        )
    }

    fn cell(&self, col: DriftCol) -> AnyView {
        let d = &self.0;
        match col {
            DriftCol::Kind => {
                let tag = d
                    .conflict
                    .then(|| view! { " " <span class="tag">"At a selected file"</span> });
                view! { <Clip text=drift_kind_label(d.kind) /> {tag} }.into_any()
            }
            DriftCol::Name => view! { <Clip text=d.name.clone() /> }.into_any(),
            DriftCol::Game => d.game.clone().map(|g| view! { <Clip text=g /> }).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: DriftCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            DriftCol::Kind => a.kind.cmp(&b.kind),
            DriftCol::Name => a.name.cmp(&b.name),
            DriftCol::Game => a.game.cmp(&b.game),
        }
    }
}

fn drift_detail(row: DriftRow) -> AnyView {
    let d = row.0;
    view! {
        <p>{drift_kind_label(d.kind)}</p>
        {d.conflict.then(|| view! {
            <p>"It is at a selected game's file, which makes the folder incomplete."</p>
        })}
        {d.detail.map(|x| view! { <p>{x}</p> })}
        {d.game.map(|g| view! {
            <dl class="facts">
                <dt>"Game"</dt>
                <dd>{g}</dd>
            </dl>
        })}
    }
    .into_any()
}

/// A cleanup of what the latest check found, in the plan shape: every entry Stage Select did not build, built file
/// that is not TorrentZip and kept file, left as it is until you choose. Once planned, it opens on the Plan tab for
/// you to review and approve.
#[component]
fn CleanupStart(folder: i64, busy: Signal<bool>, refresh: RwSignal<u64>) -> impl IntoView {
    view! { <CleanupDraft folder refresh busy /> }
}

/// Plans building one of the bound selection profile's selections of the source set.
#[component]
fn PlanForm(folder: LibraryFolder) -> impl IntoView {
    let id = folder.id;
    let set = folder.source_set.clone();
    let selections = LocalResource::new(move || {
        let path = format!("/selections?source_set={}", api::segment(&set));
        async move { api::get::<Vec<SelectionRecord>>(&path).await }
    });
    let folders = StoredValue::new(vec![folder]);
    let usable = move || {
        selections
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.pruned && !folders_for(&folders.get_value(), s).is_empty())
            .collect::<Vec<_>>()
    };
    let chosen = RwSignal::new(String::new());
    Effect::new(move || {
        if chosen.get_untracked().is_empty()
            && let Some(first) = usable().into_iter().next()
        {
            chosen.set(first.id.to_string());
        }
    });
    let planner = use_planner();
    let busy = planner.pending(id);
    let go = navigator();
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Ok(selection) = chosen.get_untracked().parse::<i64>() else {
            return;
        };
        planner.start(id, Some(selection), PlanChoices::default());
        go.run(tab_href(id, FolderTab::Plan));
    };
    view! {
        <section aria-labelledby="plan-title">
            <h2 id="plan-title">"Plan a build of another selection"</h2>
            <p class="lede">
                "A plan lists what a build would write into the folder from a selection and the source set's \
                latest audit. Nothing is written until you approve it."
            </p>
            {move || match selections.get() {
                Some(Ok(_)) if usable().is_empty() => view! {
                    <p class="note">
                        "This source set has no selection with this selection profile yet. Make one from the source set."
                    </p>
                }
                .into_any(),
                _ => view! {
                    <form class="form" on:submit=submit>
                        <label>
                            "Selection"
                            <select prop:value=chosen on:change=move |ev| chosen.set(event_target_value(&ev))>
                                {move || {
                                    usable()
                                        .into_iter()
                                        .map(|s| {
                                            let label = format!(
                                                "#{}, version {}, DAT revision {}, {}",
                                                s.id,
                                                s.profile.version,
                                                s.dat_revision_version,
                                                when(&s.created_at),
                                            );
                                            view! { <option value=s.id.to_string()>{label}</option> }
                                        })
                                        .collect_view()
                                }}
                            </select>
                        </label>
                        <button type="submit" disabled=move || busy.get() || chosen.with(String::is_empty)>
                            "Plan a build"
                        </button>
                    </form>
                }
                .into_any(),
            }}
        </section>
    }
}
/// Rebinds the folder to another source set of the same DAT, or to another selection profile.
#[component]
fn ChangeBinding(folder: LibraryFolder, refresh: RwSignal<u64>) -> impl IntoView {
    let id = folder.id;
    let system = folder.system.clone();
    let sets = LocalResource::new(|| api::get::<Vec<SourceSetRecord>>("/source-sets"));
    let profiles = LocalResource::new(|| api::get::<Vec<ProfileRecord>>("/profiles"));
    let set = RwSignal::new(folder.source_set.clone());
    let profile = RwSignal::new(folder.profile.clone());
    let (was_set, was_profile) = (folder.source_set.clone(), folder.profile.clone());
    // A retired profile stays offered only to the folder already bound to it.
    let was_profile_shown = StoredValue::new(folder.profile.clone());
    let problem = RwSignal::new(None::<String>);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let (s, p) = (set.get_untracked(), profile.get_untracked());
        let request = ChangeLibraryFolder {
            source_set: (s != was_set).then_some(s),
            profile: (p != was_profile).then_some(p),
        };
        leptos::task::spawn_local(async move {
            match api::patch::<_, LibraryFolder>(&format!("/libraries/{id}"), &request).await {
                Ok(_) => refresh.update(|n| *n += 1),
                Err(message) => problem.set(Some(message)),
            }
        });
    };
    view! {
        <section aria-labelledby="binding-title">
            <h2 id="binding-title">"Change what it builds"</h2>
            <p class="lede">
                "The next plan builds the new source set's or selection profile's selections. Files already built \
                stay until a build replaces them."
            </p>
            <form class="form" on:submit=submit>
                <label>
                    "Source set"
                    <select prop:value=set on:change=move |ev| set.set(event_target_value(&ev))>
                        {move || {
                            let system = system.clone();
                            sets.get()
                                .and_then(Result::ok)
                                .unwrap_or_default()
                                .into_iter()
                                .filter(move |s| s.dat == system)
                                .map(|s| view! { <option value=s.name.clone()>{s.name.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <label>
                    "Selection profile"
                    <select prop:value=profile on:change=move |ev| profile.set(event_target_value(&ev))>
                        {move || {
                            profiles
                                .get()
                                .and_then(Result::ok)
                                .unwrap_or_default()
                                .into_iter()
                                .filter(|p| {
                                    p.latest.is_some()
                                        && (p.retired_at.is_none() || p.name == was_profile_shown.get_value())
                                })
                                .map(|p| view! { <option value=p.name.clone()>{p.name.clone()}</option> })
                                .collect_view()
                        }}
                    </select>
                </label>
                <button type="submit">"Change"</button>
            </form>
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </section>
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildCol {
    Build,
    State,
    Selection,
    Finished,
    Written,
    Failed,
    NotWritten,
}

#[derive(Clone, PartialEq)]
struct BuildRow(BuildSummary);

impl ListRow for BuildRow {
    type Col = BuildCol;
    const COLUMNS: &'static [BuildCol] = &[
        BuildCol::Build,
        BuildCol::State,
        BuildCol::Selection,
        BuildCol::Finished,
        BuildCol::Written,
        BuildCol::Failed,
        BuildCol::NotWritten,
    ];

    fn column(col: BuildCol) -> Column {
        match col {
            BuildCol::Build => Column::new("build", "Build", Width::Fixed(5.0)).sortable(),
            BuildCol::State => Column::new("state", "State", Width::Flex { min: 7.0, share: 1 }),
            BuildCol::Selection => Column::new("selection", "Selection", Width::Fixed(6.0)),
            BuildCol::Finished => Column::new(
                "finished",
                "Finished",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            BuildCol::Written => Column::new("written", "Written", Width::Fixed(5.0)).numeric(),
            BuildCol::Failed => Column::new("failed", "Failed", Width::Fixed(5.0)).numeric(),
            BuildCol::NotWritten => Column::new("not-written", "Not written", Width::Fixed(6.0))
                .numeric()
                .hint("Left for a new plan"),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        format!("Build #{}", self.0.id)
    }

    fn search(&self) -> String {
        format!("#{} {}", self.0.id, build_state_label(self.0.state))
    }

    fn cell(&self, col: BuildCol) -> AnyView {
        let b = &self.0;
        match col {
            BuildCol::Build => format!("#{}", b.id).into_any(),
            BuildCol::State => build_state_label(b.state).into_any(),
            BuildCol::Selection => format!("#{}", b.selection).into_any(),
            BuildCol::Finished => b
                .finished_at
                .as_deref()
                .map(when)
                .unwrap_or_default()
                .into_any(),
            BuildCol::Written => b.applied.to_string().into_any(),
            BuildCol::Failed => b.failed.to_string().into_any(),
            BuildCol::NotWritten => b.pending.to_string().into_any(),
        }
    }

    fn compare(&self, other: &Self, col: BuildCol) -> Ordering {
        match col {
            BuildCol::Finished => self.0.finished_at.cmp(&other.0.finished_at),
            _ => self.0.id.cmp(&other.0.id),
        }
    }

    fn href(&self) -> Option<String> {
        Some(format!("/builds/{}", self.0.id))
    }
}

fn build_detail(row: BuildRow) -> AnyView {
    let b = row.0;
    view! {
        <dl class="facts">
            <dt>"State"</dt>
            <dd>{build_state_label(b.state)}</dd>
            <dt>"Generation"</dt>
            <dd>{b.generation}</dd>
            <dt>"Selection"</dt>
            <dd>
                <A href=format!("/selections/{}", b.selection)>{format!("#{}", b.selection)}</A>
            </dd>
            <dt>"Started"</dt>
            <dd>{when(&b.started_at)}</dd>
            <dt>"Finished"</dt>
            <dd>{b.finished_at.as_deref().map(when).unwrap_or_default()}</dd>
        </dl>
        <ul class="counts">
            <StatusCount status=ItemState::Applied>{b.applied}</StatusCount>
            <StatusCount status=ItemState::Failed>{b.failed}</StatusCount>
            <StatusCount status=ItemState::Pending>{b.pending}</StatusCount>
        </ul>
    }
    .into_any()
}

/// The folder's builds, newest first.
#[component]
fn Builds(folder: i64) -> impl IntoView {
    let live = use_live();
    let builds = LocalResource::new(move || {
        live.settled.track();
        async move { api::get::<Vec<BuildSummary>>(&format!("/libraries/{folder}/builds")).await }
    });
    let rows = last_good_rows(move || {
        builds
            .get()
            .map(|r| r.map(|b| b.into_iter().map(BuildRow).collect::<Vec<_>>()))
    });
    view! {
        {move || match builds.get() {
            None => view! { <Loading what="the builds" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <List
            id="builds"
            label="Builds"
            rows
            empty="Not built yet."
            detail=Callback::new(build_detail)
        />
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileCol {
    Kind,
    Copy,
    Target,
    Game,
    Build,
    Size,
}

/// A built file, and whether it is its game's only copy now, placed under single copy, or that isn't known yet.
#[derive(Clone, PartialEq)]
struct FileRow(BuiltFile, Option<Placement>);

impl ListRow for FileRow {
    type Col = FileCol;
    const COLUMNS: &'static [FileCol] = &[
        FileCol::Kind,
        FileCol::Copy,
        FileCol::Target,
        FileCol::Game,
        FileCol::Build,
        FileCol::Size,
    ];

    fn column(col: FileCol) -> Column {
        match col {
            FileCol::Kind => Column::new("kind", "Kind", Width::Fixed(4.5))
                .sortable()
                .hint("How its build wrote it"),
            FileCol::Copy => Column::new("copies", "Copies", Width::Fixed(4.5))
                .sortable()
                .hint("Marks a file that is its game's only copy"),
            FileCol::Target => Column::new(
                "file",
                "File",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            FileCol::Game => Column::new(
                "game",
                "Game",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
            FileCol::Build => Column::new("build", "Build", Width::Fixed(5.0)).sortable(),
            FileCol::Size => Column::new("size", "Bytes", Width::Fixed(7.0))
                .sortable()
                .numeric(),
        }
    }

    fn key(&self) -> String {
        self.0.target.clone()
    }

    fn title(&self) -> String {
        self.0.target.clone()
    }

    fn search(&self) -> String {
        format!("{} {}", self.0.target, self.0.game)
    }

    fn cell(&self, col: FileCol) -> AnyView {
        let f = &self.0;
        match col {
            FileCol::Kind => {
                view! { <StatusIcon status=BuildKind::from(f.kind) tab_stop=false /> }.into_any()
            }
            FileCol::Copy => self
                .1
                .map(|p| view! { <StatusIcon status=p tab_stop=false /> })
                .into_any(),
            FileCol::Target => view! { <Clip text=f.target.clone() /> }.into_any(),
            FileCol::Game => view! { <Clip text=f.game.clone() /> }.into_any(),
            FileCol::Build => format!("#{}", f.build).into_any(),
            FileCol::Size => f.file.size.to_string().into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FileCol) -> Ordering {
        let (a, b) = (&self.0, &other.0);
        match col {
            FileCol::Kind => BuildKind::from(a.kind)
                .rank()
                .cmp(&BuildKind::from(b.kind).rank()),
            FileCol::Copy => other.1.map(|p| p.rank()).cmp(&self.1.map(|p| p.rank())),
            FileCol::Target => a.target.cmp(&b.target),
            FileCol::Game => a.game.cmp(&b.game),
            FileCol::Build => a.build.cmp(&b.build),
            FileCol::Size => a.file.size.cmp(&b.file.size),
        }
    }
}

fn file_detail(row: FileRow) -> AnyView {
    let FileRow(f, placement) = row;
    let only = placement.map(|p| {
        view! {
            <p>
                <StatusBadge status=p />
            </p>
            {(p == Placement::Placed).then(|| view! { <p class="note">{ONLY_COPY}</p> })}
        }
    });
    view! {
        <p>
            <StatusBadge status=BuildKind::from(f.kind) />
        </p>
        {only}
        <dl class="facts">
            <dt>"Game"</dt>
            <dd>{f.game.clone()}</dd>
            <dt>"Build"</dt>
            <dd>
                <A href=format!("/builds/{}", f.build)>{format!("#{}", f.build)}</A>
            </dd>
            <dt>"Bytes"</dt>
            <dd>{f.file.size}</dd>
        </dl>
    }
    .into_any()
}

/// What a placed file being the game's only copy means for you.
const ONLY_COPY: &str = "Single copy placed this game here: your source set no longer holds it, so this file is its \
only copy. Deleting or changing it by hand loses the game; your own backups are the only other copy. To keep a \
copy in your source set, turn single copy off for its system, and the next build returns it there.";

/// Each file the store built into the folder, with the build that wrote it; check a game's files to remove the game
/// from the folder.
#[component]
fn BuiltFiles(folder: i64, busy: Signal<bool>, refresh: RwSignal<u64>) -> impl IntoView {
    let live = use_live();
    let files = LocalResource::new(move || {
        live.settled.track();
        async move { api::get::<Vec<BuiltFile>>(&format!("/libraries/{folder}/files")).await }
    });
    // Which files are their games' only copies now, from the folder's placed files, never from how a build wrote
    // them. Each read is stamped with the job-settled count it started at, so one a newer read is replacing shows as
    // being read again. The built files keep their last good read apart, so their markers always follow this.
    let placed = LocalResource::new(move || {
        let at = live.settled.get();
        async move {
            let read = api::get::<Vec<PlacedFile>>(&format!("/libraries/{folder}/placed-files"))
                .await
                .map(|p| OnlyCopies::of(&p));
            (at, read)
        }
    });
    let copies = Memo::new(move |prev: Option<&Fresh<OnlyCopies>>| {
        prev.cloned()
            .unwrap_or_default()
            .next(placed.get().as_ref(), live.settled.get())
    });
    let built = last_good_rows(move || files.get());
    let rows = Signal::derive(move || {
        copies.with(|copies| {
            built.with(|files| {
                Arc::new(
                    marked(files, copies)
                        .into_iter()
                        .map(|(f, p)| FileRow(f, p))
                        .collect::<Vec<_>>(),
                )
            })
        })
    });
    let removing = RwSignal::new(false);
    let chosen = RwSignal::new(ChosenGames::default());
    let action = RwSignal::new(RemoveAction::SetAside);
    let actions = RemoveAction::ALL
        .into_iter()
        .map(|a| {
            let glyph = match a {
                RemoveAction::SendBack => Glyph::FolderInput,
                RemoveAction::SetAside => Glyph::Archive,
                RemoveAction::Delete => Glyph::FileX,
            };
            ToolAction::checked(glyph, removal_label(a), move |picked: Selected<FileRow>| {
                let all = rows.get_untracked();
                let all: Vec<_> = all.iter().map(|r| (r.0.game.as_str(), r.1)).collect();
                chosen.set(ChosenGames::of_checked(
                    picked
                        .rows
                        .iter()
                        .map(|r| (r.0.game.as_str(), r.1, is_generated_playlist(&r.0))),
                    &all,
                ));
                action.set(a);
                removing.set(true);
            })
            .held_while(busy)
        })
        .collect::<Vec<_>>();
    let looks = Signal::derive(move || {
        rows.with(|rows| {
            let mut looks = present_looks(rows.iter().map(|r| BuildKind::from(r.0.kind)));
            looks.extend(present_looks(rows.iter().filter_map(|r| r.1)));
            looks
        })
    });
    view! {
        <section aria-labelledby="files-title">
            <h2 id="files-title">"Built files"</h2>
            {move || match files.get() {
                None => view! { <Loading what="the built files" /> }.into_any(),
                Some(Err(message)) => view! { <Problem message /> }.into_any(),
                Some(Ok(_)) => ().into_any(),
            }}
            <Pending
                pending=Signal::derive(move || copies.with(|c| c.reading))
                status=READING_ONLY_COPIES
                problem=Signal::derive(move || {
                    copies.with(|c| c.problem.as_deref().map(only_copies_unknown))
                })
            >
                ""
            </Pending>
            <List
                id="built-files"
                label="Built files"
                rows
                empty="No files built yet."
                placeholder="Filter by file or game"
                actions
                detail=Callback::new(file_detail)
                legend=move || view! { <LegendStrip looks list="built-files" /> }
            />
            <Drawer
                open=removing
                title=Signal::derive(move || match chosen.with(|c| c.games.len()) {
                    1 => "Remove a game".to_string(),
                    n => format!("Remove {n} games"),
                })
            >
                <RemoveGamesForm folder chosen action open=removing refresh />
            </Drawer>
        </section>
    }
}

/// A plan, after you confirm, that removes the games you checked from the folder: sent back to your source set, set
/// aside, or deleted. Each way says why it doesn't apply to these games, and the plan opens for your review.
#[component]
fn RemoveGamesForm(
    folder: i64,
    chosen: RwSignal<ChosenGames>,
    action: RwSignal<RemoveAction>,
    open: RwSignal<bool>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let go = navigator();
    let problem = RwSignal::new(None::<String>);
    let plan = Action::new_local(move |body: &RemoveGames| {
        let body = body.clone();
        async move { api::post::<_, Plan>(&format!("/libraries/{folder}/game-removals"), &body).await }
    });
    Effect::new(move || match plan.value().get() {
        Some(Ok(_)) => {
            open.set(false);
            refresh.update(|n| *n += 1);
            go.run(tab_href(folder, FolderTab::Plan));
        }
        Some(Err(message)) => problem.set(Some(message)),
        None => {}
    });
    let refused = move || chosen.with(|c| removal_refusal(action.get(), c));
    let choices = RemoveAction::ALL.into_iter().map(|a| {
        let why = move || chosen.with(|c| removal_refusal(a, c));
        view! {
            <Choice
                radio="remove-action"
                checked=Signal::derive(move || action.get() == a)
                on_change=Callback::new(move |on: bool| if on { problem.set(None); action.set(a) })
                disabled=Signal::derive(move || why().is_some())
                note=move || why().unwrap_or_default()
            >
                {removal_label(a)}
            </Choice>
        }
    });
    let games = move || chosen.with(|c| c.games.join(", "));
    view! {
        <p>{games}</p>
        <fieldset>
            <legend>"How to remove them"</legend>
            {choices.collect_view()}
        </fieldset>
        {move || {
            let said = chosen.with(|c| removal_result(action.get(), c));
            let warn = action.get() == RemoveAction::Delete && chosen.with(|c| !c.placed.is_empty());
            if warn {
                view! { <Message kind=MessageKind::NOTICE><p>{said}</p></Message> }.into_any()
            } else {
                view! { <p>{said}</p> }.into_any()
            }
        }}
        <p class="note">
            "Nothing changes until you approve the plan. Each removed game stays out of this folder's builds until you \
            restore it."
        </p>
        <div class="form">
            <button
                type="button"
                class="primary"
                disabled=move || plan.pending().get() || refused().is_some()
                on:click=move |_| {
                    problem.set(None);
                    let games = chosen.with_untracked(|c| c.games.clone());
                    plan.dispatch_local(RemoveGames { games, action: action.get_untracked() });
                }
            >
                "Make the plan"
            </button>
            <button type="button" on:click=move |_| open.set(false)>"Cancel"</button>
        </div>
        {move || problem.get().map(|message| view! { <Problem message /> })}
    }
}

/// The games you removed from the folder, which its builds leave out, each with how you removed it and a way to
/// restore it to the next build.
#[component]
fn RemovedGames(
    folder: i64,
    removed: Vec<RemovedGame>,
    busy: Signal<bool>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let problem = RwSignal::new(None::<String>);
    let restore = Action::new_local(move |game: &String| {
        let body = RestoreGames {
            games: vec![game.clone()],
        };
        async move {
            api::post::<_, LibraryFolder>(&format!("/libraries/{folder}/game-restorations"), &body)
                .await
        }
    });
    Effect::new(move || match restore.value().get() {
        Some(Ok(_)) => refresh.update(|n| *n += 1),
        Some(Err(message)) => problem.set(Some(message)),
        None => {}
    });
    let rows = removed.into_iter().map(|r| {
        let game = r.name.clone();
        let how = format!("{} · {}", removed_label(r.action), when(&r.removed_at));
        view! {
            <li>
                <strong>{r.name.clone()}</strong>
                " · "
                {how}
                " "
                <button
                    type="button"
                    disabled=move || busy.get() || restore.pending().get()
                    on:click=move |_| { problem.set(None); restore.dispatch_local(game.clone()); }
                >
                    <LabelledIcon glyph=Glyph::Undo2 label="Restore" />
                </button>
            </li>
        }
    });
    view! {
        <section aria-labelledby="removed-title">
            <h2 id="removed-title">"Removed games"</h2>
            <p>
                "You removed these games from this folder, so its builds leave them out. Restore a game and your next \
                build puts it back here."
            </p>
            <ul class="plain">{rows.collect_view()}</ul>
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </section>
    }
}

/// One build: what it wrote, and what failed.
#[component]
pub fn BuildScreen() -> impl IntoView {
    let params = use_params_map();
    let id = move || {
        params
            .read()
            .get("id")
            .and_then(|id| id.parse::<i64>().ok())
    };
    let live = use_live();
    let detail = LocalResource::new(move || {
        live.settled.track();
        let id = id();
        async move {
            match id {
                Some(id) => api::get::<BuildDetail>(&format!("/builds/{id}")).await,
                None => Err("That is not a build number.".into()),
            }
        }
    });
    move || match detail.get() {
        None => view! { <Loading what="the build" /> }.into_any(),
        Some(Err(message)) => view! {
            <h1>"Build"</h1>
            <Problem message />
        }
        .into_any(),
        Some(Ok(detail)) => build_view(detail).into_any(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemCol {
    State,
    Kind,
    Target,
    Game,
}

/// A file a build wrote or meant to, by its place in the build: a build may set a file aside and write another at the
/// same target.
#[derive(Clone, PartialEq)]
struct BuildItemRow(usize, BuildItem);

impl ListRow for BuildItemRow {
    type Col = ItemCol;
    const COLUMNS: &'static [ItemCol] = &[
        ItemCol::State,
        ItemCol::Kind,
        ItemCol::Target,
        ItemCol::Game,
    ];

    fn column(col: ItemCol) -> Column {
        match col {
            ItemCol::State => Column::new("state", "State", Width::Fixed(4.5))
                .sortable()
                .hint("Whether the build wrote it"),
            ItemCol::Kind => Column::new("kind", "Kind", Width::Fixed(4.5))
                .sortable()
                .hint("How the build writes it"),
            ItemCol::Target => Column::new(
                "file",
                "File",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            ItemCol::Game => Column::new(
                "game",
                "Game",
                Width::Flex {
                    min: 10.0,
                    share: 2,
                },
            )
            .sortable(),
        }
    }

    fn key(&self) -> String {
        self.0.to_string()
    }

    fn title(&self) -> String {
        self.1.target.clone()
    }

    fn search(&self) -> String {
        format!("{} {}", self.1.target, self.1.game)
    }

    fn cell(&self, col: ItemCol) -> AnyView {
        let item = &self.1;
        match col {
            ItemCol::State => view! { <StatusIcon status=item.state tab_stop=false /> }.into_any(),
            ItemCol::Kind => {
                view! { <StatusIcon status=BuildKind::from(item.kind) tab_stop=false /> }.into_any()
            }
            ItemCol::Target => view! { <Clip text=item.target.clone() /> }.into_any(),
            ItemCol::Game => view! { <Clip text=item.game.clone() /> }.into_any(),
        }
    }

    fn compare(&self, other: &Self, col: ItemCol) -> Ordering {
        let (a, b) = (&self.1, &other.1);
        match col {
            ItemCol::State => a.state.rank().cmp(&b.state.rank()),
            ItemCol::Kind => BuildKind::from(a.kind)
                .rank()
                .cmp(&BuildKind::from(b.kind).rank()),
            ItemCol::Target => a.target.cmp(&b.target),
            ItemCol::Game => a.game.cmp(&b.game),
        }
    }
}

fn build_item_detail(row: BuildItemRow) -> AnyView {
    let item = row.1;
    view! {
        <p>
            <StatusBadge status=item.state />
            " "
            <StatusBadge status=BuildKind::from(item.kind) />
        </p>
        {item.error.map(|message| view! { <Problem message live=MessageLive::Off /> })}
        <dl class="facts">
            <dt>"Game"</dt>
            <dd>{item.game}</dd>
        </dl>
    }
    .into_any()
}

/// The library folder a build wrote into, named by where it is once it loads, and the plan it built: a link to the
/// folder's Plan tab while that plan is still the folder's newest, which is the one the tab shows.
#[component]
fn FolderAndPlan(folder: i64, plan: i64) -> impl IntoView {
    let loaded = LocalResource::new(move || async move {
        api::get::<LibraryFolder>(&format!("/libraries/{folder}")).await
    });
    let loaded = Memo::new(move |_| loaded.get().and_then(Result::ok));
    view! {
        <dt>"Library folder"</dt>
        <dd>
            <A href=folder_href(folder)>
                {move || loaded.with(|f| f.as_ref().map_or(format!("#{folder}"), location))}
            </A>
        </dd>
        <dt>"Plan"</dt>
        <dd>
            {move || {
                let newest = loaded.with(|f| f.as_ref().and_then(|f| f.latest_plan)) == Some(plan);
                if newest {
                    view! { <A href=tab_href(folder, FolderTab::Plan)>{format!("Plan #{plan}")}</A> }.into_any()
                } else {
                    format!("Plan #{plan}").into_any()
                }
            }}
        </dd>
    }
}

fn build_view(detail: BuildDetail) -> impl IntoView {
    let files = build_files(&detail);
    let b = detail.build;
    let trail = vec![
        ("/libraries".to_string(), "Library folders".to_string()),
        (
            folder_href(b.folder),
            format!("Library folder #{}", b.folder),
        ),
    ];
    let rows: Signal<Arc<Vec<BuildItemRow>>> = Signal::stored(Arc::new(
        files
            .rows
            .into_iter()
            .map(|(i, item)| BuildItemRow(i, item))
            .collect(),
    ));
    let looks = Signal::derive(move || {
        rows.with(|rows| {
            let mut looks = present_looks(rows.iter().map(|r| r.1.state));
            looks.extend(present_looks(
                rows.iter().map(|r| BuildKind::from(r.1.kind)),
            ));
            looks
        })
    });
    let counts: Vec<(ItemState, usize)> = files
        .counts
        .into_iter()
        .map(|(state, n)| (state, n as usize))
        .collect();
    let (only, show_only) = use_status_filter::<ItemState>("state");
    let keep = Signal::derive(move || -> Keep<BuildItemRow> {
        only.get()
            .map(|state| Arc::new(move |r: &BuildItemRow| r.1.state == state) as _)
    });
    // A build that didn't succeed says so, and how far it got, in its outcome, which links to its job.
    let succeeded = b.state == BuildState::Succeeded;
    view! {
        <Crumbs trail here=format!("Build #{}", b.id) />
        <header class="page-head">
            <div class="page-title">
                <h1>{format!("Build #{}", b.id)}</h1>
            </div>
            <div class="page-actions">
                <A href=folder_href(b.folder) attr:class="button primary">
                    "Open the library folder"
                </A>
            </div>
        </header>
        {(!succeeded).then(|| view! { <JobOutcome job=b.job /> })}
        <KindCounts counts=Signal::stored(counts) active=only on_filter=show_only label="Files by state" />
        <List
            id="build-files"
            label="Files"
            rows
            empty="The build had no files to write."
            placeholder="Filter by file or game"
            keep
            detail=Callback::new(build_item_detail)
            legend=move || view! { <LegendStrip looks list="build-files" /> }
        />
        <Help summary="About this build">
        <dl class="facts">
            <FolderAndPlan folder=b.folder plan=b.plan />
            {succeeded.then(|| view! {
                <dt>"State"</dt>
                <dd>{build_state_label(b.state)}</dd>
                <dt>"Job"</dt>
                <dd>
                    <A href=job_href(b.job)>{format!("Job #{}", b.job)}</A>
                </dd>
            })}
            <dt>"Selection"</dt>
            <dd>
                <A href=format!("/selections/{}", b.selection)>{format!("#{}", b.selection)}</A>
            </dd>
            <dt>"Audit"</dt>
            <dd>
                <A href=format!("/audits/{}", b.audit)>{format!("#{}", b.audit)}</A>
            </dd>
            <dt>"DAT revision"</dt>
            <dd>
                <super::dats::RevisionName sha256=b.dat_revision.clone() />
            </dd>
            <dt>"Generation"</dt>
            <dd>{b.generation}</dd>
            <dt>"Started"</dt>
            <dd>{when(&b.started_at)}</dd>
            <dt>"Finished"</dt>
            <dd>{b.finished_at.as_deref().map(when).unwrap_or_default()}</dd>
        </dl>
        </Help>
    }
}

/// On a selection's screen, its primary action: plans building it into the one library folder bound to its source set
/// and profile, or offers each such folder in a drawer when there are several. With none, it creates a library folder
/// of it, in a drawer, which plans its first build.
#[component]
pub fn PlanABuild(selection: SelectionRecord) -> impl IntoView {
    let folders = LocalResource::new(|| api::get::<Vec<LibraryFolder>>("/libraries"));
    let id = selection.id;
    let selection = StoredValue::new(selection);
    let planner = use_planner();
    let go = navigator();
    let plan = move |folder: i64| {
        planner.start(folder, Some(id), PlanChoices::default());
        go.run(tab_href(folder, FolderTab::Plan));
    };
    let choosing = RwSignal::new(false);
    let creating = RwSignal::new(false);
    let matching = Memo::new(move |_| {
        let all = folders.get().and_then(Result::ok).unwrap_or_default();
        selection.with_value(|s| {
            folders_for(&all, s)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    view! {
        {move || {
            let matching = matching.get();
            match matching.as_slice() {
                [] if folders.get().is_none() => ().into_any(),
                [] => view! {
                    <button type="button" class="primary" on:click=move |_| creating.set(true)>
                        <LabelledIcon glyph=Glyph::Plus label="Create library folder" />
                    </button>
                }
                .into_any(),
                [one] => {
                    let folder = one.id;
                    let hint = format!("Plan a build into {}", location(one));
                    view! {
                        <button type="button" class="primary" title=hint on:click=move |_| plan(folder)>
                            <LabelledIcon glyph=Glyph::ClipboardList label="Plan build" />
                        </button>
                    }
                    .into_any()
                }
                _ => view! {
                    <button type="button" class="primary" on:click=move |_| choosing.set(true)>
                        <LabelledIcon glyph=Glyph::ClipboardList label="Plan build" />
                    </button>
                }
                .into_any(),
            }
        }}
        <Drawer open=choosing title="Plan a build">
            <p>"Plan building this selection into one of the library folders that use its source set and profile."</p>
            <ul class="plain">
                {move || {
                    matching
                        .get()
                        .into_iter()
                        .map(|f| {
                            let folder = f.id;
                            view! {
                                <li>
                                    <button type="button" on:click=move |_| plan(folder)>
                                        {format!("Plan a build into {}", location(&f))}
                                    </button>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
            <button
                type="button"
                on:click=move |_| {
                    choosing.set(false);
                    creating.set(true);
                }
            >
                "Create another library folder"
            </button>
        </Drawer>
        <Drawer open=creating title="Create library folder">
            <LibraryFolderForm source_set=None selection=Some(id) />
        </Drawer>
    }
}
