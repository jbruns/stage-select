//! The Build stage: its block, the Library Folders built from the Source Set, which one is open, and where an old link
//! to a Library Folder, its tabs or its form lands.

use stage_select_api::Job;
use stage_select_api::build::LibraryFolder;

use super::{LIST_KEYS, Stage, StageBlock, SystemFacts, count, stage_href};
use crate::kept_model::KeptPlace;
use crate::library_model::{PLAN_KEY, checked_in};
use crate::parts::status::{LibraryStatus, StageState, Status, highest};
use crate::parts::url_state::encode;

/// Waits on you while a Library Folder has a build plan open, has drifted, is incomplete or is stale, or its folder
/// can't be used.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let n = facts.folders.len();
    let Some(worst) = highest(facts.folders.iter().copied()) else {
        return StageBlock::new(StageState::NoFolder, "0")
            // Making one needs no audit, only building it does.
            .facts("No library folder", "Make one to build into")
            .off(!facts.audited());
    };
    let waits = facts.folders.iter().copied().any(waits_on_you);
    let same = facts.folders.iter().filter(|s| **s == worst).count();
    StageBlock::new(worst, n.to_string())
        .facts(
            count(n, "library folder", "library folders"),
            format!("{same} {}", worst.look().label.to_lowercase()),
        )
        .waits(waits)
}

/// Whether a Library Folder with `status` waits on you: a plan to review, drift, something it lacks, a selection
/// that changed since its build, or a folder that can't be used (ADR 0034: a failed status waits on you).
pub fn waits_on_you(status: LibraryStatus) -> bool {
    matches!(
        status,
        LibraryStatus::PlanOpen
            | LibraryStatus::Drift
            | LibraryStatus::Incomplete
            | LibraryStatus::Stale
            | LibraryStatus::FolderUnusable
    )
}

/// The URL key of the open Library Folder, by its ID.
pub const FOLDER: &str = "folder";
/// The URL key of the part of the open folder a link shows, cleared once it is shown.
pub const PART: &str = "part";
/// The URL key that opens the form making a Library Folder, and the Selection it builds first when made from one.
pub const NEW: &str = "new";
pub const SELECTION: &str = "selection";
/// The URL keys that go with the open folder: a plan a hand-off named for it (`plan`), and the part a link scrolls to.
/// Opening another folder drops them, so its plan is never another folder's.
pub const OF_THE_OPEN_FOLDER: &[&str] = &[PLAN_KEY, PART];

/// The query edit that shows the open folder's plan once you start planning it: the new plan, not one a hand-off named.
pub fn plan_started() -> Vec<(&'static str, Option<String>)> {
    vec![(PART, Some(Part::Plan.slug().into())), (PLAN_KEY, None)]
}
/// The URL scope of the Library Folders list, so its filter, sort and checks don't meet the open folder's lists'.
pub const FOLDERS_SCOPE: &str = "folders";
/// The URL scopes of the open folder's lists. Its plan is the stage's one unscoped list; what it lacks, its checks
/// and its drift already had scopes of their own.
pub const FILES_SCOPE: &str = "files";
pub const BUILDS_SCOPE: &str = "builds";
pub const ROMM_SCOPE: &str = "romm";
pub const PERMISSIONS_SCOPE: &str = "folder-permissions";

/// A part of the open Library Folder, where a link can take you: each was a tab of the folder's own page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Plan,
    Selection,
    Builds,
    Drift,
    Files,
    Romm,
    Permissions,
}

impl Part {
    pub const ALL: [Part; 7] = [
        Part::Plan,
        Part::Selection,
        Part::Builds,
        Part::Drift,
        Part::Files,
        Part::Romm,
        Part::Permissions,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Part::Plan => "plan",
            Part::Selection => "selection",
            Part::Builds => "builds",
            Part::Drift => "drift",
            Part::Files => "files",
            Part::Romm => "romm",
            Part::Permissions => "permissions",
        }
    }

    pub fn parse(slug: &str) -> Option<Part> {
        Part::ALL.into_iter().find(|p| p.slug() == slug)
    }

    /// The element ID of its section in the open folder.
    pub fn anchor(self) -> String {
        format!("folder-{}", self.slug())
    }

    /// Whether its section is folded away until a link shows it.
    pub fn folded(self) -> bool {
        matches!(self, Part::Romm | Part::Permissions)
    }

    /// The part an old tab of the folder's page shows: none for its Overview, the open folder's top.
    fn of_old_tab(tab: &str) -> Option<Part> {
        match tab {
            "overview" => None,
            "files" => None,
            tab => Part::parse(tab),
        }
    }

    /// The scope its list's URL keys take now, which they didn't as a tab of their own: the Overview's built files,
    /// the Builds tab's builds, RomM's files and the Permissions tab's review. The plan keeps its keys.
    fn old_scope(tab: &str) -> Option<&'static str> {
        match tab {
            "overview" => Some(FILES_SCOPE),
            "builds" => Some(BUILDS_SCOPE),
            "romm" => Some(ROMM_SCOPE),
            "permissions" => Some(PERMISSIONS_SCOPE),
            _ => None,
        }
    }
}

