//! The Build stage's block: the Library Folders built from the Source Set, by their most urgent status.

use super::{StageBlock, SystemFacts, count};
use crate::parts::status::{LibraryStatus, StageState, Status, highest};

/// Waits on you while a Library Folder has a build plan open, has drifted, is incomplete or is stale.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let n = facts.folders.len();
    let Some(worst) = highest(facts.folders.iter().copied()) else {
        return StageBlock::new(StageState::NoFolder, "0")
            // Making one needs no audit, only building it does.
            .facts("No library folder", "Make one to build into")
            .off(!facts.audited());
    };
    let waits = facts.folders.iter().any(|s| {
        matches!(
            s,
            LibraryStatus::PlanOpen
                | LibraryStatus::Drift
                | LibraryStatus::Incomplete
                | LibraryStatus::Stale
        )
    });
    let same = facts.folders.iter().filter(|s| **s == worst).count();
    StageBlock::new(worst, n.to_string())
        .facts(
            count(n, "library folder", "library folders"),
            format!("{same} {}", worst.look().label.to_lowercase()),
        )
        .waits(waits)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{facts, verified};
    use super::*;

    #[test]
    fn before_the_first_audit_the_build_stage_still_offers_making_a_library_folder() {
        let b = block(&facts());
        assert!(b.off, "dashed: nothing is built yet");
        assert_eq!(b.second, "Make one to build into");
    }

    #[test]
    fn the_build_stage_waits_on_an_open_plan_drift_incomplete_or_stale() {
        assert!(block(&facts()).off);
        let none = block(&verified());
        assert_eq!(none.first, "No library folder");
        assert!(!none.waits && !none.off);

        let mut f = verified();
        f.folders = vec![LibraryStatus::Current, LibraryStatus::Current];
        let b = block(&f);
        assert!(!b.waits);
        assert_eq!(b.figure, "2");
        assert_eq!(b.first, "2 library folders");
        assert_eq!(b.second, "2 current");

        for waiting in [
            LibraryStatus::PlanOpen,
            LibraryStatus::Drift,
            LibraryStatus::Incomplete,
            LibraryStatus::Stale,
        ] {
            f.folders = vec![LibraryStatus::Current, waiting];
            let b = block(&f);
            assert!(b.waits, "{waiting:?}");
            assert_eq!(b.state, waiting.look());
        }
        f.folders = vec![LibraryStatus::Running];
        assert!(!block(&f).waits);
    }
}
