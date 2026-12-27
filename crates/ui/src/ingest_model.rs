//! What an Ingest Folder item is to the workbench, and the decisions you make on many items at once: which items a
//! decision applies to, what the strip of counts offers, and the plan request each makes.

use std::collections::BTreeMap;

use stage_select_api::JobState;
use stage_select_api::additions::NewAddition;
use stage_select_api::dat::shown_version;
use stage_select_api::ingest::{
    Assessment, IngestAction, IngestFolder, IngestItem, IngestOutcome, IngestPlan, IngestPlanItem,
    ItemState, Need, PlanIngest, Proposal,
};

use crate::model::when;
use crate::parts::icon::Glyph;
use crate::parts::outcome::Link;
use crate::parts::plan_model::{self, Does};
use crate::parts::status::{IngestStatus, ItemOutcome, Status};
use crate::parts::url_state::query_string;
use crate::screens::additions::new_addition;

/// The checksum to show for an assessed item: a game file's own SHA-256, but none for a DAT, whose SHA-256 is its
/// DAT Revision's identity and which is shown by name and version instead.
pub fn item_checksum(a: &Assessment) -> Option<&str> {
    a.sha256.as_deref().filter(|_| a.dat.is_none())
}

/// What an item that matches a source set's game proposes, in a few words: the game and where it goes, or, when the
/// source set's coverage leaves the game out or can't be applied, that it proposes nothing.
pub fn source_set_match(source_set: &str, game: &str, need: Need) -> String {
    match need {
        Need::OutsideCoverage => "Outside your coverage".into(),
        Need::CoverageUnavailable => "Coverage unknown".into(),
        _ => format!("{game} in {source_set}"),
    }
}

/// The checksum to show for a plan item: none for a DAT file, whatever the plan does with it, as [`item_checksum`].
pub fn plan_checksum(item: &IngestPlanItem) -> Option<&str> {
    item.sha256
        .as_deref()
        .filter(|_| !item.dat_file && item.dat.is_none())
}

/// Whether a move of the item out of the folder is under way.
pub fn moving(item: &IngestItem) -> bool {
    item.last_move.as_ref().is_some_and(|m| m.under_way)
}

/// When an arriving item in `folder` is next looked at: the follow-up scan the Service has pending, else the folder's
/// own scan cadence, else the next scan, whoever starts it.
pub fn arriving_note(folder: &IngestFolder) -> String {
    let next = match (&folder.next_check_at, folder.scan_every_minutes) {
        (Some(at), _) => format!("next check {}", when(at)),
        (None, Some(1)) => "scanned every minute".into(),
        (None, Some(m)) => format!("scanned every {m} minutes"),
        (None, None) => "at the next scan".into(),
    };
    format!("Assessed once settled · {next}")
}

/// The status the item shows, or none for an item no longer in the folder that no plan moved.
pub fn status(item: &IngestItem) -> Option<IngestStatus> {
    if moving(item) {
        return Some(IngestStatus::Moving);
    }
    Some(match item.state {
        ItemState::Arriving | ItemState::Stale => IngestStatus::Arriving,
        ItemState::AlreadyHeld => IngestStatus::Duplicate,
        ItemState::Unreadable | ItemState::Failed | ItemState::Unsupported => {
            IngestStatus::Unreadable
        }
        ItemState::Dismissed => IngestStatus::Dismissed,
        ItemState::Moved => IngestStatus::Done,
        ItemState::Gone => return None,
        ItemState::Assessed => match &item.assessment.proposal {
            Some(Proposal::SourceSet { .. }) => IngestStatus::MatchesSourceSet,
            Some(Proposal::DatImport | Proposal::SupportFileImport) => IngestStatus::ImportFile,
            Some(Proposal::Addition { .. }) | None => IngestStatus::NoDatMatch,
        },
    })
}

/// What is proposed for an item of `status`, or under way, in a few words for its list cell; `arriving` says when an
/// arriving item is next looked at. Never a reason: why an item couldn't be read and what a move did besides what was
/// planned are in its detail.
pub fn proposed(status: IngestStatus, item: &IngestItem, arriving: &str) -> String {
    let job = item.last_move.as_ref().and_then(|m| m.job);
    match status {
        IngestStatus::Moving => match job {
            Some(job) => format!("Moving · job #{job}"),
            None => "Moving".into(),
        },
        IngestStatus::Arriving => arriving.into(),
        IngestStatus::MatchesSourceSet => match &item.assessment.proposal {
            Some(Proposal::SourceSet {
                source_set,
                game,
                need,
            }) => source_set_match(source_set, game, *need),
            _ => "A source set needs it".into(),
        },
        IngestStatus::NoDatMatch => match &item.assessment.proposal {
            Some(Proposal::Addition {
                system: Some(system),
            }) => format!("Addition for {system}"),
            _ => "Addition; choose its system".into(),
        },
        IngestStatus::ImportFile => match (&item.assessment.dat, &item.assessment.support_file) {
            (Some(d), _) => format!("Import DAT {} {}", d.name, shown_version(&d.version)),
            (None, Some(f)) => format!("Import {} {}", f.kind.file_name(), f.mame_version),
            (None, None) => "Import it".into(),
        },
        IngestStatus::Duplicate => match (&item.assessment.dat, &item.assessment.support_file) {
            (Some(_), _) => "DAT already imported".into(),
            (None, Some(_)) => "Already imported".into(),
            (None, None) => "Already held".into(),
        },
        IngestStatus::Unreadable => match item.state {
            ItemState::Failed => "Reading failed; tried again at the next scan".into(),
            ItemState::Unsupported => "Not supported".into(),
            _ => "Couldn't be read".into(),
        },
        IngestStatus::Dismissed => "Dismissed until it changes".into(),
        IngestStatus::Done => "Moved out of the folder".into(),
    }
}

/// A decision you make on items: one plan for the first three, nothing moved for the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Add,
    Import,
    Discard,
    Dismiss,
}

impl Decision {
    pub const ALL: [Decision; 4] = [
        Decision::Add,
        Decision::Import,
        Decision::Discard,
        Decision::Dismiss,
    ];

    /// The plan it makes, if it makes one.
    pub fn action(self) -> Option<IngestAction> {
        match self {
            Decision::Add => Some(IngestAction::Addition),
            Decision::Import => Some(IngestAction::DatImport),
            Decision::Discard => Some(IngestAction::Discard),
            Decision::Dismiss => None,
        }
    }

    pub fn glyph(self) -> Glyph {
        match self {
            Decision::Add => Glyph::CirclePlus,
            Decision::Import => Glyph::Upload,
            Decision::Discard => Glyph::Archive,
            Decision::Dismiss => Glyph::CircleOff,
        }
    }

    /// The toolbar's label, for the checked rows.
    pub fn verb(self) -> &'static str {
        match self {
            Decision::Add => "Add as additions",
            Decision::Import => "Import",
            Decision::Discard => "Discard",
            Decision::Dismiss => "Dismiss",
        }
    }

    /// The label of the decision on `n` items.
    pub fn label(self, n: usize) -> String {
        match (self, n) {
            (Decision::Add, 1) => "Add 1 as an addition".into(),
            (Decision::Add, n) => format!("Add {n} as additions"),
            (Decision::Import, 1) => "Import 1 file".into(),
            (Decision::Import, n) => format!("Import {n} files"),
            (Decision::Discard, n) => format!("Discard {n}"),
            (Decision::Dismiss, n) => format!("Dismiss {n}"),
        }
    }

    /// The label of the decision on one item, as a row's action.
    pub fn single(self) -> &'static str {
        match self {
            Decision::Add => "Add as an addition",
            Decision::Import => "Import it",
            Decision::Discard => "Discard",
            Decision::Dismiss => "Dismiss until it changes",
        }
    }

    /// What shows while it is under way.
    pub fn pending(self) -> &'static str {
        match self {
            Decision::Add => "Planning additions…",
            Decision::Import => "Planning imports…",
            Decision::Discard => "Planning discards…",
            Decision::Dismiss => "Dismissing…",
        }
    }

    /// Why an item it was asked for was left out.
    pub fn left_out(self, n: usize) -> String {
        let (one, many) = match self {
            Decision::Add => (
                "1 item can't be added as an addition: it matched a DAT, holds more than one file, or has no system yet",
                "items can't be added as additions: they matched a DAT, hold more than one file, or have no system yet",
            ),
            Decision::Import => (
                "1 item isn't a DAT or support file to import",
                "items aren't DATs or support files to import",
            ),
            Decision::Discard => (
                "1 item can't be discarded yet: it's still arriving, being moved or gone",
                "items can't be discarded yet: they're still arriving, being moved or gone",
            ),
            Decision::Dismiss => (
                "1 item can't be dismissed: it's arriving, dismissed already, being moved or gone",
                "items can't be dismissed: they're arriving, dismissed already, being moved or gone",
            ),
        };
        match n {
            1 => format!("{one}."),
            n => format!("{n} {many}."),
        }
    }
}

