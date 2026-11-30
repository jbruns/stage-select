//! A Library Folder's cleanup plan, reviewed in the plan shape: every candidate the latest check and the kept files
//! offer, what the plan does with each, and the cleanup you plan again from your choices.

use std::collections::BTreeMap;

use stage_select_api::additions::NewAddition;
use stage_select_api::build::{
    BuildDetail, BuildState, CheckedFile, Cleanup, CleanupAction, DriftEntry, DriftKind,
    FileOutcome, ItemKind, KeptFile, PlanCleanup,
};

use crate::build_model::{self, cleanup_actions};
use crate::parts::plan_model::{self, Does, Picks};
use crate::parts::status::{CleanupKind, ItemOutcome};

/// What you choose for one candidate of a cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CleanupChoice {
    Leave,
    SetAside,
    Adopt,
    Acknowledge,
    AddAddition,
    Repack,
    PutBack,
    Forget,
}

impl CleanupChoice {
    pub fn label(self) -> &'static str {
        match self {
            CleanupChoice::Leave => "Leave it",
            CleanupChoice::SetAside => "Set aside",
            CleanupChoice::Adopt => "Adopt it",
            CleanupChoice::Acknowledge => "Acknowledge",
            CleanupChoice::AddAddition => "Add as addition",
            CleanupChoice::Repack => "Repack",
            CleanupChoice::PutBack => "Put back",
            CleanupChoice::Forget => "Forget it",
        }
    }

    fn of(action: CleanupAction) -> Self {
        match action {
            CleanupAction::KeepAside => CleanupChoice::SetAside,
            CleanupAction::Adopt => CleanupChoice::Adopt,
            CleanupAction::Acknowledge => CleanupChoice::Acknowledge,
            CleanupAction::AddAddition => CleanupChoice::AddAddition,
        }
    }

    fn action(self) -> Option<CleanupAction> {
        match self {
            CleanupChoice::SetAside => Some(CleanupAction::KeepAside),
            CleanupChoice::Adopt => Some(CleanupAction::Adopt),
            CleanupChoice::Acknowledge => Some(CleanupAction::Acknowledge),
            CleanupChoice::AddAddition => Some(CleanupAction::AddAddition),
            CleanupChoice::Leave
            | CleanupChoice::Repack
            | CleanupChoice::PutBack
            | CleanupChoice::Forget => None,
        }
    }
}

/// What a cleanup can be asked to do something with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Candidate {
    /// An entry Stage Select did not build, by name.
    Entry(String),
    /// A built file that is not TorrentZip, by name.
    Repack(String),
    /// A kept file, by id.
    Kept(i64),
    /// A built file missing from the folder, by name, whose record a cleanup can forget.
    Missing(String),
}

/// What the folder holds that a cleanup can change, as found when you planned: the latest check's drift and built
/// files, and the folder's kept files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub drift: Vec<DriftEntry>,
    pub files: Vec<CheckedFile>,
    pub kept: Vec<KeptFile>,
}

/// One candidate of a cleanup: what it is, what the plan shown does with it, and what you may choose instead.
#[derive(Debug, Clone, PartialEq)]
pub struct CleanupItem {
    pub key: String,
    pub candidate: Candidate,
    pub kind: CleanupKind,
    /// Its name now: in the folder, or, for a kept file, in the retention area.
    pub name: String,
    pub game: String,
    pub offers: Vec<CleanupChoice>,
    pub planned: CleanupChoice,
    /// Where the plan puts it, when it moves it: an adoption's or a put-back's name.
    pub target: Option<String>,
    pub detail: Option<String>,
}

