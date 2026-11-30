//! The Roots screen's form, as typed, turned into the Root `POST /roots` registers or `PUT /roots/{name}` replaces;
//! and what the screen says of a Root and of the plans an edit voided.

use stage_select_api::roots::{RootKind, RootSpec, VoidedPlan, VoidedPlanKind};
use stage_select_api::{Root, SourceSetRecord};

use crate::parts::status::Status;

/// A Root's form as typed. Its kind alone says whether it is writable, and each Source Set switches its own writable
/// path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootDraft {
    pub name: String,
    pub path: String,
    pub kind: RootKind,
    /// Create the folder if it is missing, when registering.
    pub create: bool,
}

impl RootDraft {
    /// The form of `root`, to edit it.
    pub fn of(root: &Root) -> RootDraft {
        RootDraft {
            name: root.name.clone(),
            path: root.path.clone(),
            kind: root.kind,
            create: false,
        }
    }

    /// Fills in the path you chose, and names the root for its last folder if you haven't named it.
    pub fn choose_path(&mut self, path: String) {
        if self.name.trim().is_empty() {
            self.name = crate::welcome_model::root_name(&path);
        }
        self.path = path;
    }

    /// The Root to send: `was` is the Root being edited, whose Ceilings it keeps, as the form doesn't show them.
    /// Only a registration asks for its folder to be created. The Service checks the rest.
    pub fn spec(&self, was: Option<&Root>) -> Result<RootSpec, String> {
        let name = match was {
            Some(root) => root.name.clone(),
            None => self.name.trim().to_owned(),
        };
        if name.is_empty() {
            return Err("Give the root a name.".into());
        }
        let path = self.path.trim();
        if path.is_empty() {
            return Err("Give the path of the root's folder.".into());
        }
        Ok(RootSpec {
            name,
            path: path.to_owned(),
            kind: self.kind,
            readers: was.and_then(|r| r.readers),
            read_mib_per_s: was.and_then(|r| r.read_mib_per_s),
            write_mib_per_s: was.and_then(|r| r.write_mib_per_s),
            create: self.create && was.is_none(),
        })
    }
}

/// A kind as its column and its choice say it.
pub fn kind_label(kind: RootKind) -> &'static str {
    kind.look().label
}

/// A Root's ceilings, as its detail says them: how many payload readers it allows, and how fast it reads and writes.
pub fn ceilings_line(root: &Root) -> String {
    let rate =
        |r: Option<u64>| r.map_or_else(|| "no ceiling".to_string(), |r| format!("{r} MiB/s"));
    let readers = root
        .readers
        .map_or_else(|| "no ceiling".to_string(), |n| n.to_string());
    format!(
        "Payload readers: {readers}. Reading: {}. Writing: {}.",
        rate(root.read_mib_per_s),
        rate(root.write_mib_per_s)
    )
}

/// What a kind is for, under its choice.
pub fn kind_note(kind: RootKind) -> &'static str {
    match kind {
        RootKind::Sources => {
            "Holds your source sets. Read-only: Stage Select changes only the source sets you let it change."
        }
        RootKind::Library => "Holds your play library folders. Writable.",
        RootKind::Ingest => {
            "Where new files arrive. They move out only in plans you approve. Always writable."
        }
        RootKind::Additions => {
            "Where your additions sets live, a folder for each system. Always writable, and there is only one."
        }
    }
}

/// Where Stage Select may write in `root`, as its cell says it; the Source Sets it may change have a column of their
/// own.
pub fn access(root: &Root) -> &'static str {
    if root.writable {
        "Writable"
    } else {
        "Read-only"
    }
}

/// The names of the Source Sets in the Root `root` that Stage Select may change, in `sets`' order.
pub fn changeable_sets(root: &str, sets: &[SourceSetRecord]) -> Vec<String> {
    sets.iter()
        .filter(|s| s.root == root && s.repairs_may_change)
        .map(|s| s.name.clone())
        .collect()
}

/// A row of the Roots list: a Root, and the Source Sets in it that Stage Select may change.
#[derive(Debug, Clone, PartialEq)]
pub struct RootRow {
    pub root: Root,
    pub changeable: Vec<String>,
}

impl RootRow {
    /// The text the list's filter matches: its name, path, kind and access.
    pub fn search(&self) -> String {
        let r = &self.root;
        format!("{} {} {} {}", r.name, r.path, kind_label(r.kind), access(r))
    }
}

/// The Roots list's rows, in `roots`' order, each with the Source Sets of `sets` in it that Stage Select may change.
pub fn root_rows(roots: &[Root], sets: &[SourceSetRecord]) -> Vec<RootRow> {
    roots
        .iter()
        .map(|root| RootRow {
            root: root.clone(),
            changeable: changeable_sets(&root.name, sets),
        })
        .collect()
}

/// What a read-only Root's form says of the `count` Source Sets in it that Stage Select may change.
pub fn changeable_line(count: usize) -> String {
    match count {
        0 => "Stage Select may change no source sets in this root.".into(),
        1 => "Stage Select may change 1 source set in this root:".into(),
        n => format!("Stage Select may change {n} source sets in this root:"),
    }
}

