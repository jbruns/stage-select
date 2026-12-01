//! Recreating a library folder whose folder or marker is gone, on its Overview: what it says of the folder, planning
//! the recreation, and reviewing it in the plan shape, where you confirm each placed game it gives up before you
//! approve it. The plan's id is in the URL's `recreation`. The pure logic is in `recreate_model`.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::sync::Arc;

use leptos::prelude::*;
use leptos::tachys::view::any_view::AnyView;
use leptos_router::hooks::use_query_map;
use stage_select_api::lifecycle::{ApproveRecreation, RecreateGone, Recreation};

use crate::api;
use crate::app::Loading;
use crate::model::short_sha;
use crate::parts::choice::Choice;
use crate::parts::help::Help;
use crate::parts::icon::{Glyph, LabelledIcon};
use crate::parts::list::{Clip, Column, ListRow, Selected, ToolAction, Width};
use crate::parts::message::{Message, MessageKind, Problem};
use crate::parts::pending::ActionPending;
use crate::parts::plan::{self, ApproveBar, PlanReview, PlanRow};
use crate::parts::plan_model::{Approval, PlanBlocker, PlanPart};
use crate::parts::status::{ItemOutcome, RecreateKind, Status, StatusBadge, StatusIcon};
use crate::parts::url_state::use_query_edit;
use crate::recreate_model::{
    RecreateRow, approve_label, gone_notice, outcome, rows, summary, unconfirmed,
};

const SHOWN: &str = "recreation";
const SCOPE: &str = "recreation";
const REVIEW_KEYS: [&str; 6] = [
    "recreation-q",
    "recreation-sort",
    "recreation-row",
    "recreation-sel",
    "recreation-all",
    "recreation-kind",
];

/// One thing a recreation does, in its review, with what became of it once approved.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item(RecreateRow, Option<ItemOutcome>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    Kind,
    Name,
    Outcome,
}

impl PlanRow for Item {
    type Kind = RecreateKind;
    fn part(col: Col) -> PlanPart {
        match col {
            Col::Kind => PlanPart::Kind,
            Col::Name => PlanPart::Change,
            Col::Outcome => PlanPart::Outcome,
        }
    }

    fn kind(&self) -> RecreateKind {
        self.0.kind
    }
    fn outcome(&self) -> Option<ItemOutcome> {
        self.1
    }
}

impl ListRow for Item {
    type Col = Col;
    const COLUMNS: &'static [Col] = &[Col::Kind, Col::Name, Col::Outcome];

    fn column(col: Col) -> Column {
        match col {
            Col::Kind => Column::new("kind", "Kind", Width::Fixed(3.5))
                .sortable()
                .hint("What recreating the folder does with it"),
            Col::Name => Column::new(
                "name",
                "What",
                Width::Flex {
                    min: 12.0,
                    share: 3,
                },
            )
            .sortable(),
            Col::Outcome => plan::outcome_column(),
        }
    }

    fn key(&self) -> String {
        format!("{}:{}", self.0.kind.look().label, self.0.name)
    }

    fn title(&self) -> String {
        self.0.name.clone()
    }

    fn search(&self) -> String {
        format!(
            "{} {} {}",
            self.0.name,
            self.0.kind.look().label,
            self.0.detail
        )
    }

    fn cell(&self, col: Col) -> AnyView {
        match col {
            Col::Kind => view! { <StatusIcon status=self.0.kind tab_stop=false /> }.into_any(),
            Col::Name => view! { <Clip text=self.0.name.clone() /> }.into_any(),
            Col::Outcome => plan::outcome_cell(self.1),
        }
    }

    fn compare(&self, other: &Self, col: Col) -> Ordering {
        match col {
            Col::Kind => self.0.kind.rank().cmp(&other.0.kind.rank()),
            Col::Name => self.0.name.cmp(&other.0.name),
            Col::Outcome => plan::compare_outcome(self.1, other.1),
        }
    }
}

/// What became of each item of `plan`: done once it recreated the folder, not done when it failed, nothing before.
fn items(plan: &Recreation) -> Vec<Item> {
    let done = outcome(plan).map(|o| match o {
        Ok(_) => ItemOutcome::Done,
        Err(_) => ItemOutcome::NotDone,
    });
    rows(plan).into_iter().map(|r| Item(r, done)).collect()
}

