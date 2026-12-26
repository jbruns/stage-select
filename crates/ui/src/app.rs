use codee::string::FromToStringCodec;
use leptos::prelude::*;
use leptos_router::components::{A, ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::hooks::use_navigate;
use leptos_router::{NavigateOptions, path};
use leptos_use::storage::use_local_storage;
use stage_select_api::ingest::IngestFolder;
use stage_select_api::settings::{Pace, SettingsView};
use stage_select_api::{Job, JobState, ServiceStatus};

use crate::api;
use crate::events::{Stream, provide_live, use_live};
use crate::parts::icon::{Glyph, Svg};
use crate::parts::message::{Live as MessageLive, Message, MessageKind, Problem};
use crate::parts::overlay::Tooltip;
use crate::parts::status::StatusIcon;
use crate::parts::theme::ThemeToggle;
#[cfg(feature = "bench")]
use crate::screens::Bench;
use crate::screens::{
    Activity, AuditScreen, BuildScreen, DatRevisions, Home, Ingest, Jobs, KeptFiles, NewProfile,
    NewSelection, OldAdditionsLink, OldFolderLink, OldLibraryLink, OldNewLibraryLink,
    OldSourceSetLink, ProfileScreen, Profiles, SelectionScreen, SettingsPage, SystemPage,
    SystemsIndex, SystemsShell, Welcome, provide_planner, provide_settings_drafts,
};
use crate::shell::{SeenJobs, needing_attention, waiting_on_decision};

/// Without the `bench` feature, `/bench` is not a screen.
#[cfg(not(feature = "bench"))]
use NotFound as Bench;

/// The workbench: a bar of screens over the routes.
#[component]
pub fn App() -> impl IntoView {
    provide_live();
    crate::screens::provide_catalogue();
    provide_seen_jobs();
    provide_context(IngestChanged(RwSignal::new(0)));
    provide_planner();
    provide_settings_drafts();
    view! {
        <Router>
            <a class="skip" href="#main">"Skip to content"</a>
            <header class="bar">
                <a class="brand" href="/" aria-label="Stage Select">
                    <img src="/stage-select-emblem-small.svg" alt="" width="24" height="24" />
                    <span class="brand-name">"Stage Select"</span>
                </a>
                <Nav />
                <PaceMark />
                <StreamStatus />
                <ThemeToggle />
            </header>
            <main id="main" tabindex="-1">
                <JobsHeld />
                <Routes fallback=|| view! { <NotFound /> }>
                    <Route path=path!("/") view=Home />
                    <Route path=path!("/welcome") view=Welcome />
                    <ParentRoute path=path!("/systems") view=SystemsShell>
                        <Route path=path!("") view=SystemsIndex />
                        <Route path=path!(":name/:stage?") view=SystemPage />
                    </ParentRoute>
                    // Old links land on the system, their query kept.
                    <Route path=path!("/source-sets") view=OldSourceSetLink />
                    <Route path=path!("/source-sets/:name") view=OldSourceSetLink />
                    <Route path=path!("/dats") view=DatRevisions />
                    <Route path=path!("/audits/:id") view=AuditScreen />
                    <Route path=path!("/profiles") view=Profiles />
                    <Route path=path!("/new-profile") view=NewProfile />
                    <Route path=path!("/profiles/:name") view=ProfileScreen />
                    <Route path=path!("/selections/new") view=NewSelection />
                    <Route path=path!("/selections/:id") view=SelectionScreen />
                    // Library folders are each system's Build stage: old links land there.
                    <Route path=path!("/libraries") view=|| view! { <Redirect path="/systems" options=replace() /> } />
                    <Route path=path!("/libraries/new") view=OldNewLibraryLink />
                    <Route path=path!("/libraries/:id") view=OldLibraryLink />
                    <Route path=path!("/builds/:id") view=BuildScreen />
                    <Route path=path!("/ingest") view=Ingest />
                    <Route path=path!("/ingest/:root") view=OldFolderLink />
                    // Old links to the additions open the Ingest page's Additions lens.
                    <Route path=path!("/additions") view=OldAdditionsLink />
                    <ParentRoute path=path!("/activity") view=Activity>
                        <Route path=path!("") view=Jobs />
                        <Route path=path!("kept") view=|| view! { <KeptFiles /> } />
                    </ParentRoute>
                    // One page, the group in the path; old paths land on the group that holds their settings.
                    <Route path=path!("/settings/:group?") view=SettingsPage />
                    <Route path=path!("/bench") view=Bench />
                </Routes>
            </main>
            <footer class="footer">
                <A href="/settings/about">"About Stage Select and its licences"</A>
            </footer>
        </Router>
    }
}

/// The top navigation: the six pages, with a badge on Ingest for the items waiting on a decision, and on Activity
/// for the failed Jobs not yet seen.
#[component]
fn Nav() -> impl IntoView {
    let live = use_live();
    let seen = use_seen_jobs();
    let ingest_changed = use_ingest_changed();
    let folders = LocalResource::new(move || {
        live.settled.track();
        ingest_changed.track();
        api::get::<Vec<IngestFolder>>("/ingest-folders")
    });
    let failed = LocalResource::new(move || {
        live.settled.track();
        api::get::<Vec<Job>>("/failed-jobs")
    });
    // Forget the seen Jobs that no longer failed, which keeps local storage bounded. A failure the live Jobs show
    // may be newer than the fetched list, so it stays.
    Effect::new(move || {
        if let Some(Ok(failed)) = failed.get() {
            let mut ids: Vec<i64> = failed.iter().map(|j| j.id).collect();
            live.book.with_untracked(|book| {
                ids.extend(
                    book.newest_first()
                        .iter()
                        .filter(|l| l.job.state == JobState::Failed)
                        .map(|l| l.job.id),
                )
            });
            seen.keep_only(ids);
        }
    });
    let waiting = Signal::derive(move || {
        folders
            .get()
            .and_then(Result::ok)
            .map_or(0, |f| waiting_on_decision(&f))
    });
    let attention = Signal::derive(move || {
        let failed = failed.get().and_then(Result::ok).unwrap_or_default();
        let failed = failed.iter().map(|j| j.id);
        let live = live.book.with(|book| book.newest_first());
        seen.get()
            .with(|seen| needing_attention(live.iter().map(|l| &l.job), failed, seen))
    });
    view! {
        <nav aria-label="Workbench">
            <NavLink href="/systems" label="Systems" />
            <NavLink
                href="/ingest"
                label="Ingest"
                badge=waiting
                badge_label=|n| format!("{n} waiting on your decision")
            />
            <NavLink
                href="/activity"
                label="Activity"
                badge=attention
                badge_label=|n| format!("{n} failed and not yet seen")
            />
            <NavLink href="/profiles" label="Profiles" />
            <NavLink href="/dats" label="DATs" />
            <NavLink href="/settings" label="Settings" />
        </nav>
    }
}

/// A page in the top navigation, with an optional count of waiting work shown when it isn't zero.
#[component]
fn NavLink(
    href: &'static str,
    label: &'static str,
    #[prop(optional, into)] badge: Option<Signal<u64>>,
    #[prop(optional)] badge_label: Option<fn(u64) -> String>,
) -> impl IntoView {
    let count = move || badge.map_or(0, |b| b.get());
    let words = move |n: u64| badge_label.map(|f| f(n)).unwrap_or_default();
    // The tooltip names the count in words; the link is its one tab stop, so the keyboard reaches it too.
    let tip = Signal::derive(move || match count() {
        0 => label.to_string(),
        n => format!("{label}: {}", words(n)),
    });
    view! {
        <Tooltip label=tip>
        <A href=href>
            <span class="nav-label">{label}</span>
            {move || {
                let n = count();
                (n > 0)
                    .then(|| {
                        view! {
                            <span class="nav-badge data" aria-hidden="true">{n}</span>
                            <span class="visually-hidden">{format!(", {}", words(n))}</span>
                        }
                    })
            }}
        </A>
        </Tooltip>
    }
}

/// Says on every page that no job starts, after the Service stopped unexpectedly, with the action that lets them.
#[component]
fn JobsHeld() -> impl IntoView {
    let live = use_live();
    let released = RwSignal::new(0u64);
    let status = LocalResource::new(move || {
        live.settled.track();
        released.track();
        api::get::<ServiceStatus>("/status")
    });
    let held = Memo::new(move |_| {
        status
            .get()
            .and_then(Result::ok)
            .is_some_and(|s| s.jobs_held_since.is_some())
    });
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let release = move |_| {
        busy.set(true);
        leptos::task::spawn_local(async move {
            let done = api::post_empty("/held-jobs/release", &serde_json::json!({})).await;
            busy.set(false);
            problem.set(done.err());
            released.update(|n| *n += 1);
        });
    };
    view! {
        <Show when=move || held.get()>
            <Message kind=MessageKind::NOTICE live=MessageLive::Off>
                <p>
                    "The service stopped unexpectedly, so no job starts until you queue an "
                    <A href="/activity?state=interrupted">"interrupted job"</A>
                    " again or let the waiting jobs run. "
                    <button type="button" disabled=move || busy.get() on:click=release>
                        "Let jobs run"
                    </button>
                </p>
            </Message>
            {move || problem.get().map(|message| view! { <Problem message /> })}
        </Show>
    }
}

/// Default pages redirect in place, so that Back doesn't return to the bare path only to be sent forward again.
fn replace() -> NavigateOptions {
    NavigateOptions {
        replace: true,
        ..Default::default()
    }
}

/// The local storage key holding the failed Jobs the Operator opened.
const SEEN_JOBS_KEY: &str = "stage-select.seen-failed-jobs";

/// The failed Jobs the Operator opened, shared by the Activity badge and the screen that marks them seen.
#[derive(Clone, Copy)]
pub struct Seen {
    seen: Signal<SeenJobs>,
    set: WriteSignal<SeenJobs>,
}

impl Seen {
    pub fn get(self) -> Signal<SeenJobs> {
        self.seen
    }

    /// Marks a failed Job seen, so the Activity badge stops counting it.
    pub fn mark(self, id: i64) {
        if !self.seen.with_untracked(|s| s.is_seen(id)) {
            let mut next = self.seen.get_untracked();
            next.mark(id);
            self.set.set(next);
        }
    }

    /// Marks every failed Job in `ids` seen at once.
    pub fn mark_all(self, ids: impl IntoIterator<Item = i64>) {
        let mut next = self.seen.get_untracked();
        let before = next.clone();
        ids.into_iter().for_each(|id| next.mark(id));
        if next != before {
            self.set.set(next);
        }
    }

    /// Forgets the seen Jobs not in `failed`, the server's list of every Failed Job's ID.
    fn keep_only(self, failed: Vec<i64>) {
        let mut next = self.seen.get_untracked();
        if next.keep_only(failed) {
            self.set.set(next);
        }
    }
}

/// Bumped whenever an ingest screen changes an Ingest Folder, so the Ingest badge counts again: dismissing an item
/// settles no Job.
#[derive(Clone, Copy)]
struct IngestChanged(RwSignal<u64>);

/// The shared ingest-change counter; ingest screens fetch again on it and bump it after each change.
pub fn use_ingest_changed() -> RwSignal<u64> {
    expect_context::<IngestChanged>().0
}

fn provide_seen_jobs() {
    let (seen, set, _) = use_local_storage::<SeenJobs, FromToStringCodec>(SEEN_JOBS_KEY);
    provide_context(Seen { seen, set });
}

pub fn use_seen_jobs() -> Seen {
    expect_context::<Seen>()
}

/// A mark in the header while jobs run unthrottled, linking to the setting.
#[component]
fn PaceMark() -> impl IntoView {
    let live = use_live();
    let pace = LocalResource::new(move || {
        live.settings.track();
        async {
            api::get::<SettingsView>("/settings")
                .await
                .map(|s| s.jobs.pace)
        }
    });
    move || {
        (pace.get() == Some(Ok(Pace::Unthrottled))).then(|| {
            view! {
                <Tooltip label="Jobs run unthrottled, at every ceiling in full. Open the setting.".to_string()>
                    <A href="/settings/jobs?setting=pace" attr:class="pace-mark tone-review">
                        <Svg glyph=Glyph::Gauge />
                        <span class="pace-mark-text">"Unthrottled"</span>
                    </A>
                </Tooltip>
            }
        })
    }
}

#[component]
fn StreamStatus() -> impl IntoView {
    let live = use_live();
    let active = move || live.book.with(|b| b.active());
    view! {
        <p class="stream" aria-live="polite">
            {move || view! { <StatusIcon status=live.stream.get() tab_stop=false /> }}
            <span class="stream-text">
                {move || match live.stream.get() {
                    Stream::Live => format!("Live · {} jobs active", active()),
                    other => other.label().to_string(),
                }}
            </span>
        </p>
    }
}

#[component]
fn NotFound() -> impl IntoView {
    view! {
        <h1>"Not found"</h1>
        <p>"There is no workbench screen here. Choose one above."</p>
    }
}

/// Navigates within the workbench from an event handler.
pub fn navigator() -> Callback<String> {
    let target = RwSignal::new(None::<String>);
    let navigate = use_navigate();
    Effect::new(move || {
        if let Some(path) = target.get() {
            navigate(&path, Default::default());
        }
    });
    Callback::new(move |path: String| target.set(Some(path)))
}

#[component]
pub fn Loading(what: &'static str) -> impl IntoView {
    view! { <p class="loading-note" aria-live="polite">{format!("Loading {what}…")}</p> }
}
