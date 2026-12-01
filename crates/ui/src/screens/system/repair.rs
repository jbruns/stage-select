//! The Repair stage: today's repair tab, the plan open or the one the URL names, under the system's head.

use leptos::prelude::*;
use leptos_router::hooks::use_query_map;

use super::{NextAction, SystemContext};
use crate::screens::repair::RepairTab;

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
    let audited = Memo::new(move |_| cx.facts.with(|f| f.as_ref().is_some_and(|f| f.audited())));
    let auditing = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.auditing.is_some()))
    });
    move || {
        if audited.get() || named.with(Option::is_some) {
            view! { <RepairTab desk=cx.desk named current running /> }.into_any()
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
