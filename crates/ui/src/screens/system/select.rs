//! The Select stage: the selections made for the source set, newest first, each a link to its page, and a way to
//! preview another. Choosing between releases stays on the selection's page until #451.

use std::cmp::Ordering;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::components::A;
use stage_select_api::SelectionRecord;

use super::{NextAction, SystemContext};
use crate::api;
use crate::app::Loading;
use crate::events::use_live;
use crate::model::when;
use crate::parts::list::{Column, List, ListRow, Width, last_good_rows};
use crate::parts::message::Problem;
use crate::screens::source_sets::preview_href;

#[component]
pub fn Pane(cx: SystemContext) -> impl IntoView {
    let live = use_live();
    let name = StoredValue::new(cx.name());
    let selections = LocalResource::new(move || {
        live.settled.track();
        let path = format!("/selections?source_set={}", api::segment(&name.get_value()));
        async move { api::get::<Vec<SelectionRecord>>(&path).await }
    });
    let rows = last_good_rows(move || {
        selections.get().map(|loaded| {
            loaded.map(|mut records| {
                records.sort_by_key(|r| std::cmp::Reverse(r.id));
                records.into_iter().map(SelectionLine).collect::<Vec<_>>()
            })
        })
    });
    let audited = Memo::new(move |_| cx.facts.with(|f| f.as_ref().is_some_and(|f| f.audited())));
    let auditing = Memo::new(move |_| {
        cx.facts
            .with(|f| f.as_ref().is_some_and(|f| f.auditing.is_some()))
    });
    view! {
        {move || match selections.get() {
            None => view! { <Loading what="its selections" /> }.into_any(),
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            Some(Ok(records)) if records.is_empty() && !audited.get() => view! {
                <NextAction line="No selection made yet. A selection keeps the releases its profile prefers of the \
                    games your latest audit found, so audit it first."
                    .to_string()>
                    <button type="button" class="primary" disabled=auditing on:click=move |_| cx.audit()>
                        "Audit"
                    </button>
                </NextAction>
            }
            .into_any(),
            Some(Ok(records)) if records.is_empty() => view! {
                <NextAction line="No selection made yet. Preview one to see which release of each game group a \
                    selection profile keeps."
                    .to_string()>
                    <A href=preview_href(&name.get_value()) attr:class="button primary">
                        "Preview a selection"
                    </A>
                </NextAction>
            }
            .into_any(),
            Some(Ok(_)) => view! {
                <p class="stage-sub">
                    <A href=preview_href(&name.get_value())>"Preview a selection"</A>
                </p>
            }
            .into_any(),
        }}
        <Show when=move || rows.with(|r| !r.is_empty())>
            <List
                id="set-selections"
                label="Selections"
                rows
                empty="No selection made yet."
                placeholder="Filter by profile"
                detail=Callback::new(|row: SelectionLine| row.detail())
            />
        </Show>
    }
}

/// A selection made for the source set.
#[derive(Clone, PartialEq)]
struct SelectionLine(SelectionRecord);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionCol {
    Name,
    Kept,
    Unresolved,
    Made,
}

impl SelectionLine {
    fn detail(&self) -> AnyView {
        let s = &self.0;
        let used = if s.library_folders.is_empty() {
            "No library folder uses it.".to_string()
        } else {
            crate::system_model::count(
                s.library_folders.len(),
                "library folder uses it",
                "library folders use it",
            )
        };
        view! {
            <dl class="facts">
                <dt>"Profile"</dt>
                <dd>{format!("{} v{}", s.profile.name, s.profile.version)}</dd>
                <dt>"DAT revision"</dt>
                <dd>{s.dat_revision_version.clone()}</dd>
                <dt>"Game groups"</dt>
                <dd>{format!("Keeps {} of {}; {} unresolved", s.summary.kept, s.summary.groups, s.summary.unresolved)}</dd>
                <dt>"Made"</dt>
                <dd>{when(&s.created_at)}</dd>
            </dl>
            <p class="note">{used}</p>
            <p><A href=format!("/selections/{}", s.id)>{format!("Open selection #{}", s.id)}</A></p>
        }
        .into_any()
    }
}

impl ListRow for SelectionLine {
    type Col = SelectionCol;
    const COLUMNS: &'static [SelectionCol] = &[
        SelectionCol::Name,
        SelectionCol::Kept,
        SelectionCol::Unresolved,
        SelectionCol::Made,
    ];

    fn column(col: SelectionCol) -> Column {
        match col {
            SelectionCol::Name => Column::new(
                "name",
                "Selection",
                Width::Flex {
                    min: 14.0,
                    share: 2,
                },
            )
            .sortable(),
            SelectionCol::Kept => Column::new("kept", "Kept", Width::Fixed(6.0))
                .sortable()
                .numeric()
                .hint("How many game groups it keeps a release of"),
            SelectionCol::Unresolved => Column::new("unresolved", "Unresolved", Width::Fixed(7.0))
                .sortable()
                .numeric()
                .hint("How many game groups wait on your choice"),
            SelectionCol::Made => Column::new("made", "Made", Width::Fixed(11.0)).sortable(),
        }
    }

    fn key(&self) -> String {
        self.0.id.to_string()
    }

    fn title(&self) -> String {
        format!(
            "Selection #{}: {} v{}",
            self.0.id, self.0.profile.name, self.0.profile.version
        )
    }

    fn search(&self) -> String {
        self.title()
    }

    fn href(&self) -> Option<String> {
        Some(format!("/selections/{}", self.0.id))
    }

    fn cell(&self, col: SelectionCol) -> AnyView {
        match col {
            SelectionCol::Name => self.title().into_any(),
            SelectionCol::Kept => self.0.summary.kept.into_any(),
            SelectionCol::Unresolved => self.0.summary.unresolved.into_any(),
            SelectionCol::Made => when(&self.0.created_at).into_any(),
        }
    }

    fn compare(&self, other: &Self, col: SelectionCol) -> Ordering {
        match col {
            SelectionCol::Name => self.0.id.cmp(&other.0.id),
            SelectionCol::Kept => self.0.summary.kept.cmp(&other.0.summary.kept),
            SelectionCol::Unresolved => self.0.summary.unresolved.cmp(&other.0.summary.unresolved),
            SelectionCol::Made => self.0.created_at.cmp(&other.0.created_at),
        }
    }
}