/// What you chose beyond the decision: what each item is added as, where you changed it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    pub additions: BTreeMap<i64, NewAddition>,
}

impl Choices {
    /// What `item` is added as: what you chose, or its suggested system and name.
    pub fn addition(&self, item: &IngestItem) -> Option<NewAddition> {
        let Some(Proposal::Addition { system }) = &item.assessment.proposal else {
            return None;
        };
        Some(
            self.additions
                .get(&item.id)
                .cloned()
                .unwrap_or_else(|| new_addition(&item.name, system.as_deref())),
        )
    }
}

/// Whether `decision` applies to `item`.
pub fn applies(decision: Decision, item: &IngestItem, choices: &Choices) -> bool {
    if moving(item) {
        return false;
    }
    let state = item.state;
    match decision {
        Decision::Add => {
            state == ItemState::Assessed
                && item.assessment.payloads.len() == 1
                && choices
                    .addition(item)
                    .is_some_and(|a| !a.system.trim().is_empty() && !a.name.trim().is_empty())
        }
        Decision::Import => {
            state == ItemState::Assessed
                && (item.assessment.dat.as_ref().is_some_and(|d| !d.imported)
                    || item
                        .assessment
                        .support_file
                        .as_ref()
                        .is_some_and(|f| !f.imported))
        }
        Decision::Discard => matches!(
            state,
            ItemState::Assessed
                | ItemState::AlreadyHeld
                | ItemState::Unreadable
                | ItemState::Unsupported
                | ItemState::Dismissed
        ),
        Decision::Dismiss => matches!(
            state,
            ItemState::Assessed
                | ItemState::AlreadyHeld
                | ItemState::Unreadable
                | ItemState::Unsupported
        ),
    }
}

/// The items a decision applies to, among those it was asked for, and how many it leaves out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bulk {
    pub items: Vec<i64>,
    pub left_out: usize,
}

/// Chooses, among `items`, those `decision` applies to.
pub fn choose<'a>(
    decision: Decision,
    items: impl IntoIterator<Item = &'a IngestItem>,
    choices: &Choices,
) -> Bulk {
    let mut bulk = Bulk::default();
    for item in items {
        if applies(decision, item, choices) {
            bulk.items.push(item.id);
        } else {
            bulk.left_out += 1;
        }
    }
    bulk
}

/// The plan request a decision makes for the items `bulk` chose, or none for a dismissal or when it chose none.
pub fn request(
    decision: Decision,
    bulk: &Bulk,
    items: &[IngestItem],
    choices: &Choices,
) -> Option<PlanIngest> {
    let action = decision.action()?;
    if bulk.items.is_empty() {
        return None;
    }
    Some(PlanIngest {
        action,
        items: bulk.items.clone(),
        additions: match action {
            IngestAction::Addition => items
                .iter()
                .filter(|i| bulk.items.contains(&i.id))
                .filter_map(|i| choices.addition(i).map(|a| (i.id, a)))
                .collect(),
            _ => BTreeMap::new(),
        },
    })
}

/// The decisions the strip offers for every item of a status.
pub fn offered(status: IngestStatus) -> &'static [Decision] {
    match status {
        IngestStatus::MatchesSourceSet => &[Decision::Dismiss],
        IngestStatus::Duplicate => &[Decision::Discard, Decision::Dismiss],
        IngestStatus::NoDatMatch => &[Decision::Add, Decision::Discard, Decision::Dismiss],
        IngestStatus::ImportFile => &[Decision::Import, Decision::Dismiss],
        IngestStatus::Unreadable => &[Decision::Discard, Decision::Dismiss],
        IngestStatus::Dismissed => &[Decision::Discard],
        IngestStatus::Arriving | IngestStatus::Moving | IngestStatus::Done => &[],
    }
}

/// One status on the strip: how many items show it, and each decision you can apply to all of them, with the items
/// it applies to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub status: IngestStatus,
    pub items: usize,
    pub decisions: Vec<(Decision, Bulk)>,
}

/// The strip of counts, one per status present, in the legend's order.
pub fn strip(items: &[IngestItem], choices: &Choices) -> Vec<Count> {
    IngestStatus::ALL
        .iter()
        .filter_map(|&status| {
            let of: Vec<&IngestItem> = items
                .iter()
                .filter(|i| self::status(i) == Some(status))
                .collect();
            if of.is_empty() {
                return None;
            }
            let decisions = offered(status)
                .iter()
                .map(|&d| (d, choose(d, of.iter().copied(), choices)))
                .filter(|(_, bulk)| !bulk.items.is_empty())
                .collect();
            Some(Count {
                status,
                items: of.len(),
                decisions,
            })
        })
        .collect()
}

/// The system an item goes to: the source set whose game it fills, or for a candidate addition the system you chose
/// to add it to, or else the one its extension suggests.
pub fn system_of(item: &IngestItem, choices: &Choices) -> Option<String> {
    if let Some(chosen) = choices.additions.get(&item.id) {
        return Some(chosen.system.clone());
    }
    match &item.assessment.proposal {
        Some(Proposal::SourceSet { source_set, .. }) => Some(source_set.clone()),
        Some(Proposal::Addition { system }) => system.clone(),
        _ => None,
    }
}

/// A file's size, in bytes or the largest decimal unit it fills.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return if bytes == 1 {
            "1 byte".into()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.95 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

/// The `status` URL value that shows only items of a status.
pub fn slug(status: IngestStatus) -> &'static str {
    match status {
        IngestStatus::Arriving => "arriving",
        IngestStatus::MatchesSourceSet => "source-set",
        IngestStatus::Duplicate => "duplicate",
        IngestStatus::NoDatMatch => "no-dat-match",
        IngestStatus::ImportFile => "dat",
        IngestStatus::Unreadable => "unreadable",
        IngestStatus::Dismissed => "dismissed",
        IngestStatus::Moving => "moving",
        IngestStatus::Done => "done",
    }
}

/// The status a `status` URL value names.
pub fn parse_slug(value: &str) -> Option<IngestStatus> {
    IngestStatus::ALL
        .iter()
        .copied()
        .find(|s| slug(*s) == value)
}

/// Whether the list shows an item of `status` with `only` chosen: that status alone, or, with none chosen, everything
/// still in the folder.
pub fn shown(only: Option<IngestStatus>, status: IngestStatus) -> bool {
    match only {
        Some(only) => only == status,
        None => status != IngestStatus::Done,
    }
}

/// The "Repair {source set}" action of an item that matches a source set: its label, and its system's Repair stage,
/// where a repair that fills from the folder is proposed or reviewed.
pub fn repair_link(status: IngestStatus, item: &IngestItem) -> Option<(String, String)> {
    match (status, &item.assessment.proposal) {
        (IngestStatus::MatchesSourceSet, Some(Proposal::SourceSet { source_set, .. })) => Some((
            format!("Repair {source_set}"),
            crate::system_model::stage_href(source_set, crate::system_model::Stage::Repair),
        )),
        _ => None,
    }
}

/// Where one item of a plan stands: waiting for you to approve the plan, being moved, or how its move ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Waiting,
    Moving,
    Moved,
    Left,
    Failed,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Waiting => "Not yet approved",
            Outcome::Moving => "Moving",
            Outcome::Moved => "Moved",
            Outcome::Left => "Left as it is",
            Outcome::Failed => "Failed",
        }
    }

    /// The outcome every plan shows for it: none until its move ends.
    pub fn item_outcome(self) -> Option<ItemOutcome> {
        match self {
            Outcome::Waiting | Outcome::Moving => None,
            Outcome::Moved => Some(ItemOutcome::Done),
            Outcome::Left => Some(ItemOutcome::NotDone),
            Outcome::Failed => Some(ItemOutcome::Failed),
        }
    }
}

/// A plan's one-line summary in numbers: what it does with its `n` items.
pub fn plan_line(action: IngestAction, n: usize) -> String {
    let does = match action {
        IngestAction::Discard => Does::new("sets aside", "item", "items"),
        IngestAction::DatImport => Does::new("imports", "file", "files"),
        IngestAction::Addition => Does::new("adds", "addition", "additions"),
    };
    plan_model::plan_line([(does, n)], "Moves nothing")
}

/// The plan the Plan tab opens: the one the URL names (`wanted`), or else the newest of `plans`, which come newest
/// first.
pub fn shown_plan(plans: &[IngestPlan], wanted: Option<i64>) -> Option<i64> {
    wanted.or_else(|| plans.first().map(|p| p.id))
}