/// The Build stage of the system `set` with the Library Folder `id` open.
pub fn folder_href(set: &str, id: i64) -> String {
    format!("{}?{FOLDER}={id}", stage_href(set, Stage::Build))
}

/// A link to the Library Folder `id` that knows only its ID: `/libraries/<id>`, which finds its system and lands there
/// (`old_folder_link`).
pub fn folder_link(id: i64) -> String {
    format!("/libraries/{id}")
}

/// As `folder_href`, showing `part` of the folder.
pub fn part_href(set: &str, id: i64, part: Part) -> String {
    format!("{}&{PART}={}", folder_href(set, id), part.slug())
}

/// The Build stage of the system `set` with the form open that makes a Library Folder, of the Selection `selection`
/// when given.
pub fn new_folder_href(set: &str, selection: Option<i64>) -> String {
    let mut href = format!("{}?{NEW}=1", stage_href(set, Stage::Build));
    if let Some(id) = selection {
        href.push_str(&format!("&{SELECTION}={id}"));
    }
    href
}

/// The Select stage of the system `set` with the Selection of `profile` chosen (#451's picker key).
pub fn profile_href(set: &str, profile: &str) -> String {
    format!(
        "{}?profile={}",
        stage_href(set, Stage::Select),
        encode(profile)
    )
}

/// Activity's kept files, filtered to the Library Folder `id`: where its kept files are listed and deleted.
pub fn kept_href(id: i64) -> String {
    library_place(id).kept_href()
}

fn library_place(id: i64) -> KeptPlace {
    KeptPlace::LibraryFolder {
        id,
        path: String::new(),
    }
}

/// The old key of the folder's own review of a deletion of its kept files.
const OLD_KEPT_DELETION: &str = "kept-deletion";

/// Where an old link to the Library Folder `id` of the system `set` lands, given its query's `pairs`: the Build stage
/// with the folder open, its old `tab` the part shown, and that tab's list keys in the list's scope. Its Kept files
/// tab, and its review of a deletion of them, are in Activity now.
pub fn old_folder_link(set: &str, id: i64, pairs: &[(String, String)]) -> String {
    let get = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if let Some(deletion) = get(OLD_KEPT_DELETION).and_then(|d| d.parse::<i64>().ok()) {
        return library_place(id).deletion_href(deletion);
    }
    let tab = get("tab").unwrap_or("overview");
    if tab == "kept" {
        return kept_href(id);
    }
    let scope = Part::old_scope(tab);
    let mut href = match Part::of_old_tab(tab) {
        Some(part) => part_href(set, id, part),
        None => folder_href(set, id),
    };
    for (k, v) in pairs {
        if k == "tab" || k == FOLDER || k == PART {
            continue;
        }
        let key = match scope {
            Some(scope)
                if LIST_KEYS.contains(&k.as_str())
                    || (scope == PERMISSIONS_SCOPE && matches!(k.as_str(), "kind" | "outcome")) =>
            {
                format!("{scope}-{k}")
            }
            _ => k.clone(),
        };
        href.push_str(&format!("&{}={}", encode(&key), encode(v)));
    }
    href
}

/// The Library Folders built from the Source Set `set`, with their live status, in the list's order: what waits on
/// you first, then by where they are. Each is keyed by its ID, so a check or the open folder means the same folder
/// after a reload.
pub fn folder_rows(
    folders: &[LibraryFolder],
    set: &str,
    jobs: &[Job],
) -> Vec<(LibraryStatus, LibraryFolder)> {
    let own: Vec<LibraryFolder> = folders
        .iter()
        .filter(|f| f.source_set == set)
        .cloned()
        .collect();
    checked_in(&own, jobs)
}

/// Which Library Folder the stage shows open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Open {
    /// None: the system has no Library Folder.
    Nothing,
    /// The one the URL names.
    Shown(i64),
    /// The URL names none: the first in the list, which the URL is to name.
    First(i64),
    /// The URL names a folder that isn't one of this system's, or no folder at all.
    Unknown(String),
}

/// The open folder, given the folders' IDs in the list's order and the URL's `folder`.
pub fn open_folder(ids: &[i64], asked: Option<&str>) -> Open {
    match asked.filter(|a| !a.is_empty()) {
        None => ids.first().map_or(Open::Nothing, |id| Open::First(*id)),
        Some(asked) => match asked.parse::<i64>() {
            Ok(id) if ids.contains(&id) => Open::Shown(id),
            _ => Open::Unknown(asked.to_string()),
        },
    }
}

