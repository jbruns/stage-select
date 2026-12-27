//! What a system's page decides without rendering (ADR 0034): its five stages, which one opens, where an old link
//! lands, and each stage's block in the pipeline.
//!
//! A stage's block is its own module's (`source`, `audit`, `repair`, `select`, `build`), each a `block` from the one
//! [`SystemFacts`], so a later slice changes one stage's block without touching another's. The page's view does the
//! same with `screens::system`.

pub mod audit;
pub mod build;
pub mod repair;
pub mod select;
pub mod settings;
pub mod source;

use stage_select_api::{
    AuditSummary, Job, JobKind, JobState, SelectionRecord, SourceSetRecord, SourceSetSummary,
};

use crate::parts::status::{LibraryStatus, Look, PlanState, SourceSetStatus, Status};
use crate::parts::url_state::encode;
use crate::source_set_model;
use crate::summary_model::NextStep;
use crate::systems_model::SystemStatus;

/// One stage of a system's pipeline, in order. Its slug is the last segment of the page's path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Source,
    Audit,
    Repair,
    Select,
    Build,
}

impl Stage {
    pub const ALL: [Stage; 5] = [
        Stage::Source,
        Stage::Audit,
        Stage::Repair,
        Stage::Select,
        Stage::Build,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Stage::Source => "source",
            Stage::Audit => "audit",
            Stage::Repair => "repair",
            Stage::Select => "select",
            Stage::Build => "build",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Stage::Source => "Source",
            Stage::Audit => "Audit",
            Stage::Repair => "Repair",
            Stage::Select => "Select",
            Stage::Build => "Build",
        }
    }

    /// Its place in the pipeline, from 1.
    pub fn number(self) -> usize {
        Stage::ALL.iter().position(|s| *s == self).unwrap_or(0) + 1
    }

    /// The stage `slug` names; none for one it doesn't know.
    pub fn parse(slug: &str) -> Option<Stage> {
        Stage::ALL.into_iter().find(|s| s.slug() == slug)
    }
}

/// The query key of the Source stage's second view, and its values: a Source Set's kept files, until #453 gives them
/// their own place, and its DAT's additions, which an old link names and which now redirect to the Ingest page's
/// Additions lens.
pub const VIEW: &str = "view";
pub const VIEW_KEPT: &str = "kept";
pub const VIEW_ADDITIONS: &str = "additions";

/// Stage `stage` of the system `name`.
pub fn stage_href(name: &str, stage: Stage) -> String {
    format!("/systems/{}/{}", encode(name), stage.slug())
}

/// Where an old tab of a Source Set's page, the URL's `tab`, lands: its stage, and the Source stage's view it opens.
/// Overview, games and entries are the Audit stage; library folders the Build stage; additions, history, kept files and
/// permissions the Source stage; repair the Repair stage. `None` for a tab it doesn't know.
pub fn old_tab(tab: &str) -> Option<(Stage, Option<&'static str>)> {
    Some(match tab {
        "overview" | "games" | "entries" => (Stage::Audit, None),
        "libraries" => (Stage::Build, None),
        "additions" => (Stage::Source, Some(VIEW_ADDITIONS)),
        "kept" => (Stage::Source, Some(VIEW_KEPT)),
        "history" | "permissions" => (Stage::Source, None),
        "repair" => (Stage::Repair, None),
        _ => return None,
    })
}

/// The URL key of an old link's open entry, which the Audit stage translates into its game (or the entries of no
/// game) once the audit loads.
pub const OLD_ENTRY: &str = "entry";
/// The URL key of an old link's open game, by its number in the audit, which the Audit stage translates into its name.
pub const OLD_GAME: &str = "game";
/// The URL scopes of the Source stage's two lists, so each keeps its own filter, sort, open row and checks.
pub const HISTORY_SCOPE: &str = "history";
pub const PERMISSIONS_SCOPE: &str = "permissions";

/// The list keys a scoped list prefixes with its scope.
pub(crate) const LIST_KEYS: [&str; 5] = ["q", "sort", "row", "sel", "all"];

