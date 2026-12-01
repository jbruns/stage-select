//! Fetching newer DAT revisions from Redump and MAME, as the DATs screen's Revisions list shows it: fetching now, where
//! it stands, and the detail of one thing a provider fetches.

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::use_location;
use leptos_use::use_media_query;
use stage_select_api::fetch::FetchStatus;

use crate::api;
use crate::events::use_live;
use crate::fetch_model::{FetchRow, Fetched, NextFetch, artifact_name, refresh_after, succeeded};
use crate::model::when;
use crate::parts::icon::Glyph;
use crate::parts::list::{NARROW, RowAction};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::pending::{PendingStatus, action_problem};
use crate::parts::status::StatusBadge;

/// Where you turn fetching from each provider on or off.
pub(crate) const FETCHING_SETTING: &str = "/settings/operations#fetching";
/// Where you choose what is fetched: each source set's "Follow its DAT".
pub(crate) const FOLLOWING: &str = "/systems";

/// Scrolls to the element `id` once `drawn`, when the link that opened the page named it (`#id`). The browser can't
/// do it itself: the link arrives before the element exists.
pub(crate) fn scroll_when_named(id: &'static str, drawn: impl Fn() -> bool + 'static) {
    let hash = use_location().hash;
    let scrolled = StoredValue::new(false);
    Effect::new(move || {
        if drawn() && !scrolled.get_value() && hash.get_untracked() == format!("#{id}") {
            scrolled.set_value(true);
            request_animation_frame(move || {
                if let Some(element) = document().get_element_by_id(id) {
                    element.scroll_into_view();
                }
            });
        }
    });
}

/// When a row is next fetched, as its cell says it.
fn next_text(row: &FetchRow) -> String {
    match row.next() {
        Some(NextFetch::Now) => "Now".into(),
        Some(NextFetch::At(t)) => when(&t),
        None => "Not due".into(),
    }
}

fn last_text(row: &FetchRow) -> String {
    row.last_fetched()
        .map_or_else(|| "Never".to_string(), |t| when(&t))
}

/// The row's one action: fetching from its provider now, or why you can't. It reads whether a fetch is pending, so
/// the detail's button is held while one is.
pub(crate) fn fetch_actions(
    row: &FetchRow,
    fetch: Action<String, Result<FetchStatus, String>>,
) -> Vec<RowAction> {
    let name = row.provider.name();
    if fetch.pending().get() {
        return vec![RowAction::unavailable(
            Glyph::RefreshCw,
            "Can't fetch now: a fetch is under way",
        )];
    }
    match row.fetch_now() {
        Ok(key) => vec![RowAction::run(
            Glyph::RefreshCw,
            format!("Fetch from {name} now"),
            move || {
                fetch.dispatch_local(key.to_string());
            },
        )],
        Err(why) => vec![RowAction::unavailable(Glyph::RefreshCw, why)],
    }
}

/// Fetching from a provider now, by its key, and where fetching stands. It lives with the DATs page, so a fetch's
/// pending status and problem outlive a change of view, and a fetch that brings anything bumps `changed`, the DATs
/// page's count of changes to what its views list, whichever is open.
#[derive(Clone, Copy)]
pub struct Fetching {
    pub fetch: Action<String, Result<FetchStatus, String>>,
    pub status: LocalResource<Result<FetchStatus, String>>,
}

impl Fetching {
    pub fn new(changed: RwSignal<u32>) -> Self {
        let live = use_live();
        // Bumped by each fetch's answer and by each poll.
        let fetched = RwSignal::new(0u32);
        let fetch = Action::new_local(move |provider: &String| {
            let path = format!("/fetch/{provider}");
            async move {
                let now: Result<FetchStatus, String> = api::post(&path, &()).await;
                fetched.update(|n| *n += 1);
                now
            }
        });
        let status = LocalResource::new(move || {
            live.settled.track();
            fetched.track();
            api::get::<FetchStatus>("/fetch")
        });
        // A fetch by hand, one the schedule ran, or one that finished after its POST returned, shows up as a newer
        // success: the other tabs reload what it brought.
        let successes = StoredValue::new(None::<Vec<i64>>);
        Effect::new(move |_| {
            let Some(Ok(now)) = status.get() else {
                return;
            };
            let now = succeeded(&now);
            let before = successes.get_value();
            successes.set_value(Some(now.clone()));
            if before.is_some_and(|before| before != now) {
                changed.update(|n| *n += 1);
            }
        });
        // The event stream carries jobs only, so a fetch that the schedule starts, or one still running after its
        // POST returned, shows up by polling.
        Effect::new(move |_| {
            let after = status
                .get()
                .and_then(Result::ok)
                .as_ref()
                .and_then(refresh_after);
            if let Some(after) = after
                && let Ok(handle) =
                    set_timeout_with_handle(move || fetched.update(|n| *n += 1), after)
            {
                on_cleanup(move || handle.clear());
            }
        });
        Fetching { fetch, status }
    }
}