/// What the stage says with no Library Folder. It always offers to make one, as making one needs no audit; building
/// into it does, which it says before the first audit.
pub fn empty_line(facts: &SystemFacts) -> &'static str {
    if facts.audited() {
        "No library folder is built from this system yet. A library folder holds the games a selection keeps, ready \
         for your player. Your source set stays as it is."
    } else {
        "No library folder is built from this system yet. You can make one now; building into it waits for your \
         first audit."
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::tests::{facts, job, verified};
    use super::*;
    use stage_select_api::{JobKind, JobState};

    pub(crate) fn folder(id: i64, set: &str, path: &str) -> LibraryFolder {
        LibraryFolder {
            id,
            root: "play".into(),
            path: path.into(),
            system: "No-Intro/Nintendo - NES".into(),
            source_set: set.into(),
            profile: "Everyday".into(),
            generation: 0,
            created_at: "2026-01-01T00:00:00Z".into(),
            writable: true,
            build: None,
            files: 0,
            active_job: None,
            latest_plan: None,
            incomplete: None,
            unfinished: None,
            check: None,
            plan_open: false,
            stale: Vec::new(),
            built_for: None,
            disk_folders: Vec::new(),
            removed: Vec::new(),
            gone: None,
        }
    }

    #[test]
    fn opening_another_folder_drops_the_plan_a_hand_off_named_for_the_one_open() {
        use crate::parts::url_state::{edited, open_edit};
        let url = [("folder", "3"), ("plan", "52"), ("files-q", "x")];
        assert_eq!(
            edited(
                url,
                &open_edit(FOLDER, Some("3"), Some("7".into()), OF_THE_OPEN_FOLDER)
            ),
            pairs(&[("files-q", "x"), ("folder", "7")])
        );
        assert_eq!(
            edited(
                url,
                &open_edit(FOLDER, Some("3"), Some("3".into()), OF_THE_OPEN_FOLDER)
            ),
            pairs(&[("plan", "52"), ("files-q", "x"), ("folder", "3")]),
            "opening the folder already open keeps its plan"
        );
    }

    #[test]
    fn starting_a_plan_shows_it_and_not_the_plan_a_hand_off_named() {
        use crate::parts::url_state::edited;
        assert_eq!(
            edited([("folder", "3"), ("plan", "52")], &plan_started()),
            pairs(&[("folder", "3"), ("part", "plan")])
        );
    }

    fn pairs(p: &[(&str, &str)]) -> Vec<(String, String)> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn before_the_first_audit_the_build_stage_still_offers_making_a_library_folder() {
        let b = block(&facts());
        assert!(b.off, "dashed: nothing is built yet");
        assert_eq!(b.second, "Make one to build into");
    }

    #[test]
    fn the_build_stage_waits_on_an_open_plan_drift_incomplete_stale_or_an_unusable_folder() {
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
            LibraryStatus::FolderUnusable,
        ] {
            f.folders = vec![LibraryStatus::Current, waiting];
            let b = block(&f);
            assert!(b.waits, "{waiting:?}");
            assert_eq!(b.state, waiting.look());
        }
        for not in [
            LibraryStatus::Running,
            LibraryStatus::Current,
            LibraryStatus::NeverBuilt,
        ] {
            f.folders = vec![not];
            assert!(!block(&f).waits, "{not:?}");
        }
    }

    #[test]
    fn the_list_holds_this_systems_folders_what_waits_on_you_first_keyed_by_id() {
        let drifted = LibraryFolder {
            plan_open: true,
            ..folder(7, "NES", "nes-b")
        };
        let folders = [
            folder(3, "NES", "nes-a"),
            folder(4, "SNES", "snes"),
            drifted,
            folder(9, "NES", "nes-c"),
        ];
        let rows = folder_rows(&folders, "NES", &[]);
        let ids: Vec<i64> = rows.iter().map(|(_, f)| f.id).collect();
        assert_eq!(
            ids,
            [7, 3, 9],
            "the open plan first, then by where they are"
        );
        assert_eq!(rows[0].0, LibraryStatus::PlanOpen);

        // A job started for one shows it running before the folders are fetched again.
        let working = stage_select_api::Job {
            library_folder: Some(9),
            ..job(1, JobKind::Check, JobState::Running, "2026-11-30T03:00:00Z")
        };
        let rows = folder_rows(&folders, "NES", &[working]);
        assert!(
            rows.iter()
                .any(|(s, f)| f.id == 9 && *s == LibraryStatus::Running)
        );
    }

    #[test]
    fn the_open_folder_is_the_one_the_url_names_else_the_first() {
        assert_eq!(open_folder(&[], None), Open::Nothing);
        assert_eq!(open_folder(&[7, 3], None), Open::First(7));
        assert_eq!(open_folder(&[7, 3], Some("")), Open::First(7));
        assert_eq!(open_folder(&[7, 3], Some("3")), Open::Shown(3));
        // Another system's folder, or no folder at all, is said so: never another folder in its place.
        assert_eq!(open_folder(&[7, 3], Some("4")), Open::Unknown("4".into()));
        assert_eq!(open_folder(&[7], Some("x")), Open::Unknown("x".into()));
        assert_eq!(open_folder(&[], Some("4")), Open::Unknown("4".into()));
    }

    #[test]
    fn a_folder_and_its_parts_are_linked_on_its_systems_build_stage() {
        assert_eq!(
            folder_href("Nintendo - NES", 3),
            "/systems/Nintendo%20-%20NES/build?folder=3"
        );
        assert_eq!(
            part_href("NES", 3, Part::Drift),
            "/systems/NES/build?folder=3&part=drift"
        );
        assert_eq!(new_folder_href("NES", None), "/systems/NES/build?new=1");
        assert_eq!(
            new_folder_href("NES", Some(12)),
            "/systems/NES/build?new=1&selection=12"
        );
        assert_eq!(
            profile_href("NES", "My & co"),
            "/systems/NES/select?profile=My%20%26%20co"
        );
        assert_eq!(kept_href(3), "/activity/kept?place=library-folder%3A3");
        for part in Part::ALL {
            assert_eq!(Part::parse(part.slug()), Some(part));
            assert_eq!(part.anchor(), format!("folder-{}", part.slug()));
        }
    }

    #[test]
    fn an_old_folder_link_lands_on_its_build_stage_with_the_folder_open() {
        assert_eq!(
            old_folder_link("NES", 3, &[]),
            "/systems/NES/build?folder=3"
        );
        for (tab, part) in [
            ("plan", "plan"),
            ("selection", "selection"),
            ("builds", "builds"),
            ("drift", "drift"),
            ("romm", "romm"),
            ("permissions", "permissions"),
        ] {
            assert_eq!(
                old_folder_link("NES", 3, &pairs(&[("tab", tab)])),
                format!("/systems/NES/build?folder=3&part={part}"),
                "{tab}"
            );
        }
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "overview")])),
            "/systems/NES/build?folder=3"
        );
        // A tab it no longer knows opens the folder.
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "nope")])),
            "/systems/NES/build?folder=3"
        );
    }

    #[test]
    fn an_old_folder_links_list_keys_move_into_that_lists_own_keys() {
        // The Overview's built files.
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("sort", "copies"), ("row", "a b.zip")])),
            "/systems/NES/build?folder=3&files-sort=copies&files-row=a%20b.zip"
        );
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "builds"), ("row", "5")])),
            "/systems/NES/build?folder=3&part=builds&builds-row=5"
        );
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "permissions"), ("q", "x")])),
            "/systems/NES/build?folder=3&part=permissions&folder-permissions-q=x"
        );
        assert_eq!(
            old_folder_link(
                "NES",
                3,
                &pairs(&[
                    ("tab", "permissions"),
                    ("kind", "write"),
                    ("outcome", "denied")
                ])
            ),
            "/systems/NES/build?folder=3&part=permissions&folder-permissions-kind=write&folder-permissions-outcome=denied"
        );
        // The plan is the stage's one unscoped list, and the drift lists were scoped already.
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "plan"), ("kind", "write")])),
            "/systems/NES/build?folder=3&part=plan&kind=write"
        );
        // Planning a cleanup elsewhere hands off to the folder's plan, naming it.
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "plan"), ("plan", "12")])),
            "/systems/NES/build?folder=3&part=plan&plan=12"
        );
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "drift"), ("drift-q", "y")])),
            "/systems/NES/build?folder=3&part=drift&drift-q=y"
        );
    }

    #[test]
    fn an_old_link_to_a_folders_kept_files_goes_to_activity() {
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "kept")])),
            "/activity/kept?place=library-folder%3A3"
        );
        assert_eq!(
            old_folder_link("NES", 3, &pairs(&[("tab", "kept"), ("kept-deletion", "9")])),
            "/activity/kept?place=library-folder%3A3&deleting=library-folder-9"
        );
    }

    #[test]
    fn with_no_folder_the_stage_offers_to_make_one_and_says_what_building_waits_on() {
        let never = empty_line(&facts());
        assert!(never.contains("waits for your first audit"), "{never}");
        let audited = empty_line(&verified());
        assert!(!audited.contains("audit"), "{audited}");
        assert!(audited.contains("source set stays as it is"), "{audited}");
    }
}
