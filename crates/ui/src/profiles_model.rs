//! The Selection Profile editor's pure parts: the scope it edits (the Profile's defaults or one System's settings)
//! and where that sits in the URL, how many changes are unsaved, the save request, and the preview's comparison with
//! the latest saved Selection for its DAT Revision; the drafts kept per profile while you look at another; and the
//! list of profiles, filtered and sorted.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use stage_select_api::selection::{SelectionProfile, SystemSettings};
use stage_select_api::{
    ProfileRecord, ProfileVersionRef, SaveProfile, SavedProfile, SourceSetSystem, StartSelectionFor,
};

use crate::arcade_model::reset_arcade;
use crate::parts::url_state::{Sort, encode, query_string};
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
    source_set: &str,
    against: Option<i64>,
    made_with: Option<&ProfileVersionRef>,
    this: Option<&str>,
    changes: usize,
) -> String {
    let Some(id) = against else {
        return format!(
            "No selection of {source_set} is saved for this DAT revision yet, so there is nothing to compare with."
        );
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

/// What the editor had unsaved for one profile when you left it: the version it started from and its settings, your
/// changes, and, for a new profile, the name you gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub base: Option<u32>,
    pub saved: SelectionProfile,
    pub profile: SelectionProfile,
    pub name: String,
}

/// The name a new profile starts with.
pub const NEW_NAME: &str = "Default";

impl Draft {
    /// Whether it holds anything a save would keep: a change of setting, or a new profile's own name.
    pub fn is_unsaved(&self, new: bool) -> bool {
        self.profile != self.saved || (new && self.name != NEW_NAME)
    }
}

/// The drafts kept while the page is open, by profile (`None` for the new profile), so that opening another profile
/// and coming back keeps your changes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drafts(BTreeMap<Option<String>, Draft>);

impl Drafts {
    /// Keeps `draft` for `profile`, or forgets the profile's draft when it holds nothing unsaved.
    pub fn keep(&mut self, profile: Option<&str>, draft: Draft) {
        let key = profile.map(str::to_owned);
        if draft.is_unsaved(key.is_none()) {
            self.0.insert(key, draft);
        } else {
            self.0.remove(&key);
        }
    }

    /// The draft kept for `profile`, if any.
    pub fn get(&self, profile: Option<&str>) -> Option<&Draft> {
        self.0.get(&profile.map(str::to_owned))
    }

    /// Forgets the draft of `profile`: once saved or discarded.
    pub fn forget(&mut self, profile: Option<&str>) {
        self.0.remove(&profile.map(str::to_owned));
    }

    /// Whether `profile` has a draft kept.
    pub fn has(&self, profile: Option<&str>) -> bool {
        self.get(profile).is_some()
    }
}

/// What the editor says when your kept changes start from a version older than the newest: a save of them is
/// refused, so you discard them to edit the newest.
pub fn draft_notice(draft_base: Option<u32>, newest: Option<u32>) -> Option<String> {
    match (draft_base, newest) {
        (Some(b), Some(n)) if b != n => Some(format!(
            "Your unsaved changes start from version {b}, and version {n} was saved since, so saving them is \
             refused. Discard them to edit version {n}."
        )),
        _ => None,
    }
}

/// How the preview's last result stands against what the editor shows now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewShown {
    /// It previewed this source set with your changes as they are.
    Current,
    /// It previewed this source set before your latest change: shown, marked out of date.
    Stale,
    /// It previewed another source set: not shown.
    Hidden,
}

/// Whether a preview made of `made_set` with `made_profile` still describes `set` with `profile`.
pub fn preview_shown(
    made_set: &str,
    made_profile: &SelectionProfile,
    set: &str,
    profile: &SelectionProfile,
) -> PreviewShown {
    if made_set != set {
        PreviewShown::Hidden
    } else if made_profile != profile {
        PreviewShown::Stale
    } else {
        PreviewShown::Current
    }
}

