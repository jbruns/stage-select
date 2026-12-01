//! The settings column's own logic: who else a Storage Policy override reaches, and the Library Folders built from the
//! Source Set with their Selection Profiles.

use stage_select_api::build::LibraryFolder;
use stage_select_api::{ProfileRecord, SourceSetRecord};

/// The other Source Sets bound to `dat` than `this`, by name: a Storage Policy override of the System reaches them
/// too.
pub fn others_of_dat<'a>(this: &str, dat: &str, sets: &'a [SourceSetRecord]) -> Vec<&'a str> {
    let mut others: Vec<&str> = sets
        .iter()
        .filter(|s| s.dat == dat && s.name != this)
        .map(|s| s.name.as_str())
        .collect();
    others.sort_unstable();
    others
}

/// Who an override reaches: every Source Set of this DAT, naming the others.
pub fn reach_line(others: &[String]) -> String {
    const ALL: &str = "Your changes here apply to every source set of this DAT";
    match others {
        [] => format!("{ALL}; it has no other now."),
        [one] => format!("{ALL}, so to {one} too."),
        [rest @ .., last] => format!("{ALL}, so to {} and {last} too.", rest.join(", ")),
    }
}

/// A Library Folder built from the Source Set, with its Selection Profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderProfile {
    pub id: i64,
    /// Where it is, as "root: path".
    pub place: String,
    pub profile: String,
    /// Whether the profile's latest version builds this System's additions; `None` before its first save, or when
    /// the profile is gone.
    pub additions: Option<bool>,
    /// How many Library Folders use the profile, this one among them.
    pub uses: usize,
}

/// The Library Folders built from Source Set `set`, of System `system`, each with its profile.
pub fn folder_profiles(
    folders: &[LibraryFolder],
    profiles: &[ProfileRecord],
    set: &str,
    system: &str,
) -> Vec<FolderProfile> {
    folders
        .iter()
        .filter(|f| f.source_set == set)
        .map(|f| {
            let profile = profiles.iter().find(|p| p.name == f.profile);
            FolderProfile {
                id: f.id,
                place: format!("{}: {}", f.root, f.path),
                profile: f.profile.clone(),
                additions: profile
                    .and_then(|p| p.latest.as_ref())
                    .map(|v| v.profile.systems.get(system).is_some_and(|s| s.additions)),
                uses: profile.map_or(1, |p| p.library_folders.len().max(1)),
            }
        })
        .collect()
}

/// Whether a profile builds this System's additions, as the column says it.
pub fn additions_line(additions: Option<bool>) -> &'static str {
    match additions {
        Some(true) => "On for this system",
        Some(false) => "Off for this system",
        None => "Not saved yet",
    }
}

/// What saving a profile in its editor reaches.
pub fn uses_line(profile: &str, uses: usize) -> String {
    let now = if uses > 1 {
        format!("{uses} now")
    } else {
        "only this one now".to_string()
    };
    format!("Saving {profile} changes every library folder that uses it: {now}.")
}

/// The profiles a Library Folder bound to `current` can be bound to: every saved one not retired, and `current`
/// even if it is.
pub fn profile_choices(profiles: &[ProfileRecord], current: &str) -> Vec<String> {
    profiles
        .iter()
        .filter(|p| p.latest.is_some() && (p.retired_at.is_none() || p.name == current))
        .map(|p| p.name.clone())
        .collect()
}

/// The rare and destructive actions, last in the column: each is reviewed before it happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rare {
    ChangeDat,
    SetAside,
    Unregister,
}

impl Rare {
    pub const ALL: [Rare; 3] = [Rare::ChangeDat, Rare::SetAside, Rare::Unregister];

    /// The action's name, a verb; its button adds "…", as it opens a review.
    pub fn label(self) -> &'static str {
        match self {
            Rare::ChangeDat => "Change DAT",
            Rare::SetAside => "Set aside",
            Rare::Unregister => "Unregister",
        }
    }

    /// How it is reviewed before it happens.
    pub fn review(self) -> &'static str {
        match self {
            Rare::ChangeDat => "Binds it to another DAT. You see what it would change first.",
            Rare::SetAside => {
                "Keeps every file aside, then unregisters it. You review its plan before anything moves."
            }
            Rare::Unregister => {
                "Stops managing it, leaving its files where they are. You see what holds it first."
            }
        }
    }
}

