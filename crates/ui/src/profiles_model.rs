//! The Selection Profile editor's pure parts: the scope it edits (the Profile's defaults or one System's settings)
//! and where that sits in the URL, how many changes are unsaved, the save request, and the preview's comparison with
//! the latest saved Selection for its DAT Revision.

use std::collections::BTreeSet;

use stage_select_api::selection::{SelectionProfile, SystemSettings};
use stage_select_api::{
    ProfileRecord, ProfileVersionRef, SaveProfile, SavedProfile, StartSelectionFor,
};

use crate::arcade_model::reset_arcade;
use crate::parts::url_state::{encode, query_string};
use crate::selection_model::{on_newest, reset_global, reset_system, system_tabs};

/// The query key that holds the System the editor is scoped to. Absent, the editor shows the Profile's defaults.
pub const SCOPE_KEY: &str = "system";
/// The key that held the open System before the editor had a scope: an old link's `?tab=<System>`.
const OLD_SCOPE_KEY: &str = "tab";

/// What the editor edits: the Profile's defaults, which every System uses unless it sets its own, or one System's
/// settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    Defaults,
    System(String),
}

impl Scope {
    /// The scope a URL names: its `system`, or an old link's `tab`, or else the defaults.
    pub fn from_query<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Scope {
        let (mut system, mut old) = (None, None);
        for (k, v) in pairs {
            match k {
                SCOPE_KEY => system = Some(v),
                OLD_SCOPE_KEY => old = Some(v),
                _ => {}
            }
        }
        system.or(old).map_or(Scope::Defaults, Scope::from_choice)
    }

    /// The System it is scoped to, if any.
    pub fn system(&self) -> Option<&str> {
        match self {
            Scope::Defaults => None,
            Scope::System(s) => Some(s),
        }
    }

    /// The scope a value of the scope select stands for: empty for the defaults.
    pub fn from_choice(value: &str) -> Scope {
        match value.trim() {
            "" => Scope::Defaults,
            system => Scope::System(system.to_string()),
        }
    }

    /// The scope select's value for it: empty for the defaults.
    pub fn choice(&self) -> String {
        self.system().unwrap_or_default().to_string()
    }

    /// How the scope select names it.
    pub fn label(&self) -> String {
        match self {
            Scope::Defaults => DEFAULTS_LABEL.to_string(),
            Scope::System(s) => s.clone(),
        }
    }
}

/// How the scope select names the Profile's defaults.
pub const DEFAULTS_LABEL: &str = "Every system (your defaults)";

/// The page of the Selection Profile `name`.
pub fn profile_href(name: &str) -> String {
    format!("/profiles/{}", encode(name))
}

/// The page of the Selection Profile `name`, its editor scoped to `system`'s settings, or to its defaults for none.
/// Other pages link here to edit a System's settings in a Profile: `/profiles/Everyday?system=Nintendo%20-%20Game%20Boy`.
pub fn scoped_profile_href(name: &str, system: Option<&str>) -> String {
    let pairs: Vec<(String, String)> = system
        .map(|s| (SCOPE_KEY.to_string(), s.to_string()))
        .into_iter()
        .collect();
    format!("{}{}", profile_href(name), query_string(&pairs))
}

/// The Systems the scope select offers after the defaults, in order: those the Profile has settings or choices for,
/// those of the registered Source Sets, the one last previewed, and the one the URL names, each once.
pub fn scope_systems<'a>(
    profile: &SelectionProfile,
    registered: impl IntoIterator<Item = &'a str>,
    previewed: Option<&str>,
    scope: &Scope,
) -> Vec<String> {
    let mut systems: BTreeSet<String> = system_tabs(profile, registered, previewed)
        .into_iter()
        .collect();
    systems.extend(scope.system().map(str::to_owned));
    systems.into_iter().collect()
}

/// "Reset to defaults" for the scope open: the profile's defaults, keeping each System's own settings and the
/// choices; or one System's settings, its arcade settings when `arcade` (its DATs are Arcade DATs), keeping its
/// choices.
pub fn reset_scope(profile: &mut SelectionProfile, scope: &Scope, arcade: bool) {
    match scope.system() {
        None => reset_global(profile),
        Some(system) if arcade => reset_arcade(profile, system),
        Some(system) => reset_system(profile, system),
    }
}

