//! The review of an action the Service performs directly, with no plan of its own, such as deleting DAT revisions:
//! a managed list's checked rows in the plan shape, through `PlanReview`. It says what the action does and which rows
//! it refuses and why, approving runs it on each row it goes ahead on, one after another, and each row then shows its
//! outcome. No plan kind is added. The pure logic is in `parts::review_model`.

use std::cmp::Ordering;
use std::future::Future;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;

use super::list::{Clip, Column, ListRow, Width, last_good_rows};
use super::plan::{self, ApproveBar, PlanReview, PlanRow};
use super::plan_model::{Approval, PlanPart};
use super::review_model::{DirectError, DirectItem, DirectReview};
use super::status::{DirectKind, ItemOutcome, Status, StatusBadge, StatusIcon};

/// A checked row in a direct action's review, with what the review says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectRow<T> {
    pub row: T,
    pub item: DirectItem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectCol {
    Kind,
    Name,
    Outcome,
}

impl<T: ListRow + Eq> PlanRow for DirectRow<T> {
    type Kind = DirectKind;
    fn part(col: DirectCol) -> PlanPart {
        match col {
            DirectCol::Kind => PlanPart::Kind,
            DirectCol::Name => PlanPart::Change,
            DirectCol::Outcome => PlanPart::Outcome,
        }
    }

    fn kind(&self) -> DirectKind {
        self.item.kind()
    }
    fn outcome(&self) -> Option<ItemOutcome> {
        self.item.outcome
    }
}

impl<T: ListRow + Eq> ListRow for DirectRow<T> {
    type Col = DirectCol;
    const COLUMNS: &'static [DirectCol] = &[DirectCol::Kind, DirectCol::Name, DirectCol::Outcome];

    fn column(col: DirectCol) -> Column {
        match col {
            DirectCol::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("Whether the action goes ahead on it, or is refused"),
            DirectCol::Name => Column::new(
                "name",
                "Name",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            DirectCol::Outcome => plan::outcome_column(),
        }
    }

    fn key(&self) -> String {
        self.item.key.clone()
    }

    fn title(&self) -> String {
        self.row.title()
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.row.search(),
            self.item.kind().look().label,
            self.item
                .refused
                .as_deref()
                .or(self.item.error.as_deref())
                .unwrap_or_default()
        )
    }

    fn cell(&self, col: DirectCol) -> AnyView {
        match col {
            DirectCol::Kind => {
                view! { <StatusIcon status=self.item.kind() tab_stop=false /> }.into_any()
            }
            DirectCol::Name => view! { <Clip text=self.row.title() /> }.into_any(),
            DirectCol::Outcome => plan::outcome_cell(self.item.outcome),
        }
    }

    fn compare(&self, other: &Self, col: DirectCol) -> Ordering {
        match col {
            DirectCol::Kind => self.item.kind().rank().cmp(&other.item.kind().rank()),
            DirectCol::Name => self.row.title().cmp(&other.row.title()),
            DirectCol::Outcome => plan::compare_outcome(self.item.outcome, other.item.outcome),
        }
    }
}

