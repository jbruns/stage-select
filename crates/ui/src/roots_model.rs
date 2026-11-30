//! The Roots screen's form, as typed, turned into the Root `POST /roots` registers or `PUT /roots/{name}` replaces;
//! and what the screen says of a Root and of the plans an edit voided.

use stage_select_api::roots::{RootKind, RootSpec, VoidedPlan, VoidedPlanKind};
use stage_select_api::settings::{Ceiling, CeilingSource, RootCeilings};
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

/// Where a ceiling of a Root comes from, as its line says it: `own` when the Root sets its own value, as only payload
/// readers fall back to a value of yours for the host.
fn ceiling_source(source: Option<CeilingSource>, own: bool) -> &'static str {
    match source {
        Some(CeilingSource::Yours) if own => "yours",
        Some(CeilingSource::Yours) => "your host setting",
        Some(CeilingSource::Calibration) => "calibration",
        Some(CeilingSource::Cpus) => "CPU count",
        Some(CeilingSource::Default) | None => "default",
    }
}

/// One ceiling the Service applies, with where it comes from: "4 (CPU count)", or "no ceiling" when nothing sets it.
fn effective(ceiling: &Ceiling, own: bool, unit: &str) -> String {
    match ceiling.ceiling {
        Some(value) => format!("{value}{unit} ({})", ceiling_source(ceiling.source, own)),
        None => "no ceiling".into(),
    }
}

/// A Root's ceilings, as its detail says them: how many payload readers it allows, and how fast it reads and writes.
/// Each is the one the Service applies, and where it comes from, once the settings have loaded; until then, a value
/// the Root sets itself is yours, one it doesn't set is the default, and writing without one of yours has none.
pub fn ceilings_line(row: &RootRow) -> String {
    let root = &row.root;
    let Some(c) = &row.ceilings else {
        let own = |v: Option<u64>, unit: &str| {
            v.map_or_else(|| "default".to_string(), |v| format!("{v}{unit} (yours)"))
        };
        return format!(
            "Payload readers: {}. Reading: {}. Writing: {}. Payload readers default to your host setting, the \
             calibration or the CPU count, and reading to the calibration, if one measured it.",
            own(root.readers, ""),
            own(root.read_mib_per_s, " MiB/s"),
            // Only ever yours: writes are never measured.
            root.write_mib_per_s.map_or_else(
                || "no ceiling".to_string(),
                |v| format!("{v} MiB/s (yours)")
            ),
        );
    };
    format!(
        "Payload readers: {}. Reading: {}. Writing: {}.",
        effective(&c.readers, root.readers.is_some(), ""),
        effective(&c.read_mib_per_s, root.read_mib_per_s.is_some(), " MiB/s"),
        effective(&c.write_mib_per_s, root.write_mib_per_s.is_some(), " MiB/s"),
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

/// A row of the Roots list: a Root, the Source Sets in it that Stage Select may change, and the Ceilings the Service
/// applies to it, once the settings have loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct RootRow {
    pub root: Root,
    pub changeable: Vec<String>,
    pub ceilings: Option<RootCeilings>,
}

impl RootRow {
    /// The text the list's filter matches: its name, path, kind and access.
    pub fn search(&self) -> String {
        let r = &self.root;
        format!("{} {} {} {}", r.name, r.path, kind_label(r.kind), access(r))
    }
}

/// The Roots list's rows, in `roots`' order, each with the Source Sets of `sets` in it that Stage Select may change,
/// and its Ceilings of `ceilings`, the settings' Ceilings of each Root, once they have loaded.
pub fn root_rows(
    roots: &[Root],
    sets: &[SourceSetRecord],
    ceilings: Option<&[RootCeilings]>,
) -> Vec<RootRow> {
    roots
        .iter()
        .map(|root| RootRow {
            root: root.clone(),
            changeable: changeable_sets(&root.name, sets),
            ceilings: ceilings.and_then(|c| c.iter().find(|c| c.root == root.name).cloned()),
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

    fn applied(ceiling: Option<u64>, source: Option<CeilingSource>) -> Ceiling {
        Ceiling {
            ceiling,
            in_force: ceiling,
            source,
            yours: None,
            measured: None,
        }
    }

    #[test]
    fn a_roots_ceilings_say_what_the_service_applies_and_where_it_comes_from() {
        let mut row = RootRow {
            root: root(),
            changeable: Vec::new(),
            ceilings: Some(RootCeilings {
                root: "sets".into(),
                readers: applied(Some(4), Some(CeilingSource::Yours)),
                read_mib_per_s: applied(Some(410), Some(CeilingSource::Calibration)),
                write_mib_per_s: applied(Some(90), Some(CeilingSource::Yours)),
                observed_write_mib_per_s: None,
            }),
        };
        assert_eq!(
            ceilings_line(&row),
            "Payload readers: 4 (yours). Reading: 410 MiB/s (calibration). Writing: 90 MiB/s (yours)."
        );

        row.root.readers = None;
        row.root.write_mib_per_s = None;
        row.ceilings.as_mut().unwrap().write_mib_per_s = applied(None, None);
        assert_eq!(
            ceilings_line(&row),
            "Payload readers: 4 (your host setting). Reading: 410 MiB/s (calibration). Writing: no ceiling.",
            "readers the root doesn't set follow the host's"
        );
        row.ceilings.as_mut().unwrap().readers = applied(Some(8), Some(CeilingSource::Cpus));
        assert!(ceilings_line(&row).starts_with("Payload readers: 8 (CPU count)."));
    }

    #[test]
    fn before_the_settings_load_a_ceiling_the_root_doesnt_set_is_the_default() {
        let row = RootRow {
            root: root(),
            changeable: Vec::new(),
            ceilings: None,
        };
        assert_eq!(
            ceilings_line(&row),
            "Payload readers: 4 (yours). Reading: default. Writing: 90 MiB/s (yours). Payload readers default to \
             your host setting, the calibration or the CPU count, and reading to the calibration, if one measured it."
        );
    }

    #[test]
    fn each_root_row_carries_its_ceilings_once_they_load() {
        let ceilings = [RootCeilings {
            root: "sets".into(),
            readers: applied(Some(4), Some(CeilingSource::Yours)),
            read_mib_per_s: applied(None, None),
            write_mib_per_s: applied(None, None),
            observed_write_mib_per_s: None,
        }];
        let mut other = root();
        other.name = "other".into();
        let rows = root_rows(&[root(), other], &[], Some(&ceilings));
        assert_eq!(rows[0].ceilings.as_ref(), Some(&ceilings[0]));
        assert_eq!(rows[1].ceilings, None);
        assert_eq!(root_rows(&[root()], &[], None)[0].ceilings, None);
    }

    #[test]
    fn each_root_row_carries_the_source_sets_in_it_stage_select_may_change() {
        let mut library = root();
        library.name = "library".into();
        library.kind = RootKind::Library;
        let sets = [set("GBA", "sets", true), set("Saturn", "sets", false)];

        let rows = root_rows(&[root(), library], &sets, None);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].changeable, ["GBA"]);
        assert!(rows[1].changeable.is_empty());
        assert_eq!(rows[1].root.kind, RootKind::Library);
        assert_eq!(rows[0].search(), "sets /srv/sets Source sets Read-only");
    }
}
