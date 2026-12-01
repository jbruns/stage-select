//! The Repair stage: the open repair's plan, or the one the URL names, reviewed in the plan shape (counts by kind, each
//! with its bulk choice, Approve above the list, a row per item reading kind, your choice, current → proposed, why and
//! outcome). With no plan open it says why, what a repair could change, and offers to propose one; or, when Stage
//! Select may not change the source set, says so and points to that setting.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_query_map;

use super::{NextAction, SystemContext};
use crate::parts::help::Help;
use crate::parts::message::{Live, Message, MessageKind};
use crate::parts::status::{FindingStatus, StatusCount};
use crate::repair_model::Found;
use crate::screens::repair::RepairTab;
use crate::system_model::repair::{
    Could, MAY_NOT_CHANGE, NoPlan, may_change_href, no_plan, turn_on, why_none,
};

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    let query = use_query_map();
    // Each its own memo, so a change to the rest of the query (a filter, a sort, a row) remounts nothing.
    let named = Memo::new(move |_| query.read().get("plan").and_then(|p| p.parse::<i64>().ok()));
    let current = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref()
                .and_then(|f| f.summary.repair.as_ref().map(|r| r.id))
        })
    });
    let running = Memo::new(move |_| {
        cx.facts.with(|f| {
            f.as_ref()
                .is_some_and(|f| f.summary.repair.as_ref().is_some_and(|r| r.approved))
        })
    });
    let may_change = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.summary.set.repairs_may_change))
    });
    let audited = Memo::new(move |_| cx.facts.with(|f| f.as_ref().is_some_and(|f| f.audited())));
    let auditing = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.auditing.is_some()))
    });
    let no_plan_state = Memo::new(move |_| cx.facts.with(|f| f.as_ref().map(no_plan)));
    move || {
        if audited.get() || named.with(Option::is_some) {
            view! {
                <RepairTab
                    desk=cx.desk
                    named
                    current
                    running
                    may_change
                    no_plan_view=move || view! { <NoPlanOpen cx state=no_plan_state.get() /> }
                />
            }
            .into_any()
        } else {
            view! {
                <NextAction line="A repair fills what an audit finds missing, so audit it first.".to_string()>
                    <button type="button" class="primary" disabled=auditing on:click=move |_| cx.audit()>
                        "Audit"
                    </button>
                </NextAction>
            }
            .into_any()
        }
    }
}

/// No repair open: why, what the latest audit found that a repair could change, and proposing one; or that Stage
/// Select may not change the source set, and where that is set.
#[component]
fn NoPlanOpen(cx: SystemContext, state: Option<NoPlan>) -> impl IntoView {
    let proposing = cx.desk.proposing();
    let state = state?;
    let lead = state.lead();
    match state {
        NoPlan::NotAudited => None,
        NoPlan::Propose { audit, could } => Some(
            view! {
                <div class="stage-empty repair-none">
                    <p>{why_none(audit)}</p>
                    <p>{lead}</p>
                    <CouldChangeCounts could />
                    <div class="actions">
                        <button
                            type="button"
                            class="primary"
                            disabled=proposing
                            on:click=move |_| cx.desk.propose()
                        >
                            "Propose a repair"
                        </button>
                    </div>
                </div>
                <AboutRepairs />
            }
            .into_any(),
        ),
        NoPlan::MayNotChange { could } => Some(
            view! {
                <Message kind=MessageKind::NOTICE live=Live::Off>
                    <p>{MAY_NOT_CHANGE}</p>
                    <p>{turn_on()} " " <A href=may_change_href(&cx.name())>"Open that setting"</A></p>
                </Message>
                <p>{lead}</p>
                <CouldChangeCounts could />
                <AboutRepairs />
            }
            .into_any(),
        ),
    }
}

/// What the latest audit found that a repair could change, each count opening the games list filtered to it.
#[component]
fn CouldChangeCounts(could: Vec<Could>) -> impl IntoView {
    (!could.is_empty()).then(|| {
        let tiles = could
            .into_iter()
            .map(|Could { change, href }| {
                let n = view! { <A href>{change.n}</A> };
                match change.found {
                    Found::Entries(f) => view! {
                        <StatusCount status=FindingStatus::from(f) what=change.what()>{n}</StatusCount>
                    }
                    .into_any(),
                    Found::Games(s) => {
                        view! { <StatusCount status=s what=change.what()>{n}</StatusCount> }.into_any()
                    }
                }
            })
            .collect_view();
        view! { <ul class="counts" aria-label="What a repair could change">{tiles}</ul> }
    })
}

#[component]
fn AboutRepairs() -> impl IntoView {
    view! {
        <Help summary="About repairs">
            <p>
                "A repair is proposed from the source set's latest audit and from items in your ingest folders: it \
                renames misnamed entries, replaces mismatched or unreadable ones and fills missing games from your \
                ingest folders, repacks what isn't stored as your storage policy says, and sets aside what no game \
                needs. You review every change, and nothing changes until you approve. Nothing is deleted: what a \
                repair replaces or sets aside goes to kept files."
            </p>
        </Help>
    }
}
