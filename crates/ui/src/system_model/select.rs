//! The Select stage: which Selection it shows, and its block.
//!
//! A Selection Profile is bound to a Library Folder, so the system has one current Selection per profile its folders
//! use: the latest made with that profile, a preview included, since resolving makes one before any folder builds it.
//! The stage shows one at a time, picked by profile in the URL's `profile`.

use stage_select_api::SelectionRecord;

use super::{NO_FIGURE, StageBlock, SystemFacts, count};
use crate::parts::status::StageState;

/// The URL key of the profile whose Selection the stage shows.
pub const PROFILE_KEY: &str = "profile";

/// The profiles the system's Library Folders use, in name order, each once.
pub fn folder_profiles(facts: &SystemFacts) -> Vec<String> {
    let mut profiles: Vec<String> = facts
        .summary
        .library_folders
        .iter()
        .map(|f| f.profile.clone())
        .collect();
    profiles.sort();
    profiles.dedup();
    profiles
}

/// The current Selection of `profile` among the source set's `selections`: the latest made with it.
pub fn current<'a>(
    selections: &'a [SelectionRecord],
    profile: &str,
) -> Option<&'a SelectionRecord> {
    selections
        .iter()
        .filter(|s| s.profile.name == profile)
        .max_by_key(|s| s.id)
}

/// The profile the stage shows: the one `wanted` names when a folder uses it, else the first.
pub fn picked<'a>(profiles: &'a [String], wanted: Option<&str>) -> Option<&'a str> {
    wanted
        .and_then(|w| profiles.iter().find(|p| *p == w))
        .or_else(|| profiles.first())
        .map(String::as_str)
}

/// One profile a folder uses, as the picker offers it: its current Selection's id and unresolved Game Groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileChoice {
    pub name: String,
    /// Its current Selection, when one is made.
    pub selection: Option<i64>,
    pub unresolved: usize,
}

/// What the stage shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// No Library Folder, so no Selection: make one, or preview a profile.
    NoFolder,
    /// A folder uses `profile`, but no Selection is made with it yet.
    NoSelection { profile: String },
    /// The current Selection of the profile picked.
    Selection(Box<SelectionRecord>),
}

/// What the stage shows, by identity: a reload that leaves it the same keeps the list, its open row and checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShownKey {
    NoFolder,
    NoSelection(String),
    Selection(i64),
}

impl Shown {
    pub fn key(&self) -> ShownKey {
        match self {
            Shown::NoFolder => ShownKey::NoFolder,
            Shown::NoSelection { profile } => ShownKey::NoSelection(profile.clone()),
            Shown::Selection(s) => ShownKey::Selection(s.id),
        }
    }
}

impl Shown {
    /// The profile shown, and the link that edits it: scoped to the System a Profile files its settings and choices
    /// under, the shown Selection's (the name the engine derives from the DAT header, not the DAT's name), or
    /// unscoped where no Selection says it.
    pub fn profile_link(&self) -> Option<(String, String)> {
        match self {
            Shown::NoFolder => None,
            Shown::NoSelection { profile } => Some((
                profile.clone(),
                crate::profiles_model::scoped_profile_href(profile, None),
            )),
            Shown::Selection(s) => Some((
                s.profile.name.clone(),
                crate::profiles_model::scoped_profile_href(&s.profile.name, Some(&s.system)),
            )),
        }
    }
}

/// The profiles the picker offers, and what the stage shows for the profile `wanted`.
pub fn shown(facts: &SystemFacts, wanted: Option<&str>) -> (Vec<ProfileChoice>, Shown) {
    let profiles = folder_profiles(facts);
    let choices = profiles
        .iter()
        .map(|name| {
            let selection = current(&facts.selections, name);
            ProfileChoice {
                name: name.clone(),
                selection: selection.map(|s| s.id),
                unresolved: selection.map_or(0, |s| s.summary.unresolved),
            }
        })
        .collect();
    let shown = match picked(&profiles, wanted) {
        None => Shown::NoFolder,
        Some(profile) => match current(&facts.selections, profile) {
            Some(s) => Shown::Selection(Box::new(s.clone())),
            None => Shown::NoSelection {
                profile: profile.to_string(),
            },
        },
    };
    (choices, shown)
}