/// How many settings and choices `draft` changes from `saved`: each default setting, each setting of a System, and
/// each Game Group's choice counts once.
pub fn unsaved_changes(saved: &SelectionProfile, draft: &SelectionProfile) -> usize {
    let (a, b) = (to_json(saved), to_json(draft));
    let mut changes = 0;
    for key in keys(&a, &b) {
        let (x, y) = (a.get(key), b.get(key));
        changes += match key {
            "systems" => differing_leaves(
                x,
                y,
                &serde_json::to_value(SystemSettings::default()).unwrap_or_default(),
            ),
            "choices" => differing_leaves(x, y, &serde_json::Value::Null),
            _ => usize::from(x != y),
        };
    }
    changes
}

fn to_json(p: &SelectionProfile) -> serde_json::Value {
    serde_json::to_value(p).unwrap_or_default()
}

fn keys<'a>(a: &'a serde_json::Value, b: &'a serde_json::Value) -> BTreeSet<&'a str> {
    let of = |v: &'a serde_json::Value| {
        v.as_object()
            .into_iter()
            .flat_map(|o| o.keys().map(String::as_str))
    };
    of(a).chain(of(b)).collect()
}

/// The entries two levels down (a System's setting, or a Game Group's choice) that differ, a System that is absent
/// standing for `absent`.
fn differing_leaves(
    a: Option<&serde_json::Value>,
    b: Option<&serde_json::Value>,
    absent: &serde_json::Value,
) -> usize {
    let null = serde_json::Value::Null;
    let (a, b) = (a.unwrap_or(&null), b.unwrap_or(&null));
    keys(a, b)
        .into_iter()
        .map(|system| {
            let (x, y) = (
                a.get(system).unwrap_or(absent),
                b.get(system).unwrap_or(absent),
            );
            keys(x, y)
                .into_iter()
                .filter(|k| x.get(*k) != y.get(*k))
                .count()
        })
        .sum()
}

/// The page head's count of unsaved changes, or nothing when there are none.
pub fn unsaved_line(changes: usize) -> Option<String> {
    match changes {
        0 => None,
        1 => Some("1 unsaved change".to_string()),
        n => Some(format!("{n} unsaved changes")),
    }
}

/// The Save button's label: the version a save makes.
pub fn save_label(base: Option<u32>) -> String {
    match base {
        None => "Confirm and save version 1".to_string(),
        Some(v) => format!("Save version {}", v + 1),
    }
}

/// The request that saves `profile` as the version after `base`, so that the Service refuses it when another version
/// was saved meanwhile, and queues a Selection of `then_select` with it.
pub fn save_request(
    profile: SelectionProfile,
    base: Option<u32>,
    then_select: Option<&str>,
) -> SaveProfile {
    SaveProfile {
        profile,
        base_version: base,
        queue: then_select
            .filter(|s| !s.is_empty())
            .map(|s| StartSelectionFor {
                source_set: s.to_string(),
                revision: None,
            })
            .into_iter()
            .collect(),
    }
}

/// What a save did.
pub fn saved_line(saved: &SavedProfile) -> String {
    if saved.created {
        format!("Saved version {}.", saved.version.version)
    } else {
        format!(
            "Nothing changed, so no new version was saved; version {} stays the newest.",
            saved.version.version
        )
    }
}

/// A profile's line under its name in the list of profiles.
pub fn profile_line(record: &ProfileRecord) -> String {
    let version = match &record.latest {
        Some(v) => format!("Version {}", v.version),
        None => "Not saved yet".to_string(),
    };
    format!("{version} · {}", folders(record.library_folders.len()))
}

/// What uses the profile, for the editor's foot: its library folders, and how many are built with its newest version.
pub fn uses_line(record: &ProfileRecord) -> String {
    match record.library_folders.len() {
        0 => "No library folder uses it".to_string(),
        n => format!(
            "Used by {}, {} built with the newest version",
            folders(n),
            on_newest(record)
        ),
    }
}