/// Whether the System `system` takes arcade settings: from the profile's own arcade settings for it, else the
/// registered source set of it, else the last preview of it (`previewed`: its System and whether it was arcade).
/// `None` until the registered source sets are known (`registered`), so neither its form nor its reset guesses.
/// A System no source set is registered for and none previewed takes the console settings.
pub fn system_is_arcade(
    system: &str,
    registered: Option<&[SourceSetSystem]>,
    previewed: Option<(&str, bool)>,
    profile: &SelectionProfile,
) -> Option<bool> {
    if profile
        .systems
        .get(system)
        .is_some_and(|s| s.arcade.is_some())
    {
        return Some(true);
    }
    if let Some((s, arcade)) = previewed
        && s == system
    {
        return Some(arcade);
    }
    let registered = registered?;
    Some(
        registered
            .iter()
            .any(|r| r.system.as_deref() == Some(system) && r.arcade),
    )
}

/// The sorts the profile list offers, by the URL's `sort` value, and how it names each.
pub const PROFILE_SORTS: [(&str, &str); 4] = [
    ("", "Name"),
    ("-name", "Name, Z to A"),
    ("-saved", "Newest saved first"),
    ("saved", "Oldest saved first"),
];

/// How the profile list names a sort an older link holds, by a column the list once had.
pub fn sort_label(sort: &str) -> String {
    if let Some((_, label)) = PROFILE_SORTS.iter().find(|(k, _)| *k == sort) {
        return label.to_string();
    }
    let (column, descending) = match sort.strip_prefix('-') {
        Some(c) => (c, true),
        None => (sort, false),
    };
    let name = match column {
        "version" => "Version",
        "folders" => "Library folders",
        "on-newest" => "On newest",
        "saved-by" => "Saved by",
        "name" => "Name",
        "saved" => "Saved",
        other => other,
    };
    format!("{name}{}", if descending { ", descending" } else { "" })
}

/// The profiles whose name or saver contains `filter` (case aside), in `sort`'s order (a column the profile list has
/// had: name, version, folders, on-newest, saved, saved-by), or by name.
pub fn profile_rows(
    records: &[ProfileRecord],
    filter: &str,
    sort: Option<&Sort>,
) -> Vec<ProfileRecord> {
    let filter = filter.trim().to_lowercase();
    let mut rows: Vec<ProfileRecord> = records
        .iter()
        .filter(|r| {
            filter.is_empty()
                || r.name.to_lowercase().contains(&filter)
                || r.latest
                    .as_ref()
                    .is_some_and(|v| v.saved_by.to_lowercase().contains(&filter))
        })
        .cloned()
        .collect();
    let by_name =
        |a: &ProfileRecord, b: &ProfileRecord| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    rows.sort_by(|a, b| {
        let order = sort.map_or(Ordering::Equal, |s| {
            let (x, y) = (a.latest.as_ref(), b.latest.as_ref());
            let o = match s.column.as_str() {
                "version" => x.map(|v| v.version).cmp(&y.map(|v| v.version)),
                "folders" => a.library_folders.len().cmp(&b.library_folders.len()),
                "on-newest" => on_newest(a).cmp(&on_newest(b)),
                "saved" => x.map(|v| &v.saved_at).cmp(&y.map(|v| &v.saved_at)),
                "saved-by" => x.map(|v| &v.saved_by).cmp(&y.map(|v| &v.saved_by)),
                _ => by_name(a, b),
            };
            if s.descending { o.reverse() } else { o }
        });
        order.then_with(|| by_name(a, b))
    });
    rows
}

