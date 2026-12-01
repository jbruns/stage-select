//! The Select stage's block: the latest Selection, and its unresolved Game Groups.

use super::{NO_FIGURE, StageBlock, SystemFacts, count};
use crate::parts::status::StageState;

/// Waits on you while the latest Selection leaves a Game Group unresolved. Off until there is an audit to select from.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let Some(selection) = &facts.selection else {
        return StageBlock::new(StageState::NoSelection, NO_FIGURE)
            .facts("No selection yet", "Preview one from its profile")
            .off(!facts.audited());
    };
    let summary = &selection.summary;
    let state = if summary.unresolved > 0 {
        StageState::Unresolved
    } else {
        StageState::Selected
    };
    StageBlock::new(state, summary.kept.to_string())
        .facts(
            format!(
                "Keeps {} of {}",
                summary.kept,
                count(summary.groups, "game group", "game groups")
            ),
            format!(
                "Selection #{}, {} unresolved",
                selection.id, summary.unresolved
            ),
        )
        .waits(summary.unresolved > 0)
}

#[cfg(test)]
mod tests {
    use stage_select_api::SelectionRecord;

    use super::super::tests::{facts, verified};
    use super::*;

    pub(crate) fn selection(unresolved: usize) -> SelectionRecord {
        serde_json::from_value(serde_json::json!({
            "id": 2,
            "source_set": "NES",
            "dat_revision_sha256": "abc",
            "dat_revision_version": "20260101",
            "profile": { "name": "Everyday", "version": 1 },
            "latest_profile_version": 1,
            "job": null,
            "system": "Nintendo - NES",
            "system_settings": false,
            "pins": {},
            "summary": { "groups": 8, "kept": 7, "clones": 0, "left_out": 1, "unresolved": unresolved },
            "created_at": "2026-11-30T03:50:00Z",
            "pruned": false,
            "library_folders": [],
        }))
        .unwrap()
    }

    #[test]
    fn the_select_stage_waits_while_a_game_group_is_unresolved() {
        assert!(block(&facts()).off);
        assert!(!block(&verified()).off);

        let mut f = verified();
        f.selection = Some(selection(0));
        let b = block(&f);
        assert!(!b.waits);
        assert_eq!(b.figure, "7");
        assert_eq!(b.first, "Keeps 7 of 8 game groups");

        f.selection = Some(selection(2));
        let b = block(&f);
        assert!(b.waits);
        assert_eq!(b.state.label, "Unresolved");
    }
}