/// Where a plan you approved that hasn't finished stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfinished {
    /// Its approval is moving the items.
    Moving,
    /// The service stopped unexpectedly while it moved them, and its job, the one here, waits for you to queue it
    /// again.
    Stopped(i64),
    /// The job here is queued to finish the move a stop of the service cut off.
    Queued(i64),
    /// The job here is finishing the move a stop of the service cut off.
    Finishing(i64),
    /// The job here couldn't finish it, and waits for you to queue it again once you've fixed why; the service also
    /// queues another when it next starts.
    Failed(i64),
    /// The job here couldn't finish it; the service queues another when it next starts.
    Stalled(i64),
}

impl Unfinished {
    /// The job that finishes the plan's move, once a stop cut it off.
    pub fn job(self) -> Option<i64> {
        match self {
            Unfinished::Moving => None,
            Unfinished::Stopped(job)
            | Unfinished::Queued(job)
            | Unfinished::Finishing(job)
            | Unfinished::Failed(job)
            | Unfinished::Stalled(job) => Some(job),
        }
    }

    /// What it says on the plan, after "You approved it …".
    pub fn text(self) -> String {
        match self {
            Unfinished::Moving => "It's moving the items now.".into(),
            Unfinished::Stopped(_) => "The service stopped unexpectedly while it moved the items, so the plan is \
                                       unfinished. Queue its job again to finish the move it cut off; the items it \
                                       hadn't reached stay where they are, for you to plan again."
                .into(),
            Unfinished::Queued(job) => format!(
                "A stop of the service cut off one of its moves; job #{job} is queued to finish it. The items it \
                 hadn't reached stay where they are, for you to plan again."
            ),
            Unfinished::Finishing(job) => format!(
                "A stop of the service cut off one of its moves; job #{job} is finishing it. The items it hadn't \
                 reached stay where they are, for you to plan again."
            ),
            Unfinished::Failed(job) => format!(
                "A stop of the service cut off one of its moves, and job #{job} couldn't finish it; it says why. \
                 Once you've fixed that, queue it again to finish the move. The service also tries again when it \
                 next starts."
            ),
            Unfinished::Stalled(job) => format!(
                "A stop of the service cut off one of its moves, and job #{job} couldn't finish it. The service tries \
                 again when it next starts."
            ),
        }
    }
}

/// Where `plan` stands if you approved it and it hasn't finished.
pub fn unfinished(plan: &IngestPlan) -> Option<Unfinished> {
    if plan.approval.is_none() || plan.finished_at.is_some() {
        return None;
    }
    Some(match plan.job.as_deref() {
        None => Unfinished::Moving,
        Some(job) if job.queue_again && job.state == JobState::Failed => Unfinished::Failed(job.id),
        Some(job) if job.queue_again => Unfinished::Stopped(job.id),
        Some(job) if job.state == JobState::Queued => Unfinished::Queued(job.id),
        Some(job) if job.state == JobState::Running => Unfinished::Finishing(job.id),
        Some(job) => Unfinished::Stalled(job.id),
    })
}

/// Where the item of `plan` whose outcome, if it has one yet, is `ended` stands.
pub fn outcome(plan: &IngestPlan, ended: Option<&IngestOutcome>) -> Outcome {
    match ended {
        Some(o) if o.error.is_some() => Outcome::Failed,
        Some(o) if o.moved => Outcome::Moved,
        Some(_) => Outcome::Left,
        None if plan.approval.is_none() => Outcome::Waiting,
        None if plan.finished_at.is_none() => Outcome::Moving,
        None => Outcome::Left,
    }
}

/// Where what an item of a plan of `action` made, as `ended` says, can be seen: the DAT revision a DAT import
/// recorded, even when moving the file afterwards failed, or the additions set of the system an addition, as
/// `addition` planned it, moved into.
pub fn made_link(
    action: IngestAction,
    addition: Option<&NewAddition>,
    ended: &IngestOutcome,
) -> Option<Link> {
    match action {
        IngestAction::DatImport => ended
            .dat_revision
            .as_ref()
            .map(|sha| Link::new(format!("/dats?row={sha}"), "Open the DAT revision")),
        IngestAction::Addition => (ended.moved && ended.error.is_none())
            .then(|| additions_link(addition.map(|a| &a.system))),
        IngestAction::Discard => None,
    }
}

/// The additions set of `system`, or every additions set.
fn additions_link(system: Option<&String>) -> Link {
    match system {
        Some(system) => Link::new(additions_href(Some(system)), "Open the additions set"),
        None => Link::new(additions_href(None), "Open the additions"),
    }
}

/// Where what `plan` made can be seen, once it made anything: the one DAT revision or additions set its items made,
/// or every DAT revision or additions set when they made several.
pub fn plan_made_link(plan: &IngestPlan) -> Option<Link> {
    let action = plan.content.action;
    let made: Vec<Link> = plan
        .outcomes
        .iter()
        .filter_map(|o| {
            let addition = plan
                .content
                .items
                .iter()
                .find(|i| i.item == o.item)
                .and_then(|i| i.addition.as_ref());
            made_link(action, addition, o)
        })
        .collect();
    let first = made.first()?;
    Some(match action {
        _ if made.iter().all(|l| l == first) => first.clone(),
        IngestAction::DatImport => Link::new("/dats", "Open the DAT revisions"),
        _ => additions_link(None),
    })
}

/// The `folder` URL value: the one Ingest Folder the Items lens shows, by its Root's name.
pub const FOLDER: &str = "folder";
/// The `view` URL value: with a folder chosen, its plan (`plan`) in the list's place.
pub const VIEW: &str = "view";
pub const VIEW_PLAN: &str = "plan";

/// An item with the Ingest Folder it is in, by its Root's name.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderItem {
    pub folder: String,
    pub item: IngestItem,
}

/// The items of `folders`, each folder's as loaded, as one list: the folders in the order given, each folder's items
/// in its own order. With `only`, that folder's items alone.
pub fn merged(folders: &[(String, Vec<IngestItem>)], only: Option<&str>) -> Vec<FolderItem> {
    folders
        .iter()
        .filter(|(folder, _)| only.is_none_or(|only| only == folder))
        .flat_map(|(folder, items)| {
            items.iter().map(|item| FolderItem {
                folder: folder.clone(),
                item: item.clone(),
            })
        })
        .collect()
}

/// What a decision asks of the Service for the items of one folder: a plan to review, or dismissing them at once.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Plan(PlanIngest),
    Dismiss(Vec<i64>),
}

/// One request a set of decisions makes: for `folder`, `decision` on some of its items.
#[derive(Debug, Clone, PartialEq)]
pub struct FolderAsk {
    pub folder: String,
    pub decision: Decision,
    pub ask: Ask,
}

/// What a set of decisions asks of the Service, and how many items each decision left out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Asked {
    pub asks: Vec<FolderAsk>,
    /// Each decision that left items out, in the order first met, with how many.
    pub left_out: Vec<(Decision, usize)>,
    /// The decisions held back, each with its folder and items: approving one plan of a folder makes the folder's
    /// other plans stale, so a folder gets one plan at a time and its other planned decisions stay picked.
    pub held: Vec<(String, Decision, Vec<i64>)>,
}

impl Asked {
    /// What was held back and why, if anything was.
    pub fn held_note(&self) -> Option<String> {
        if self.held.is_empty() {
            return None;
        }
        let mut out: Vec<String> = self
            .held
            .iter()
            .map(|(folder, decision, items)| {
                let n = items_text(items.len());
                let what = match decision {
                    Decision::Add => format!("add {n} as additions"),
                    Decision::Import => format!("import {n}"),
                    Decision::Discard => format!("discard {n}"),
                    Decision::Dismiss => format!("dismiss {n}"),
                };
                format!("Ingest folder {folder}: your decision to {what} stays picked.")
            })
            .collect();
        out.push(
            "A folder gets one plan at a time; plan it once you've approved or rejected this one."
                .into(),
        );
        Some(out.join(" "))
    }
}

impl FolderAsk {
    /// The items it asks about.
    pub fn items(&self) -> &[i64] {
        match &self.ask {
            Ask::Plan(plan) => &plan.items,
            Ask::Dismiss(items) => items,
        }
    }
}

/// What one request of a set of decisions came to.
#[derive(Debug, Clone, PartialEq)]
pub enum Made {
    /// A plan made, with what it does.
    Planned {
        folder: String,
        plan: i64,
        line: String,
    },
    /// Items dismissed, which moves nothing.
    Dismissed { folder: String, items: usize },
    /// The Service refused the request: its items, by name, and why.
    Refused {
        folder: String,
        items: Vec<String>,
        why: String,
    },
}