/// The editor's foot's count of saved versions: as many as the newest version's number, since none is deleted.
pub fn versions_line(record: &ProfileRecord) -> String {
    match record.latest.as_ref().map_or(0, |v| v.version) {
        1 => "1 version saved".to_string(),
        n => format!("{n} versions saved"),
    }
}

fn folders(n: usize) -> String {
    if n == 1 {
        "1 library folder".to_string()
    } else {
        format!("{n} library folders")
    }
}

/// What the preview says about the latest saved Selection for its DAT Revision: which one it compares with, which
/// profile made it when that is known, since it may have been made with another profile, and how many games change.
///
/// `against` is that Selection, `made_with` the profile version that made it, once fetched, `this` the profile in the
/// editor (none for a new one), and `changes` how many games change outcome.
pub fn comparison_line(
    against: Option<i64>,
    made_with: Option<&ProfileVersionRef>,
    this: Option<&str>,
    changes: usize,
) -> String {
    let Some(id) = against else {
        return "No selection is saved for this DAT revision yet, so there is nothing to compare with.".to_string();
    };
    let made = match made_with {
        Some(r) if Some(r.name.as_str()) == this => {
            format!("made with version {} of this profile", r.version)
        }
        Some(r) => format!("made with the profile {}, version {}", r.name, r.version),
        None => "which may have been made with another profile".to_string(),
    };
    let outcome = match changes {
        0 => "no game changes outcome".to_string(),
        1 => "1 game changes outcome".to_string(),
        n => format!("{n} games change outcome"),
    };
    format!(
        "Compared with selection #{id}, the latest saved selection for this DAT revision, {made}: {outcome}."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::ProfileVersion;

    fn version(n: u32) -> ProfileVersion {
        ProfileVersion {
            name: "Everyday".into(),
            version: n,
            sha256: "ab".repeat(32),
            saved_at: "2026-11-30T10:00:00Z".into(),
            saved_by: "you".into(),
            profile: SelectionProfile::default(),
        }
    }

    #[test]
    fn the_scope_is_the_urls_system_or_an_old_links_tab_or_else_the_defaults() {
        assert_eq!(Scope::from_query([]), Scope::Defaults);
        assert_eq!(Scope::from_query([("uses", "versions")]), Scope::Defaults);
        assert_eq!(
            Scope::from_query([("system", "Nintendo - Game Boy")]),
            Scope::System("Nintendo - Game Boy".into())
        );
        assert_eq!(
            Scope::from_query([("tab", "Atari - 2600")]),
            Scope::System("Atari - 2600".into()),
            "an old link to a system's tab opens that system's settings"
        );
        assert_eq!(
            Scope::from_query([("tab", "Atari - 2600"), ("system", "Nintendo - Game Boy")]),
            Scope::System("Nintendo - Game Boy".into()),
            "system wins over an old tab"
        );
        assert_eq!(Scope::from_query([("system", " ")]), Scope::Defaults);
    }

    #[test]
    fn the_scope_select_round_trips_its_value() {
        for scope in [
            Scope::Defaults,
            Scope::System("Sega - Mega Drive - Genesis".into()),
        ] {
            assert_eq!(Scope::from_choice(&scope.choice()), scope);
        }
        assert_eq!(Scope::Defaults.label(), "Every system (your defaults)");
        assert_eq!(Scope::System("Atari - 2600".into()).label(), "Atari - 2600");
    }

    #[test]
    fn a_link_scopes_the_editor_to_one_system_in_the_query() {
        assert_eq!(scoped_profile_href("Everyday", None), "/profiles/Everyday");
        assert_eq!(
            scoped_profile_href("Every day", Some("Nintendo - Game Boy")),
            "/profiles/Every%20day?system=Nintendo%20-%20Game%20Boy"
        );
        let href = scoped_profile_href("Everyday", Some("Nintendo - Game Boy"));
        let query = href.split_once('?').unwrap().1;
        let pairs: Vec<(String, String)> = query
            .split('&')
            .map(|kv| {
                let (k, v) = kv.split_once('=').unwrap();
                (k.to_string(), v.replace("%20", " "))
            })
            .collect();
        assert_eq!(
            Scope::from_query(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str()))),
            Scope::System("Nintendo - Game Boy".into()),
            "the editor reads back the scope a link names"
        );
    }

    #[test]
    fn the_scope_select_offers_each_system_once_and_the_one_the_url_names() {
        let mut profile = SelectionProfile::default();
        profile.systems.insert(
            "Sega - Mega Drive - Genesis".into(),
            SystemSettings::default(),
        );
        let systems = scope_systems(
            &profile,
            ["Nintendo - Game Boy", "Sega - Mega Drive - Genesis"],
            Some("Atari - 2600"),
            &Scope::System("NEC - PC Engine".into()),
        );
        assert_eq!(
            systems,
            [
                "Atari - 2600",
                "NEC - PC Engine",
                "Nintendo - Game Boy",
                "Sega - Mega Drive - Genesis"
            ]
        );
        assert_eq!(
            scope_systems(&SelectionProfile::default(), [], None, &Scope::Defaults),
            Vec::<String>::new()
        );
    }

    #[test]
    fn reset_to_defaults_resets_the_scope_open_and_an_arcade_systems_arcade_settings() {
        let mut profile = SelectionProfile {
            region_order: vec!["Japan".into()],
            ..SelectionProfile::default()
        };
        profile.systems.insert(
            "MAME".into(),
            SystemSettings {
                arcade: Some(Default::default()),
                ..SystemSettings::default()
            },
        );
        profile.systems.insert(
            "Nintendo - Game Boy".into(),
            SystemSettings {
                region_order: Some(vec!["Europe".into()]),
                ..SystemSettings::default()
            },
        );

        let mut arcade = profile.clone();
        reset_scope(&mut arcade, &Scope::System("MAME".into()), true);
        let mame = &arcade.systems["MAME"];
        assert!(
            mame.arcade.is_some(),
            "its arcade settings stay arcade settings"
        );
        assert_eq!(
            mame.region_order, None,
            "it gains no settings an Arcade DAT never reads"
        );
        assert_eq!(arcade.region_order, ["Japan"], "your defaults stay");

        let mut system = profile.clone();
        reset_scope(
            &mut system,
            &Scope::System("Nintendo - Game Boy".into()),
            false,
        );
        assert_eq!(
            system.systems["Nintendo - Game Boy"].region_order,
            Some(Vec::new())
        );
        assert_eq!(system.region_order, ["Japan"], "your defaults stay");

        let mut defaults = profile.clone();
        reset_scope(&mut defaults, &Scope::Defaults, false);
        assert!(defaults.region_order.is_empty());
        assert_eq!(
            defaults.systems, profile.systems,
            "each system's own settings stay"
        );
    }

    #[test]
    fn each_changed_default_system_setting_and_choice_counts_once() {
        let saved = SelectionProfile::default();
        assert_eq!(unsaved_changes(&saved, &saved), 0);

        let mut draft = saved.clone();
        draft.region_order = vec!["USA".into(), "Europe".into()];
        draft.options.prefer_oldest = true;
        assert_eq!(unsaved_changes(&saved, &draft), 2, "two default settings");

        draft.systems.insert(
            "Nintendo - Game Boy".into(),
            SystemSettings {
                region_order: Some(vec!["Japan".into()]),
                exclude: Some(BTreeSet::new()),
                ..SystemSettings::default()
            },
        );
        assert_eq!(
            unsaved_changes(&saved, &draft),
            4,
            "and two of one system's settings"
        );

        draft
            .choices
            .entry("Nintendo - Game Boy".into())
            .or_default()
            .insert(
                "Tetris".into(),
                BTreeSet::from(["Tetris (Japan)".to_string()]),
            );
        assert_eq!(
            unsaved_changes(&saved, &draft),
            5,
            "and one game group's choice"
        );
        assert_eq!(
            unsaved_changes(&draft, &saved),
            5,
            "undoing them counts the same"
        );
    }

    #[test]
    fn the_head_counts_unsaved_changes_and_the_save_names_its_version() {
        assert_eq!(unsaved_line(0), None);
        assert_eq!(unsaved_line(1).as_deref(), Some("1 unsaved change"));
        assert_eq!(unsaved_line(2).as_deref(), Some("2 unsaved changes"));
        assert_eq!(save_label(None), "Confirm and save version 1");
        assert_eq!(save_label(Some(3)), "Save version 4");
    }

    #[test]
    fn a_save_names_the_version_it_started_from_so_a_newer_one_refuses_it() {
        let profile = SelectionProfile {
            region_order: vec!["Japan".into()],
            ..SelectionProfile::default()
        };
        let request = save_request(profile.clone(), Some(2), Some("Nintendo - Game Boy"));
        assert_eq!(request.base_version, Some(2));
        assert_eq!(request.profile, profile);
        assert_eq!(
            request.queue,
            [StartSelectionFor {
                source_set: "Nintendo - Game Boy".into(),
                revision: None
            }]
        );
        let first = save_request(SelectionProfile::default(), None, None);
        assert_eq!(first.base_version, None, "a first save names no version");
        assert!(first.queue.is_empty());
        assert!(
            save_request(SelectionProfile::default(), None, Some(""))
                .queue
                .is_empty(),
            "no source set, no selection"
        );
    }

    #[test]
    fn a_save_says_whether_it_made_a_version() {
        let made = SavedProfile {
            version: version(3),
            created: true,
            jobs: Vec::new(),
        };
        assert_eq!(saved_line(&made), "Saved version 3.");
        let same = SavedProfile {
            created: false,
            ..made
        };
        assert_eq!(
            saved_line(&same),
            "Nothing changed, so no new version was saved; version 3 stays the newest."
        );
    }

    #[test]
    fn a_profile_says_its_version_and_what_uses_it() {
        let folder = |id, built| stage_select_api::ProfileFolder {
            id,
            root: "play".into(),
            path: format!("folder-{id}"),
            built_version: built,
        };
        let mut record = ProfileRecord {
            name: "Everyday".into(),
            created_at: "2026-11-30T10:00:00Z".into(),
            latest: None,
            retired_at: None,
            library_folders: Vec::new(),
        };
        assert_eq!(profile_line(&record), "Not saved yet · 0 library folders");
        assert_eq!(uses_line(&record), "No library folder uses it");
        assert_eq!(versions_line(&record), "0 versions saved");
        record.latest = Some(version(2));
        record.library_folders = vec![folder(1, Some(2)), folder(2, Some(1))];
        assert_eq!(profile_line(&record), "Version 2 · 2 library folders");
        assert_eq!(
            uses_line(&record),
            "Used by 2 library folders, 1 built with the newest version"
        );
        assert_eq!(versions_line(&record), "2 versions saved");
        record.latest = Some(version(1));
        assert_eq!(versions_line(&record), "1 version saved");
        record.library_folders.pop();
        assert_eq!(profile_line(&record), "Version 1 · 1 library folder");
    }

    #[test]
    fn the_preview_compares_with_the_latest_saved_selection_whichever_profile_made_it() {
        assert_eq!(
            comparison_line(None, None, Some("Everyday"), 0),
            "No selection is saved for this DAT revision yet, so there is nothing to compare with."
        );
        assert_eq!(
            comparison_line(Some(2), None, Some("Everyday"), 3),
            "Compared with selection #2, the latest saved selection for this DAT revision, which may have been made \
             with another profile: 3 games change outcome."
        );
        let mine = ProfileVersionRef {
            name: "Everyday".into(),
            version: 1,
        };
        assert_eq!(
            comparison_line(Some(2), Some(&mine), Some("Everyday"), 0),
            "Compared with selection #2, the latest saved selection for this DAT revision, made with version 1 of \
             this profile: no game changes outcome."
        );
        let other = ProfileVersionRef {
            name: "Handheld".into(),
            version: 3,
        };
        assert_eq!(
            comparison_line(Some(7), Some(&other), Some("Everyday"), 1),
            "Compared with selection #7, the latest saved selection for this DAT revision, made with the profile \
             Handheld, version 3: 1 game changes outcome."
        );
        assert_eq!(
            comparison_line(Some(7), Some(&other), None, 1),
            "Compared with selection #7, the latest saved selection for this DAT revision, made with the profile \
             Handheld, version 3: 1 game changes outcome.",
            "a new profile has made nothing yet"
        );
    }
}
