//! What the source set screens decide without rendering: a source set's row status, where its repair is, its page's
//! tabs, and one timeline of what happened to it.

use stage_select_api::build::{BuildState, BuildSummary};
use stage_select_api::ingest::{IngestAction, IngestPlan};
use stage_select_api::repair::{RepairPlan, RepairStep};
use stage_select_api::roots::VoidedPlan;
use stage_select_api::selection::ARCADE_COVERAGE_REFUSAL;
use stage_select_api::{
    AuditEvidence, AuditSummary, Dat, DatChange, DatFormat, Finding, FollowedRevision, Job,
    JobKind, JobState, OpenRepair, SourceSetStale, SourceSetSummary, StatWalk,
};

use crate::library_model;
use crate::model::needs_review_from_counts;
use crate::parts::status::{
    LibraryStatus, PlanState, SourceSetFacts, SourceSetStatus, StaleCause, by_attention,
};
use crate::parts::url_state::encode;
use crate::roots_model::voided_lines;

/// The API path of the Source Set `name`, or of `what` under it. Its page is a system's, at `/systems/…`
/// (ADR 0034), but the API keeps `/source-sets/…`: never build one from the other.
pub fn api_path(name: &str, what: Option<&str>) -> String {
    let base = format!("/source-sets/{}", encode(name));
    match what {
        Some(what) => format!("{base}/{what}"),
        None => base,
    }
}

/// The switch that lets Stage Select change a Source Set's folder, as registering and its overview label it.
pub const MAY_CHANGE: &str = "Stage Select may change this source set";

/// What the switch governs, beneath it.
pub const MAY_CHANGE_NOTE: &str = "Lets repairs fix its files, and lets single copy place its games into your play \
    library folders. Turned off, Stage Select only reads it: repairs are refused and single copy copies each game.";

/// The registration choice that creates a missing folder, and what it needs.
pub const CREATE_SET: &str = "Create an empty source set";
pub const CREATE_SET_NOTE: &str = "If the folder doesn't exist yet, Stage Select creates it, and any missing \
    folders above it in the root, for ingest to fill. It needs \"Stage Select may change this source set\" on.";

/// What switching it said: whether Stage Select may now change the Source Set `set`, and each approved plan, not
/// yet started, that turning it off voided.
pub fn may_change_said(set: &str, on: bool, voided: &[VoidedPlan]) -> String {
    let mut said = if on {
        format!("Stage Select may now change source set {set}.")
    } else {
        format!("Stage Select may no longer change source set {set}.")
    };
    if !voided.is_empty() {
        said.push_str(" These approved plans would have changed it, so they were voided:");
        for line in voided_lines(voided) {
            said.push(' ');
            said.push_str(&line);
        }
    }
    said
}

/// The DATs a source set bound to `current` may be bound to instead: every other imported DAT of its DAT format, by
/// name.
pub fn dat_choices(dats: &[Dat], current: &str) -> Vec<String> {
    let Some(format) = dats.iter().find(|d| d.dat == current).map(|d| d.format) else {
        return Vec::new();
    };
    let mut choices: Vec<String> = dats
        .iter()
        .filter(|d| d.format == format && d.dat != current)
        .map(|d| d.dat.clone())
        .collect();
    choices.sort();
    choices
}

/// What binding a source set to another DAT does, a line each, as its preview says it before you confirm.
pub fn dat_change_lines(change: &DatChange) -> Vec<String> {
    let mut lines = vec![format!(
        "Its history, kept files and marker stay, and each earlier audit keeps the DAT revision it used. It is stale \
         until you audit it against {}.",
        change.to
    )];
    if let Some(regions) = &change.cleared_coverage {
        lines.push(format!(
            "Its coverage is cleared, as no game of {} is in {}: it covers every game.",
            change.to,
            regions.join(", ")
        ));
    }
    for v in &change.voided {
        let kind = match v.kind {
            stage_select_api::roots::VoidedPlanKind::Build => "build",
            stage_select_api::roots::VoidedPlanKind::Repair => "repair",
        };
        lines.push(format!(
            "The approved {kind} plan #{}, writing to {}, is voided: it was made from {}.",
            v.plan, v.writes_to, change.from
        ));
    }
    for f in &change.library_folders {
        lines.push(format!(
            "Play library folder {}/{} is stale until you build a selection of {} there.",
            f.root, f.path, change.to
        ));
    }
    lines
}

/// What binding a source set to another DAT said, once made.
pub fn dat_changed_said(change: &DatChange) -> String {
    let mut said = format!(
        "Source set {} is now bound to {}, was {}. Audit it to check it against its new DAT.",
        change.source_set.name, change.to, change.from
    );
    if let Some(regions) = &change.cleared_coverage {
        said.push_str(&format!(
            " Its coverage of {} was cleared: it covers every game.",
            regions.join(", ")
        ));
    }
    if !change.voided.is_empty() {
        said.push_str(" These approved plans were made from its old DAT, so they were voided:");
        for line in voided_lines(&change.voided) {
            said.push(' ');
            said.push_str(&line);
        }
    }
    for f in &change.library_folders {
        said.push_str(&format!(
            " Play library folder {}/{} is stale until you build a selection of the new DAT there.",
            f.root, f.path
        ));
    }
    said
}

/// Why a Source Set takes no Coverage, from the DAT Formats of its DAT's revisions: a MAME ListXML's covers every Game,
/// as the arcade Selection decides what a Play Library keeps (ADR 0027). `None` for any other.
pub fn no_coverage(formats: impl IntoIterator<Item = DatFormat>) -> Option<&'static str> {
    formats
        .into_iter()
        .any(|f| f == DatFormat::Listxml)
        .then_some(ARCADE_COVERAGE_REFUSAL)
}

/// What is true of a source set: `running` when a job is queued or running for it. With a coverage, its latest
/// audit's entries count only as `covered_entries` says.
pub fn facts(summary: &SourceSetSummary, running: bool) -> SourceSetFacts {
    let latest = summary.latest.as_ref();
    let (needs_review, claims) = match (&summary.covered_entries, latest) {
        (Some(covered), Some(_)) => (
            needs_review_from_counts(&covered.findings) > 0,
            covered.claimed > 0,
        ),
        _ => (
            latest.is_some_and(|a| needs_review_from_counts(&a.findings) > 0),
            latest.is_some_and(rests_on_claims),
        ),
    };
    SourceSetFacts {
        running,
        repair_open: summary.repair.is_some(),
        needs_review,
        stale: !summary.set.stale.is_empty(),
        claims,
        audited: latest.is_some(),
        folder_problem: summary.folder_problem.is_some(),
        audit_failed: false,
    }
}