/// The link the picker gives the profile `name`: none for the first, which the stage shows without one.
pub fn profile_tab<'a>(choices: &[ProfileChoice], name: &'a str) -> Option<&'a str> {
    (choices.first().map(|c| c.name.as_str()) != Some(name)).then_some(name)
}

/// What a draft of staged choices was staged on: a Selection, the profile version it was made with, and its DAT
/// revision. Choices staged on one apply unchanged to another of the same version and revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftOn {
    pub selection: i64,
    pub version: u32,
    pub revision: String,
}

impl DraftOn {
    pub fn of(record: &SelectionRecord) -> Self {
        DraftOn {
            selection: record.id,
            version: record.profile.version,
            revision: record.dat_revision_sha256.clone(),
        }
    }

    /// Whether choices staged on this apply unchanged to `other`.
    pub fn same_ground(&self, other: &DraftOn) -> bool {
        self.version == other.version && self.revision == other.revision
    }
}

/// What becomes of a profile's draft when the Selection `shown` loads, given what it was staged `on`, how many
/// changes it holds that aren't saved (`unsaved`), and how many of those the loaded version lacks (`lost`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reseed {
    /// Start from the shown Selection: nothing is staged, or its version already holds what was, as once saved.
    Seed,
    /// Keep it, editable: it was staged on the same version and DAT revision.
    Keep,
    /// Keep it, read-only: it was staged on another version or DAT revision, so saving it here would be refused or
    /// wrong. You stage it on the shown Selection, or discard it: it is never dropped.
    Hold,
}

pub fn reseed(on: Option<&DraftOn>, unsaved: usize, lost: usize, shown: &DraftOn) -> Reseed {
    match on {
        None => Reseed::Seed,
        Some(_) if unsaved == 0 => Reseed::Seed,
        Some(on) if on.same_ground(shown) => Reseed::Keep,
        Some(_) if lost == 0 => Reseed::Seed,
        Some(_) => Reseed::Hold,
    }
}

/// The notice over a draft held because it was staged `on` another version or DAT revision than the `shown`
/// Selection's.
pub fn held_notice(on: &DraftOn, shown: &DraftOn, changes: usize) -> String {
    let what = if changes == 1 {
        "change is"
    } else {
        "changes are"
    };
    let ground = if on.version != shown.version {
        format!(
            "version {} of this profile, and this selection is of version {}",
            on.version, shown.version
        )
    } else {
        format!(
            "selection #{}, of another DAT revision than this one",
            on.selection
        )
    };
    format!(
        "Your {changes} {what} staged on {ground}. Stage them on this selection to save them, or discard them."
    )
}

/// The picker's link to the profile `profile` (`None` for the first) from the page at `path` with the query
/// `pairs`: as the page's second row of tabs, and without the checked game groups, which belong to the Selection
/// shown before.
pub fn profile_href<'a>(
    path: &str,
    pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    profile: Option<&str>,
) -> String {
    let kept = pairs
        .into_iter()
        .filter(|(k, _)| !matches!(*k, "sel" | "all"));
    crate::parts::tabs::keyed_tab_href(path, kept, PROFILE_KEY, profile)
}

/// The Games an export of the checked game groups lists: those each keeps, each once, in order.
pub fn export_games<'a>(kept: impl IntoIterator<Item = &'a [String]>) -> Vec<String> {
    let mut games: Vec<String> = Vec::new();
    for title in kept.into_iter().flatten() {
        if !games.contains(title) {
            games.push(title.clone());
        }
    }
    games
}

/// Why the checked game groups can't be exported: an export lists what the latest audit says you have, so it needs
/// an audit of the Selection's DAT revision, and a game to list.
pub fn export_refusal(
    latest_audit_revision: Option<&str>,
    selection_revision: &str,
    keeps_a_game: bool,
) -> Option<&'static str> {
    match latest_audit_revision {
        None => Some("No audit says what you have: audit this system first"),
        Some(revision) if revision != selection_revision => {
            Some("The latest audit is of another DAT revision than this selection")
        }
        _ if !keeps_a_game => Some("The game groups you checked keep no game"),
        _ => None,
    }
}