/// The day a profile's newest version was saved, for its row: `Saved 2026-11-30`.
pub fn saved_on(record: &ProfileRecord) -> Option<String> {
    let v = record.latest.as_ref()?;
    Some(format!(
        "Saved {}",
        v.saved_at.get(..10).unwrap_or(&v.saved_at)
    ))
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
            comparison_line("Atari - 2600", None, None, Some("Everyday"), 0),
            "No selection of Atari - 2600 is saved for this DAT revision yet, so there is nothing to compare with."
        );
        assert_eq!(
            comparison_line("Atari - 2600", Some(2), None, Some("Everyday"), 3),
            "Compared with selection #2, the latest saved selection for this DAT revision, which may have been made \
             with another profile: 3 games change outcome."
        );
        let mine = ProfileVersionRef {
            name: "Everyday".into(),
            version: 1,
        };
        assert_eq!(
            comparison_line("Atari - 2600", Some(2), Some(&mine), Some("Everyday"), 0),
            "Compared with selection #2, the latest saved selection for this DAT revision, made with version 1 of \
             this profile: no game changes outcome."
        );
        let other = ProfileVersionRef {
            name: "Handheld".into(),
            version: 3,
        };
        assert_eq!(
            comparison_line("Atari - 2600", Some(7), Some(&other), Some("Everyday"), 1),
            "Compared with selection #7, the latest saved selection for this DAT revision, made with the profile \
             Handheld, version 3: 1 game changes outcome."
        );
        assert_eq!(
            comparison_line("Atari - 2600", Some(7), Some(&other), None, 1),
            "Compared with selection #7, the latest saved selection for this DAT revision, made with the profile \
             Handheld, version 3: 1 game changes outcome.",
            "a new profile has made nothing yet"
        );
    }

    fn record(name: &str, saved_at: &str, by: &str, folders: usize) -> ProfileRecord {
        ProfileRecord {
            name: name.into(),
            created_at: saved_at.into(),
            latest: Some(ProfileVersion {
                name: name.into(),
                saved_at: saved_at.into(),
                saved_by: by.into(),
                ..version(1)
            }),
            retired_at: None,
            library_folders: (0..folders)
                .map(|i| stage_select_api::ProfileFolder {
                    id: i as i64,
                    root: "play".into(),
                    path: format!("f{i}"),
                    built_version: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_draft_is_kept_per_profile_until_it_holds_nothing_unsaved() {
        let saved = SelectionProfile::default();
        let changed = SelectionProfile {
            region_order: vec!["Japan".into()],
            ..SelectionProfile::default()
        };
        let draft = |profile: &SelectionProfile, name: &str| Draft {
            base: Some(1),
            saved: saved.clone(),
            profile: profile.clone(),
            name: name.into(),
        };
        let mut drafts = Drafts::default();
        drafts.keep(Some("Everyday"), draft(&changed, "Everyday"));
        assert_eq!(
            drafts.get(Some("Everyday")).map(|d| &d.profile),
            Some(&changed)
        );
        assert!(!drafts.has(Some("Handheld")), "each profile keeps its own");
        assert!(!drafts.has(None));

        drafts.keep(Some("Everyday"), draft(&saved, "Everyday"));
        assert!(
            !drafts.has(Some("Everyday")),
            "undoing every change forgets it"
        );

        drafts.keep(None, draft(&saved, NEW_NAME));
        assert!(!drafts.has(None), "an untouched new profile keeps nothing");
        drafts.keep(None, draft(&saved, "Handheld"));
        assert!(drafts.has(None), "a new profile's name is worth keeping");
        drafts.forget(None);
        assert!(!drafts.has(None));
    }

    #[test]
    fn kept_changes_from_an_older_version_say_a_save_is_refused() {
        assert_eq!(draft_notice(Some(2), Some(2)), None);
        assert_eq!(draft_notice(None, None), None);
        assert_eq!(
            draft_notice(Some(1), Some(2)).as_deref(),
            Some(
                "Your unsaved changes start from version 1, and version 2 was saved since, so saving them is \
                 refused. Discard them to edit version 2."
            )
        );
    }

    #[test]
    fn a_preview_shows_only_for_its_source_set_and_is_stale_once_you_change_anything() {
        let before = SelectionProfile::default();
        let after = SelectionProfile {
            exclude: BTreeSet::from([stage_select_api::selection::Category::Demos]),
            ..SelectionProfile::default()
        };
        assert_eq!(
            preview_shown("Atari", &before, "Atari", &before),
            PreviewShown::Current
        );
        assert_eq!(
            preview_shown("Atari", &before, "Atari", &after),
            PreviewShown::Stale
        );
        assert_eq!(
            preview_shown("Atari", &before, "Game Boy", &before),
            PreviewShown::Hidden
        );
        assert_eq!(
            preview_shown("Atari", &before, "Game Boy", &after),
            PreviewShown::Hidden
        );
    }

    #[test]
    fn a_systems_type_is_unknown_until_the_registered_source_sets_are() {
        let console = SourceSetSystem {
            source_set: "Game Boy".into(),
            system: Some("Nintendo - Game Boy".into()),
            arcade: false,
        };
        let mame = SourceSetSystem {
            source_set: "MAME".into(),
            system: Some("MAME".into()),
            arcade: true,
        };
        let registered = [console, mame];
        let empty = SelectionProfile::default();
        assert_eq!(
            system_is_arcade("MAME", None, None, &empty),
            None,
            "not known yet"
        );
        assert_eq!(
            system_is_arcade("MAME", Some(&registered), None, &empty),
            Some(true)
        );
        assert_eq!(
            system_is_arcade("Nintendo - Game Boy", Some(&registered), None, &empty),
            Some(false)
        );
        assert_eq!(
            system_is_arcade("Unregistered", Some(&registered), None, &empty),
            Some(false),
            "a system nothing names arcade takes the console settings"
        );
        assert_eq!(
            system_is_arcade("FBNeo", None, Some(("FBNeo", true)), &empty),
            Some(true),
            "a preview of it tells before the source sets load"
        );
        let mut own = empty.clone();
        own.systems.insert(
            "FBNeo".into(),
            SystemSettings {
                arcade: Some(Default::default()),
                ..SystemSettings::default()
            },
        );
        assert_eq!(system_is_arcade("FBNeo", None, None, &own), Some(true));
    }

    #[test]
    fn the_profile_list_filters_by_name_or_saver_and_sorts_by_any_column_it_had() {
        let records = [
            record("handheld", "2026-11-02T10:00:00Z", "ana", 2),
            record("Everyday", "2026-11-30T10:00:00Z", "you", 7),
            record("Arcade", "2026-10-01T10:00:00Z", "you", 0),
        ];
        let names = |rows: Vec<ProfileRecord>| rows.into_iter().map(|r| r.name).collect::<Vec<_>>();
        let sort = |column: &str, descending: bool| Sort {
            column: column.into(),
            descending,
        };
        assert_eq!(
            names(profile_rows(&records, "", None)),
            ["Arcade", "Everyday", "handheld"]
        );
        assert_eq!(
            names(profile_rows(&records, "YOU", None)),
            ["Arcade", "Everyday"]
        );
        assert_eq!(names(profile_rows(&records, "hand", None)), ["handheld"]);
        assert_eq!(
            names(profile_rows(&records, "", Some(&sort("saved", true)))),
            ["Everyday", "handheld", "Arcade"]
        );
        assert_eq!(
            names(profile_rows(&records, "", Some(&sort("name", true)))),
            ["handheld", "Everyday", "Arcade"]
        );
        assert_eq!(
            names(profile_rows(&records, "", Some(&sort("folders", false)))),
            ["Arcade", "handheld", "Everyday"],
            "an older link's sort still sorts"
        );
        assert_eq!(saved_on(&records[1]).as_deref(), Some("Saved 2026-11-30"));
        assert_eq!(sort_label("-saved"), "Newest saved first");
        assert_eq!(sort_label("-folders"), "Library folders, descending");
    }
}
