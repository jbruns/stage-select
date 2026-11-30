//! Recreating a library folder whose folder or marker is gone: the rows of its review, its line in numbers, what
//! blocks approving it until you confirm each placed game it gives up, and what approving says.

use std::collections::BTreeSet;

use stage_select_api::lifecycle::{RecreateGone, Recreation};

use crate::parts::plan_model::{self, Does};
use crate::parts::status::RecreateKind;

/// One thing a recreation does, as its review lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecreateRow {
    pub kind: RecreateKind,
    /// What it is about: a game, a file in the folder, a kept file or a build.
    pub name: String,
    /// For a game it gives up, its name, which you confirm; none for anything else.
    pub game: Option<String>,
    /// Why, in a sentence.
    pub detail: String,
}

/// The rows of `plan`'s review: each placed game it gives up, then what it forgets, then what it creates.
pub fn rows(plan: &Recreation) -> Vec<RecreateRow> {
    let mut rows = Vec::new();
    for game in &plan.abandons {
        let lost = game.files.iter().filter(|f| !f.there).count();
        rows.push(RecreateRow {
            kind: RecreateKind::GiveUp,
            name: game.game.clone(),
            game: Some(game.game.clone()),
            detail: format!(
                "It was placed here as the only copy Stage Select knew of, and {} gone from the folder. Once you \
                 give it up, it is missing from source set {}; add it to an ingest folder and plan a repair \
                 instead to keep it.",
                match lost {
                    1 => "1 of its files is".to_owned(),
                    n => format!("{n} of its files are"),
                },
                game.source_set
            ),
        });
    }
    for file in &plan.built_files {
        rows.push(RecreateRow {
            kind: RecreateKind::Forget,
            name: file.clone(),
            game: None,
            detail: "A build wrote it here, and it is gone: the next build writes it again.".into(),
        });
    }
    for kept in &plan.kept_files {
        rows.push(RecreateRow {
            kind: RecreateKind::Forget,
            name: format!("Kept file #{kept}"),
            game: None,
            detail: "It was set aside in the folder, and it is gone.".into(),
        });
    }
    for build in &plan.builds {
        rows.push(RecreateRow {
            kind: RecreateKind::Forget,
            name: format!("Build #{build}"),
            game: None,
            detail: "It stopped before it finished. Once the marker is back, what it left is cleaned up. If that \
                     can't finish, the build is given up only when nothing it left is still in the folder."
                .into(),
        });
    }
    for folder in &plan.creates {
        rows.push(RecreateRow {
            kind: RecreateKind::Create,
            name: folder.clone(),
            game: None,
            detail: "This folder is missing from the root, so it is created.".into(),
        });
    }
    rows.push(RecreateRow {
        kind: RecreateKind::Create,
        name: ".stage-select/marker".into(),
        game: None,
        detail:
            "The new marker ties the folder to this store again, so the next build can write it."
                .into(),
    });
    rows
}

/// What `plan` does, in numbers.
pub fn summary(plan: &Recreation) -> String {
    plan_model::plan_line(
        [
            (
                Does::new("creates", "folder", "folders"),
                plan.creates.len(),
            ),
            (Does::new("writes", "marker", "markers"), 1),
            (
                Does::new("forgets", "record", "records"),
                plan.built_files.len() + plan.kept_files.len() + plan.builds.len(),
            ),
            (
                Does::new("gives up", "placed game", "placed games"),
                plan.abandons.len(),
            ),
        ],
        "Changes nothing",
    )
}

/// The placed games `plan` gives up that you haven't confirmed in `confirmed`, in its order.
pub fn unconfirmed<'a>(plan: &'a Recreation, confirmed: &BTreeSet<String>) -> Vec<&'a str> {
    plan.abandons
        .iter()
        .map(|g| g.game.as_str())
        .filter(|g| !confirmed.contains(*g))
        .collect()
}

/// What Approve says it does.
pub fn approve_label(plan: &Recreation) -> String {
    match plan.abandons.len() {
        0 => "Approve and recreate the folder".into(),
        1 => "Approve, give up 1 game and recreate the folder".into(),
        n => format!("Approve, give up {n} games and recreate the folder"),
    }
}