/// Waits on you while the current Selection of a profile a Library Folder uses leaves a Game Group unresolved. Off
/// without a Library Folder, as there is no Selection then; a preview needs neither a folder nor an audit.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let (choices, _) = shown(facts, None);
    if choices.is_empty() {
        return StageBlock::new(StageState::NoFolder, NO_FIGURE)
            .facts("No library folder", "Preview a profile meanwhile")
            .off(true);
    }
    let unresolved: usize = choices.iter().map(|c| c.unresolved).sum();
    let made: Vec<&SelectionRecord> = choices
        .iter()
        .filter_map(|c| current(&facts.selections, &c.name))
        .collect();
    let state = if unresolved > 0 {
        StageState::Unresolved
    } else if made.len() < choices.len() {
        StageState::NoSelection
    } else {
        StageState::Selected
    };
    let block = match (choices.as_slice(), made.as_slice()) {
        ([choice], []) => StageBlock::new(state, NO_FIGURE)
            .facts("No selection yet", format!("Profile {}", choice.name)),
        ([_], [selection]) => {
            let summary = &selection.summary;
            StageBlock::new(state, summary.kept.to_string()).facts(
                format!(
                    "Keeps {} of {}",
                    summary.kept,
                    count(summary.groups, "game group", "game groups")
                ),
                format!(
                    "{} v{}, {} unresolved",
                    selection.profile.name, selection.profile.version, summary.unresolved
                ),
            )
        }
        _ => StageBlock::new(state, choices.len().to_string()).facts(
            count(choices.len(), "profile", "profiles"),
            format!(
                "{} made, {} unresolved",
                count(made.len(), "selection", "selections"),
                unresolved
            ),
        ),
    };
    block.waits(unresolved > 0)
}

#[cfg(test)]
mod tests {
    use stage_select_api::{BoundFolder, SelectionRecord};

    use super::super::tests::{facts, verified};
    use super::*;

