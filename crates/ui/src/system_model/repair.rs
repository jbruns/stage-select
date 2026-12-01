//! The Repair stage's block, the open repair plan if any, and what the stage shows while no plan is open: why, what a
//! repair could change, and proposing one, or that Stage Select may not change the source set.

use super::{NO_FIGURE, Stage, StageBlock, SystemFacts, stage_href};
use crate::parts::status::{PlanState, StageState};
use crate::parts::url_state::encode;
use crate::repair_model::{CouldChange, could_change, repair_lead};
use crate::source_set_model::MAY_CHANGE;

/// What the stage says when Stage Select may not change the source set.
pub const MAY_NOT_CHANGE: &str = "Stage Select may not change this source set, so it can't be repaired: a repair would be refused.";

/// What turns it on, beside the link to that setting.
pub fn turn_on() -> String {
    format!("To repair it, turn on \"{MAY_CHANGE}\".")
}

/// One thing the latest audit found that a repair could change, and the link that lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Could {
    pub change: CouldChange,
    pub href: String,
}

/// What the Repair stage shows while no repair plan is open or shown.
#[derive(Debug, Clone, PartialEq)]
pub enum NoPlan {
    /// Never audited: a repair is proposed from an audit.
    NotAudited,
    /// Stage Select may not change the source set, so a repair would be refused; `could` still says what one could
    /// change.
    MayNotChange { could: Vec<Could> },
    /// None open: propose one from the latest audit, `audit`.
    Propose { audit: i64, could: Vec<Could> },
}

impl NoPlan {
    /// The line beside what the latest audit found that a repair could change.
    pub fn lead(&self) -> &'static str {
        match self {
            NoPlan::NotAudited => repair_lead(false, &[]),
            NoPlan::MayNotChange { could } | NoPlan::Propose { could, .. } => {
                repair_lead(true, &could.iter().map(|c| c.change).collect::<Vec<_>>())
            }
        }
    }
}

/// What the Repair stage shows of `facts` with no plan open or shown.
pub fn no_plan(facts: &SystemFacts) -> NoPlan {
    let Some(audit) = facts.summary.latest.as_ref() else {
        return NoPlan::NotAudited;
    };
    let name = &facts.summary.set.name;
    // The summary counts games only in the coverage, unless it couldn't be applied.
    let covered = facts.summary.set.coverage.is_some() && !facts.summary.coverage_unavailable;
    let could = could_change(&audit.findings, &audit.games)
        .into_iter()
        .map(|change| Could {
            change,
            href: audit_href(name, &change.filter(covered)),
        })
        .collect();
    if facts.summary.set.repairs_may_change {
        NoPlan::Propose {
            audit: audit.id,
            could,
        }
    } else {
        NoPlan::MayNotChange { could }
    }
}

/// The Audit stage of the system `name`, its games list filtered by `pairs`.
fn audit_href(name: &str, pairs: &[(&str, &str)]) -> String {
    let query = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{query}", stage_href(name, Stage::Audit))
}

/// Why no repair is open, from the latest audit, `audit`.
pub fn why_none(audit: i64) -> String {
    format!(
        "No repair is open: one opens only when you propose it, from the latest audit, #{audit}."
    )
}

/// Where the setting "Stage Select may change this source set" of the system `name` is: its control in the settings
/// column, beside the Repair stage.
pub fn may_change_href(name: &str) -> String {
    format!("{}#{}", stage_href(name, Stage::Repair), MAY_CHANGE_ID)
}

/// The id of the settings column's "Stage Select may change this source set" setting.
pub const MAY_CHANGE_ID: &str = "may-change";