/// What the folder page says of a folder whose folder or marker is gone.
pub fn gone_notice(gone: RecreateGone) -> &'static str {
    match gone {
        RecreateGone::Folder => {
            "The folder is gone from its root. If you deleted it, recreate it; if its share isn't mounted, mount it \
             instead."
        }
        RecreateGone::Marker => {
            "The folder's marker is gone, so nothing can be built here. If you deleted it, recreate the folder; if \
             this isn't the right mount, fix the mount instead."
        }
    }
}

/// What a finished recreation says: done, or why it failed.
pub fn outcome(plan: &Recreation) -> Option<Result<String, String>> {
    let outcome = plan.outcome.as_deref()?;
    Some(match outcome.strip_prefix("failed: ") {
        Some(why) => Err(format!("The folder was not recreated: {why}")),
        None => Ok("Recreated the folder. Plan a build to write it again.".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::lifecycle::{AbandonedFile, AbandonedGame};

    fn plan(gone: RecreateGone) -> Recreation {
        Recreation {
            id: 7,
            folder: 3,
            root: "play".into(),
            path: "3do".into(),
            gone,
            creates: match gone {
                RecreateGone::Folder => vec!["3do".into()],
                RecreateGone::Marker => vec![],
            },
            built_files: vec!["Orbit (USA).zip".into(), "Saga (USA).zip".into()],
            kept_files: vec![],
            builds: vec![12],
            abandons: vec![AbandonedGame {
                source_set: "3DO".into(),
                game: "Orbit (USA)".into(),
                files: vec![AbandonedFile {
                    path: "Orbit (USA).zip".into(),
                    there: false,
                }],
            }],
            digest: "d".into(),
            created_at: "2026-11-29T00:00:00Z".into(),
            approved_by: None,
            approved_at: None,
            finished_at: None,
            outcome: None,
        }
    }

    #[test]
    fn a_recreation_says_in_numbers_what_it_creates_forgets_and_gives_up() {
        assert_eq!(
            summary(&plan(RecreateGone::Folder)),
            "Creates 1 folder, writes 1 marker, forgets 3 records, gives up 1 placed game"
        );
        let mut marker = plan(RecreateGone::Marker);
        marker.abandons.clear();
        marker.built_files.clear();
        marker.builds.clear();
        assert_eq!(summary(&marker), "Writes 1 marker");
    }

    #[test]
    fn its_rows_lead_with_each_game_it_gives_up_and_end_with_the_marker() {
        let rows = rows(&plan(RecreateGone::Folder));
        let kinds: Vec<RecreateKind> = rows.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [
                RecreateKind::GiveUp,
                RecreateKind::Forget,
                RecreateKind::Forget,
                RecreateKind::Forget,
                RecreateKind::Create,
                RecreateKind::Create,
            ]
        );
        assert_eq!(rows[0].game.as_deref(), Some("Orbit (USA)"));
        assert_eq!(
            rows[0].detail,
            "It was placed here as the only copy Stage Select knew of, and 1 of its files is gone from the folder. \
             Once you give it up, it is missing from source set 3DO; add it to an ingest folder and plan a repair \
             instead to keep it."
        );
        assert_eq!(rows.last().unwrap().name, ".stage-select/marker");
    }

    #[test]
    fn approving_waits_until_you_confirm_each_game_it_gives_up() {
        let plan = plan(RecreateGone::Folder);
        assert_eq!(unconfirmed(&plan, &BTreeSet::new()), ["Orbit (USA)"]);
        let confirmed = BTreeSet::from(["Orbit (USA)".to_string()]);
        assert!(unconfirmed(&plan, &confirmed).is_empty());
        assert_eq!(
            approve_label(&plan),
            "Approve, give up 1 game and recreate the folder"
        );
    }

    #[test]
    fn a_finished_recreation_says_whether_the_folder_was_recreated() {
        let mut done = plan(RecreateGone::Folder);
        assert_eq!(outcome(&done), None);
        done.outcome = Some("recreated".into());
        assert_eq!(
            outcome(&done),
            Some(Ok(
                "Recreated the folder. Plan a build to write it again.".into()
            ))
        );
        done.outcome = Some("failed: no room".into());
        assert_eq!(
            outcome(&done),
            Some(Err("The folder was not recreated: no room".into()))
        );
    }
}