    pub(crate) fn selection_of(id: i64, profile: &str, unresolved: usize) -> SelectionRecord {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "source_set": "NES",
            "dat_revision_sha256": "abc",
            "dat_revision_version": "20260101",
            "profile": { "name": profile, "version": 1 },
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

    fn folder(id: i64, profile: &str) -> BoundFolder {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "root": "play",
            "path": format!("nes-{id}"),
            "profile": profile,
            "status": "current",
        }))
        .unwrap()
    }

    fn with_folders(profiles: &[&str]) -> SystemFacts {
        let mut f = verified();
        f.summary.library_folders = profiles
            .iter()
            .enumerate()
            .map(|(i, p)| folder(i as i64 + 1, p))
            .collect();
        f
    }

    #[test]
    fn each_profile_a_folder_uses_shows_its_latest_selection() {
        let selections = vec![
            selection_of(1, "Everyday", 0),
            selection_of(4, "Handheld", 0),
            selection_of(3, "Everyday", 2),
            selection_of(2, "Handheld", 1),
        ];
        assert_eq!(current(&selections, "Everyday").map(|s| s.id), Some(3));
        assert_eq!(current(&selections, "Handheld").map(|s| s.id), Some(4));
        assert_eq!(current(&selections, "Other"), None);

        let mut f = with_folders(&["Handheld", "Everyday", "Everyday"]);
        f.selections = selections;
        assert_eq!(folder_profiles(&f), ["Everyday", "Handheld"]);
        let (choices, shown) = shown(&f, None);
        assert_eq!(
            choices,
            [
                ProfileChoice {
                    name: "Everyday".into(),
                    selection: Some(3),
                    unresolved: 2
                },
                ProfileChoice {
                    name: "Handheld".into(),
                    selection: Some(4),
                    unresolved: 0
                },
            ]
        );
        assert!(matches!(shown, Shown::Selection(s) if s.id == 3));
    }

    #[test]
    fn the_profile_in_the_url_picks_the_selection_shown() {
        let profiles = vec!["Everyday".to_string(), "Handheld".to_string()];
        assert_eq!(picked(&profiles, Some("Handheld")), Some("Handheld"));
        assert_eq!(picked(&profiles, None), Some("Everyday"));
        // A profile no folder here uses falls back to the first.
        assert_eq!(picked(&profiles, Some("Gone")), Some("Everyday"));
        assert_eq!(picked(&[], Some("Everyday")), None);

        let mut f = with_folders(&["Everyday", "Handheld"]);
        f.selections = vec![
            selection_of(1, "Everyday", 0),
            selection_of(2, "Handheld", 0),
        ];
        let (choices, shown) = shown(&f, Some("Handheld"));
        assert!(matches!(shown, Shown::Selection(s) if s.id == 2));
        // The first profile's link names none, so the stage's own link opens on it.
        assert_eq!(profile_tab(&choices, "Everyday"), None);
        assert_eq!(profile_tab(&choices, "Handheld"), Some("Handheld"));
    }

    #[test]
    fn without_a_library_folder_there_is_no_selection_to_show() {
        let mut f = verified();
        // A preview is a selection too, but no folder makes it current.
        f.selections = vec![selection_of(1, "Everyday", 3)];
        assert_eq!(shown(&f, Some("Everyday")), (vec![], Shown::NoFolder));
        let b = block(&f);
        assert!(b.off && !b.waits);
        assert_eq!(b.first, "No library folder");

        let f = with_folders(&["Everyday"]);
        assert_eq!(
            shown(&f, None).1,
            Shown::NoSelection {
                profile: "Everyday".into()
            }
        );
        let b = block(&f);
        assert!(!b.off && !b.waits);
        assert_eq!(b.state.label, "No selection");
        assert_eq!(b.second, "Profile Everyday");
    }

    #[test]
    fn the_select_stage_waits_while_a_current_selection_leaves_a_game_group_unresolved() {
        assert!(block(&facts()).off);

        let mut f = with_folders(&["Everyday"]);
        f.selections = vec![selection_of(1, "Everyday", 0)];
        let b = block(&f);
        assert!(!b.waits);
        assert_eq!(b.figure, "7");
        assert_eq!(b.first, "Keeps 7 of 8 game groups");
        assert_eq!(b.second, "Everyday v1, 0 unresolved");

        f.selections.push(selection_of(2, "Everyday", 2));
        let b = block(&f);
        assert!(b.waits);
        assert_eq!(b.state.label, "Unresolved");

        // An older selection's unresolved groups don't count once a newer one resolves them.
        f.selections.push(selection_of(3, "Everyday", 0));
        assert!(!block(&f).waits);

        // Nor does a preview of a profile no folder uses.
        f.selections.push(selection_of(4, "Preview", 5));
        assert!(!block(&f).waits);

        // Any profile a folder uses counts.
        let mut two = with_folders(&["Everyday", "Handheld"]);
        two.selections = vec![
            selection_of(1, "Everyday", 0),
            selection_of(2, "Handheld", 1),
        ];
        let b = block(&two);
        assert!(b.waits);
        assert_eq!(b.figure, "2");
        assert_eq!(b.first, "2 profiles");
        assert_eq!(b.second, "2 selections made, 1 unresolved");
    }

    fn on(selection: i64, version: u32, revision: &str) -> DraftOn {
        DraftOn {
            selection,
            version,
            revision: revision.into(),
        }
    }

    #[test]
    fn a_draft_follows_a_new_selection_only_when_none_of_it_would_be_lost_or_misapplied() {
        let shown = on(5, 3, "a");
        assert_eq!(reseed(None, 0, 0, &shown), Reseed::Seed);
        // Nothing unsaved: start from what is shown, whatever it was staged on.
        assert_eq!(reseed(Some(&on(2, 2, "b")), 0, 4, &shown), Reseed::Seed);
        // Another selection of the same version and revision, such as a preview: the choices apply unchanged.
        assert_eq!(reseed(Some(&on(4, 3, "a")), 2, 2, &shown), Reseed::Keep);
        // Saved as version 3: what was staged on 2 is what 3 holds.
        assert_eq!(reseed(Some(&on(4, 2, "a")), 2, 0, &shown), Reseed::Seed);
        // Another version arrived meanwhile: held.
        assert_eq!(reseed(Some(&on(4, 2, "a")), 2, 2, &shown), Reseed::Hold);
        // Staged on DAT revision b, shown on a: held, never saved against a.
        assert_eq!(reseed(Some(&on(4, 3, "b")), 1, 1, &shown), Reseed::Hold);
    }

    #[test]
    fn a_held_draft_says_what_it_was_staged_on_and_how_to_go_on() {
        assert_eq!(
            held_notice(&on(4, 2, "a"), &on(5, 3, "a"), 1),
            "Your 1 change is staged on version 2 of this profile, and this selection is of version 3. Stage them \
             on this selection to save them, or discard them."
        );
        assert_eq!(
            held_notice(&on(4, 3, "b"), &on(5, 3, "a"), 2),
            "Your 2 changes are staged on selection #4, of another DAT revision than this one. Stage them on this \
             selection to save them, or discard them."
        );
    }

    #[test]
    fn editing_the_profile_opens_the_system_it_files_choices_under_not_the_dat() {
        let mut f = with_folders(&["Everyday"]);
        // The source set's DAT is "No-Intro/Nintendo - Game Boy"; the profile keys its settings by the header's name.
        f.summary.set.dat = "No-Intro/Nintendo - Game Boy".into();
        let mut record = selection_of(1, "Everyday", 0);
        record.system = "Nintendo - Game Boy (No-Intro)".into();
        f.selections = vec![record];
        let (_, shown) = shown(&f, None);
        assert_eq!(
            shown.profile_link(),
            Some((
                "Everyday".to_string(),
                crate::profiles_model::scoped_profile_href(
                    "Everyday",
                    Some("Nintendo - Game Boy (No-Intro)")
                )
            ))
        );
        assert_eq!(
            shown.profile_link().unwrap().1,
            "/profiles/Everyday?system=Nintendo%20-%20Game%20Boy%20%28No-Intro%29"
        );
        // No selection says which system: the link is unscoped.
        let (_, none) = super::shown(&with_folders(&["Everyday"]), None);
        assert_eq!(
            none.profile_link(),
            Some((
                "Everyday".to_string(),
                crate::profiles_model::scoped_profile_href("Everyday", None)
            ))
        );
        assert_eq!(Shown::NoFolder.profile_link(), None);
    }

    #[test]
    fn the_picker_leaves_the_checked_game_groups_behind() {
        let pairs = [
            ("profile", "Everyday"),
            ("sel", "pong"),
            ("all", "1"),
            ("q", "po"),
            ("selections-q", "x"),
        ];
        assert_eq!(
            profile_href("/systems/NES/select", pairs, Some("Handheld")),
            "/systems/NES/select?q=po&profile=Handheld"
        );
        assert_eq!(
            profile_href("/systems/NES/select", pairs, None),
            "/systems/NES/select?q=po"
        );
    }

    #[test]
    fn an_export_lists_the_games_the_checked_groups_keep_from_an_audit_of_their_revision() {
        let a = vec!["Saga (Disc 1)".to_string(), "Saga (Disc 2)".to_string()];
        let b: Vec<String> = vec![];
        let c = vec!["Pong (USA)".to_string(), "Saga (Disc 1)".to_string()];
        assert_eq!(
            export_games([a.as_slice(), b.as_slice(), c.as_slice()]),
            ["Saga (Disc 1)", "Saga (Disc 2)", "Pong (USA)"]
        );
        assert_eq!(export_refusal(Some("abc"), "abc", true), None);
        assert_eq!(
            export_refusal(None, "abc", true),
            Some("No audit says what you have: audit this system first")
        );
        assert_eq!(
            export_refusal(Some("def"), "abc", true),
            Some("The latest audit is of another DAT revision than this selection")
        );
        assert_eq!(
            export_refusal(Some("abc"), "abc", false),
            Some("The game groups you checked keep no game")
        );
    }
}
