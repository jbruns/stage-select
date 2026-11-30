//! The DATs screen's Fetching tab: where fetching newer DAT revisions from Redump and MAME stands, one row per thing
//! each provider fetches, with a way to fetch now.

use std::cmp::Ordering;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use leptos_router::hooks::use_location;
use leptos_use::use_media_query;
use stage_select_api::fetch::{FetchProvider, FetchStatus};

use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::fetch_model::{
    FetchRow, Fetched, NextFetch, artifact_name, fetch_rows, refresh_after, succeeded,
};
use crate::model::when;
use crate::parts::help::Help;
use crate::parts::icon::Glyph;
use crate::parts::legend::{Legend, present};
use crate::parts::list::{
    Clip, Column, Keep, List, ListRow, NARROW, RowAction, ToolAction, Width, last_good_rows,
};
use crate::parts::message::{Live, Message, MessageKind, Problem};
use crate::parts::pending::{ActionPending, PendingStatus, action_problem};
use crate::parts::plan::{KindCounts, use_status_filter};
use crate::parts::plan_model::kind_counts;
use crate::parts::status::{FetchState, StatusBadge, StatusIcon};

/// Where you turn fetching from each provider on or off.
pub(crate) const FETCHING_SETTING: &str = "/settings/operations#fetching";
/// Where you choose what is fetched: each source set's "Follow its DAT".
pub(crate) const FOLLOWING: &str = "/source-sets";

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchCol {
    State,
    Provider,
    What,
    Fetches,
    SourceSets,
    Last,
    Next,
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

impl ListRow for FetchRow {
    type Col = FetchCol;
    const COLUMNS: &'static [FetchCol] = &[
        FetchCol::State,
        FetchCol::Provider,
        FetchCol::What,
        FetchCol::Fetches,
        FetchCol::SourceSets,
        FetchCol::Last,
        FetchCol::Next,
    ];

    fn column(col: FetchCol) -> Column {
        match col {
            FetchCol::State => Column::new("state", "State", Width::Fixed(3.5))
                .sortable()
                .hint("Where its last fetch stands"),
            FetchCol::Provider => Column::new("provider", "Provider", Width::Fixed(5.5))
                .sortable()
                .hint("Who it is fetched from"),
            FetchCol::What => Column::new(
                "dat",
                "DAT",
                Width::Flex {
                    min: 10.5,
                    share: 3,
                },
            )
            .sortable()
            .hint("The DAT fetched, or what else the provider fetches"),
            FetchCol::Fetches => {
                Column::new("fetches", "Fetches", Width::Flex { min: 7.0, share: 2 })
                    .hint("What each fetch asks for")
            }
            FetchCol::SourceSets => Column::new("source-sets", "Source sets", Width::Fixed(6.5))
                .sortable()
                .numeric()
                .hint("How many source sets it is fetched for"),
            FetchCol::Last => {
                Column::new("last", "Last fetched", Width::Flex { min: 6.0, share: 1 }).sortable()
            }
            FetchCol::Next => Column::new("next", "Next", Width::Flex { min: 5.5, share: 1 })
                .sortable()
                .hint("When it may be fetched next"),
        }
    }

    fn key(&self) -> String {
        FetchRow::key(self)
    }

    fn title(&self) -> String {
        format!("{}: {}", self.provider.name(), self.what())
    }

    fn search(&self) -> String {
        format!(
            "{} {} {} {}",
            self.provider.name(),
            self.what(),
            self.fetches(),
            self.source_sets().join(" ")
        )
    }

    fn cell(&self, col: FetchCol) -> AnyView {
        match col {
            FetchCol::State => {
                view! { <StatusIcon status=self.state() tab_stop=false /> }.into_any()
            }
            FetchCol::Provider => self.provider.name().into_any(),
            FetchCol::What => view! { <Clip text=self.what().to_string() /> }.into_any(),
            FetchCol::Fetches => view! { <Clip text=self.fetches() /> }.into_any(),
            FetchCol::SourceSets => match self.fetched {
                Fetched::System(_) | Fetched::Support(_) => {
                    self.source_sets().len().to_string().into_any()
                }
                Fetched::Release(_) | Fetched::Nothing => ().into_any(),
            },
            FetchCol::Last => view! { <Clip text=last_text(self) /> }.into_any(),
            FetchCol::Next => view! { <Clip text=next_text(self) /> }.into_any(),
        }
    }

    fn compare(&self, other: &Self, col: FetchCol) -> Ordering {
        use crate::parts::status::Status;
        match col {
            FetchCol::State => self.state().rank().cmp(&other.state().rank()),
            FetchCol::Provider => self.provider.name().cmp(other.provider.name()),
            FetchCol::What => self.what().cmp(other.what()),
            FetchCol::Fetches => self.fetches().cmp(&other.fetches()),
            FetchCol::SourceSets => self.source_sets().len().cmp(&other.source_sets().len()),
            FetchCol::Last => self.last_fetched().cmp(&other.last_fetched()),
            FetchCol::Next => next_order(self).cmp(&next_order(other)),
        }
    }
}