impl Made {
    /// A refusal's line: which items, and why.
    pub fn line(&self) -> String {
        match self {
            Made::Planned { folder, plan, line } => {
                format!("Ingest folder {folder}: plan #{plan}. {line}")
            }
            Made::Dismissed { folder, items } => format!(
                "Ingest folder {folder}: dismissed {}. They stay dismissed until they change.",
                items_text(*items)
            ),
            Made::Refused { folder, items, why } => {
                format!("Ingest folder {folder}: refused {}: {why}", names(items))
            }
        }
    }
}

/// "a", "a and b", "a, b and c".
fn names(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// "1 item", "3 items".
pub fn items_text(n: usize) -> String {
    if n == 1 {
        "1 item".to_string()
    } else {
        format!("{n} items")
    }
}

/// What a set of decisions came to, in a sentence each: the plans made, the items dismissed, and the items refused,
/// whose choice stays for you to try again.
pub fn made_summary(done: &[Made]) -> String {
    let (mut plans, mut dismissed, mut refused) = (0, 0, 0);
    for m in done {
        match m {
            Made::Planned { .. } => plans += 1,
            Made::Dismissed { items, .. } => dismissed += items,
            Made::Refused { items, .. } => refused += items.len(),
        }
    }
    let mut out = Vec::new();
    match plans {
        0 => {}
        1 => out.push("Made 1 plan.".to_string()),
        n => out.push(format!("Made {n} plans, one per folder.")),
    }
    if dismissed > 0 {
        out.push(format!("Dismissed {}.", items_text(dismissed)));
    }
    if refused > 0 {
        out.push(format!(
            "Refused {}, which keep your choice.",
            items_text(refused)
        ));
    }
    out.join(" ")
}

/// What deciding `picks`, each an item's id and the decision on it, asks of the Service: for each folder, in the order
/// its items come in `rows`, a plan for its first planned decision in [`Decision::ALL`]'s order and a dismissal for its
/// dismissed items. An ingest plan is one folder's, and approving it makes the folder's other plans stale, so
/// decisions on items of two folders make a plan for each, and a folder's other planned decisions are held. An item missing from `rows`, or that its decision doesn't
/// apply to, is left out and counted.
pub fn asks(picks: &[(i64, Decision)], rows: &[FolderItem], choices: &Choices) -> Asked {
    let mut asked = Asked::default();
    let leave_out = |asked: &mut Asked, decision: Decision| match asked
        .left_out
        .iter_mut()
        .find(|(d, _)| *d == decision)
    {
        Some((_, n)) => *n += 1,
        None => asked.left_out.push((decision, 1)),
    };
    // The items each decision goes ahead on, by folder.
    let mut going: Vec<(String, Decision, Vec<IngestItem>)> = Vec::new();
    for &(id, decision) in picks {
        let Some(row) = rows.iter().find(|r| r.item.id == id) else {
            leave_out(&mut asked, decision);
            continue;
        };
        if !applies(decision, &row.item, choices) {
            leave_out(&mut asked, decision);
            continue;
        }
        match going
            .iter_mut()
            .find(|(f, d, _)| *f == row.folder && *d == decision)
        {
            Some((_, _, items)) => items.push(row.item.clone()),
            None => going.push((row.folder.clone(), decision, vec![row.item.clone()])),
        }
    }
    let mut folders: Vec<&str> = Vec::new();
    for row in rows {
        if !folders.contains(&row.folder.as_str()) {
            folders.push(&row.folder);
        }
    }
    for folder in folders {
        let mut planned = false;
        for decision in Decision::ALL {
            let Some((_, _, items)) = going.iter().find(|(f, d, _)| f == folder && *d == decision)
            else {
                continue;
            };
            let bulk = Bulk {
                items: items.iter().map(|i| i.id).collect(),
                left_out: 0,
            };
            let ask = match request(decision, &bulk, items, choices) {
                Some(_) if planned => {
                    asked.held.push((folder.to_string(), decision, bulk.items));
                    continue;
                }
                Some(plan) => {
                    planned = true;
                    Ask::Plan(plan)
                }
                None => Ask::Dismiss(bulk.items),
            };
            asked.asks.push(FolderAsk {
                folder: folder.to_string(),
                decision,
                ask,
            });
        }
    }
    asked
}

/// One of the Ingest page's two lenses: the items in the ingest folders, or the additions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lens {
    Items,
    Additions,
}

impl Lens {
    pub const ALL: [Lens; 2] = [Lens::Items, Lens::Additions];

    /// The lens the URL's `tab` names: the items unless it names the additions.
    pub fn parse(tab: Option<&str>) -> Lens {
        match tab {
            Some("additions") => Lens::Additions,
            _ => Lens::Items,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Lens::Items => "Items",
            Lens::Additions => "Additions",
        }
    }
}

/// The link to `lens` from the Ingest page whose query is `now`: each lens keeps its own filter (the folder, or the
/// system) and nothing else.
pub fn lens_href(lens: Lens, now: &[(String, String)]) -> String {
    let (mut pairs, keep) = match lens {
        Lens::Items => (Vec::new(), FOLDER),
        Lens::Additions => (
            vec![("tab".to_string(), "additions".to_string())],
            crate::screens::additions::SYSTEM,
        ),
    };
    pairs.extend(now.iter().filter(|(k, _)| k == keep).cloned());
    format!("/ingest{}", query_string(&pairs))
}

/// The Items lens, filtered to `folder` when one is given.
pub fn ingest_href(folder: Option<&str>) -> String {
    let pairs: Vec<(String, String)> = folder
        .map(|f| (FOLDER.to_string(), f.to_string()))
        .into_iter()
        .collect();
    format!("/ingest{}", query_string(&pairs))
}

/// The Additions lens, filtered to `system`'s additions when one is given.
pub fn additions_href(system: Option<&str>) -> String {
    let mut pairs = vec![("tab".to_string(), "additions".to_string())];
    pairs.extend(system.map(|s| (crate::screens::additions::SYSTEM.to_string(), s.to_string())));
    format!("/ingest{}", query_string(&pairs))
}

/// The Additions lens with addition `id` open.
pub fn addition_href(id: i64) -> String {
    format!("/ingest?tab=additions&row={id}")
}

/// The review of ingest plan `plan` of `folder`, in the Items lens's list's place.
pub fn plan_href(folder: &str, plan: i64) -> String {
    format!(
        "/ingest{}",
        query_string(&[
            (FOLDER.into(), folder.into()),
            (VIEW.into(), VIEW_PLAN.into()),
            ("plan".into(), plan.to_string()),
        ])
    )
}

/// Where an old link to an Ingest Folder's own page, `/ingest/{root}` with the query `pairs`, goes: the Items lens
/// filtered to the folder, its Plan tab now the folder's plan view, the rest of the query kept. Its Kept tab is
/// Activity's kept files filtered to the folder, and a saved review there of deleting or restoring them
/// (`kept-deletion`, `kept-restore`) reopens in Activity.
pub fn folder_redirect(root: &str, pairs: &[(String, String)]) -> String {
    let value = |key: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let place = crate::kept_model::KeptPlace::IngestFolder(root.to_string());
    let review = |key: &str| value(key).and_then(|v| v.parse::<i64>().ok());
    if let Some(deletion) = review("kept-deletion") {
        return place.deletion_href(deletion);
    }
    if let Some(restore) = review("kept-restore") {
        return place.restore_href(restore);
    }
    if value("tab") == Some("kept") {
        return place.kept_href();
    }
    let mut out = vec![(FOLDER.to_string(), root.to_string())];
    // An older link named a plan alone, which opened the plan tab.
    let tab = pairs.iter().any(|(k, _)| k == "tab");
    let plan = pairs
        .iter()
        .any(|(k, v)| k == "plan" && v.parse::<i64>().is_ok());
    if !tab && plan {
        out.push((VIEW.into(), VIEW_PLAN.into()));
    }
    for (k, v) in pairs {
        match (k.as_str(), v.as_str()) {
            (FOLDER, _) => {}
            ("tab", VIEW_PLAN) => out.push((VIEW.into(), VIEW_PLAN.into())),
            ("tab", _) => {}
            _ => out.push((k.clone(), v.clone())),
        }
    }
    format!("/ingest{}", query_string(&out))
}