/// The open row: where it stands and why, what it fetches and for which source sets, when it was last fetched and
/// is next, and each failed request's error.
pub(crate) fn fetch_detail(
    row: FetchRow,
    fetch: Action<String, Result<FetchStatus, String>>,
) -> AnyView {
    // Below the list's width for a detail pane, the detail is a drawer over the page, which hides the page's status
    // of the fetch: the drawer shows it beside its button.
    let narrow = use_media_query(NARROW);
    let problem = action_problem(fetch);
    let fetching = move || {
        narrow.get().then(|| {
            if fetch.pending().get() {
                view! { <PendingStatus status="Fetching…".to_string() /> }.into_any()
            } else {
                problem
                    .get()
                    .map(|message| view! { <Problem message /> })
                    .into_any()
            }
        })
    };
    let state = row.state();
    let name = row.provider.name();
    let off = (!row.provider.enabled).then(|| {
        view! {
            <Message kind=MessageKind::NOTICE live=Live::Off>
                {format!("Fetching from {name} is off. To turn it on, go to ")}
                <A href=FETCHING_SETTING>"Settings, then Operations"</A>
                "."
            </Message>
        }
    });
    let problems: Vec<String> = row
        .failures()
        .into_iter()
        .map(|(artifact, error)| format!("{}: {error}", artifact_name(artifact)))
        .collect();
    let failed = (!problems.is_empty()).then(|| {
        view! {
            <Message kind=MessageKind::PROBLEM live=Live::Off>
                <p>"Its last fetch failed. The last good files stay, and it's tried again a day later."</p>
                <ul aria-label="Failed fetches">
                    {problems.into_iter().map(|p| view! { <li>{p}</li> }).collect_view()}
                </ul>
            </Message>
        }
    });
    let about = match &row.fetched {
        Fetched::Release(release) => release
            .last_success
            .as_ref()
            .and_then(|a| a.release.clone())
            .map_or_else(
                || "No release found yet.".to_string(),
                |tag| format!("Latest release found: {tag}."),
            ),
        Fetched::System(system) if system.system.is_none() => format!(
            "Stage Select doesn't know which {name} system publishes this DAT, so it can't fetch it."
        ),
        Fetched::System(_) => format!("Newer revisions of this DAT, fetched from {name}."),
        Fetched::Support(support) => {
            if support.fetched_for_listxml {
                "catver.ini, languages.ini and bestgames.ini from progetto-SNAPS, fetched for your newest MAME ListXML DAT revisions. They're fetched again when a newer one arrives.".to_string()
            } else {
                "catver.ini, languages.ini and bestgames.ini from progetto-SNAPS, not yet fetched for your newest MAME ListXML DAT revisions.".to_string()
            }
        }
        Fetched::Nothing => format!("No source set follows a {name} DAT, so nothing is fetched."),
    };
    let sets = row.source_sets().to_vec();
    view! {
        {fetching}
        {off}
        {failed}
        <p>{about}</p>
        <dl class="facts">
            <dt>"State"</dt>
            <dd><StatusBadge status=state /></dd>
            <dt>"Provider"</dt>
            <dd>{name}</dd>
            {(!row.fetches().is_empty()).then(|| view! {
                <dt>"Fetches"</dt>
                <dd>{row.fetches()}</dd>
            })}
            {(!sets.is_empty()).then(|| view! {
                <dt>"Source sets"</dt>
                <dd>
                    <ul>
                        {sets
                            .into_iter()
                            .map(|name| {
                                let href = super::source_sets::set_href(&name);
                                view! { <li><A href=href>{name}</A></li> }
                            })
                            .collect_view()}
                    </ul>
                </dd>
            })}
            <dt>"Last fetched"</dt>
            <dd>{last_text(&row)}</dd>
            <dt>"Next"</dt>
            <dd>{next_text(&row)}</dd>
        </dl>
    }
    .into_any()
}