/// An old tab's query key as the stage it lands on reads it: renamed, or `None` to drop it. The Entries tab's open
/// row names an entry and its checked rows entries, and the Games tab's its games by number, none of which the games
/// list keys by; its sorts the games list has stay. History's and Permissions' list keys move into their scopes.
fn old_key(tab: &str, key: &str, value: &str) -> Option<String> {
    let descending = value.strip_prefix('-').unwrap_or(value);
    match (tab, key) {
        ("entries", "row") => Some(OLD_ENTRY.into()),
        ("games", "row") => Some(OLD_GAME.into()),
        ("entries" | "games", "sel" | "all") => None,
        ("entries", "algorithm") => None,
        ("entries", "sort") => matches!(descending, "finding" | "status").then(|| key.into()),
        ("history", k) if LIST_KEYS.contains(&k) => Some(format!("{HISTORY_SCOPE}-{k}")),
        ("permissions", k) if LIST_KEYS.contains(&k) || matches!(k, "kind" | "outcome") => {
            Some(format!("{PERMISSIONS_SCOPE}-{k}"))
        }
        _ => Some(key.into()),
    }
}

/// Where `/systems/<name>` lands, given its query's `pairs`: the stage its old `tab` names, its other keys kept as
/// that stage reads them (`old_key`) and the tab dropped, or else `open`, the stage the page opens on.
pub fn landing(name: &str, pairs: &[(String, String)], open: Stage) -> String {
    let tab = pairs
        .iter()
        .find(|(k, _)| k == "tab")
        .map(|(_, v)| v.as_str());
    let (stage, view) = tab.and_then(old_tab).unwrap_or((open, None));
    let mut kept: Vec<(String, String)> = pairs
        .iter()
        .filter(|(k, _)| k != "tab" && k != VIEW)
        .filter_map(|(k, v)| match tab {
            Some(tab) => old_key(tab, k, v).map(|k| (k, v.clone())),
            None => Some((k.clone(), v.clone())),
        })
        .collect();
    if let Some(view) = view {
        kept.push((VIEW.to_string(), view.to_string()));
    }
    let query = kept
        .iter()
        .map(|(k, v)| format!("{}={}", encode(k), encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let path = stage_href(name, stage);
    if query.is_empty() {
        path
    } else {
        format!("{path}?{query}")
    }
}

/// The Audit Job that failed for the Source Set `set` and leaves it failed: the newest of its Audit Jobs among `jobs`
/// since it was registered that has ended, when that one failed and no Audit has finished since, `latest` being its latest finished Audit.
/// `jobs` are `/failed-jobs` and the live book together, so one may appear twice.
pub fn failed_audit<'a>(
    jobs: impl IntoIterator<Item = &'a Job>,
    set: &SourceSetRecord,
    latest: Option<&AuditSummary>,
) -> Option<&'a Job> {
    // A job made before this registration was of a source set unregistered since, under the same name.
    let job = jobs
        .into_iter()
        .filter(|j| {
            j.kind == JobKind::Audit
                && j.source_set == set.name
                && j.state.is_final()
                && !stage_select_api::earlier(&j.created_at, &set.added_at)
        })
        .max_by_key(|j| j.id)?;
    let ended = job.finished_at.as_deref().unwrap_or(&job.created_at);
    (job.state == JobState::Failed
        && latest.is_none_or(|audit| stage_select_api::earlier(&audit.finished_at, ended)))
    .then_some(job)
}

/// The first line of a Job's error, to quote beside a count.
pub fn first_line(error: Option<&str>) -> Option<&str> {
    error
        .and_then(|e| e.lines().map(str::trim).find(|l| !l.is_empty()))
        .map(|l| l.trim_end_matches('.'))
}