/// Orders "now" first, then the times, then rows that aren't due.
fn next_order(row: &FetchRow) -> (u8, Option<String>) {
    match row.next() {
        Some(NextFetch::Now) => (0, None),
        Some(NextFetch::At(t)) => (1, Some(t)),
        None => (2, None),
    }
}

/// The row's one action: fetching from its provider now, or why you can't. It reads whether a fetch is pending, so
/// the detail's button is held while one is.
fn fetch_actions(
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

/// Fetching from a provider now, by its key, and a count that each fetch's answer bumps. It lives with the DATs page,
/// so a fetch's pending status and problem outlive a change of tab. `changed` is the DATs page's count of changes to
/// what the other tabs list: a fetch that brings anything bumps it, as a newer revision or pack changes them.
#[derive(Clone, Copy)]
pub struct Fetching {
    pub fetch: Action<String, Result<FetchStatus, String>>,
    pub fetched: RwSignal<u32>,
    pub changed: RwSignal<u32>,
}

impl Fetching {
    pub fn new(changed: RwSignal<u32>) -> Self {
        let fetched = RwSignal::new(0u32);
        let fetch = Action::new_local(move |provider: &String| {
            let path = format!("/fetch/{provider}");
            async move {
                let now: Result<FetchStatus, String> = api::post(&path, &()).await;
                fetched.update(|n| *n += 1);
                if now.is_ok() {
                    changed.update(|n| *n += 1);
                }
                now
            }
        });
        Fetching {
            fetch,
            fetched,
            changed,
        }
    }
}

/// The Fetching tab: a row for each thing each provider fetches, with a strip of counts by state that filters the
/// list, and a way to fetch from each provider now.
#[component]
pub fn FetchingTab(fetching: Fetching) -> impl IntoView {
    let live = use_live();
    let Fetching {
        fetch,
        fetched,
        changed,
    } = fetching;
    let status = LocalResource::new(move || {
        live.settled.track();
        fetched.track();
        api::get::<FetchStatus>("/fetch")
    });
    // A fetch the schedule ran, or one that finished after its POST returned, shows up here as a newer success: the
    // other tabs reload what it brought.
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
    // The event stream carries jobs only, so a fetch that the schedule starts, or one still running after its POST
    // returned, shows up by polling.
    Effect::new(move |_| {
        let after = status
            .get()
            .and_then(Result::ok)
            .as_ref()
            .and_then(refresh_after);
        if let Some(after) = after
            && let Ok(handle) = set_timeout_with_handle(move || fetched.update(|n| *n += 1), after)
        {
            on_cleanup(move || handle.clear());
        }
    });
    let rows = last_good_rows(move || status.get().map(|s| s.map(|s| fetch_rows(&s))));
    let (only, show_only) = use_status_filter::<FetchState>("state");
    let counts = Signal::derive(move || rows.with(|r| kind_counts(r.iter().map(FetchRow::state))));
    let statuses = Signal::derive(move || present(rows.get().iter().map(FetchRow::state)));
    let keep = Signal::derive(move || -> Keep<FetchRow> {
        only.get().map(|state| {
            let keep: Arc<dyn Fn(&FetchRow) -> bool + Send + Sync> =
                Arc::new(move |r: &FetchRow| r.state() == state);
            keep
        })
    });
    let actions = FetchProvider::ALL
        .into_iter()
        .map(|provider| {
            // Held until the provider is loaded, on and idle.
            let held = Signal::derive(move || {
                fetch.pending().get()
                    || !rows.with(|r| {
                        r.iter()
                            .find(|r| r.provider.provider == provider)
                            .is_some_and(|r| r.fetch_now().is_ok())
                    })
            });
            ToolAction::page(
                Glyph::RefreshCw,
                format!("Fetch from {} now", provider.dat_provider()),
                move || {
                    fetch.dispatch_local(provider.as_str().to_string());
                },
            )
            .held_while(held)
        })
        .collect::<Vec<_>>();

    view! {
        <KindCounts counts active=only on_filter=show_only label="Fetching by state" />
        {move || match status.get() {
            None => view! { <Loading what="fetching" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(_)) => ().into_any(),
        }}
        <ActionPending action=fetch status="Fetching…".to_string()>
            <List
                id="fetching"
                label="Fetching"
                rows
                empty="Nothing to show yet."
                placeholder="Filter by provider, DAT or source set"
                actions=actions.clone()
                row_actions=Callback::new(move |row: FetchRow| fetch_actions(&row, fetch))
                detail=Callback::new(move |row| fetch_detail(row, fetch))
                keep
                legend=move || view! { <Legend statuses list="fetching" /> }
            />
        </ActionPending>
        <Help summary="You turn fetching on under Settings, then Operations, and it fetches the DATs your source sets follow.">
            <p>
                "Turn fetching from each provider on or off under "
                <A href=FETCHING_SETTING>"Settings, then Operations"</A>
                ". Choose what is fetched by following a source set's DAT on its page, under "
                <A href=FOLLOWING>"Source sets"</A> "."
            </p>
            <p>
                "For the systems your source sets follow, the service can fetch newer DAT revisions from Redump and from MAME's releases, and Redump's cue and SBI packs. Each provider is off until you turn it on. Each system is fetched at most once a day, even when you fetch by hand. A fetch that fails keeps the last good DAT revision. A newer DAT revision makes the following source sets stale; fetching never starts an audit."
            </p>
            <p>
                "With MAME on, the service also fetches catver.ini, languages.ini and bestgames.ini from progetto-SNAPS, for selecting arcade machines: when a source set first has a MAME ListXML DAT revision, and whenever a newer one arrives. A fetch that fails keeps the last good files. You can also import them yourself on the Revisions tab, or drop them into an ingest folder."
            </p>
            <p>
                "No-Intro DATs are never fetched: download them yourself and drop them into an ingest folder, or import them on the Revisions tab."
            </p>
        </Help>
    }
}

/// The open row: where it stands and why, what it fetches and for which source sets, when it was last fetched and
/// is next, and each failed request's error.
fn fetch_detail(row: FetchRow, fetch: Action<String, Result<FetchStatus, String>>) -> AnyView {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parts::list::Width;

    #[test]
    fn the_columns_fit_the_list_budget() {
        let widths: Vec<Width> = FetchRow::COLUMNS
            .iter()
            .map(|&c| FetchRow::column(c).width)
            .collect();
        let (_, min) = crate::parts::list_model::template(2.5, &widths, 2.25);
        assert!(min <= 50.0, "{min}rem");
    }
}