/// Why the source set's folder can't be used, for its detail pane and its page; `None` when it can.
pub fn folder_problem_line(summary: &SourceSetSummary) -> Option<String> {
    summary
        .folder_problem
        .as_ref()
        .map(|why| format!("Its folder can't be used: {why}."))
}

/// Whether some of `audit`'s entries rest on Claim Evidence: those it counts, or, once it's pruned and they can't be
/// counted, whether it was a quick inventory.
pub fn rests_on_claims(audit: &AuditSummary) -> bool {
    match audit.claimed {
        Some(n) => n > 0,
        None => audit.evidence == AuditEvidence::Quick,
    }
}

/// What `audit`'s entries rest on: how many on payloads read, how many on claims, and how many couldn't be read.
pub fn evidence_coverage(audit: &AuditSummary) -> String {
    let total: usize = audit.findings.values().sum();
    let unreadable = audit
        .findings
        .get(&Finding::Unreadable)
        .copied()
        .unwrap_or(0);
    let entries = |n: usize| if n == 1 { "entry" } else { "entries" };
    let Some(claimed) = audit.claimed else {
        return format!(
            "Unknown: the audit is pruned, so its {total} {} are no longer kept",
            entries(total)
        );
    };
    let payload = total.saturating_sub(claimed + unreadable);
    let mut said = format!("{payload} of {total} {} on payloads read", entries(total));
    if claimed > 0 {
        said.push_str(&format!(
            "; {claimed} on claims, which never verify an entry"
        ));
    }
    if unreadable > 0 {
        said.push_str(&format!("; {unreadable} unreadable"));
    }
    said
}

/// The status that shows a source set's stale causes beside it.
pub const STALE: SourceSetStatus = SourceSetStatus::Stale;

pub fn status(summary: &SourceSetSummary, running: bool) -> SourceSetStatus {
    SourceSetStatus::of(facts(summary, running))
}

/// Every source set with its row status, `running` naming those a job is under way for, in the list's default order:
/// what needs attention first, then by name. The Source sets badge counts the same statuses.
pub fn checked_in(
    summaries: &[SourceSetSummary],
    running: &[String],
) -> Vec<(SourceSetStatus, SourceSetSummary)> {
    let mut rows: Vec<(SourceSetStatus, SourceSetSummary)> = summaries
        .iter()
        .map(|s| (status(s, running.contains(&s.set.name)), s.clone()))
        .collect();
    rows.sort_by(|(a, x), (b, y)| by_attention((*a, &x.set.name), (*b, &y.set.name)));
    rows
}

/// What a check counted, leaving out what it found none of: "2 changed, 1 added".
pub fn change_counts(changed: u64, added: u64, removed: u64) -> String {
    [(changed, "changed"), (added, "added"), (removed, "removed")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Why a source set is stale: each cause, with a line that says what it found.
pub fn stale_causes(stale: &[SourceSetStale]) -> Vec<(StaleCause, String)> {
    stale
        .iter()
        .map(|s| match s {
            SourceSetStale::FilesChanged {
                changed,
                added,
                removed,
                ..
            } => (
                StaleCause::FilesChanged,
                format!("Files {}", change_counts(*changed, *added, *removed)),
            ),
            SourceSetStale::NewerRevision { version, .. } => (
                StaleCause::NewerRevision,
                format!("DAT revision {version} waits"),
            ),
            SourceSetStale::DatChanged { from, .. } => {
                (StaleCause::DatChanged, format!("DAT changed from {from}"))
            }
            SourceSetStale::KeptFilesRestored { files, .. } => (
                StaleCause::KeptFilesRestored,
                match files {
                    1 => "1 kept file restored".to_string(),
                    n => format!("{n} kept files restored"),
                },
            ),
        })
        .collect()
}

/// What a check found of files whose permissions or owner alone changed, which leaves the source set fresh: none when
/// it found none.
pub fn unconfirmed_line(files: u64) -> Option<String> {
    match files {
        0 => None,
        1 => Some(
            "1 file's permissions or owner changed; its size and time are the same. Your next audit re-reads just \
             this one."
                .into(),
        ),
        n => Some(format!(
            "{n} files' permissions or owner changed; their size and time are the same. Your next audit re-reads \
             just these."
        )),
    }
}

/// Where the source set's repair is, if one is under way: `proposing` while you wait for a plan, and `job_running`
/// while the open repair's job is queued or running.
pub fn repair_state(
    open: Option<&OpenRepair>,
    job_running: bool,
    proposing: bool,
) -> Option<PlanState> {
    if proposing {
        return Some(PlanState::Proposing);
    }
    let open = open?;
    Some(match (open.approved, job_running) {
        (true, true) => PlanState::Running,
        (true, false) => PlanState::Approved,
        (false, _) => PlanState::Open,
    })
}

/// A tab of a source set's page, named in the URL's `tab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTab {
    Overview,
    Games,
    Entries,
    Libraries,
    Additions,
    History,
    Kept,
    Permissions,
    Repair,
}

impl PageTab {
    pub const ALL: [PageTab; 9] = [
        PageTab::Overview,
        PageTab::Games,
        PageTab::Entries,
        PageTab::Libraries,
        PageTab::Additions,
        PageTab::History,
        PageTab::Kept,
        PageTab::Permissions,
        PageTab::Repair,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            PageTab::Overview => "overview",
            PageTab::Games => "games",
            PageTab::Entries => "entries",
            PageTab::Libraries => "libraries",
            PageTab::Additions => "additions",
            PageTab::History => "history",
            PageTab::Kept => "kept",
            PageTab::Permissions => "permissions",
            PageTab::Repair => "repair",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PageTab::Overview => "Overview",
            PageTab::Games => "Games",
            PageTab::Entries => "Entries",
            PageTab::Libraries => "Library folders",
            PageTab::Additions => "Additions",
            PageTab::History => "History",
            PageTab::Kept => "Kept files",
            PageTab::Permissions => "Permissions",
            PageTab::Repair => "Repair",
        }
    }

    /// The tab `tab` names; the overview when it names none.
    pub fn from_query(tab: Option<&str>) -> PageTab {
        PageTab::ALL
            .into_iter()
            .find(|t| Some(t.slug()) == tab)
            .unwrap_or(PageTab::Overview)
    }
}