/// Every candidate of `cleanup`, with `found`: the entries it lists, then the built files to repack, then the kept
/// files, then the built files missing from the folder, each with the choice the plan gives it. With no cleanup
/// planned yet, every entry `found` and every candidate is left as it is.
pub fn items(cleanup: Option<&Cleanup>, found: &Found) -> Vec<CleanupItem> {
    type Listed<'a> = (
        &'a str,
        DriftKind,
        Option<&'a String>,
        Option<CleanupAction>,
        Option<&'a String>,
    );
    let listed: Vec<Listed> = match cleanup {
        Some(c) => c
            .entries
            .iter()
            .map(|e| {
                (
                    e.name.as_str(),
                    e.kind,
                    e.game.as_ref(),
                    e.action,
                    e.target.as_ref(),
                )
            })
            .collect(),
        None => found
            .drift
            .iter()
            .map(|d| (d.name.as_str(), d.kind, d.game.as_ref(), None, None))
            .collect(),
    };
    let repacks_planned = cleanup.map_or(&[][..], |c| &c.repacks);
    let restores = cleanup.map_or(&[][..], |c| &c.restores);
    let entries = listed
        .into_iter()
        .map(|(name, kind, game, action, target)| {
            let drift = found.drift.iter().find(|d| d.name == name);
            let planned = action.map_or(CleanupChoice::Leave, CleanupChoice::of);
            // An entry the latest check no longer reports is offered only what's safe anywhere.
            let actions = match drift {
                Some(d) => cleanup_actions(d),
                None => vec![CleanupAction::KeepAside],
            };
            let mut offers: Vec<CleanupChoice> = std::iter::once(CleanupChoice::Leave)
                .chain(actions.into_iter().map(CleanupChoice::of))
                .collect();
            if !offers.contains(&planned) {
                offers.push(planned);
            }
            let kind = match (drift.is_some_and(|d| d.conflict), kind) {
                (true, _) => CleanupKind::Conflict,
                (_, DriftKind::Selected) => CleanupKind::NotBuilt,
                (_, DriftKind::Renamed) => CleanupKind::Renamed,
                (_, DriftKind::Unselected) => CleanupKind::Unselected,
                (_, DriftKind::Unknown) => CleanupKind::Unknown,
                (_, DriftKind::Directory) => CleanupKind::Directory,
            };
            CleanupItem {
                key: format!("entry:{name}"),
                candidate: Candidate::Entry(name.to_string()),
                kind,
                name: name.to_string(),
                game: game.cloned().unwrap_or_default(),
                offers,
                planned,
                target: (planned == CleanupChoice::Adopt)
                    .then(|| target.cloned())
                    .flatten(),
                detail: drift.and_then(|d| d.detail.clone()),
            }
        });
    let mut repackable: Vec<(String, String)> = found
        .files
        .iter()
        .filter(|f| {
            !f.torrentzip
                && matches!(
                    f.outcome,
                    FileOutcome::Unchanged | FileOutcome::Refreshed | FileOutcome::Repacked
                )
        })
        .map(|f| (f.target.clone(), f.game.clone()))
        .collect();
    for r in repacks_planned {
        if !repackable.iter().any(|(t, _)| *t == r.target) {
            repackable.push((r.target.clone(), r.game.clone()));
        }
    }
    let repacks = repackable.into_iter().map(|(target, game)| {
        let planned = if repacks_planned.iter().any(|r| r.target == target) {
            CleanupChoice::Repack
        } else {
            CleanupChoice::Leave
        };
        CleanupItem {
            key: format!("repack:{target}"),
            candidate: Candidate::Repack(target.clone()),
            kind: CleanupKind::Repack,
            name: target,
            game,
            offers: vec![CleanupChoice::Leave, CleanupChoice::Repack],
            planned,
            target: None,
            detail: None,
        }
    });
    let mut kept: Vec<&KeptFile> = found.kept.iter().collect();
    for r in restores {
        if !kept.iter().any(|k| k.id == r.kept.id) {
            kept.push(&r.kept);
        }
    }
    let kept = kept.into_iter().map(|k| {
        let restore = restores.iter().find(|r| r.kept.id == k.id);
        CleanupItem {
            key: format!("kept:{}", k.id),
            candidate: Candidate::Kept(k.id),
            kind: CleanupKind::Kept,
            name: format!("{}/{}", k.generation, k.kept_name),
            game: k.game.clone().unwrap_or_default(),
            offers: vec![CleanupChoice::Leave, CleanupChoice::PutBack],
            planned: if restore.is_some() {
                CleanupChoice::PutBack
            } else {
                CleanupChoice::Leave
            },
            target: Some(restore.map_or_else(|| k.name.clone(), |r| r.target.clone())),
            detail: None,
        }
    });
    let forgets_planned = cleanup.map_or(&[][..], |c| &c.forgets);
    let mut missing: Vec<(String, String, bool)> = found
        .files
        .iter()
        .filter(|f| f.outcome == FileOutcome::Missing)
        .map(|f| (f.target.clone(), f.game.clone(), f.placed))
        .collect();
    for target in forgets_planned {
        if !missing.iter().any(|(t, _, _)| t == target) {
            missing.push((target.clone(), String::new(), false));
        }
    }
    let missing = missing.into_iter().map(|(target, game, placed)| {
        let planned = if forgets_planned.contains(&target) {
            CleanupChoice::Forget
        } else {
            CleanupChoice::Leave
        };
        // A placed game's only copy is never forgotten here: a repair fill gets it back, or recreating the folder
        // gives it up.
        let offers = match placed {
            true => vec![CleanupChoice::Leave],
            false => vec![CleanupChoice::Leave, CleanupChoice::Forget],
        };
        CleanupItem {
            key: format!("missing:{target}"),
            candidate: Candidate::Missing(target.clone()),
            kind: CleanupKind::Missing,
            name: target,
            game,
            offers,
            planned,
            target: None,
            detail: placed.then(|| {
                "It is a placed game's only copy, so a cleanup can't forget it: add the game to an ingest folder and \
                 plan a repair, or recreate the folder to give it up."
                    .to_string()
            }),
        }
    });
    entries.chain(repacks).chain(kept).chain(missing).collect()
}