/// Where an old link to the additions, `/additions` with the query `pairs`, goes: the Additions lens, the rest of the
/// query kept.
pub fn additions_redirect(pairs: &[(String, String)]) -> String {
    let mut out = vec![("tab".to_string(), "additions".to_string())];
    out.extend(pairs.iter().filter(|(k, _)| k != "tab").cloned());
    format!("/ingest{}", query_string(&out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::ingest::ItemMove;

    use crate::kept_model::KeptPlace;

    #[test]
    fn a_dat_shows_its_name_not_its_checksum_but_a_game_file_keeps_its_own() {
        let game = Assessment {
            sha256: Some("ab".repeat(32)),
            ..Assessment::default()
        };
        assert_eq!(item_checksum(&game), Some("ab".repeat(32).as_str()));
        let dat: Assessment = serde_json::from_value(serde_json::json!({
            "sha256": "cd".repeat(32),
            "dat": {"name": "Atari - 2600", "version": "1", "sha256": "cd".repeat(32),
                    "dat": "No-Intro/Atari - 2600", "known": false, "imported": false},
        }))
        .unwrap();
        assert_eq!(item_checksum(&dat), None);

        let plan_item = |dat: Option<&str>, dat_file: bool| -> IngestPlanItem {
            serde_json::from_value(serde_json::json!({
                "item": 1, "name": "x", "identity": {"dev": 1, "ino": 1},
                "file": {"size": 1, "mtime_ns": 1, "nlink": 1}, "ctime_ns": 1,
                "sha256": "ef".repeat(32), "destination": "d", "reason": "r", "dat": dat,
                "dat_file": dat_file,
            }))
            .unwrap()
        };
        let game = plan_item(None, false);
        assert_eq!(plan_checksum(&game), Some("ef".repeat(32).as_str()));
        let import = plan_item(Some("No-Intro/Atari - 2600"), true);
        assert_eq!(plan_checksum(&import), None);
        let discarded_dat = plan_item(None, true);
        assert_eq!(plan_checksum(&discarded_dat), None);
    }

    fn item(id: i64, name: &str, state: &str, assessment: serde_json::Value) -> IngestItem {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "state": state,
            "file": {"size": 4, "mtime_ns": 0},
            "identity": {"dev": 1, "ino": id},
            "first_seen_at": "2026-01-01T00:00:00Z",
            "assessment": assessment,
        }))
        .unwrap()
    }

    fn payload() -> serde_json::Value {
        serde_json::json!({"size": 4, "crc": "c", "md5": "m", "sha1": "s", "sha256": "h"})
    }

    fn homebrew(id: i64, system: Option<&str>) -> IngestItem {
        item(
            id,
            &format!("hack {id}.a26"),
            "assessed",
            serde_json::json!({"payloads": [payload()], "proposal": {"kind": "addition", "system": system}}),
        )
    }

    fn fill(id: i64) -> IngestItem {
        item(
            id,
            "pong.a26",
            "assessed",
            serde_json::json!({"payloads": [payload()], "proposal": {
                "kind": "source_set", "source_set": "Atari", "game": "Pong", "need": "missing"}}),
        )
    }

    #[test]
    fn an_items_system_is_the_source_set_it_fills_or_the_one_you_chose_to_add_it_to() {
        let mut choices = Choices::default();
        assert_eq!(system_of(&fill(1), &choices).as_deref(), Some("Atari"));
        assert_eq!(
            system_of(&homebrew(2, Some("No-Intro/Atari - 2600")), &choices).as_deref(),
            Some("No-Intro/Atari - 2600"),
            "a candidate addition shows the system its extension suggests"
        );
        assert_eq!(system_of(&homebrew(3, None), &choices), None);
        choices.additions.insert(
            3,
            NewAddition {
                system: "No-Intro/Atari - 7800".into(),
                name: "hack".into(),
                parent: None,
            },
        );
        assert_eq!(
            system_of(&homebrew(3, None), &choices).as_deref(),
            Some("No-Intro/Atari - 7800"),
            "what you chose to add it as wins"
        );
    }

    #[test]
    fn an_item_matching_a_source_set_offers_its_repair_tab() {
        assert_eq!(
            repair_link(IngestStatus::MatchesSourceSet, &fill(1)),
            Some((
                "Repair Atari".to_string(),
                "/systems/Atari/repair".to_string()
            ))
        );
        assert_eq!(repair_link(IngestStatus::Moving, &fill(1)), None);
        assert_eq!(
            repair_link(IngestStatus::ImportFile, &homebrew(2, None)),
            None
        );
    }

    fn dat(id: i64, provider: Option<&str>, imported: bool) -> IngestItem {
        let key = format!("{}/Atari", provider.unwrap_or("unknown-logiqx"));
        item(
            id,
            "new.dat",
            if imported { "already_held" } else { "assessed" },
            serde_json::json!({"dat": {"name": "Atari", "version": "2", "sha256": "d",
                "dat": key, "provider": provider, "imported": imported},
                "proposal": {"kind": "dat_import"}}),
        )
    }

    fn duplicate(id: i64) -> IngestItem {
        item(id, "pong copy.a26", "already_held", serde_json::json!({}))
    }

    fn being_moved(mut item: IngestItem, under_way: bool) -> IngestItem {
        item.last_move = Some(ItemMove {
            plan: Some(9),
            repair: None,
            job: Some(4),
            under_way,
            finished_at: None,
            error: None,
            note: None,
        });
        item
    }

    #[test]
    fn an_item_shows_what_it_is_and_a_move_under_way_shows_over_its_state() {
        let mut moved = homebrew(6, None);
        moved.state = ItemState::Moved;
        let cases = [
            (fill(1), Some(IngestStatus::MatchesSourceSet)),
            (homebrew(2, None), Some(IngestStatus::NoDatMatch)),
            (dat(3, None, false), Some(IngestStatus::ImportFile)),
            (duplicate(4), Some(IngestStatus::Duplicate)),
            (
                item(5, "x.7z", "unsupported", serde_json::json!({})),
                Some(IngestStatus::Unreadable),
            ),
            (
                item(5, "x.zip", "failed", serde_json::json!({})),
                Some(IngestStatus::Unreadable),
            ),
            (
                item(5, "x.a26", "stale", serde_json::json!({})),
                Some(IngestStatus::Arriving),
            ),
            (
                item(5, "x.a26", "dismissed", serde_json::json!({})),
                Some(IngestStatus::Dismissed),
            ),
            (moved, Some(IngestStatus::Done)),
            (item(7, "y.a26", "gone", serde_json::json!({})), None),
            (
                being_moved(homebrew(8, Some("Atari")), true),
                Some(IngestStatus::Moving),
            ),
            (
                being_moved(homebrew(9, Some("Atari")), false),
                Some(IngestStatus::NoDatMatch),
            ),
        ];
        for (item, expected) in cases {
            assert_eq!(status(&item), expected, "{item:?}");
        }
    }

    #[test]
    fn a_proposed_cell_says_a_short_status_and_leaves_the_reason_to_the_detail() {
        let reason = "The ZIP's central directory is damaged";
        let with_reason = |state: &str| {
            let mut i = item(1, "x.zip", state, serde_json::json!({}));
            i.reason = Some(reason.into());
            i
        };
        let mut moved = being_moved(homebrew(2, Some("Atari")), false);
        moved.state = ItemState::Moved;
        moved.last_move.as_mut().unwrap().note =
            Some("kept the original, which changed while it was moved".into());
        let cases = [
            (with_reason("unreadable"), "Couldn't be read"),
            (
                with_reason("failed"),
                "Reading failed; tried again at the next scan",
            ),
            (with_reason("unsupported"), "Not supported"),
            (moved, "Moved out of the folder"),
        ];
        for (item, expected) in cases {
            let status = status(&item).unwrap();
            assert_eq!(proposed(status, &item, ""), expected, "{item:?}");
        }
    }

    #[test]
    fn a_listxml_to_import_is_proposed_by_its_mame_version_alone() {
        let listxml = item(
            1,
            "mame0289.xml",
            "assessed",
            serde_json::json!({"dat": {"name": "MAME", "version": "0.289 (unknown)", "sha256": "d",
                "dat": "MAME/MAME", "provider": "MAME", "imported": false},
                "proposal": {"kind": "dat_import"}}),
        );
        let status = status(&listxml).unwrap();
        assert_eq!(status, IngestStatus::ImportFile);
        assert_eq!(proposed(status, &listxml, ""), "Import DAT MAME 0.289");
    }

    #[test]
    fn adding_as_additions_takes_only_items_with_one_file_and_a_system() {
        let mut two_files = homebrew(3, Some("Atari"));
        two_files
            .assessment
            .payloads
            .push(two_files.assessment.payloads[0].clone());
        let items = [
            homebrew(1, Some("Atari")),
            homebrew(2, None),
            two_files,
            fill(4),
            being_moved(homebrew(5, Some("Atari")), true),
        ];
        let bulk = choose(Decision::Add, &items, &Choices::default());
        assert_eq!(
            bulk,
            Bulk {
                items: vec![1],
                left_out: 4
            }
        );

        let mut choices = Choices::default();
        choices.additions.insert(
            2,
            NewAddition {
                system: "Atari/2600".into(),
                name: "My Hack".into(),
                parent: None,
            },
        );
        let bulk = choose(Decision::Add, &items, &choices);
        assert_eq!(bulk.items, [1, 2], "a system you chose makes it addable");
        let plan = request(Decision::Add, &bulk, &items, &choices).unwrap();
        assert_eq!(plan.action, IngestAction::Addition);
        assert_eq!(plan.items, [1, 2]);
        assert_eq!(plan.additions[&1].system, "Atari");
        assert_eq!(plan.additions[&1].name, "hack 1", "named after its file");
        assert_eq!(plan.additions[&2].name, "My Hack");
    }

    #[test]
    fn importing_dats_asks_for_no_provider_whether_or_not_the_header_names_one() {
        let items = [
            dat(1, Some("No-Intro"), false),
            dat(2, None, false),
            dat(3, Some("No-Intro"), true),
            homebrew(4, Some("Atari")),
        ];
        let bulk = choose(Decision::Import, &items, &Choices::default());
        assert_eq!(bulk.items, [1, 2]);
        let plan = request(Decision::Import, &bulk, &items, &Choices::default()).unwrap();
        assert_eq!(
            (plan.action, plan.items),
            (IngestAction::DatImport, vec![1, 2])
        );
    }

    #[test]
    fn discarding_takes_anything_settled_and_dismissing_anything_waiting_on_you() {
        let items = [
            duplicate(1),
            item(2, "x.7z", "unsupported", serde_json::json!({})),
            item(3, "y.a26", "dismissed", serde_json::json!({})),
            item(4, "z.a26", "arriving", serde_json::json!({})),
            item(5, "w.zip", "failed", serde_json::json!({})),
            being_moved(duplicate(6), true),
            being_moved(duplicate(7), false),
        ];
        let discard = choose(Decision::Discard, &items, &Choices::default());
        assert_eq!(discard.items, [1, 2, 3, 7]);
        assert_eq!(discard.left_out, 3);
        let dismiss = choose(Decision::Dismiss, &items, &Choices::default());
        assert_eq!(dismiss.items, [1, 2, 7]);
        assert_eq!(
            request(Decision::Dismiss, &dismiss, &items, &Choices::default()),
            None,
            "a dismissal is no plan"
        );
        let none = choose(Decision::Discard, &items[3..4], &Choices::default());
        assert_eq!(
            request(Decision::Discard, &none, &items, &Choices::default()),
            None
        );
    }

    #[test]
    fn the_strip_counts_each_status_and_offers_what_applies_to_all_of_it() {
        let items = [
            homebrew(1, Some("Atari")),
            homebrew(2, None),
            duplicate(3),
            duplicate(4),
            being_moved(homebrew(5, Some("Atari")), true),
            fill(6),
        ];
        let strip = strip(&items, &Choices::default());
        type Shown = (IngestStatus, usize, Vec<(Decision, Vec<i64>)>);
        let shown: Vec<Shown> = strip
            .into_iter()
            .map(|c| {
                (
                    c.status,
                    c.items,
                    c.decisions.into_iter().map(|(d, b)| (d, b.items)).collect(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    IngestStatus::MatchesSourceSet,
                    1,
                    vec![(Decision::Dismiss, vec![6])]
                ),
                (
                    IngestStatus::Duplicate,
                    2,
                    vec![
                        (Decision::Discard, vec![3, 4]),
                        (Decision::Dismiss, vec![3, 4])
                    ]
                ),
                (
                    IngestStatus::NoDatMatch,
                    2,
                    vec![
                        (Decision::Add, vec![1]),
                        (Decision::Discard, vec![1, 2]),
                        (Decision::Dismiss, vec![1, 2])
                    ]
                ),
                (IngestStatus::Moving, 1, vec![]),
            ]
        );
    }

    #[test]
    fn a_support_file_is_imported_as_a_dat_is_until_it_is_held() {
        let support = |imported: bool| {
            item(
                1,
                "catver.ini",
                if imported { "already_held" } else { "assessed" },
                serde_json::json!({"support_file": {"kind": "catver", "mame_version": "0.289",
                    "imported": imported}, "proposal": {"kind": "support_file_import"}}),
            )
        };
        let choices = Choices::default();
        let new = support(false);
        assert_eq!(status(&new), Some(IngestStatus::ImportFile));
        assert!(applies(Decision::Import, &new, &choices));
        assert!(!applies(Decision::Add, &new, &choices));
        let held = support(true);
        assert_eq!(status(&held), Some(IngestStatus::Duplicate));
        assert!(!applies(Decision::Import, &held, &choices));
    }

    #[test]
    fn labels_count_the_items() {
        assert_eq!(Decision::Add.label(1), "Add 1 as an addition");
        assert_eq!(Decision::Add.label(3), "Add 3 as additions");
        assert_eq!(Decision::Import.label(2), "Import 2 files");
        assert_eq!(
            Decision::Discard.left_out(2),
            "2 items can't be discarded yet: they're still arriving, being moved or gone."
        );
    }

    #[test]
    fn the_list_shows_what_is_still_in_the_folder_unless_you_choose_a_status() {
        assert!(shown(None, IngestStatus::Moving));
        assert!(!shown(None, IngestStatus::Done));
        assert!(shown(Some(IngestStatus::Done), IngestStatus::Done));
        assert!(!shown(Some(IngestStatus::Done), IngestStatus::Duplicate));
        for status in IngestStatus::ALL {
            assert_eq!(parse_slug(slug(*status)), Some(*status));
        }
        assert_eq!(parse_slug("everything"), None);
    }

    #[test]
    fn sizes_read_in_the_largest_unit_they_fill() {
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(1_000), "1.0 KB");
        assert_eq!(size(999_960), "1.0 MB");
        assert_eq!(size(4_700_000_000), "4.7 GB");
    }
    #[test]
    fn a_plan_item_waits_for_approval_then_moves_then_ends_as_its_outcome_says() {
        let mut plan: IngestPlan = serde_json::from_value(serde_json::json!({
            "id": 3, "digest": "d", "created_at": "2026-01-01T00:00:00Z",
            "content": {"ingest_folder": 1, "root": "in", "action": "discard", "generation": 1,
                        "items": [], "fingerprint": []},
        }))
        .unwrap();
        let ended = |moved: bool, error: Option<&str>| IngestOutcome {
            item: 1,
            name: "x".into(),
            moved,
            detail: None,
            error: error.map(Into::into),
            dat_revision: None,
        };
        assert_eq!(outcome(&plan, None), Outcome::Waiting);
        plan.approval = serde_json::from_value(
            serde_json::json!({"digest": "d", "actor": "Operator", "at": "t"}),
        )
        .unwrap();
        assert_eq!(outcome(&plan, None), Outcome::Moving);
        assert_eq!(outcome(&plan, Some(&ended(true, None))), Outcome::Moved);
        assert_eq!(outcome(&plan, Some(&ended(false, None))), Outcome::Left);
        assert_eq!(
            outcome(&plan, Some(&ended(false, Some("gone")))),
            Outcome::Failed
        );
        plan.finished_at = Some("t".into());
        assert_eq!(outcome(&plan, None), Outcome::Left, "never reached");
    }

    #[test]
    fn a_moved_item_links_to_what_it_made() {
        let ended = |moved: bool, dat_revision: Option<&str>| IngestOutcome {
            item: 1,
            name: "x".into(),
            moved,
            detail: None,
            error: None,
            dat_revision: dat_revision.map(Into::into),
        };
        let atari = NewAddition {
            system: "No-Intro/Atari 2600".into(),
            name: "hack".into(),
            parent: None,
        };
        assert_eq!(
            made_link(IngestAction::DatImport, None, &ended(true, Some("abc"))),
            Some(Link::new("/dats?row=abc", "Open the DAT revision"))
        );
        assert_eq!(
            made_link(IngestAction::DatImport, None, &ended(true, None)),
            None,
            "a support file makes no DAT revision"
        );
        let mut unmoved = ended(false, Some("abc"));
        unmoved.error = Some("the move failed".into());
        assert_eq!(
            made_link(IngestAction::DatImport, None, &unmoved),
            Some(Link::new("/dats?row=abc", "Open the DAT revision")),
            "a DAT recorded before its move failed is still imported"
        );
        assert_eq!(
            made_link(IngestAction::Addition, Some(&atari), &ended(true, None)),
            Some(Link::new(
                "/ingest?tab=additions&system=No-Intro%2FAtari%202600",
                "Open the additions set"
            )),
            "an addition opens its system's additions set"
        );
        assert_eq!(
            made_link(IngestAction::Addition, None, &ended(true, None)),
            Some(Link::new("/ingest?tab=additions", "Open the additions"))
        );
        assert_eq!(
            made_link(IngestAction::Addition, Some(&atari), &ended(false, None)),
            None
        );
        assert_eq!(
            made_link(IngestAction::Discard, None, &ended(true, None)),
            None
        );

        let mut plan: IngestPlan = serde_json::from_value(serde_json::json!({
            "id": 3, "digest": "d", "created_at": "2026-01-01T00:00:00Z",
            "content": {"ingest_folder": 1, "root": "in", "action": "dat_import", "generation": 1,
                        "items": [], "fingerprint": []},
        }))
        .unwrap();
        assert_eq!(plan_made_link(&plan), None, "nothing moved yet");
        plan.outcomes = vec![ended(false, None), ended(true, Some("abc"))];
        assert_eq!(
            plan_made_link(&plan),
            Some(Link::new("/dats?row=abc", "Open the DAT revision"))
        );
        plan.outcomes.push(ended(true, Some("def")));
        assert_eq!(
            plan_made_link(&plan),
            Some(Link::new("/dats", "Open the DAT revisions"))
        );
    }

    #[test]
    fn a_finished_additions_plan_links_to_the_additions_set_it_added_to() {
        let plan_of = |systems: &[&str]| -> IngestPlan {
            let items: Vec<_> = systems
                .iter()
                .enumerate()
                .map(|(i, system)| {
                    serde_json::json!({
                        "item": i, "name": format!("hack {i}"), "identity": {"dev": 1, "ino": i},
                        "file": {"size": 4, "mtime_ns": 0}, "ctime_ns": 0, "sha256": "h",
                        "destination": "x", "reason": "r",
                        "addition": {"system": system, "name": format!("hack {i}")},
                    })
                })
                .collect();
            let outcomes: Vec<_> = (0..systems.len())
                .map(|i| serde_json::json!({"item": i, "name": format!("hack {i}"), "moved": true}))
                .collect();
            serde_json::from_value(serde_json::json!({
                "id": 3, "digest": "d", "created_at": "2026-01-01T00:00:00Z",
                "content": {"ingest_folder": 1, "root": "in", "action": "addition", "generation": 1,
                            "items": items, "fingerprint": []},
                "outcomes": outcomes,
            }))
            .unwrap()
        };
        assert_eq!(
            plan_made_link(&plan_of(&["Atari", "Atari"])),
            Some(Link::new(
                "/ingest?tab=additions&system=Atari",
                "Open the additions set"
            ))
        );
        assert_eq!(
            plan_made_link(&plan_of(&["Atari", "NES"])),
            Some(Link::new("/ingest?tab=additions", "Open the additions"))
        );
    }

    #[test]
    fn arriving_items_say_when_they_are_next_checked() {
        let folder = |next: Option<&str>, every: Option<u64>| -> IngestFolder {
            serde_json::from_value(serde_json::json!({
                "root": "drop", "path": "/drop", "settle_secs": 60,
                "scan_every_minutes": every, "next_check_at": next,
            }))
            .unwrap()
        };
        assert_eq!(
            arriving_note(&folder(Some("2026-11-12T04:13:05.25Z"), Some(5))),
            "Assessed once settled · next check 2026-11-12 04:13:05 UTC"
        );
        assert_eq!(
            arriving_note(&folder(None, Some(1))),
            "Assessed once settled · scanned every minute"
        );
        assert_eq!(
            arriving_note(&folder(None, Some(5))),
            "Assessed once settled · scanned every 5 minutes"
        );
        assert_eq!(
            arriving_note(&folder(None, None)),
            "Assessed once settled · at the next scan"
        );
    }

    #[test]
    fn a_match_outside_the_coverage_proposes_nothing_and_says_why() {
        assert_eq!(
            source_set_match("GB", "Pong (Japan)", Need::OutsideCoverage),
            "Outside your coverage"
        );
        assert_eq!(
            source_set_match("GB", "Pong (Japan)", Need::CoverageUnavailable),
            "Coverage unknown"
        );
        assert_eq!(
            source_set_match("GB", "Pong (USA)", Need::Missing),
            "Pong (USA) in GB"
        );
    }

    fn plan(id: i64, approved: bool, finished: bool) -> IngestPlan {
        serde_json::from_value(serde_json::json!({
            "id": id, "digest": "d", "created_at": "2026-01-01T00:00:00Z",
            "content": {"ingest_folder": 1, "root": "in", "action": "discard", "generation": 1,
                        "items": [], "fingerprint": []},
            "approval": approved.then(|| serde_json::json!({"digest": "d", "actor": "Operator", "at": "t"})),
            "finished_at": finished.then_some("2026-01-02T00:00:00Z"),
        }))
        .unwrap()
    }

    #[test]
    fn an_approved_plan_a_stop_cut_off_says_whether_its_job_waits_for_you() {
        let job = |state: &str, queue_again: bool| -> stage_select_api::Job {
            serde_json::from_value(serde_json::json!({
                "id": 7, "kind": "ingest", "state": state, "source_set": "", "dat_revision": "",
                "actor": "Operator", "attempt": 1, "requeued_from": null, "queue_again": queue_again,
                "audit": null, "error": null, "workers": {"readers": 1, "hashers": 1},
                "created_at": "t", "started_at": null, "finished_at": null, "version": 1,
                "ingest_plan": 4, "ingest_folder": "in"
            }))
            .unwrap()
        };
        assert_eq!(unfinished(&plan(4, false, false)), None);
        assert_eq!(unfinished(&plan(4, true, true)), None);
        let mut approved = plan(4, true, false);
        assert_eq!(unfinished(&approved), Some(Unfinished::Moving));
        approved.job = Some(Box::new(job("interrupted", true)));
        assert_eq!(unfinished(&approved), Some(Unfinished::Stopped(7)));
        assert!(Unfinished::Stopped(7).text().contains("unfinished"));
        approved.job = Some(Box::new(job("queued", false)));
        assert_eq!(unfinished(&approved), Some(Unfinished::Queued(7)));
        approved.job = Some(Box::new(job("running", false)));
        assert_eq!(unfinished(&approved), Some(Unfinished::Finishing(7)));
        assert_eq!(Unfinished::Finishing(7).job(), Some(7));
        assert_eq!(Unfinished::Moving.job(), None);
        approved.job = Some(Box::new(job("failed", false)));
        assert_eq!(unfinished(&approved), Some(Unfinished::Stalled(7)));
        approved.job = Some(Box::new(job("failed", true)));
        assert_eq!(unfinished(&approved), Some(Unfinished::Failed(7)));
        assert!(Unfinished::Failed(7).text().contains("queue it again"));
        let mut done = plan(4, true, true);
        done.job = Some(Box::new(job("succeeded", false)));
        assert_eq!(unfinished(&done), None);
    }

    #[test]
    fn the_plan_tab_opens_the_plan_the_url_names_or_else_the_newest() {
        let plans = [plan(5, false, false), plan(4, true, true)];
        assert_eq!(shown_plan(&plans, Some(4)), Some(4));
        assert_eq!(
            shown_plan(&plans, Some(9)),
            Some(9),
            "an older plan than the list holds still opens"
        );
        assert_eq!(shown_plan(&plans, None), Some(5));
        assert_eq!(shown_plan(&[], None), None);
    }

    #[test]
    fn an_ingest_plan_says_what_it_does_in_numbers_and_each_ended_move_is_an_outcome() {
        use crate::parts::status::ItemOutcome;
        assert_eq!(plan_line(IngestAction::Discard, 3), "Sets aside 3 items");
        assert_eq!(plan_line(IngestAction::DatImport, 1), "Imports 1 file");
        assert_eq!(plan_line(IngestAction::Addition, 2), "Adds 2 additions");
        assert_eq!(plan_line(IngestAction::Addition, 0), "Moves nothing");
        assert_eq!(Outcome::Waiting.item_outcome(), None);
        assert_eq!(Outcome::Moving.item_outcome(), None);
        assert_eq!(Outcome::Moved.item_outcome(), Some(ItemOutcome::Done));
        assert_eq!(Outcome::Left.item_outcome(), Some(ItemOutcome::NotDone));
        assert_eq!(Outcome::Failed.item_outcome(), Some(ItemOutcome::Failed));
    }

    fn folders() -> Vec<(String, Vec<IngestItem>)> {
        vec![
            (
                "drop".to_string(),
                vec![homebrew(1, Some("Atari")), duplicate(2)],
            ),
            (
                "downloads".to_string(),
                vec![homebrew(3, Some("Atari")), fill(4)],
            ),
        ]
    }

    #[test]
    fn items_of_every_folder_show_in_one_list_until_you_choose_a_folder() {
        let shown = |only: Option<&str>| -> Vec<(String, i64)> {
            merged(&folders(), only)
                .into_iter()
                .map(|r| (r.folder, r.item.id))
                .collect()
        };
        assert_eq!(
            shown(None),
            [
                ("drop".to_string(), 1),
                ("drop".to_string(), 2),
                ("downloads".to_string(), 3),
                ("downloads".to_string(), 4),
            ]
        );
        assert_eq!(
            shown(Some("downloads")),
            [("downloads".to_string(), 3), ("downloads".to_string(), 4)]
        );
        assert!(
            shown(Some("elsewhere")).is_empty(),
            "a folder that isn't registered shows nothing"
        );
    }

    #[test]
    fn the_strip_counts_the_items_of_the_folders_shown_with_decisions_on_all_of_them() {
        type Shown = (IngestStatus, usize, Vec<(Decision, Vec<i64>)>);
        let counts = |only: Option<&str>| -> Vec<Shown> {
            let rows = merged(&folders(), only);
            let items: Vec<IngestItem> = rows.into_iter().map(|r| r.item).collect();
            strip(&items, &Choices::default())
                .into_iter()
                .map(|c| {
                    let decisions = c.decisions.into_iter().map(|(d, b)| (d, b.items)).collect();
                    (c.status, c.items, decisions)
                })
                .collect()
        };
        assert_eq!(
            counts(None)[2],
            (
                IngestStatus::NoDatMatch,
                2,
                vec![
                    (Decision::Add, vec![1, 3]),
                    (Decision::Discard, vec![1, 3]),
                    (Decision::Dismiss, vec![1, 3]),
                ]
            ),
            "a decision on a status takes its items in every folder"
        );
        assert_eq!(
            counts(Some("drop")),
            [
                (
                    IngestStatus::Duplicate,
                    1,
                    vec![(Decision::Discard, vec![2]), (Decision::Dismiss, vec![2])]
                ),
                (
                    IngestStatus::NoDatMatch,
                    1,
                    vec![
                        (Decision::Add, vec![1]),
                        (Decision::Discard, vec![1]),
                        (Decision::Dismiss, vec![1]),
                    ]
                ),
            ],
            "with one folder chosen, only its items"
        );
    }

    #[test]
    fn what_a_set_of_decisions_came_to_counts_plans_dismissals_and_each_refused_item() {
        let planned = |folder: &str, plan| Made::Planned {
            folder: folder.into(),
            plan,
            line: "Adds 1 addition.".into(),
        };
        assert_eq!(made_summary(&[planned("drop", 4)]), "Made 1 plan.");
        assert_eq!(
            made_summary(&[Made::Dismissed {
                folder: "drop".into(),
                items: 3
            }]),
            "Dismissed 3 items.",
            "dismissing makes no plan, so it isn't counted as one"
        );
        let refused = Made::Refused {
            folder: "downloads".into(),
            items: vec!["a.bin".into(), "b.bin".into()],
            why: "the folder is being scanned".into(),
        };
        assert_eq!(
            made_summary(&[
                planned("drop", 4),
                planned("downloads", 5),
                Made::Dismissed {
                    folder: "drop".into(),
                    items: 1
                },
                refused.clone(),
            ]),
            "Made 2 plans, one per folder. Dismissed 1 item. Refused 2 items, which keep your choice."
        );
        assert_eq!(
            refused.line(),
            "Ingest folder downloads: refused a.bin and b.bin: the folder is being scanned"
        );
        assert_eq!(
            made_summary(&[refused]),
            "Refused 2 items, which keep your choice."
        );
    }

    #[test]
    fn decisions_on_items_of_two_folders_make_one_plan_per_folder_and_hold_the_rest() {
        let rows = merged(&folders(), None);
        let picks = [
            (3, Decision::Discard),
            (1, Decision::Add),
            (2, Decision::Discard),
            (4, Decision::Dismiss),
            (2, Decision::Import),
            (9, Decision::Discard),
        ];
        let asked = asks(&picks, &rows, &Choices::default());
        let shown: Vec<(&str, Decision, Option<IngestAction>, Vec<i64>)> = asked
            .asks
            .iter()
            .map(|a| match &a.ask {
                Ask::Plan(p) => (
                    a.folder.as_str(),
                    a.decision,
                    Some(p.action),
                    p.items.clone(),
                ),
                Ask::Dismiss(items) => (a.folder.as_str(), a.decision, None, items.clone()),
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("drop", Decision::Add, Some(IngestAction::Addition), vec![1]),
                (
                    "downloads",
                    Decision::Discard,
                    Some(IngestAction::Discard),
                    vec![3]
                ),
                ("downloads", Decision::Dismiss, None, vec![4]),
            ],
            "folders in the list's order, each folder's first planned decision and its dismissals"
        );
        assert_eq!(
            asked.held,
            [("drop".to_string(), Decision::Discard, vec![2])],
            "approving one plan of a folder makes its others stale, so a folder's other decisions wait"
        );
        assert_eq!(
            asked.held_note().as_deref(),
            Some(
                "Ingest folder drop: your decision to discard 1 item stays picked. A folder gets one plan at a \
                 time; plan it once you've approved or rejected this one."
            )
        );
        assert_eq!(Asked::default().held_note(), None);
        let Ask::Plan(add) = &asked.asks[0].ask else {
            panic!("adding makes a plan")
        };
        assert_eq!(
            add.additions.get(&1).map(|a| a.system.as_str()),
            Some("Atari"),
            "an addition carries what it is added as"
        );
        assert_eq!(
            asked.left_out,
            [(Decision::Import, 1), (Decision::Discard, 1)],
            "an item its decision doesn't apply to, or no longer listed, is left out and counted"
        );
    }

    #[test]
    fn an_old_link_to_an_ingest_folder_opens_the_ingest_page_filtered_to_it() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(folder_redirect("drop", &[]), "/ingest?folder=drop");
        assert_eq!(
            folder_redirect("my drop", &pairs(&[("status", "dismissed"), ("row", "4")])),
            "/ingest?folder=my%20drop&status=dismissed&row=4"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("tab", "plan"), ("plan", "7")])),
            "/ingest?folder=drop&view=plan&plan=7",
            "its plan tab is the folder's plan, in the list's place"
        );
        let drop = KeptPlace::IngestFolder("drop".into());
        assert_eq!(
            folder_redirect("drop", &pairs(&[("tab", "kept")])),
            drop.kept_href(),
            "its kept tab is Activity's kept files, filtered to the folder"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("tab", "kept"), ("kept-restore", "3")])),
            drop.restore_href(3),
            "a saved review of restoring its kept files reopens in Activity"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("tab", "kept"), ("kept-deletion", "4")])),
            drop.deletion_href(4),
            "a saved review of deleting its kept files reopens in Activity"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("plan", "7")])),
            "/ingest?folder=drop&view=plan&plan=7",
            "an older link naming a plan alone opened the plan tab"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("plan", "x")])),
            "/ingest?folder=drop&plan=x",
            "only a plan's id names a plan"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("tab", "kept"), ("plan", "7")])),
            drop.kept_href(),
            "a tab the link names wins"
        );
        assert_eq!(
            folder_redirect("drop", &pairs(&[("folder", "other")])),
            "/ingest?folder=drop"
        );
    }

    #[test]
    fn an_old_link_to_the_additions_opens_the_additions_lens() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert_eq!(additions_redirect(&[]), "/ingest?tab=additions");
        assert_eq!(
            additions_redirect(&pairs(&[("system", "No-Intro/Atari"), ("row", "8")])),
            "/ingest?tab=additions&system=No-Intro%2FAtari&row=8"
        );
        assert_eq!(
            additions_redirect(&pairs(&[("tab", "x")])),
            "/ingest?tab=additions"
        );
    }

    #[test]
    fn each_lens_keeps_only_its_own_filter() {
        let pairs = |p: &[(&str, &str)]| -> Vec<(String, String)> {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        let now = pairs(&[
            ("folder", "drop"),
            ("system", "A"),
            ("status", "done"),
            ("view", "kept"),
        ]);
        assert_eq!(lens_href(Lens::Items, &now), "/ingest?folder=drop");
        assert_eq!(
            lens_href(Lens::Additions, &now),
            "/ingest?tab=additions&system=A"
        );
        assert_eq!(Lens::parse(Some("additions")), Lens::Additions);
        assert_eq!(Lens::parse(None), Lens::Items);
        assert_eq!(Lens::parse(Some("plan")), Lens::Items);
    }
}