/// Everything a system's page shows its stages from: its Source Set's summary, what runs for it, its latest failed
/// Audit Job, its repair, its latest Selection and its Library Folders' statuses.
#[derive(Debug, Clone, PartialEq)]
pub struct SystemFacts {
    pub summary: SourceSetSummary,
    /// A Job is queued or running for it.
    pub running: bool,
    /// The Audit Job queued or running for it.
    pub auditing: Option<i64>,
    /// Its latest Audit Job, when it failed and no Audit has finished since ([`failed_audit`]).
    pub failed_audit: Option<Job>,
    /// Where its repair is, if one is under way (`source_set_model::repair_state`).
    pub repair: Option<PlanState>,
    /// Its latest Selection, if any.
    pub selection: Option<SelectionRecord>,
    /// Every Selection made of it, previews included: the Select stage picks each profile's current one.
    pub selections: Vec<SelectionRecord>,
    /// The live status of each Library Folder built from it.
    pub folders: Vec<LibraryStatus>,
}

impl SystemFacts {
    /// Its Source Set's status, a failed Audit included.
    pub fn set_status(&self) -> SourceSetStatus {
        let mut facts = source_set_model::facts(&self.summary, self.running);
        facts.audit_failed = self.failed_audit.is_some();
        SourceSetStatus::of(facts)
    }

    /// The system's status, beside its name: the most urgent of its Source Set's and its Library Folders'.
    pub fn status(&self) -> SystemStatus {
        SystemStatus::of(self.set_status(), self.folders.iter().copied())
    }

    pub fn audited(&self) -> bool {
        self.summary.latest.is_some()
    }
}

/// A stage's block in the pipeline: its state, one figure, and two facts. It `waits` when the stage waits on you, and is
/// `off` when it doesn't apply yet.
#[derive(Debug, Clone, PartialEq)]
pub struct StageBlock {
    pub state: Look,
    pub figure: String,
    pub first: String,
    pub second: String,
    pub waits: bool,
    pub off: bool,
}

impl StageBlock {
    pub fn new(state: impl Status, figure: impl Into<String>) -> Self {
        StageBlock {
            state: state.look(),
            figure: figure.into(),
            first: String::new(),
            second: String::new(),
            waits: false,
            off: false,
        }
    }

    pub fn facts(mut self, first: impl Into<String>, second: impl Into<String>) -> Self {
        self.first = first.into();
        self.second = second.into();
        self
    }

    pub fn waits(mut self, waits: bool) -> Self {
        self.waits = waits;
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }
}

/// The figure of a stage with nothing to count.
pub const NO_FIGURE: &str = "—";

/// Each stage's block, in pipeline order.
pub fn blocks(facts: &SystemFacts) -> [(Stage, StageBlock); 5] {
    [
        (Stage::Source, source::block(facts)),
        (Stage::Audit, audit::block(facts)),
        (Stage::Repair, repair::block(facts)),
        (Stage::Select, select::block(facts)),
        (Stage::Build, build::block(facts)),
    ]
}

/// The stage the page opens on: the first that waits on you, else Audit.
pub fn default_stage(facts: &SystemFacts) -> Stage {
    blocks(facts)
        .into_iter()
        .find(|(_, b)| b.waits)
        .map_or(Stage::Audit, |(s, _)| s)
}

/// The one primary action beside a system's name, and the stage it leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primary {
    /// Its folder can't be used: see why, under Source.
    SeeFolder,
    /// Review its open repair plan.
    Review(i64),
    /// Propose a repair from its latest audit, and open the plan.
    Propose,
    /// Audit it.
    Audit,
}

impl Primary {
    pub fn stage(self) -> Stage {
        match self {
            Primary::SeeFolder => Stage::Source,
            Primary::Review(_) | Primary::Propose => Stage::Repair,
            Primary::Audit => Stage::Audit,
        }
    }
}

/// The usual next step for the system, from its source set's `next` step: none while an audit runs.
pub fn primary(facts: &SystemFacts, next: NextStep) -> Option<Primary> {
    if facts.summary.folder_problem.is_some() {
        return Some(Primary::SeeFolder);
    }
    match next {
        NextStep::Review(id) => Some(Primary::Review(id)),
        NextStep::Auditing(_) => None,
        // A failed audit is audited again before a repair is proposed from the one before it.
        NextStep::Repair if facts.failed_audit.is_none() => Some(Primary::Propose),
        _ => Some(Primary::Audit),
    }
}

