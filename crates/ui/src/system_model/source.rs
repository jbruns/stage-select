//! The Source stage's block: whether the Source Set's folder can be used, and how many Entries its latest Audit read.

use super::{NO_FIGURE, StageBlock, SystemFacts, count};
use crate::parts::status::{SourceSetStatus, StageState};

/// Waits on you while the folder can't be used.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let set = &facts.summary.set;
    let entries: Option<usize> = facts
        .summary
        .latest
        .as_ref()
        .map(|a| a.findings.values().sum());
    let figure = entries.map_or(NO_FIGURE.to_string(), |n| n.to_string());
    let place = format!("{}: {}", set.root, set.path);
    if facts.summary.folder_problem.is_some() {
        return StageBlock::new(SourceSetStatus::FolderUnusable, figure)
            .facts("Its folder can't be used", place)
            .waits(true);
    }
    let first = entries.map_or("Not read yet".to_string(), |n| {
        format!("{} in the latest audit", count(n, "file", "files"))
    });
    StageBlock::new(StageState::Registered, figure).facts(first, place)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{facts, verified};
    use super::*;

    #[test]
    fn the_source_stage_waits_only_while_its_folder_cant_be_used() {
        let block = block(&verified());
        assert!(!block.waits);
        assert_eq!(block.figure, "3");
        assert_eq!(block.first, "3 files in the latest audit");
        assert_eq!(block.second, "sets: nes");
        assert_eq!(block.state.label, "Registered");
        assert_eq!(super::block(&facts()).figure, NO_FIGURE);

        let mut gone = verified();
        gone.summary.folder_problem = Some("it is gone".into());
        let block = super::block(&gone);
        assert!(block.waits);
        assert_eq!(block.state.label, "Folder unusable");
    }
}