/// What happened to a source set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Happened {
    Audit {
        id: i64,
        revision: String,
        needs_review: usize,
        pruned: bool,
    },
    Repair {
        id: i64,
        changes: usize,
        approved: bool,
        finished: bool,
    },
    /// Games a repair moved in from ingest folders.
    Ingest { repair: i64, games: usize },
    /// An approved ingest plan that changed the source set: a DAT import, or additions to its DAT's additions set.
    Ingested {
        id: i64,
        root: String,
        addition: bool,
        items: usize,
        finished: bool,
    },
    Build {
        id: i64,
        folder: i64,
        path: String,
        state: BuildState,
    },
    /// A check found files changed, added or removed since the audit it names.
    FilesChanged {
        walk: i64,
        audit: i64,
        changed: u64,
        added: u64,
        removed: u64,
    },
    /// A newer revision of the DAT it follows was imported.
    NewerRevision { sha256: String, version: String },
}

/// One moment of a source set's timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    pub at: String,
    pub what: Happened,
}

impl Moment {
    /// Unique across the timeline.
    pub fn key(&self) -> String {
        match &self.what {
            Happened::Audit { id, .. } => format!("audit-{id}"),
            Happened::Repair { id, .. } => format!("repair-{id}"),
            Happened::Ingest { repair, .. } => format!("ingest-{repair}"),
            Happened::Ingested { id, .. } => format!("ingested-{id}"),
            Happened::Build { id, .. } => format!("build-{id}"),
            Happened::FilesChanged { walk, .. } => format!("walk-{walk}"),
            Happened::NewerRevision { sha256, .. } => format!("revision-{sha256}"),
        }
    }
}

/// One timeline, newest first, of a source set's audits, its repairs and the games they moved in from ingest folders,
/// the ingest plans that changed it, the builds of its library folders, each given with its folder's path, the checks
/// that found its files changed, and each newer revision of the DAT it follows that made it stale, whether or not it
/// still is.
pub fn timeline(
    audits: &[AuditSummary],
    repairs: &[RepairPlan],
    ingests: &[IngestPlan],
    builds: &[(String, BuildSummary)],
    walks: &[StatWalk],
    followed: &[FollowedRevision],
) -> Vec<Moment> {
    let mut moments: Vec<Moment> = audits
        .iter()
        .map(|a| Moment {
            at: a.finished_at.clone(),
            what: Happened::Audit {
                id: a.id,
                revision: a.dat_revision_version.clone(),
                needs_review: needs_review_from_counts(&a.findings),
                pruned: a.pruned,
            },
        })
        .collect();
    for p in repairs {
        let at = p
            .finished_at
            .clone()
            .or_else(|| p.approval.as_ref().map(|a| a.at.clone()))
            .unwrap_or_else(|| p.created_at.clone());
        let fills = p
            .content
            .steps
            .iter()
            .filter(|s| matches!(s.step, RepairStep::Fill { .. }))
            .count();
        if fills > 0 && p.approval.is_some() {
            moments.push(Moment {
                at: at.clone(),
                what: Happened::Ingest {
                    repair: p.id,
                    games: fills,
                },
            });
        }
        moments.push(Moment {
            at,
            what: Happened::Repair {
                id: p.id,
                changes: p.content.steps.len(),
                approved: p.approval.is_some(),
                finished: p.finished_at.is_some(),
            },
        });
    }
    moments.extend(ingests.iter().map(|p| {
        Moment {
            at: p
                .finished_at
                .clone()
                .or_else(|| p.approval.as_ref().map(|a| a.at.clone()))
                .unwrap_or_else(|| p.created_at.clone()),
            what: Happened::Ingested {
                id: p.id,
                root: p.content.root.clone(),
                addition: p.content.action == IngestAction::Addition,
                items: p.content.items.len(),
                finished: p.finished_at.is_some(),
            },
        }
    }));
    moments.extend(builds.iter().map(|(path, b)| {
        Moment {
            at: b
                .finished_at
                .clone()
                .unwrap_or_else(|| b.started_at.clone()),
            what: Happened::Build {
                id: b.id,
                folder: b.folder,
                path: path.clone(),
                state: b.state,
            },
        }
    }));
    // A check that found only files whose permissions or owner changed made nothing stale.
    moments.extend(walks.iter().filter(|w| w.looks_changed()).map(|w| Moment {
        at: w.found_at.clone(),
        what: Happened::FilesChanged {
            walk: w.id,
            audit: w.audit,
            changed: w.changed,
            added: w.added,
            removed: w.removed,
        },
    }));
    moments.extend(followed.iter().map(|r| Moment {
        at: r.found_at.clone(),
        what: Happened::NewerRevision {
            sha256: r.sha256.clone(),
            version: r.version.clone(),
        },
    }));
    // Timestamps are ISO 8601 in UTC, so they sort as text.
    moments.sort_by(|a, b| b.at.cmp(&a.at));
    moments
}

/// The source sets running a job: those of the jobs given that are queued or running. A check for changes counts
/// only while it runs: one waits, at low priority, for every other job.
pub fn running<'a>(jobs: impl IntoIterator<Item = &'a stage_select_api::Job>) -> Vec<String> {
    let mut names: Vec<String> = jobs
        .into_iter()
        .filter(|j| !j.state.is_final() && !j.source_set.is_empty())
        .filter(|j| !(j.kind == JobKind::StatWalk && j.state == JobState::Queued))
        .map(|j| j.source_set.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// What a source set's latest audit found missing, exported as a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingExport {
    Fixdat,
    HaveMiss,
}

/// Which games an export of what's missing lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportScope {
    /// The games the source set's Coverage covers.
    Coverage,
    /// Every game of the DAT.
    Dat,
    /// The winners of the selection with this id.
    Selection(i64),
}

impl ExportScope {
    /// The scope an export starts at: the Coverage when the source set has one, else the whole DAT.
    pub fn default_for(covered: bool) -> ExportScope {
        if covered {
            ExportScope::Coverage
        } else {
            ExportScope::Dat
        }
    }