/// The cleanup to plan again: each of `items` as you `picks`ed it, and what each entry you add as an addition is
/// added as, from `additions`, by name.
pub fn request(
    items: &[CleanupItem],
    picks: &Picks<CleanupChoice>,
    additions: &BTreeMap<String, NewAddition>,
) -> PlanCleanup {
    let mut request = PlanCleanup::default();
    for item in items {
        let choice = picks.now(&item.key, item.planned);
        match (&item.candidate, choice) {
            (_, CleanupChoice::Leave) => {}
            (Candidate::Entry(name), c) => {
                if let Some(action) = c.action() {
                    request.entries.insert(name.clone(), action);
                }
                if let Some(a) = additions
                    .get(name)
                    .filter(|_| c == CleanupChoice::AddAddition)
                {
                    request.additions.insert(name.clone(), a.clone());
                }
            }
            (Candidate::Repack(target), CleanupChoice::Repack) => {
                request.repack.push(target.clone())
            }
            (Candidate::Kept(id), CleanupChoice::PutBack) => request.restore.push(*id),
            (Candidate::Missing(target), CleanupChoice::Forget) => {
                request.forget.push(target.clone())
            }
            _ => {}
        }
    }
    request
}

/// The cleanup's one-line summary in numbers.
pub fn plan_line(items: &[CleanupItem]) -> String {
    let does = |c: CleanupChoice| match c {
        CleanupChoice::SetAside => Some(Does::new("sets aside", "entry", "entries")),
        CleanupChoice::Adopt => Some(Does::new("adopts", "file", "files")),
        CleanupChoice::Acknowledge => Some(Does::new("acknowledges", "entry", "entries")),
        CleanupChoice::AddAddition => Some(Does::new("adds", "addition", "additions")),
        CleanupChoice::Repack => Some(Does::new("repacks", "file", "files")),
        CleanupChoice::PutBack => Some(Does::new("puts back", "kept file", "kept files")),
        CleanupChoice::Forget => Some(Does::new("forgets", "missing file", "missing files")),
        CleanupChoice::Leave => None,
    };
    plan_model::plan_line(
        items.iter().filter_map(|i| does(i.planned)).map(|d| (d, 1)),
        "Changes nothing",
    )
}

