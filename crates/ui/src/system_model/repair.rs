//! The Repair stage's block: the open repair plan, if any.

use super::{NO_FIGURE, StageBlock, SystemFacts};
use crate::parts::status::{PlanState, StageState};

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
        (None, _) => StageBlock::new(StageState::NoRepair, NO_FIGURE)
            .facts("No repair open", "Propose one from the latest audit"),
    }
}

#[cfg(test)]
mod tests {
    use stage_select_api::OpenRepair;

    use super::super::tests::{facts, verified};
    use super::*;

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
}