    /// The value of the scope's `<option>`.
    pub fn value(self) -> String {
        match self {
            ExportScope::Coverage => "coverage".into(),
            ExportScope::Dat => "dat".into(),
            ExportScope::Selection(id) => id.to_string(),
        }
    }

    /// The scope an `<option>`'s value names; the whole DAT for one it doesn't know.
    pub fn parse(value: &str) -> ExportScope {
        match value {
            "coverage" => ExportScope::Coverage,
            _ => value
                .parse()
                .map_or(ExportScope::Dat, ExportScope::Selection),
        }
    }
}

/// The API path that downloads `export` of `scope` for the source set whose escaped name is `set`. The have/miss CSV
/// reports every game, covered or not, so only a selection limits it.
pub fn missing_export_path(set: &str, export: MissingExport, scope: ExportScope) -> String {
    let query = match (export, scope) {
        (_, ExportScope::Selection(id)) => format!("?selection={id}"),
        (MissingExport::Fixdat, ExportScope::Coverage) => "?scope=coverage".into(),
        (MissingExport::Fixdat, ExportScope::Dat) => "?scope=dat".into(),
        (MissingExport::HaveMiss, _) => String::new(),
    };
    let file = match export {
        MissingExport::Fixdat => "fixdat",
        MissingExport::HaveMiss => "have-miss.csv",
    };
    format!("/source-sets/{set}/{file}{query}")
}

/// The selections an export can be limited to: those of the latest audit's DAT revision that still hold their rows.
pub fn export_selections<'a>(
    latest: &AuditSummary,
    selections: &'a [stage_select_api::SelectionRecord],
) -> Vec<&'a stage_select_api::SelectionRecord> {
    selections
        .iter()
        .filter(|s| !s.pruned && s.dat_revision_sha256 == latest.dat_revision_sha256)
        .collect()
}

/// How a selection is offered in the export's choice.
pub fn selection_option(selection: &stage_select_api::SelectionRecord) -> String {
    format!(
        "Selection #{}: {} v{}",
        selection.id, selection.profile.name, selection.profile.version
    )
}

/// A library folder bound to a source set, as the source sets list's detail pane shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderLine {
    /// Its live status, as the Library folders list shows it.
    pub status: LibraryStatus,
    /// Its root and path.
    pub location: String,
    /// Its page.
    pub href: String,
    /// The selection profile it builds.
    pub profile: String,
    /// The source set's placed games it holds, when it holds any.
    pub placed: Option<PlacedLink>,
}

/// How many of a source set's placed games a library folder holds, linking to its files with the only copies first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedLink {
    /// "holds N placed games".
    pub text: String,
    pub href: String,
}

/// Each library folder bound to the source set, by root and path, with its live status: `jobs` are the live
/// book's, so a folder a job was just started for shows as running before it is fetched again.
pub fn folder_lines(summary: &SourceSetSummary, jobs: &[Job]) -> Vec<FolderLine> {
    summary
        .library_folders
        .iter()
        .map(|bound| {
            let href = crate::system_model::build::folder_href(&summary.set.name, bound.id);
            FolderLine {
                status: library_model::with_live_jobs(bound.id, bound.status.into(), jobs),
                location: format!("{}: {}", bound.root, bound.path),
                placed: bound.placed.map(|n| {
                    let games = if n == 1 { "game" } else { "games" };
                    PlacedLink {
                        text: format!("holds {n} placed {games}"),
                        href: format!(
                            "{}&{}-sort=copies",
                            crate::system_model::build::part_href(
                                &summary.set.name,
                                bound.id,
                                crate::system_model::build::Part::Files
                            ),
                            crate::system_model::build::FILES_SCOPE
                        ),
                    }
                }),
                href,
                profile: bound.profile.clone(),
            }
        })
        .collect()
}

/// The source set's library folders cell: how many, or "None".
pub fn folders_label(summary: &SourceSetSummary) -> String {
    match summary.library_folders.len() {
        0 => "None".to_string(),
        n => n.to_string(),
    }
}