/// A line for each approved plan a change voided: which, what it would have written to, and that it changed nothing.
pub fn voided_lines(voided: &[VoidedPlan]) -> Vec<String> {
    voided
        .iter()
        .map(|v| {
            let kind = match v.kind {
                VoidedPlanKind::Build => "build",
                VoidedPlanKind::Repair => "repair",
            };
            format!(
                "The {kind} plan #{}, writing to {}: its job #{} failed, having changed nothing.",
                v.plan, v.writes_to, v.job
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_path_names_an_unnamed_root_for_its_last_folder() {
        let mut draft = RootDraft::default();
        draft.choose_path("/mnt/roms".into());
        assert_eq!(
            (draft.name.as_str(), draft.path.as_str()),
            ("roms", "/mnt/roms")
        );
        draft.choose_path("/srv/games".into());
        assert_eq!(
            (draft.name.as_str(), draft.path.as_str()),
            ("roms", "/srv/games"),
            "a name you have is kept"
        );
    }

    fn root() -> Root {
        Root {
            name: "sets".into(),
            path: "/srv/sets".into(),
            kind: RootKind::Sources,
            writable: false,
            writable_paths: vec!["Nintendo - GBA".into(), "Sega - Saturn".into()],
            readers: Some(4),
            read_mib_per_s: None,
            write_mib_per_s: Some(90),
            updated_by: "Operator token".into(),
            updated_at: "2025-01-02T03:04:05Z".into(),
        }
    }

    #[test]
    fn a_new_root_is_sent_trimmed_with_its_kind_and_created_if_asked() {
        let mut draft = RootDraft {
            name: " drop ".into(),
            path: " /srv/drop ".into(),
            kind: RootKind::Ingest,
            create: false,
        };
        assert_eq!(
            draft.spec(None),
            Ok(RootSpec::new("drop", "/srv/drop").of_kind(RootKind::Ingest))
        );

        draft.kind = RootKind::Sources;
        assert_eq!(draft.spec(None), Ok(RootSpec::new("drop", "/srv/drop")));
        draft.kind = RootKind::Library;
        assert_eq!(
            draft.spec(None),
            Ok(RootSpec::new("drop", "/srv/drop").library())
        );
        draft.kind = RootKind::Sources;
        draft.create = true;
        assert_eq!(
            draft.spec(None),
            Ok(RootSpec::new("drop", "/srv/drop").creating())
        );
        draft.create = false;

        draft.name = "  ".into();
        assert_eq!(draft.spec(None), Err("Give the root a name.".into()));
        draft.name = "drop".into();
        draft.path = String::new();
        assert_eq!(
            draft.spec(None),
            Err("Give the path of the root's folder.".into())
        );
    }

    #[test]
    fn an_edit_keeps_the_roots_name_and_ceilings_and_creates_nothing() {
        let was = root();
        let mut draft = RootDraft::of(&was);
        assert_eq!(draft.spec(Some(&was)), Ok(RootSpec::from(&was)));

        draft.name = "renamed".into();
        draft.kind = RootKind::Library;
        draft.create = true;
        assert_eq!(draft.spec(Some(&was)), Ok(RootSpec::from(&was).library()));
    }

    #[test]
    fn a_voided_plan_says_what_it_would_have_written_to() {
        let voided = [VoidedPlan {
            kind: VoidedPlanKind::Repair,
            plan: 12,
            job: 30,
            writes_to: "source set GBA".into(),
        }];
        assert_eq!(
            voided_lines(&voided),
            [
                "The repair plan #12, writing to source set GBA: its job #30 failed, having changed nothing."
            ]
        );
    }

    fn set(name: &str, root: &str, may_change: bool) -> SourceSetRecord {
        SourceSetRecord {
            name: name.into(),
            root: root.into(),
            path: name.into(),
            dat: "No-Intro/Nintendo - Game Boy".into(),
            added_at: "2026-01-01T00:00:00Z".into(),
            last_verified_against: None,
            follow: false,
            stale: Vec::new(),
            unconfirmed: 0,
            coverage: None,
            repairs_may_change: may_change,
            folder_created: None,
        }
    }

    #[test]
    fn a_root_lists_the_source_sets_in_it_that_stage_select_may_change() {
        let sets = [
            set("GBA", "sets", true),
            set("Saturn", "sets", false),
            set("NES", "other", true),
            set("SNES", "sets", true),
        ];
        assert_eq!(changeable_sets("sets", &sets), ["GBA", "SNES"]);
        assert_eq!(
            changeable_line(0),
            "Stage Select may change no source sets in this root."
        );
        assert_eq!(
            changeable_line(1),
            "Stage Select may change 1 source set in this root:"
        );
        assert_eq!(
            changeable_line(3),
            "Stage Select may change 3 source sets in this root:"
        );
    }

    #[test]
    fn a_roots_ceilings_say_none_where_it_has_none() {
        assert_eq!(
            ceilings_line(&root()),
            "Payload readers: 4. Reading: no ceiling. Writing: 90 MiB/s."
        );
    }

    #[test]
    fn each_root_row_carries_the_source_sets_in_it_stage_select_may_change() {
        let mut library = root();
        library.name = "library".into();
        library.kind = RootKind::Library;
        let sets = [set("GBA", "sets", true), set("Saturn", "sets", false)];

        let rows = root_rows(&[root(), library], &sets);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].changeable, ["GBA"]);
        assert!(rows[1].changeable.is_empty());
        assert_eq!(rows[1].root.kind, RootKind::Library);
        assert_eq!(rows[0].search(), "sets /srv/sets Source sets Read-only");
    }
}