/// Waits on you while a repair plan is open and not yet approved. Off until there is an audit to repair from.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let open = facts.summary.repair.as_ref();
    match (facts.repair, open) {
        (Some(state), Some(plan)) => {
            let first = match state {
                PlanState::Open => format!("Plan #{} waits for you", plan.id),
                PlanState::Approved => format!("Plan #{} approved", plan.id),
                PlanState::Running => format!("Plan #{} running", plan.id),
                PlanState::Proposing => "Making a plan".to_string(),
            };
            let second = match state {
                PlanState::Open => "Review it, then approve",
                _ => "An audit follows it",
            };
            StageBlock::new(state, format!("#{}", plan.id))
                .facts(first, second)
                .waits(state == PlanState::Open)
        }
        (Some(state), None) => {
            StageBlock::new(state, NO_FIGURE).facts("Making a plan", "It opens when it is made")
        }
        (None, _) if !facts.audited() => StageBlock::new(StageState::NoRepair, NO_FIGURE)
            .facts("Nothing to plan from", "A repair is proposed from an audit")
            .off(true),
        (None, _) if !facts.summary.set.repairs_may_change => {
            StageBlock::new(StageState::NoRepair, NO_FIGURE)
                .facts("Read-only", "Stage Select may not change it")
        }
        (None, _) => StageBlock::new(StageState::NoRepair, NO_FIGURE)
            .facts("No repair open", "Propose one from the latest audit"),
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::{Finding, GameStatus, OpenRepair};

    use super::super::tests::{facts, verified};
    use super::*;
    use crate::parts::status::PlanKind;

    #[test]
    fn the_repair_stage_waits_while_a_plan_is_open_and_not_approved() {
        assert!(block(&facts()).off);
        let none = block(&verified());
        assert!(!none.waits && !none.off);
        assert_eq!(none.first, "No repair open");

        let mut open = verified();
        open.summary.repair = Some(OpenRepair {
            id: 3,
            audit: 4,
            approved: false,
            job: None,
        });
        open.repair = Some(PlanState::Open);
        let b = block(&open);
        assert!(b.waits);
        assert_eq!(b.figure, "#3");
        assert_eq!(b.first, "Plan #3 waits for you");

        open.repair = Some(PlanState::Running);
        assert!(!block(&open).waits);
    }

    #[test]
    fn the_block_says_when_stage_select_may_not_change_the_source_set() {
        let mut f = verified();
        f.summary.set.repairs_may_change = false;
        let b = block(&f);
        assert_eq!(b.first, "Read-only");
        assert_eq!(b.second, "Stage Select may not change it");
        assert!(!b.waits && !b.off);
    }

    fn found(f: &mut SystemFacts) {
        let latest = f.summary.latest.as_mut().unwrap();
        latest.findings.insert(Finding::Misnamed, 2);
        latest.games.insert(GameStatus::Missing, 3);
    }

    #[test]
    fn never_audited_there_is_nothing_to_plan_from() {
        assert_eq!(no_plan(&facts()), NoPlan::NotAudited);
    }

    #[test]
    fn with_no_repair_open_it_says_why_what_one_could_change_and_offers_to_propose_one() {
        let mut f = verified();
        found(&mut f);
        let NoPlan::Propose { audit, could } = no_plan(&f) else {
            panic!("{:?}", no_plan(&f));
        };
        assert_eq!(audit, 4);
        assert_eq!(
            why_none(audit),
            "No repair is open: one opens only when you propose it, from the latest audit, #4."
        );
        // Each count opens the Audit stage's games list filtered to what it counts.
        assert_eq!(
            could
                .iter()
                .map(|c| (c.change.n, c.change.kind, c.href.as_str()))
                .collect::<Vec<_>>(),
            [
                (2, PlanKind::Rename, "/systems/NES/audit?finding=misnamed"),
                (3, PlanKind::Fill, "/systems/NES/audit?status=missing"),
            ]
        );
    }

    #[test]
    fn a_count_of_games_keeps_to_the_coverage_where_it_applies() {
        let mut f = verified();
        found(&mut f);
        f.summary.set.coverage = Some(vec!["USA".into()]);
        let NoPlan::Propose { could, .. } = no_plan(&f) else {
            panic!();
        };
        assert_eq!(
            could[1].href,
            "/systems/NES/audit?status=missing&covered=yes"
        );
        f.summary.coverage_unavailable = true;
        let NoPlan::Propose { could, .. } = no_plan(&f) else {
            panic!();
        };
        assert_eq!(could[1].href, "/systems/NES/audit?status=missing");
    }

    #[test]
    fn when_stage_select_may_not_change_it_it_says_so_and_points_to_that_setting() {
        let mut f = verified();
        found(&mut f);
        f.summary.set.repairs_may_change = false;
        let NoPlan::MayNotChange { could } = no_plan(&f) else {
            panic!("{:?}", no_plan(&f));
        };
        assert_eq!(could.len(), 2, "it still says what a repair could change");
        assert!(MAY_NOT_CHANGE.contains("may not change this source set"));
        assert!(turn_on().contains(MAY_CHANGE));
        assert_eq!(may_change_href("NES"), "/systems/NES/repair#may-change");
    }
}