/// The source sets list's order by library folders: fewest first, then by name.
pub fn compare_folders(a: &SourceSetSummary, b: &SourceSetSummary) -> std::cmp::Ordering {
    a.library_folders
        .len()
        .cmp(&b.library_folders.len())
        .then_with(|| a.set.name.cmp(&b.set.name))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use stage_select_api::{Finding, SourceSetRecord};

    use stage_select_api::build::LibraryFolderStatus;
    use stage_select_api::roots::VoidedPlanKind;

    use super::*;
    use crate::parts::status::needing_a_look;

    #[test]
    fn a_source_sets_api_paths_stay_under_source_sets_while_its_page_moves_to_systems() {
        assert_eq!(api_path("Atari 2600", None), "/source-sets/Atari%202600");
        assert_eq!(
            api_path("Atari 2600", Some("repair-plannings")),
            "/source-sets/Atari%202600/repair-plannings"
        );
        assert_eq!(
            api_path("Atari 2600", Some("stat-walks")),
            "/source-sets/Atari%202600/stat-walks"
        );
        assert_eq!(
            crate::screens::source_sets::set_href("Atari 2600"),
            "/systems/Atari%202600"
        );
    }

    #[test]
    fn switching_whether_stage_select_may_change_a_source_set_says_which_plans_it_voided() {
        assert_eq!(
            may_change_said("GBA", true, &[]),
            "Stage Select may now change source set GBA."
        );
        let voided = [VoidedPlan {
            kind: VoidedPlanKind::Repair,
            plan: 12,
            job: 30,
            writes_to: "source set GBA".into(),
        }];
        assert_eq!(
            may_change_said("GBA", false, &voided),
            "Stage Select may no longer change source set GBA. These approved plans would have changed it, so they \
             were voided: The repair plan #12, writing to source set GBA: its job #30 failed, having changed nothing."
        );
    }

    fn dat(name: &str, format: DatFormat) -> Dat {
        Dat {
            dat: name.into(),
            format,
            provider: None,
            name: name.into(),
            revisions: Vec::new(),
        }
    }

    #[test]
    fn a_source_set_may_be_bound_to_any_other_dat_of_its_format() {
        let dats = [
            dat("No-Intro/Atari - 7800 (BIN)", DatFormat::Logiqx),
            dat("MAME/MAME", DatFormat::Listxml),
            dat("No-Intro/Atari - 7800 (A78)", DatFormat::Logiqx),
            dat("No-Intro/Atari - 2600", DatFormat::Logiqx),
        ];
        assert_eq!(
            dat_choices(&dats, "No-Intro/Atari - 7800 (A78)"),
            ["No-Intro/Atari - 2600", "No-Intro/Atari - 7800 (BIN)"]
        );
        assert!(dat_choices(&dats, "MAME/MAME").is_empty());
        assert!(dat_choices(&dats, "No-Intro/Gone").is_empty());
    }

    fn change() -> DatChange {
        DatChange {
            source_set: SourceSetRecord {
                name: "A7800".into(),
                root: "sets".into(),
                path: "A7800".into(),
                dat: "No-Intro/Atari - 7800 (BIN)".into(),
                added_at: "then".into(),
                last_verified_against: None,
                follow: false,
                stale: Vec::new(),
                unconfirmed: 0,
                coverage: None,
                repairs_may_change: true,
                folder_created: None,
            },
            from: "No-Intro/Atari - 7800 (A78)".into(),
            to: "No-Intro/Atari - 7800 (BIN)".into(),
            cleared_coverage: Some(vec!["USA".into(), "Canada".into()]),
            voided: vec![VoidedPlan {
                kind: VoidedPlanKind::Build,
                plan: 3,
                job: 9,
                writes_to: "play library folder play/A7800".into(),
            }],
            library_folders: vec![stage_select_api::DatChangeFolder {
                id: 1,
                root: "play".into(),
                path: "A7800".into(),
            }],
        }
    }

    #[test]
    fn binding_a_source_set_to_another_dat_says_what_it_clears_voids_and_makes_stale() {
        assert_eq!(
            dat_change_lines(&change()),
            [
                "Its history, kept files and marker stay, and each earlier audit keeps the DAT revision it used. \
                 It is stale until you audit it against No-Intro/Atari - 7800 (BIN).",
                "Its coverage is cleared, as no game of No-Intro/Atari - 7800 (BIN) is in USA, Canada: it covers \
                 every game.",
                "The approved build plan #3, writing to play library folder play/A7800, is voided: it was made from \
                 No-Intro/Atari - 7800 (A78).",
                "Play library folder play/A7800 is stale until you build a selection of No-Intro/Atari - 7800 (BIN) \
                 there.",
            ]
        );
        assert_eq!(
            dat_changed_said(&change()),
            "Source set A7800 is now bound to No-Intro/Atari - 7800 (BIN), was No-Intro/Atari - 7800 (A78). Audit \
             it to check it against its new DAT. Its coverage of USA, Canada was cleared: it covers every game. \
             These approved plans were made from its old DAT, so they were voided: The build plan #3, writing to \
             play library folder play/A7800: its job #9 failed, having changed nothing. Play library folder \
             play/A7800 is stale until you build a selection of the new DAT there."
        );
    }

    fn audit(id: i64, at: &str, sha: &str, review: usize) -> AuditSummary {
        AuditSummary {
            id,
            source_set: "GB".into(),
            started_at: at.into(),
            finished_at: at.into(),
            dat_revision_sha256: sha.into(),
            dat_revision_version: sha.into(),
            findings: BTreeMap::from([(Finding::Unmatched, review)]),
            games: BTreeMap::new(),
            nothing_to_check_found: 0,
            pruned: false,
            evidence: Default::default(),
            claimed: Some(0),
            warnings: BTreeMap::new(),
            header_rule: None,
        }
    }

    fn summary(latest: Option<AuditSummary>, repair: Option<OpenRepair>) -> SourceSetSummary {
        SourceSetSummary {
            set: SourceSetRecord {
                name: "GB".into(),
                root: "sets".into(),
                path: "GB".into(),
                dat: "No-Intro/Nintendo - Game Boy".into(),
                added_at: "2026-01-01T00:00:00Z".into(),
                last_verified_against: None,
                follow: false,
                stale: Vec::new(),
                unconfirmed: 0,
                coverage: None,
                repairs_may_change: true,
                folder_created: None,
            },
            latest,
            repair,
            outside_coverage: None,
            covered_entries: None,
            coverage_unavailable: false,
            folder_problem: None,
            library_folders: Vec::new(),
        }
    }

    #[test]
    fn a_source_set_whose_folder_cant_be_used_needs_a_look_audited_or_not() {
        let problem = "GB: GB in root sets is a symlink, and no part of a path inside a root may be a symlink";
        for latest in [None, Some(audit(1, "t", "b", 0))] {
            let set = SourceSetSummary {
                folder_problem: Some(problem.into()),
                ..summary(latest, None)
            };
            assert_eq!(
                SourceSetStatus::of(facts(&set, false)),
                SourceSetStatus::FolderUnusable
            );
            assert_eq!(
                folder_problem_line(&set).as_deref(),
                Some(format!("Its folder can't be used: {problem}.").as_str())
            );
        }
        assert_eq!(folder_problem_line(&summary(None, None)), None);
    }

    fn open(approved: bool) -> OpenRepair {
        OpenRepair {
            id: 3,
            audit: 1,
            approved,
            job: approved.then_some(9),
        }
    }

    fn named(name: &str, review: usize) -> SourceSetSummary {
        let mut s = summary(Some(audit(1, "t", "b", review)), None);
        s.set.name = name.into();
        s
    }

    #[test]
    fn the_one_source_set_needing_review_comes_first_and_is_the_one_counted() {
        let sets = [
            named("Atari 2600", 0),
            named("Game Boy", 0),
            summary(None, None),
            named("NES", 3),
            named("SNES", 0),
        ];
        let rows = checked_in(&sets, &[]);
        let order: Vec<(&str, SourceSetStatus)> = rows
            .iter()
            .map(|(s, r)| (r.set.name.as_str(), *s))
            .collect();
        assert_eq!(
            order,
            [
                ("NES", SourceSetStatus::NeedsReview),
                ("Atari 2600", SourceSetStatus::Verified),
                ("Game Boy", SourceSetStatus::Verified),
                ("SNES", SourceSetStatus::Verified),
                ("GB", SourceSetStatus::NeverAudited),
            ]
        );
        assert_eq!(needing_a_look(rows.iter().map(|(s, _)| *s)), 1);
    }

    #[test]
    fn a_running_source_set_shows_running_and_leaves_the_count() {
        let sets = [named("NES", 3), named("SNES", 2)];
        let rows = checked_in(&sets, &["NES".to_string()]);
        let order: Vec<(&str, SourceSetStatus)> = rows
            .iter()
            .map(|(s, r)| (r.set.name.as_str(), *s))
            .collect();
        assert_eq!(
            order,
            [
                ("NES", SourceSetStatus::Running),
                ("SNES", SourceSetStatus::NeedsReview)
            ]
        );
        assert_eq!(needing_a_look(rows.iter().map(|(s, _)| *s)), 1);
    }

    #[test]
    fn a_source_sets_row_status_follows_its_summary() {
        assert_eq!(
            status(&summary(None, None), false),
            SourceSetStatus::NeverAudited
        );
        assert_eq!(
            status(&summary(Some(audit(1, "t", "b", 0)), None), false),
            SourceSetStatus::Verified
        );
        let mut stale = summary(Some(audit(1, "t", "b", 0)), None);
        stale.set.stale = vec![newer("c")];
        assert_eq!(
            status(&stale, false),
            SourceSetStatus::Stale,
            "a newer revision of the DAT it follows waits"
        );
        stale.latest = None;
        assert_eq!(
            status(&stale, false),
            SourceSetStatus::NeverAudited,
            "never audited, never stale"
        );
        let claimed = AuditSummary {
            claimed: Some(3),
            ..audit(1, "t", "b", 0)
        };
        assert_eq!(
            status(&summary(Some(claimed), None), false),
            SourceSetStatus::OnClaims,
            "claims never make it verified"
        );
        let mut uncovered_trouble = summary(
            Some(AuditSummary {
                claimed: Some(2),
                ..audit(1, "t", "b", 0)
            }),
            None,
        );
        let latest = uncovered_trouble.latest.as_mut().unwrap();
        latest.findings = BTreeMap::from([(Finding::Matched, 3), (Finding::Misnamed, 1)]);
        uncovered_trouble.covered_entries = Some(stage_select_api::CoveredEntries {
            findings: BTreeMap::from([(Finding::Matched, 1)]),
            claimed: 0,
        });
        assert_eq!(
            status(&uncovered_trouble, false),
            SourceSetStatus::Verified,
            "claims and a misnamed entry of games outside the coverage don't rank"
        );
        let mut covered = audit(1, "t", "b", 1);
        covered.findings.insert(Finding::Matched, 9);
        covered.findings.insert(Finding::Unreadable, 2);
        covered.claimed = Some(3);
        assert_eq!(
            evidence_coverage(&covered),
            "7 of 12 entries on payloads read; 3 on claims, which never verify an entry; 2 unreadable"
        );
        let pruned_quick = AuditSummary {
            claimed: None,
            evidence: AuditEvidence::Quick,
            ..audit(1, "t", "b", 0)
        };
        assert_eq!(
            status(&summary(Some(pruned_quick), None), false),
            SourceSetStatus::OnClaims,
            "a quick inventory whose entries are gone can't be told verified"
        );
        assert_eq!(
            status(&summary(Some(audit(1, "t", "b", 2)), None), false),
            SourceSetStatus::NeedsReview
        );
        assert_eq!(
            status(
                &summary(Some(audit(1, "t", "b", 2)), Some(open(false))),
                false
            ),
            SourceSetStatus::RepairOpen
        );
        assert_eq!(
            status(
                &summary(Some(audit(1, "t", "b", 2)), Some(open(true))),
                true
            ),
            SourceSetStatus::Running
        );
    }

    #[test]
    fn the_repair_tab_shows_where_the_repair_is_and_the_url_names_the_tab() {
        assert_eq!(repair_state(None, false, false), None);
        assert_eq!(repair_state(None, false, true), Some(PlanState::Proposing));
        assert_eq!(
            repair_state(Some(&open(false)), false, false),
            Some(PlanState::Open)
        );
        assert_eq!(
            repair_state(Some(&open(true)), false, false),
            Some(PlanState::Approved)
        );
        assert_eq!(
            repair_state(Some(&open(true)), true, false),
            Some(PlanState::Running)
        );
        assert_eq!(PageTab::from_query(Some("kept")), PageTab::Kept);
        assert_eq!(PageTab::from_query(Some("nope")), PageTab::Overview);
        assert_eq!(PageTab::from_query(None), PageTab::Overview);
    }

    #[test]
    fn the_timeline_puts_audits_repairs_ingests_and_builds_newest_first() {
        let repair: RepairPlan = serde_json::from_value(serde_json::json!({
            "id": 4, "digest": "d", "created_at": "2026-01-02T00:00:00Z",
            "content": {
                "source_set": "GB", "set_id": 1, "root": "sets", "path": "GB", "audit": 1,
                "dat_revision": "r", "generation": 1, "creates_marker": false,
                "folder": {"dev": 1, "ino": 2}, "items": [], "steps": [], "fingerprint": []
            },
            "approval": {"digest": "d", "actor": "Operator", "at": "2026-01-03T00:00:00Z"},
            "finished_at": "2026-01-04T00:00:00Z",
        }))
        .unwrap();
        let build: BuildSummary = serde_json::from_value(serde_json::json!({
            "id": 7, "folder": 2, "plan": 5, "job": 8, "state": "succeeded", "generation": 1,
            "selection": 1, "audit": 1, "dat_revision": "r", "started_at": "2026-01-05T00:00:00Z",
            "finished_at": "2026-01-06T00:00:00Z", "applied": 1, "failed": 0, "pending": 0, "uncertain": 0,
            "planned": (stage_select_api::build::PlanSummary { copy: 1, ..Default::default() })
        }))
        .unwrap();
        let ingest: IngestPlan = serde_json::from_value(serde_json::json!({
            "id": 9, "digest": "d", "created_at": "2026-01-02T12:00:00Z",
            "content": {
                "ingest_folder": 1, "root": "drop", "action": "dat_import", "generation": 1,
                "items": [], "fingerprint": []
            },
            "approval": {"digest": "d", "actor": "Operator", "at": "2026-01-02T13:00:00Z"},
        }))
        .unwrap();
        let walk = StatWalk {
            id: 11,
            source_set: "GB".into(),
            audit: 1,
            found_at: "2026-01-07T00:00:00Z".into(),
            checked_at: "2026-01-09T00:00:00Z".into(),
            changed: 1,
            added: 0,
            removed: 2,
            unconfirmed: 0,
        };
        let moments = timeline(
            &[audit(1, "2026-01-01T00:00:00Z", "a", 0)],
            &[repair],
            &[ingest],
            &[("GB".into(), build)],
            &[walk],
            // The older made it stale before its latest audit, which cleared it; it stays in the timeline.
            &[
                followed("c", "2026-01-08T00:00:00Z"),
                followed("b", "2025-12-31T00:00:00Z"),
            ],
        );
        let keys: Vec<String> = moments.iter().map(Moment::key).collect();
        assert_eq!(
            keys,
            [
                "revision-c",
                "walk-11",
                "build-7",
                "repair-4",
                "ingested-9",
                "audit-1",
                "revision-b"
            ]
        );
        assert_eq!(
            moments[1].at, "2026-01-07T00:00:00Z",
            "a check is when it first found the changes"
        );
        assert_eq!(
            moments[4].at, "2026-01-02T13:00:00Z",
            "an unfinished ingest plan is when it was approved"
        );
        assert_eq!(
            moments[3].at, "2026-01-04T00:00:00Z",
            "a finished repair is when it finished"
        );
    }

    #[test]
    fn a_source_set_is_running_while_a_job_for_it_is_queued_or_running() {
        let job =
            |name: &str, state: &str| -> stage_select_api::Job { job_of("audit", name, state) };
        let jobs = [
            job("GB", "running"),
            job("GBA", "succeeded"),
            job("GB", "queued"),
            job("", "running"),
            job_of("stat_walk", "GBC", "queued"),
            job_of("stat_walk", "NES", "running"),
        ];
        assert_eq!(
            running(&jobs),
            ["GB", "NES"],
            "a check waiting isn't running"
        );
    }

    fn job_of(kind: &str, name: &str, state: &str) -> stage_select_api::Job {
        {
            serde_json::from_value(serde_json::json!({
                "id": 1, "kind": kind, "state": state, "source_set": name, "dat_revision": "r", "actor": "Operator",
                "attempt": 1, "requeued_from": null, "audit": null, "created_at": "t",
                "workers": {"readers": 1, "hashers": 1}, "version": 1,
            }))
            .unwrap()
        }
    }

    fn followed(sha: &str, found_at: &str) -> FollowedRevision {
        FollowedRevision {
            source_set: "GB".into(),
            sha256: sha.into(),
            version: sha.into(),
            imported_at: found_at.into(),
            found_at: found_at.into(),
        }
    }

    fn newer(sha: &str) -> SourceSetStale {
        SourceSetStale::NewerRevision {
            sha256: sha.into(),
            version: sha.into(),
            imported_at: "2026-01-08T00:00:00Z".into(),
        }
    }

    #[test]
    fn a_stale_source_set_says_each_cause_with_what_it_found() {
        let files = SourceSetStale::FilesChanged {
            walk: 1,
            found_at: "t".into(),
            changed: 2,
            added: 0,
            removed: 1,
        };
        assert_eq!(
            stale_causes(&[files, newer("20260201")]),
            [
                (
                    StaleCause::FilesChanged,
                    "Files 2 changed, 1 removed".into()
                ),
                (
                    StaleCause::NewerRevision,
                    "DAT revision 20260201 waits".into()
                ),
            ]
        );
        assert_eq!(change_counts(0, 3, 0), "3 added");
        let restored = |files| SourceSetStale::KeptFilesRestored {
            restore: 4,
            restored_at: "t".into(),
            files,
        };
        assert_eq!(
            stale_causes(&[restored(1), restored(3)]),
            [
                (StaleCause::KeptFilesRestored, "1 kept file restored".into()),
                (
                    StaleCause::KeptFilesRestored,
                    "3 kept files restored".into()
                ),
            ]
        );
    }

    #[test]
    fn files_whose_permissions_alone_changed_are_counted_in_their_own_line() {
        assert_eq!(unconfirmed_line(0), None);
        assert_eq!(
            unconfirmed_line(1).unwrap(),
            "1 file's permissions or owner changed; its size and time are the same. Your next audit re-reads just \
             this one."
        );
        assert_eq!(
            unconfirmed_line(23).unwrap(),
            "23 files' permissions or owner changed; their size and time are the same. Your next audit re-reads \
             just these."
        );
        let walk = StatWalk {
            id: 1,
            source_set: "GB".into(),
            audit: 1,
            found_at: "2026-01-07T00:00:00Z".into(),
            checked_at: "2026-01-07T00:00:00Z".into(),
            changed: 0,
            added: 0,
            removed: 0,
            unconfirmed: 2,
        };
        assert_eq!(
            timeline(&[], &[], &[], &[], &[walk], &[]),
            [],
            "nothing changed, so nothing shows in its history"
        );
    }

    fn selection(id: i64, sha: &str, pruned: bool) -> stage_select_api::SelectionRecord {
        stage_select_api::SelectionRecord {
            id,
            source_set: "GB".into(),
            dat_revision_sha256: sha.into(),
            dat_revision_version: sha.into(),
            profile: stage_select_api::ProfileVersionRef {
                name: "Mine".into(),
                version: 3,
            },
            latest_profile_version: 3,
            job: None,
            system: "Nintendo - Game Boy".into(),
            system_settings: false,
            pins: Default::default(),
            summary: Default::default(),
            created_at: "2026-01-02T00:00:00Z".into(),
            pruned,
            library_folders: Vec::new(),
        }
    }

    #[test]
    fn what_is_missing_exports_by_the_latest_audit_limited_to_a_selection_of_its_revision() {
        let latest = audit(4, "2026-01-03T00:00:00Z", "aaa", 0);
        let selections = [
            selection(9, "aaa", false),
            selection(8, "bbb", false),
            selection(7, "aaa", true),
            selection(6, "aaa", false),
        ];

        let offered: Vec<i64> = export_selections(&latest, &selections)
            .into_iter()
            .map(|s| s.id)
            .collect();

        assert_eq!(offered, [9, 6]);
        assert_eq!(selection_option(&selections[0]), "Selection #9: Mine v3");
        assert_eq!(
            missing_export_path("GB%20Color", MissingExport::Fixdat, ExportScope::Dat),
            "/source-sets/GB%20Color/fixdat?scope=dat"
        );
        assert_eq!(
            missing_export_path("GB", MissingExport::HaveMiss, ExportScope::Selection(9)),
            "/source-sets/GB/have-miss.csv?selection=9"
        );
    }

    #[test]
    fn a_covered_source_set_exports_whats_missing_in_its_coverage_by_default() {
        let scope = ExportScope::default_for(true);
        assert_eq!(ExportScope::parse(&scope.value()), scope);
        assert_eq!(
            missing_export_path("GB", MissingExport::Fixdat, scope),
            "/source-sets/GB/fixdat?scope=coverage"
        );
        assert_eq!(
            missing_export_path("GB", MissingExport::HaveMiss, scope),
            "/source-sets/GB/have-miss.csv",
            "the have/miss CSV reports every game"
        );
        assert_eq!(ExportScope::default_for(false), ExportScope::Dat);
        assert_eq!(ExportScope::parse("9"), ExportScope::Selection(9));
    }

    #[test]
    fn a_mame_listxml_source_set_takes_no_coverage_and_says_why_in_one_line() {
        let why = no_coverage([DatFormat::Listxml]).unwrap();
        assert!(
            why.starts_with("MAME source sets have no coverage"),
            "{why}"
        );
        assert!(
            !why.contains('\n') && why.matches(". ").count() == 0,
            "{why}"
        );
        assert_eq!(no_coverage([DatFormat::Logiqx]), None);
        assert_eq!(no_coverage([DatFormat::SoftwareList]), None);
        assert_eq!(no_coverage([]), None);
    }

    fn bound(id: i64, path: &str, placed: Option<u64>) -> stage_select_api::BoundFolder {
        stage_select_api::BoundFolder {
            id,
            root: "play".into(),
            path: path.into(),
            profile: "Everyday".into(),
            status: LibraryFolderStatus::NeverBuilt,
            placed,
        }
    }

    fn with_folders(name: &str, folders: Vec<stage_select_api::BoundFolder>) -> SourceSetSummary {
        let mut s = named(name, 0);
        s.library_folders = folders;
        s
    }

    #[test]
    fn a_source_set_with_no_library_folder_shows_none_and_has_no_folder_lines() {
        let none = with_folders("GB", Vec::new());
        assert_eq!(folders_label(&none), "None");
        assert_eq!(folder_lines(&none, &[]), []);
    }

    #[test]
    fn the_folders_cell_counts_them() {
        let one = with_folders("GB", vec![bound(1, "gb", None)]);
        let two = with_folders("GB", vec![bound(1, "a", None), bound(2, "b", None)]);
        assert_eq!(folders_label(&one), "1");
        assert_eq!(folders_label(&two), "2");
    }

    #[test]
    fn sorting_by_folders_puts_the_source_sets_nothing_builds_from_first_then_by_name() {
        let mut sets = [
            with_folders("NES", vec![bound(1, "a", None), bound(2, "b", None)]),
            with_folders("SNES", Vec::new()),
            with_folders("GB", vec![bound(3, "c", None)]),
            with_folders("Atari", Vec::new()),
        ];
        sets.sort_by(compare_folders);
        let names: Vec<&str> = sets.iter().map(|s| s.set.name.as_str()).collect();
        assert_eq!(names, ["Atari", "SNES", "GB", "NES"]);
    }

    #[test]
    fn each_folder_line_has_its_status_place_profile_and_link() {
        let set = with_folders("GB", vec![bound(4, "gb", None)]);
        assert_eq!(
            folder_lines(&set, &[]),
            [FolderLine {
                status: LibraryStatus::NeverBuilt,
                location: "play: gb".into(),
                href: "/systems/GB/build?folder=4".into(),
                profile: "Everyday".into(),
                placed: None,
            }]
        );
    }

    #[test]
    fn the_folder_holding_placed_games_says_how_many_and_links_to_its_placed_files() {
        let set = with_folders(
            "GB",
            vec![
                bound(4, "a", Some(12)),
                bound(5, "b", Some(1)),
                bound(6, "c", None),
            ],
        );
        let placed: Vec<_> = folder_lines(&set, &[])
            .into_iter()
            .map(|l| l.placed)
            .collect();
        assert_eq!(
            placed,
            [
                Some(PlacedLink {
                    text: "holds 12 placed games".into(),
                    href: "/systems/GB/build?folder=4&part=files&files-sort=copies".into(),
                }),
                Some(PlacedLink {
                    text: "holds 1 placed game".into(),
                    href: "/systems/GB/build?folder=5&part=files&files-sort=copies".into(),
                }),
                None,
            ]
        );
    }

    #[test]
    fn a_folder_line_shows_the_status_the_service_gave_it_in_the_library_folders_vocabulary() {
        for (given, shown) in [
            (LibraryFolderStatus::PlanOpen, LibraryStatus::PlanOpen),
            (LibraryFolderStatus::Drift, LibraryStatus::Drift),
            (LibraryFolderStatus::Incomplete, LibraryStatus::Incomplete),
            (LibraryFolderStatus::Stale, LibraryStatus::Stale),
            (LibraryFolderStatus::Current, LibraryStatus::Current),
            (LibraryFolderStatus::Running, LibraryStatus::Running),
            (
                LibraryFolderStatus::FolderUnusable,
                LibraryStatus::FolderUnusable,
            ),
        ] {
            let mut folder = bound(4, "gb", None);
            folder.status = given;
            let set = with_folders("GB", vec![folder]);
            assert_eq!(folder_lines(&set, &[])[0].status, shown, "{given:?}");
        }
    }

    #[test]
    fn a_folder_line_shows_a_job_just_started_for_the_folder_as_running() {
        let set = with_folders("GB", vec![bound(4, "gb", None)]);
        let mut job = job_of("build", "GB", "queued");
        job.library_folder = Some(4);
        assert_eq!(
            folder_lines(&set, &[job.clone()])[0].status,
            LibraryStatus::Running
        );
        job.library_folder = Some(5);
        assert_eq!(
            folder_lines(&set, &[job])[0].status,
            LibraryStatus::NeverBuilt,
            "another folder's job"
        );
    }
}