/// Where setting Source Set `name` aside is reviewed: its plan, on the Repair stage.
pub fn set_aside_href(name: &str, plan: i64) -> String {
    format!(
        "{}?plan={plan}",
        super::stage_href(name, super::Stage::Repair)
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use stage_select_api::build::LibraryFolder;
    use stage_select_api::{ProfileRecord, SourceSetRecord};

    use super::*;

    fn set(name: &str, dat: &str) -> SourceSetRecord {
        SourceSetRecord {
            dat: dat.into(),
            name: name.into(),
            ..super::super::tests::set()
        }
    }

    const GB: &str = "No-Intro/Nintendo - Game Boy";

    /// The override is per System: it names the other Source Sets of the DAT it reaches, and says when there are
    /// none.
    #[test]
    fn an_override_names_the_other_source_sets_of_its_dat() {
        let sets = [
            set("Game Boy", GB),
            set("NES", "No-Intro/Nintendo - NES"),
            set("Game Boy (spare)", GB),
            set("Game Boy (hacks)", GB),
        ];
        assert_eq!(
            others_of_dat("Game Boy", GB, &sets),
            ["Game Boy (hacks)", "Game Boy (spare)"]
        );
        assert_eq!(
            reach_line(&["Game Boy (spare)".to_string()]),
            "Your changes here apply to every source set of this DAT, so to Game Boy (spare) too."
        );
        assert_eq!(
            reach_line(&["A".to_string(), "B".to_string(), "C".to_string()]),
            "Your changes here apply to every source set of this DAT, so to A, B and C too."
        );
        assert_eq!(
            reach_line(&[]),
            "Your changes here apply to every source set of this DAT; it has no other now."
        );
    }

    fn folder(id: i64, set: &str, profile: &str) -> LibraryFolder {
        serde_json::from_value(json!({
            "id": id, "root": "play", "path": format!("folder-{id}"), "system": GB, "source_set": set,
            "profile": profile, "generation": 0, "created_at": "t", "writable": true, "build": null, "files": 0,
            "active_job": null, "latest_plan": null, "plan_open": false,
        }))
        .unwrap()
    }

    fn profile(name: &str, additions_for: Option<&str>, folders: &[i64]) -> ProfileRecord {
        let systems = additions_for.map_or(json!({}), |s| json!({ s: { "additions": true } }));
        serde_json::from_value(json!({
            "name": name, "created_at": "t",
            "latest": {
                "name": name, "version": 2, "sha256": "x", "saved_at": "t", "saved_by": "you",
                "profile": { "systems": systems },
            },
            "library_folders": folders.iter().map(|id| json!({ "id": id, "root": "play", "path": "p" })).collect::<Vec<_>>(),
        }))
        .unwrap()
    }

    /// Each Library Folder built from this Source Set, with its Selection Profile, whether that profile builds this
    /// System's additions, and how many folders a save of the profile reaches.
    #[test]
    fn each_library_folder_shows_its_profile_and_whether_it_builds_additions() {
        let folders = [
            folder(1, "Game Boy", "Everyday"),
            folder(2, "Game Boy (spare)", "Everyday"),
            folder(3, "Game Boy", "Handheld"),
            folder(4, "Game Boy", "Draft"),
        ];
        let profiles = [
            profile("Everyday", None, &[1, 2]),
            profile("Handheld", Some(GB), &[3]),
            ProfileRecord {
                latest: None,
                ..profile("Draft", None, &[4])
            },
        ];
        let rows = folder_profiles(&folders, &profiles, "Game Boy", GB);
        let shown: Vec<_> = rows
            .iter()
            .map(|r| (r.id, r.profile.as_str(), r.additions, r.uses))
            .collect();
        assert_eq!(
            shown,
            [
                (1, "Everyday", Some(false), 2),
                (3, "Handheld", Some(true), 1),
                (4, "Draft", None, 1),
            ]
        );
        assert_eq!(additions_line(Some(true)), "On for this system");
        assert_eq!(additions_line(Some(false)), "Off for this system");
        assert_eq!(additions_line(None), "Not saved yet");
        assert_eq!(
            uses_line("Everyday", 2),
            "Saving Everyday changes every library folder that uses it: 2 now."
        );
        assert_eq!(
            uses_line("Handheld", 1),
            "Saving Handheld changes every library folder that uses it: only this one now."
        );
    }

    /// Each rare and destructive action is named in words, opens its review rather than acting, and says what that
    /// review is; setting aside reviews its plan on the Repair stage.
    #[test]
    fn each_destructive_action_is_named_in_words_and_reviewed_before_it_happens() {
        let labels: Vec<_> = Rare::ALL.iter().map(|r| r.label()).collect();
        assert_eq!(labels, ["Change DAT", "Set aside", "Unregister"]);
        assert!(Rare::ChangeDat.review().contains("what it would change"));
        assert!(Rare::SetAside.review().contains("plan"));
        assert!(Rare::Unregister.review().contains("what holds it"));
        assert_eq!(
            set_aside_href("Game Boy", 7),
            "/systems/Game%20Boy/repair?plan=7"
        );
    }

    /// A folder can be bound to a saved, unretired profile, or keep the retired one it has.
    #[test]
    fn a_folder_chooses_among_saved_profiles_and_keeps_its_retired_one() {
        let retired = |name: &str| ProfileRecord {
            retired_at: Some("t".into()),
            ..profile(name, None, &[])
        };
        let profiles = [
            profile("Everyday", None, &[]),
            retired("Old"),
            retired("Older"),
            ProfileRecord {
                latest: None,
                ..profile("Unsaved", None, &[])
            },
        ];
        assert_eq!(profile_choices(&profiles, "Everyday"), ["Everyday"]);
        assert_eq!(profile_choices(&profiles, "Old"), ["Everyday", "Old"]);
    }
}