/// A folder whose folder or marker is gone: what that means, and recreating it through a plan you review here.
#[component]
pub fn RecreateFolder(folder: i64, gone: RecreateGone, refresh: RwSignal<u64>) -> impl IntoView {
    let query = use_query_map();
    let shown =
        Memo::new(move |_| query.with(|q| q.get(SHOWN).and_then(|v| v.parse::<i64>().ok())));
    let edit = use_query_edit();
    let show = Callback::new(move |id: Option<i64>| {
        let mut changes: Vec<(&'static str, Option<String>)> =
            vec![(SHOWN, id.map(|id| id.to_string()))];
        changes.extend(REVIEW_KEYS.iter().map(|k| (*k, None)));
        edit.run(changes);
    });
    let planning = Action::new_local(move |_: &()| async move {
        let planned =
            api::post::<_, Recreation>(&format!("/libraries/{folder}/recreations"), &()).await;
        if let Ok(p) = &planned {
            show.run(Some(p.id));
        }
        planned
    });
    view! {
        <section aria-label="Recreate the folder">
            <Message kind=MessageKind::NOTICE>{gone_notice(gone)}</Message>
            {move || match shown.get() {
                Some(id) => view! { <Review id planning show refresh /> }.into_any(),
                None => view! {
                    <ActionPending action=planning status="Planning the recreation…">
                        <div class="form">
                            <button
                                type="button"
                                disabled=move || planning.pending().get()
                                on:click=move |_| { planning.dispatch_local(()); }
                            >
                                <LabelledIcon glyph=Glyph::CirclePlus label="Plan recreating the folder" />
                            </button>
                        </div>
                    </ActionPending>
                    <Help summary="Nothing changes until you approve the plan.">
                        <p>
                            "The plan lists the folders it creates, the records of files that are gone that it \
                            forgets, and each placed game whose only copy was lost here. You confirm each game it \
                            gives up, then approve it. To keep a game instead, add it to an ingest folder and plan \
                            a repair first."
                        </p>
                        <p>
                            "If the folder's share isn't mounted, the plan is refused: mount it, and the folder is \
                            back as it was."
                        </p>
                    </Help>
                }
                .into_any(),
            }}
        </section>
    }
}

/// A recreation in the plan shape: what it creates, forgets and gives up, the games you confirm, and approving it.
#[component]
fn Review(
    id: i64,
    planning: Action<(), Result<Recreation, String>>,
    show: Callback<Option<i64>>,
    refresh: RwSignal<u64>,
) -> impl IntoView {
    let reloaded = RwSignal::new(0u64);
    let loaded = LocalResource::new(move || {
        reloaded.track();
        async move { api::get::<Recreation>(&format!("/library-recreations/{id}")).await }
    });
    let latest = Memo::new(
        move |prev: Option<&Option<Recreation>>| match loaded.get() {
            Some(Ok(p)) => Some(p),
            _ => prev.cloned().flatten(),
        },
    );
    let confirmed = RwSignal::new(BTreeSet::<String>::new());
    let stale = RwSignal::new(false);
    let approving = Action::new_local(move |p: &Recreation| {
        let path = format!("/library-recreations/{}/approval", p.id);
        let body = ApproveRecreation {
            digest: p.digest.clone(),
            abandon: confirmed.get_untracked().into_iter().collect(),
        };
        async move {
            let done = api::post::<_, Recreation>(&path, &body).await;
            reloaded.update(|n| *n += 1);
            match &done {
                Ok(_) => refresh.update(|n| *n += 1),
                Err(_) => stale.set(true),
            }
            done
        }
    });
    let held = Signal::derive(move || approving.pending().get() || planning.pending().get());
    let rows = Signal::derive(move || {
        Arc::new(latest.with(|p| p.as_ref().map(items).unwrap_or_default()))
    });
    let summary =
        Signal::derive(move || latest.with(|p| p.as_ref().map(summary).unwrap_or_default()));
    let blockers = Signal::derive(move || {
        latest.with(|p| {
            let Some(p) = p.as_ref().filter(|p| p.approved_at.is_none()) else {
                return Vec::new();
            };
            confirmed.with(|c| {
                unconfirmed(p, c)
                    .into_iter()
                    .map(|game| PlanBlocker {
                        what: "Not confirmed".into(),
                        item: Some(game.to_string()),
                        why: "recreating the folder gives up its only copy".into(),
                        fix: "Open it and confirm giving it up, or add it to an ingest folder and plan a repair \
                              instead."
                            .into(),
                        link: None,
                    })
                    .collect()
            })
        })
    });
    let confirm = move |game: String, yes: bool| {
        confirmed.update(|c| {
            if yes {
                c.insert(game);
            } else {
                c.remove(&game);
            }
        })
    };
    let actions = vec![
        ToolAction::checked(
            Glyph::CircleOff,
            "Confirm giving up",
            move |chosen: Selected<Item>| {
                for row in chosen.rows {
                    if let Some(game) = row.0.game {
                        confirm(game, true);
                    }
                }
            },
        )
        .held_while(held),
    ];
    let detail = Callback::new(move |row: Item| {
        let game = row.0.game.clone();
        view! {
            <dl class="facts">
                <dt>"Does"</dt>
                <dd><StatusBadge status=row.0.kind /> " — " {row.0.kind.look().hint}</dd>
                <dt>"Why"</dt>
                <dd>{row.0.detail.clone()}</dd>
            </dl>
            {game.map(|game| {
                let name = StoredValue::new(game.clone());
                view! {
                    <Choice
                        checked=Signal::derive(move || confirmed.with(|c| c.contains(&name.get_value())))
                        on_change=Callback::new(move |yes| confirm(name.get_value(), yes))
                        disabled=held
                    >
                        {format!("Give up {game}")}
                    </Choice>
                }
            })}
        }
        .into_any()
    });
    let approve = move || {
        latest.get().map(|p| {
            let said = outcome(&p).map(|o| match o {
                Ok(done) => view! { <Message kind=MessageKind::DONE>{done}</Message> }.into_any(),
                Err(message) => view! { <Problem message /> }.into_any(),
            });
            let bar = p.approved_at.is_none().then(|| {
                let shown = StoredValue::new(p.clone());
                let label = approve_label(&p);
                view! {
                    <ApproveBar
                        label
                        approval=Signal::derive(move || Approval {
                            changed: 0,
                            blocked: !blockers.with(Vec::is_empty),
                            stale: stale.get(),
                        })
                        on_approve=Callback::new(move |()| {
                            approving.dispatch_local(shown.get_value());
                        })
                        on_plan_again=Callback::new(move |()| {
                            planning.dispatch_local(());
                        })
                        busy=held
                    />
                }
            });
            view! {
                {said}
                {bar}
            }
        })
    };
    let refused = move || {
        approving
            .value()
            .get()
            .and_then(Result::err)
            .map(|message| view! { <Problem message /> })
    };
    let help = move || {
        latest.get().map(|p| {
            view! {
                <p>
                    {format!(
                        "Digest {}: approving binds the folder as it was when you planned this. ",
                        short_sha(&p.digest),
                    )}
                    "If anything changed since, approving is refused and a new plan is made for you to review. \
                    The marker is written last, so a recreation that fails can be planned again."
                </p>
                <p>"Digest " <code class="hash">{p.digest.clone()}</code></p>
            }
        })
    };
    view! {
        <h3>{format!("Recreating the folder, plan #{id}")}</h3>
        <div class="form">
            <button type="button" on:click=move |_| show.run(None)>"Back to the folder"</button>
        </div>
        {move || match loaded.get() {
            None if latest.with(Option::is_none) => {
                view! { <Loading what="the recreation" /> }.into_any()
            }
            Some(Err(message)) => view! { <Problem message /> }.into_any(),
            _ => ().into_any(),
        }}
        {move || planning.value().get().and_then(Result::err).map(|message| view! { <Problem message /> })}
        <PlanReview
            id="recreation"
            label=format!("Recreating the folder, plan #{id}")
            rows
            empty="The recreation changes nothing."
            placeholder="Filter by game, file or kind"
            actions
            detail
            summary
            blockers
            approve=move || view! {
                <ActionPending action=approving status="Recreating the folder…">
                    {refused}
                    {approve}
                </ActionPending>
            }
            help
            scope=SCOPE
        />
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recreate_plan_reads_kind_change_outcome() {
        assert!(plan::columns_in_order::<Item>());
    }
}