/// Reviews `review`, made over `rows` (the checked rows, keyed alike), in the plan shape, and on approval runs `act`
/// on each row it goes ahead on, in order, recording what the Service answered: a `DirectError::Refused` leaves the
/// row refused with its reason, any other error failed. `detail` is a row's own detail,
/// shown under what the review says of it; `note` says beside Approve what can't be undone ("A deleted DAT revision
/// is gone for good."); `back` returns to the list, offered as Cancel and, once every row has its outcome, as "Back
/// to the list"; `help` holds the action's notes.
#[allow(clippy::too_many_arguments)]
pub fn direct_review<T, Fut, E>(
    id: &'static str,
    label: String,
    review: DirectReview,
    rows: Vec<T>,
    detail: Callback<T, AnyView>,
    act: impl Fn(T) -> Fut + Clone + 'static,
    note: Option<String>,
    back: Callback<()>,
    help: Option<ViewFn>,
) -> impl IntoView
where
    T: ListRow + Eq,
    Fut: Future<Output = Result<(), E>> + 'static,
    E: Into<DirectError>,
{
    let review = RwSignal::new(review);
    let rows = StoredValue::new(Arc::new(rows));
    let running = Action::new_local(move |going: &Vec<String>| {
        let going = going.clone();
        let act = act.clone();
        async move {
            for key in going {
                let row = rows.with_value(|r| r.iter().find(|r| r.key() == key).cloned());
                let result = match row {
                    Some(row) => act(row).await.map_err(Into::into),
                    None => Err(DirectError::Failed(
                        "it is no longer in the list".to_string(),
                    )),
                };
                review.update(|r| match result {
                    Ok(()) => r.record(&key, Ok(())),
                    Err(DirectError::Refused(why)) => r.refuse(&key, why),
                    Err(DirectError::Failed(error)) => r.record(&key, Err(error)),
                });
            }
            review.update(DirectReview::stopped);
        }
    });
    let shown = last_good_rows::<_, String>(move || {
        let r = review.get();
        Some(Ok(rows.with_value(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let item = r.items.iter().find(|i| i.key == row.key())?;
                    Some(DirectRow {
                        row: row.clone(),
                        item: item.clone(),
                    })
                })
                .collect()
        })))
    });
    let summary = Signal::derive(move || review.with(DirectReview::summary));
    let blockers = Signal::derive(move || review.with(DirectReview::blockers));
    let approve = move || {
        let r = review.get();
        if r.approved && !r.finished() {
            let done = r.items.iter().filter(|i| i.outcome.is_some()).count();
            return Some(
                view! {
                    <p class="plan-line" role="status">
                        {format!("Working: {done} of {} answered.", r.items.len())}
                    </p>
                }
                .into_any(),
            );
        }
        if r.approved {
            return Some({
                view! {
                    <div class="actions plan-approve">
                        <button type="button" on:click=move |_| back.run(())>
                            "Back to the list"
                        </button>
                    </div>
                }
                .into_any()
            });
        }
        let label = r.approve_label();
        Some(
            view! {
                <ApproveBar
                    label
                    approval=Approval {
                        blocked: !r.blockers().is_empty(),
                        ..Approval::default()
                    }
                    on_approve=Callback::new(move |()| {
                        let going = review.with_untracked(DirectReview::going);
                        review.update(DirectReview::approve);
                        running.dispatch_local(going);
                    })
                    busy=running.pending()
                    note=note.clone().unwrap_or_default()
                />
                <div class="actions">
                    <button type="button" on:click=move |_| back.run(())>
                        "Cancel"
                    </button>
                </div>
            }
            .into_any(),
        )
    };
    let detail = Callback::new(move |row: DirectRow<T>| {
        let said = row
            .item
            .refused
            .clone()
            .map(|why| ("Why", why))
            .or_else(|| row.item.error.clone().map(|why| ("What went wrong", why)));
        view! {
            <dl class="facts">
                <dt>"Does"</dt>
                <dd>
                    <StatusBadge status=row.item.kind() />
                </dd>
                {said.map(|(what, why)| view! {
                    <dt>{what}</dt>
                    <dd>{why}</dd>
                })}
            </dl>
            {detail.run(row.row)}
        }
        .into_any()
    });
    let list = match help {
        Some(help) => view! {
            <PlanReview
                id
                label=label.clone()
                rows=shown
                empty="No rows are checked."
                placeholder="Filter by name or outcome"
                detail
                summary
                blockers
                approve
                help
            />
        }
        .into_any(),
        None => view! {
            <PlanReview
                id
                label=label.clone()
                rows=shown
                empty="No rows are checked."
                placeholder="Filter by name or outcome"
                detail
                summary
                blockers
                approve
            />
        }
        .into_any(),
    };
    view! {
        <h3>{label}</h3>
        {list}
    }
}