/// The primary action shown beside the name with `open` the open stage: only one that leads to another stage.
pub fn shown_primary(primary: Option<Primary>, open: Stage) -> Option<Primary> {
    primary.filter(|p| p.stage() != open)
}

/// "1 game", "2 games": `n` with `one` or `many`.
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;

    use stage_select_api::{
        AuditEvidence, Finding, GameStatus, OpenRepair, SourceSetRecord, Workers,
    };

    use super::*;

    pub(crate) fn audit(id: i64, finished: &str) -> AuditSummary {
        AuditSummary {
            id,
            source_set: "NES".into(),
            started_at: finished.into(),
            finished_at: finished.into(),
            dat_revision_sha256: "abc".into(),
            dat_revision_version: "20260101".into(),
            findings: BTreeMap::from([(Finding::Matched, 3)]),
            games: BTreeMap::from([(GameStatus::Complete, 3)]),
            nothing_to_check_found: 0,
            pruned: false,
            earlier_report: false,
            evidence: AuditEvidence::Full,
            claimed: Some(0),
            warnings: BTreeMap::new(),
            header_rule: None,
        }
    }

    pub(crate) fn job(id: i64, kind: JobKind, state: JobState, finished: &str) -> Job {
        Job {
            id,
            kind,
            state,
            source_set: "NES".into(),
            dat_revision: "abc".into(),
            actor: "you".into(),
            attempt: 1,
            requeued_from: None,
            queue_again: false,
            audit: None,
            profile: None,
            selection: None,
            library_folder: None,
            ingest_folder: None,
            ingest_plan: None,
            settling: None,
            repair: None,
            additions_set: None,
            cancel_requested_at: None,
            plan: None,
            evidence: None,
            error: (state == JobState::Failed).then(|| "the folder can't be read.\nmore".into()),
            romm_scan: None,
            build: None,
            throughput: None,
            memory: None,
            most_at_work: None,
            workers: Workers {
                readers: 1,
                hashers: 1,
            },
            created_at: finished.into(),
            started_at: Some(finished.into()),
            finished_at: state.is_final().then(|| finished.into()),
            version: 1,
        }
    }

    pub(crate) fn set() -> SourceSetRecord {
        SourceSetRecord {
            name: "NES".into(),
            root: "sets".into(),
            path: "nes".into(),
            dat: "No-Intro/Nintendo - NES".into(),
            added_at: "2026-11-01T00:00:00Z".into(),
            last_verified_against: None,
            follow: false,
            stale: vec![],
            unconfirmed: 0,
            coverage: None,
            repairs_may_change: true,
            folder_created: None,
        }
    }

    /// A system never audited, with nothing running and nothing built.
    pub(crate) fn facts() -> SystemFacts {
        SystemFacts {
            summary: SourceSetSummary {
                set: set(),
                latest: None,
                repair: None,
                outside_coverage: None,
                covered_entries: None,
                coverage_unavailable: false,
                folder_problem: None,
                library_folders: vec![],
            },
            running: false,
            auditing: None,
            failed_audit: None,
            repair: None,
            selection: None,
            selections: vec![],
            folders: vec![],
        }
    }

    /// A system audited and verified.
    pub(crate) fn verified() -> SystemFacts {
        let mut f = facts();
        f.summary.latest = Some(audit(4, "2026-11-30T03:45:00Z"));
        f
    }

    #[test]
    fn a_stage_is_named_in_the_path_by_its_slug() {
        for stage in Stage::ALL {
            assert_eq!(Stage::parse(stage.slug()), Some(stage));
        }
        assert_eq!(Stage::parse("overview"), None);
        assert_eq!(Stage::Source.number(), 1);
        assert_eq!(Stage::Build.number(), 5);
        assert_eq!(
            stage_href("Nintendo - NES", Stage::Audit),
            "/systems/Nintendo%20-%20NES/audit"
        );
    }

    #[test]
    fn an_old_tab_lands_on_its_stage() {
        for (tab, stage) in [
            ("overview", Stage::Audit),
            ("games", Stage::Audit),
            ("entries", Stage::Audit),
            ("libraries", Stage::Build),
            ("additions", Stage::Source),
            ("history", Stage::Source),
            ("kept", Stage::Source),
            ("permissions", Stage::Source),
            ("repair", Stage::Repair),
        ] {
            assert_eq!(old_tab(tab).map(|(s, _)| s), Some(stage), "{tab}");
        }
        assert_eq!(old_tab("kept"), Some((Stage::Source, Some(VIEW_KEPT))));
        assert_eq!(
            old_tab("additions"),
            Some((Stage::Source, Some(VIEW_ADDITIONS)))
        );
        assert_eq!(old_tab("nope"), None);
    }

    #[test]
    fn a_system_link_lands_on_its_old_tabs_stage_with_its_other_keys_or_else_on_the_open_stage() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "repair"), ("plan", "3")]),
                Stage::Audit
            ),
            "/systems/NES/repair?plan=3"
        );
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "games"), ("status", "missing")]),
                Stage::Source
            ),
            "/systems/NES/audit?status=missing"
        );
        assert_eq!(
            landing("NES", &pairs(&[("tab", "kept")]), Stage::Audit),
            "/systems/NES/source?view=kept"
        );
        assert_eq!(landing("NES", &[], Stage::Repair), "/systems/NES/repair");
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "nope"), ("q", "a b")]),
                Stage::Build
            ),
            "/systems/NES/build?q=a%20b"
        );
    }

    #[test]
    fn an_old_entries_or_games_link_names_its_row_for_the_audit_stage_to_translate() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        // An entry's row is an entry, not a game: the stage finds its game once the audit loads.
        assert_eq!(
            landing(
                "NES",
                &pairs(&[
                    ("tab", "entries"),
                    ("row", "7"),
                    ("sel", "1,2"),
                    ("finding", "unmatched")
                ]),
                Stage::Audit
            ),
            "/systems/NES/audit?entry=7&finding=unmatched"
        );
        // An entries-only sort or filter goes; one the games list has stays.
        assert_eq!(
            landing(
                "NES",
                &pairs(&[
                    ("tab", "entries"),
                    ("sort", "-name"),
                    ("algorithm", "crc32")
                ]),
                Stage::Audit
            ),
            "/systems/NES/audit"
        );
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "entries"), ("sort", "-finding")]),
                Stage::Audit
            ),
            "/systems/NES/audit?sort=-finding"
        );
        // A game's row was its number in the audit; the games list keys a game by its name.
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "games"), ("row", "3"), ("sort", "name")]),
                Stage::Audit
            ),
            "/systems/NES/audit?game=3&sort=name"
        );
    }

    #[test]
    fn an_old_history_or_permissions_link_keeps_its_list_state_in_that_lists_own_keys() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "history"), ("q", "build"), ("row", "audit-4")]),
                Stage::Audit
            ),
            "/systems/NES/source?history-q=build&history-row=audit-4"
        );
        assert_eq!(
            landing(
                "NES",
                &pairs(&[("tab", "permissions"), ("sort", "-path")]),
                Stage::Audit
            ),
            "/systems/NES/source?permissions-sort=-path"
        );
    }

    #[test]
    fn a_failed_audit_job_fails_the_system_until_an_audit_finishes_after_it() {
        let nes = set();
        let latest = audit(4, "2026-11-30T03:45:00Z");
        let failed = job(9, JobKind::Audit, JobState::Failed, "2026-11-30T03:58:00Z");
        assert_eq!(
            failed_audit([&failed], &nes, Some(&latest)).map(|j| j.id),
            Some(9)
        );
        // Never audited: its first audit failed.
        assert_eq!(failed_audit([&failed], &nes, None).map(|j| j.id), Some(9));
        // An audit finished since.
        let later = audit(5, "2026-11-30T04:10:00.5Z");
        assert_eq!(failed_audit([&failed], &nes, Some(&later)), None);
        // A newer audit job ended otherwise, such as interrupted.
        let cancelled = job(
            10,
            JobKind::Audit,
            JobState::Interrupted,
            "2026-11-30T04:00:00Z",
        );
        assert_eq!(
            failed_audit([&failed, &cancelled], &nes, Some(&latest)),
            None
        );
        // One still running doesn't end the failure: no audit has finished since.
        let running = job(
            11,
            JobKind::Audit,
            JobState::Running,
            "2026-11-30T04:05:00Z",
        );
        assert_eq!(
            failed_audit([&failed, &running], &nes, Some(&latest)).map(|j| j.id),
            Some(9)
        );
        // Only audits of this source set count.
        let build = job(12, JobKind::Build, JobState::Failed, "2026-11-30T04:06:00Z");
        assert_eq!(failed_audit([&build], &nes, Some(&latest)), None);
        let snes = SourceSetRecord {
            name: "SNES".into(),
            ..set()
        };
        assert_eq!(failed_audit([&failed], &snes, Some(&latest)), None);
    }

    #[test]
    fn a_source_set_registered_again_under_the_same_name_inherits_no_failed_audit() {
        let failed = job(9, JobKind::Audit, JobState::Failed, "2026-11-30T03:58:00Z");
        let again = SourceSetRecord {
            added_at: "2026-11-30T05:00:00Z".into(),
            ..set()
        };
        assert_eq!(failed_audit([&failed], &again, None), None);
        let since = job(10, JobKind::Audit, JobState::Failed, "2026-11-30T05:01:00Z");
        assert_eq!(
            failed_audit([&failed, &since], &again, None).map(|j| j.id),
            Some(10)
        );
    }

    #[test]
    fn a_failed_audit_gives_the_system_a_failed_status() {
        let mut f = verified();
        assert_eq!(f.set_status(), SourceSetStatus::Verified);
        f.failed_audit = Some(job(
            9,
            JobKind::Audit,
            JobState::Failed,
            "2026-11-30T03:58:00Z",
        ));
        assert_eq!(f.set_status(), SourceSetStatus::AuditFailed);
        assert_eq!(
            f.status(),
            SystemStatus::SourceSet(SourceSetStatus::AuditFailed)
        );
        assert_eq!(
            first_line(f.failed_audit.as_ref().and_then(|j| j.error.as_deref())),
            Some("the folder can't be read")
        );
    }

    #[test]
    fn the_page_opens_on_the_first_stage_that_waits_else_audit() {
        let mut f = verified();
        assert_eq!(default_stage(&f), Stage::Audit);
        f.folders = vec![LibraryStatus::Drift];
        assert_eq!(default_stage(&f), Stage::Build);
        f.summary.repair = Some(OpenRepair {
            id: 3,
            audit: 4,
            approved: false,
            job: None,
        });
        f.repair = Some(PlanState::Open);
        assert_eq!(default_stage(&f), Stage::Repair);
        f.summary.folder_problem = Some("it is gone".into());
        assert_eq!(default_stage(&f), Stage::Source);
        assert_eq!(default_stage(&facts()), Stage::Audit, "never audited");
    }

    #[test]
    fn the_primary_action_leads_to_another_stage_or_is_not_shown() {
        let f = verified();
        assert_eq!(primary(&f, NextStep::Audit), Some(Primary::Audit));
        assert_eq!(
            shown_primary(primary(&f, NextStep::Audit), Stage::Audit),
            None
        );
        assert_eq!(
            shown_primary(primary(&f, NextStep::Audit), Stage::Source),
            Some(Primary::Audit)
        );
        assert_eq!(primary(&f, NextStep::Review(3)), Some(Primary::Review(3)));
        assert_eq!(Primary::Review(3).stage(), Stage::Repair);
        assert_eq!(primary(&f, NextStep::Repair), Some(Primary::Propose));
        assert_eq!(primary(&f, NextStep::Auditing(7)), None);
        let mut failed = f.clone();
        failed.failed_audit = Some(job(
            9,
            JobKind::Audit,
            JobState::Failed,
            "2026-11-30T03:58:00Z",
        ));
        assert_eq!(primary(&failed, NextStep::Repair), Some(Primary::Audit));
        let mut gone = f;
        gone.summary.folder_problem = Some("it is gone".into());
        assert_eq!(primary(&gone, NextStep::Audit), Some(Primary::SeeFolder));
    }
}