/// The build item a cleanup records `item`'s action as: its kind and target.
fn action(item: &CleanupItem) -> Option<(ItemKind, &str)> {
    let name = item.name.as_str();
    match (&item.candidate, item.planned) {
        (_, CleanupChoice::Leave) => None,
        (Candidate::Entry(_), CleanupChoice::SetAside | CleanupChoice::AddAddition) => {
            Some((ItemKind::KeepAside, name))
        }
        (Candidate::Entry(_), CleanupChoice::Adopt) => {
            Some((ItemKind::Adopt, item.target.as_deref().unwrap_or(name)))
        }
        (Candidate::Entry(_), CleanupChoice::Acknowledge) => Some((ItemKind::Acknowledge, name)),
        (Candidate::Repack(target), CleanupChoice::Repack) => Some((ItemKind::Repack, target)),
        (Candidate::Kept(_), CleanupChoice::PutBack) => {
            item.target.as_deref().map(|t| (ItemKind::Restore, t))
        }
        (Candidate::Missing(target), CleanupChoice::Forget) => Some((ItemKind::Remove, target)),
        _ => None,
    }
}

/// What became of `item` once its cleanup's build `detail` ran, and why when it failed: by its own build item, as a
/// cleanup carries on past an action that fails. Nothing for what it leaves, or for what it hasn't reached while it
/// runs; a finished cleanup with no item for it is uncertain, never done.
pub fn item_outcome(
    item: &CleanupItem,
    detail: &BuildDetail,
) -> Option<(ItemOutcome, Option<String>)> {
    let (kind, target) = action(item)?;
    match detail
        .items
        .iter()
        .find(|i| i.kind == kind && i.target == target)
    {
        Some(built) => Some((build_model::item_outcome(built.state), built.error.clone())),
        None if detail.build.state == BuildState::Running => None,
        None => Some((
            ItemOutcome::Uncertain,
            Some(
                "The cleanup recorded nothing for it: check the folder to see what became of it."
                    .to_string(),
            ),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stat() -> serde_json::Map<String, serde_json::Value> {
        json!({ "file": { "size": 1, "mtime_ns": 0 }, "identity": { "dev": 1, "ino": 2 } })
            .as_object()
            .unwrap()
            .clone()
    }

    fn with_stat(mut v: serde_json::Value) -> serde_json::Value {
        v.as_object_mut().unwrap().extend(stat());
        v
    }

    fn kept(id: i64, name: &str) -> serde_json::Value {
        with_stat(json!({
            "id": id, "folder": 1, "generation": 3, "name": name, "kept_name": name,
            "reason": "drift", "build": 1, "kept_at": "now",
        }))
    }

    fn drift(name: &str, kind: &str, conflict: bool) -> DriftEntry {
        serde_json::from_value(json!({
            "name": name, "kind": kind, "game": "Pong", "conflict": conflict, "hashed": true,
        }))
        .unwrap()
    }

    /// A cleanup that sets `notes.txt` aside and puts kept file 7 back, leaving the rest, found with two more
    /// entries, a built file to repack, and two kept files.
    fn planned() -> (Cleanup, Found) {
        let entry = |name: &str, kind: &str, action: Option<&str>| {
            with_stat(json!({ "name": name, "kind": kind, "action": action, "game": "Pong" }))
        };
        let cleanup = serde_json::from_value(json!({
            "build": 1, "choices": {},
            "entries": [
                entry("notes.txt", "unknown", Some("keep_aside")),
                entry("Pong (USA).zip", "selected", None),
                entry("roms", "directory", None),
            ],
            "restores": [{ "kept": kept(7, "Combat.zip"), "kind": "put_back", "target": "Combat.zip" }],
        }))
        .unwrap();
        let files = serde_json::from_value(json!([
            { "target": "Outlaw.zip", "game": "Outlaw", "outcome": "unchanged", "hashed": false,
              "torrentzip": false, "selected": true },
            { "target": "Air.zip", "game": "Air", "outcome": "unchanged", "hashed": false,
              "torrentzip": true, "selected": true },
            { "target": "Gone.zip", "game": "Gone", "outcome": "missing", "hashed": false,
              "torrentzip": false, "selected": true },
        ]))
        .unwrap();
        let found = Found {
            drift: vec![
                drift("notes.txt", "unknown", false),
                drift("Pong (USA).zip", "selected", true),
                drift("roms", "directory", false),
            ],
            files,
            kept: vec![
                serde_json::from_value(kept(7, "Combat.zip")).unwrap(),
                serde_json::from_value(kept(8, "Tank.zip")).unwrap(),
            ],
        };
        (cleanup, found)
    }

    #[test]
    fn a_cleanup_lists_every_candidate_with_its_planned_choice_and_what_it_may_take() {
        let (cleanup, found) = planned();
        let listed: Vec<_> = items(Some(&cleanup), &found)
            .into_iter()
            .map(|i| (i.key, i.kind, i.planned, i.offers))
            .collect();
        use CleanupChoice::*;
        assert_eq!(
            listed,
            [
                (
                    "entry:notes.txt".to_string(),
                    CleanupKind::Unknown,
                    SetAside,
                    vec![Leave, SetAside, AddAddition, Acknowledge]
                ),
                // In the way of a selected game: never acknowledged.
                (
                    "entry:Pong (USA).zip".to_string(),
                    CleanupKind::Conflict,
                    Leave,
                    vec![Leave, SetAside, Adopt]
                ),
                (
                    "entry:roms".to_string(),
                    CleanupKind::Directory,
                    Leave,
                    vec![Leave, SetAside, Acknowledge]
                ),
                // Only a built file that is there and isn't TorrentZip is repacked.
                (
                    "repack:Outlaw.zip".to_string(),
                    CleanupKind::Repack,
                    Leave,
                    vec![Leave, Repack]
                ),
                (
                    "kept:7".to_string(),
                    CleanupKind::Kept,
                    PutBack,
                    vec![Leave, PutBack]
                ),
                (
                    "kept:8".to_string(),
                    CleanupKind::Kept,
                    Leave,
                    vec![Leave, PutBack]
                ),
                // A built file the check found missing, whose record a cleanup can forget.
                (
                    "missing:Gone.zip".to_string(),
                    CleanupKind::Missing,
                    Leave,
                    vec![Leave, Forget]
                ),
            ]
        );
    }

    #[test]
    fn a_missing_built_file_is_forgotten_unless_it_is_a_placed_games_only_copy() {
        let (cleanup, mut found) = planned();
        let mut picks = Picks::default();
        picks.pick("missing:Gone.zip", CleanupChoice::Forget);
        let listed = items(Some(&cleanup), &found);
        let asked = request(&listed, &picks, &BTreeMap::new());
        assert_eq!(asked.forget, ["Gone.zip"]);

        // Planned, it is shown forgotten and counted.
        let forgetting = Cleanup {
            forgets: vec!["Gone.zip".to_string()],
            entries: Vec::new(),
            restores: Vec::new(),
            ..cleanup.clone()
        };
        let planned = items(Some(&forgetting), &found);
        assert_eq!(planned.last().unwrap().planned, CleanupChoice::Forget);
        assert_eq!(plan_line(&planned), "Forgets 1 missing file");

        // A placed game's only copy is left to a repair fill or to recreating the folder.
        found.files[2].placed = true;
        let placed = items(Some(&cleanup), &found);
        let gone = placed.last().unwrap();
        assert_eq!(gone.offers, [CleanupChoice::Leave]);
        assert!(gone.detail.as_deref().unwrap().contains("plan a repair"));
    }

    #[test]
    fn planning_again_asks_for_every_choice_as_you_left_it() {
        let (cleanup, found) = planned();
        let listed = items(Some(&cleanup), &found);
        let mut picks = Picks::default();
        let outcome = picks.set(
            listed
                .iter()
                .map(|i| (i.key.as_str(), i.planned, i.offers.as_slice())),
            CleanupChoice::SetAside,
        );
        assert_eq!(outcome.changed, 2, "{outcome:?}");
        picks.pick("entry:notes.txt", CleanupChoice::AddAddition);
        picks.pick("repack:Outlaw.zip", CleanupChoice::Repack);
        picks.pick("kept:7", CleanupChoice::Leave);
        let addition = NewAddition {
            system: "No-Intro/Atari - 2600".into(),
            name: "notes".into(),
            parent: None,
        };
        let added = BTreeMap::from([("notes.txt".to_string(), addition.clone())]);

        let asked = request(&listed, &picks, &added);

        assert_eq!(
            asked,
            PlanCleanup {
                entries: BTreeMap::from([
                    ("notes.txt".to_string(), CleanupAction::AddAddition),
                    ("Pong (USA).zip".to_string(), CleanupAction::KeepAside),
                    ("roms".to_string(), CleanupAction::KeepAside),
                ]),
                restore: Vec::new(),
                repack: vec!["Outlaw.zip".to_string()],
                forget: Vec::new(),
                additions: BTreeMap::from([("notes.txt".to_string(), addition)]),
            }
        );
        // Unpicked, the plan is asked for again as it is.
        let again = request(&listed, &Picks::default(), &added);
        assert_eq!(
            again,
            PlanCleanup {
                entries: BTreeMap::from([("notes.txt".to_string(), CleanupAction::KeepAside)]),
                restore: vec![7],
                ..PlanCleanup::default()
            }
        );
    }

    #[test]
    fn the_summary_line_counts_what_the_cleanup_does() {
        let (cleanup, found) = planned();
        assert_eq!(
            plan_line(&items(Some(&cleanup), &found)),
            "Sets aside 1 entry, puts back 1 kept file"
        );
        let nothing = Cleanup {
            restores: Vec::new(),
            entries: Vec::new(),
            ..cleanup
        };
        assert_eq!(
            plan_line(&items(Some(&nothing), &Found::default())),
            "Changes nothing"
        );
    }

    #[test]
    fn each_candidate_a_cleanup_changes_takes_the_outcome_of_its_own_build_item() {
        let (cleanup, found) = planned();
        let mut listed = items(Some(&cleanup), &found);
        listed[2].planned = CleanupChoice::Acknowledge;
        listed[3].planned = CleanupChoice::Repack;
        let detail = |state: &str, items: serde_json::Value| -> BuildDetail {
            serde_json::from_value(json!({
                "build": {
                    "id": 1, "folder": 1, "plan": 1, "job": 1, "state": state, "generation": 2,
                    "selection": 1, "audit": 1, "dat_revision": "r", "started_at": "now", "finished_at": null,
                    "applied": 0, "failed": 0, "pending": 0, "uncertain": 0,
                    "planned": serde_json::to_value(stage_select_api::build::PlanSummary::default()).unwrap(),
                },
                "items": items,
            }))
            .unwrap()
        };
        let item = |target: &str, kind: &str, state: &str, error: Option<&str>| json!({ "target": target, "game": "", "kind": kind, "state": state, "error": error });
        let outcomes =
            |d: &BuildDetail| -> Vec<_> { listed.iter().map(|i| item_outcome(i, d)).collect() };
        let done = Some((ItemOutcome::Done, None));
        let refused = "it changed since you planned the cleanup";

        // A cleanup carries on past an action that fails and still succeeds: each row says how its own action went.
        let succeeded = detail(
            "succeeded",
            json!([
                item("notes.txt", "keep_aside", "applied", None),
                // Another action on the same name doesn't stand for this one.
                item("roms", "keep_aside", "applied", None),
                item("roms", "acknowledge", "failed", Some(refused)),
                item("Outlaw.zip", "repack", "applied", None),
                item("Combat.zip", "restore", "failed", Some(refused)),
            ]),
        );
        assert_eq!(
            outcomes(&succeeded),
            [
                done.clone(),
                None,
                Some((ItemOutcome::Failed, Some(refused.to_string()))),
                done,
                Some((ItemOutcome::Failed, Some(refused.to_string()))),
                None,
                None,
            ]
        );

        // What a finished cleanup has no item for is never taken as done.
        let unrecorded = detail(
            "succeeded",
            json!([item("Outlaw.zip", "repack", "applied", None)]),
        );
        let unsure = |o: &Option<(ItemOutcome, Option<String>)>| o.as_ref().map(|(o, _)| *o);
        assert_eq!(
            outcomes(&unrecorded).iter().map(unsure).collect::<Vec<_>>(),
            [
                Some(ItemOutcome::Uncertain),
                None,
                Some(ItemOutcome::Uncertain),
                Some(ItemOutcome::Done),
                Some(ItemOutcome::Uncertain),
                None,
                None,
            ]
        );

        // An interrupted cleanup keeps what it finished.
        let interrupted = detail(
            "interrupted",
            json!([
                item("notes.txt", "keep_aside", "applied", None),
                item("roms", "acknowledge", "pending", None),
            ]),
        );
        assert_eq!(
            outcomes(&interrupted)
                .iter()
                .map(unsure)
                .collect::<Vec<_>>(),
            [
                Some(ItemOutcome::Done),
                None,
                Some(ItemOutcome::NotDone),
                Some(ItemOutcome::Uncertain),
                Some(ItemOutcome::Uncertain),
                None,
                None,
            ]
        );

        // While it runs, what has no item yet has no outcome yet.
        let running = detail(
            "running",
            json!([item("notes.txt", "keep_aside", "applied", None)]),
        );
        assert_eq!(
            outcomes(&running).iter().map(unsure).collect::<Vec<_>>(),
            [Some(ItemOutcome::Done), None, None, None, None, None, None]
        );
    }

    #[test]
    fn a_cleanup_not_yet_planned_lists_everything_found_left_as_it_is_and_asks_for_nothing() {
        let (_, found) = planned();
        let draft = items(None, &found);
        use CleanupChoice::*;
        assert_eq!(
            draft
                .iter()
                .map(|i| (i.key.as_str(), i.planned, i.offers.clone()))
                .collect::<Vec<_>>(),
            [
                (
                    "entry:notes.txt",
                    Leave,
                    vec![Leave, SetAside, AddAddition, Acknowledge]
                ),
                ("entry:Pong (USA).zip", Leave, vec![Leave, SetAside, Adopt]),
                ("entry:roms", Leave, vec![Leave, SetAside, Acknowledge]),
                ("repack:Outlaw.zip", Leave, vec![Leave, Repack]),
                ("kept:7", Leave, vec![Leave, PutBack]),
                ("kept:8", Leave, vec![Leave, PutBack]),
                ("missing:Gone.zip", Leave, vec![Leave, Forget]),
            ]
        );
        assert_eq!(draft[0].game, "Pong");
        assert_eq!(plan_line(&draft), "Changes nothing");
        assert!(request(&draft, &Picks::default(), &BTreeMap::new()).is_empty());
        let mut picks = Picks::default();
        picks.pick("entry:roms", Acknowledge);
        assert_eq!(
            request(&draft, &picks, &BTreeMap::new()).entries,
            BTreeMap::from([("roms".to_string(), CleanupAction::Acknowledge)])
        );
    }
}
