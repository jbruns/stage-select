//! What the systems panel decides without rendering (ADR 0034). A system is a view, not a noun: one Source Set and
//! everything built from it. Its status is the most urgent of its Source Set's status and its Library Folders'
//! statuses, and the panel orders what waits on the Operator first, in each of its views.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use stage_select_api::report::GameStatus;
use stage_select_api::{Job, SourceSetSummary, paths};

use crate::parts::status::{LibraryStatus, Look, SourceSetStatus, Status, Tone};
use crate::source_set_model;

/// Where a tone ranks when a system's statuses are compared: the most urgent first.
pub fn tone_rank(tone: Tone) -> usize {
    match tone {
        Tone::Failed => 0,
        Tone::Review => 1,
        Tone::Active => 2,
        Tone::Good => 3,
        Tone::Neutral => 4,
    }
}

/// A system's status: its Source Set's own, or one of its Library Folders' when that is more urgent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemStatus {
    SourceSet(SourceSetStatus),
    LibraryFolder(LibraryStatus),
}

impl SystemStatus {
    /// The most urgent of `set`, the Source Set's status, and `folders`, its Library Folders' statuses, by tone
    /// (failed, review, active, good, neutral). On a tie of tone the Source Set's own status shows; between folders
    /// of one tone, the status of higher precedence.
    pub fn of(set: SourceSetStatus, folders: impl IntoIterator<Item = LibraryStatus>) -> Self {
        let folder = folders
            .into_iter()
            .min_by_key(|s| (tone_rank(s.look().tone), s.rank()));
        match folder {
            Some(f) if tone_rank(f.look().tone) < tone_rank(set.look().tone) => {
                SystemStatus::LibraryFolder(f)
            }
            _ => SystemStatus::SourceSet(set),
        }
    }

    pub fn look(self) -> Look {
        match self {
            SystemStatus::SourceSet(s) => s.look(),
            SystemStatus::LibraryFolder(s) => s.look(),
        }
    }

    pub fn tone(self) -> Tone {
        self.look().tone
    }

    pub fn group(self) -> Group {
        Group::of(self.tone())
    }

    /// The status in words, as a system's name and tooltip carry it: a Library Folder's status says it is one.
    pub fn words(self) -> String {
        match self {
            SystemStatus::SourceSet(s) => s.look().label.to_string(),
            SystemStatus::LibraryFolder(s) => {
                format!("{} in a library folder", s.look().label)
            }
        }
    }

    /// The order within a group: by tone, then precedence, a Source Set's status ahead of a Library Folder's of the
    /// same precedence.
    fn order(self) -> (usize, usize, usize) {
        let tone = tone_rank(self.tone());
        match self {
            SystemStatus::SourceSet(s) => (tone, s.rank(), 0),
            SystemStatus::LibraryFolder(s) => (tone, s.rank(), 1),
        }
    }
}

/// The panel's groups, in its order: what waits on you first. The list view heads each, and the status chips count
/// and filter by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// A status needs review or failed, or a Repair or Build plan is open.
    Waiting,
    Running,
    NotStarted,
    Verified,
}

impl Group {
    pub const ALL: [Group; 4] = [
        Group::Waiting,
        Group::Running,
        Group::NotStarted,
        Group::Verified,
    ];

    pub fn of(tone: Tone) -> Group {
        match tone {
            Tone::Failed | Tone::Review => Group::Waiting,
            Tone::Active => Group::Running,
            Tone::Neutral => Group::NotStarted,
            Tone::Good => Group::Verified,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Group::Waiting => "Waiting on you",
            Group::Running => "Running",
            Group::NotStarted => "Not started",
            Group::Verified => "Verified",
        }
    }
}

/// How many of a system's Games its latest Audit found complete, incomplete and missing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GameCounts {
    pub complete: usize,
    pub incomplete: usize,
    pub missing: usize,
}

impl GameCounts {
    fn of(games: &BTreeMap<GameStatus, usize>) -> Self {
        let n = |s| games.get(&s).copied().unwrap_or(0);
        GameCounts {
            complete: n(GameStatus::Complete),
            incomplete: n(GameStatus::Incomplete),
            missing: n(GameStatus::Missing),
        }
    }

    /// The games as the meter's parts count them.
    pub fn as_map(self) -> BTreeMap<GameStatus, usize> {
        BTreeMap::from([
            (GameStatus::Complete, self.complete),
            (GameStatus::Incomplete, self.incomplete),
            (GameStatus::Missing, self.missing),
        ])
    }
}

/// One system as the panel shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct System {
    /// Its Source Set's name, which titles it.
    pub name: String,
    /// The DAT Provider, shown above the name where the name has no maker part.
    pub provider: String,
    /// Its System's short code from the platform table; `None` for a DAT outside it.
    pub code: Option<&'static str>,
    pub status: SystemStatus,
    /// Its latest Audit's Games; `None` before its first.
    pub games: Option<GameCounts>,
}

impl System {
    /// The maker and the rest of the name, split at the first " - ", as a cell shows them: "Nintendo" over "Game Boy".
    /// A name with no maker part shows the DAT Provider above it.
    pub fn maker_and_name(&self) -> (&str, &str) {
        match self.name.split_once(" - ") {
            Some((maker, rest)) if !maker.is_empty() && !rest.is_empty() => (maker, rest),
            _ => (&self.provider, &self.name),
        }
    }

    /// The counts in figures, complete / incomplete / missing, or that there are none yet.
    pub fn counts_text(&self) -> String {
        match self.games {
            Some(g) => format!("{} / {} / {}", g.complete, g.incomplete, g.missing),
            None => "No counts yet".to_string(),
        }
    }

    /// The system in words, for its button's name and tooltip, so no view loses what another shows.
    pub fn label(&self) -> String {
        let mut label = format!("{}: {}", self.name, self.status.words());
        if let Some(g) = self.games {
            label.push_str(&format!(
                ", {} complete, {} incomplete, {} missing",
                g.complete, g.incomplete, g.missing
            ));
        }
        label
    }

    /// Whether it matches the panel's text filter: its name, short code or status, ignoring case.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.code.is_some_and(|c| c.to_lowercase() == query)
            || self.status.words().to_lowercase().contains(&query)
    }
}

/// The panel's order: by group, so what waits on you comes first, then by status, then by name.
pub fn compare(a: &System, b: &System) -> Ordering {
    a.status
        .group()
        .cmp(&b.status.group())
        .then_with(|| a.status.order().cmp(&b.status.order()))
        .then_with(|| a.name.cmp(&b.name))
}

/// Every Source Set as a system, in the panel's order. `jobs` are the live book's, applied as `folder_lines` applies
/// them, so a Job just started shows before the summaries are fetched again. `failed` are
/// `/failed-jobs`: with the live book, they say whose latest Audit failed (`system_model::failed_audit`).
pub fn systems(summaries: &[SourceSetSummary], jobs: &[Job], failed: &[Job]) -> Vec<System> {
    let running = source_set_model::running(jobs);
    let mut all: Vec<System> = summaries
        .iter()
        .map(|summary| {
            let mut facts = source_set_model::facts(summary, running.contains(&summary.set.name));
            facts.audit_failed = crate::system_model::failed_audit(
                failed.iter().chain(jobs),
                &summary.set,
                summary.latest.as_ref(),
            )
            .is_some();
            let set = SourceSetStatus::of(facts);
            let folders = source_set_model::folder_lines(summary, jobs)
                .into_iter()
                .map(|line| line.status);
            let (provider, dat) = summary
                .set
                .dat
                .split_once('/')
                .unwrap_or(("", &summary.set.dat));
            System {
                name: summary.set.name.clone(),
                provider: provider.to_string(),
                code: paths::short_code(provider, dat),
                status: SystemStatus::of(set, folders),
                games: summary.latest.as_ref().map(|a| GameCounts::of(&a.games)),
            }
        })
        .collect();
    all.sort_by(compare);
    all
}

/// The systems the panel shows: those matching `query` and, when one is chosen, in `only`. The order is kept.
pub fn visible<'a>(all: &'a [System], query: &str, only: Option<Group>) -> Vec<&'a System> {
    all.iter()
        .filter(|s| s.matches(query) && only.is_none_or(|g| s.status.group() == g))
        .collect()
}

/// How many systems are in each group, over every system: the status chips' counts.
pub fn group_counts(all: &[System]) -> BTreeMap<Group, usize> {
    let mut counts = BTreeMap::new();
    for s in all {
        *counts.entry(s.status.group()).or_insert(0) += 1;
    }
    counts
}

/// The systems panel's three views. Collapsed, it is a rail, whatever the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelView {
    Cells,
    Tiles,
    List,
}

impl PanelView {
    pub const ALL: [PanelView; 3] = [PanelView::Cells, PanelView::Tiles, PanelView::List];

    /// The view before you choose one: tiles above twelve systems, so they all fit, else cells.
    pub fn default_for(systems: usize) -> PanelView {
        if systems > 12 {
            PanelView::Tiles
        } else {
            PanelView::Cells
        }
    }

    /// Columns in the view's grid, which the arrow keys step through.
    pub fn columns(self) -> usize {
        match self {
            PanelView::Cells => 2,
            PanelView::Tiles => TILE_COLUMNS,
            PanelView::List => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PanelView::Cells => "Cells",
            PanelView::Tiles => "Tiles",
            PanelView::List => "List",
        }
    }

    /// Segments in a system's meter in the view.
    pub fn segments(self) -> usize {
        match self {
            PanelView::Cells => 10,
            PanelView::Tiles => 8,
            PanelView::List => 6,
        }
    }

    /// What the view shows, for its button's tooltip.
    pub fn hint(self) -> &'static str {
        match self {
            PanelView::Cells => "Cells: status, meter and counts for each system",
            PanelView::Tiles => "Tiles: every system on one screen",
            PanelView::List => "List: grouped by status",
        }
    }
}

/// Columns in the tiles view: five, so that 40 systems fit a 1440 by 900 window without scrolling.
pub const TILE_COLUMNS: usize = 5;

/// Stored as its name; anything else is no choice, so the default applies.
impl fmt::Display for PanelView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PanelView::Cells => "cells",
            PanelView::Tiles => "tiles",
            PanelView::List => "list",
        })
    }
}

impl FromStr for PanelView {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        match s {
            "cells" => Ok(PanelView::Cells),
            "tiles" => Ok(PanelView::Tiles),
            "list" => Ok(PanelView::List),
            _ => Err(()),
        }
    }
}

/// A key that moves the focus within the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
}

impl Move {
    pub fn of_key(key: &str) -> Option<Move> {
        Some(match key {
            "ArrowLeft" => Move::Left,
            "ArrowRight" => Move::Right,
            "ArrowUp" => Move::Up,
            "ArrowDown" => Move::Down,
            "Home" => Move::Home,
            "End" => Move::End,
            _ => return None,
        })
    }
}

/// Where the focus goes from `at` among `len` systems laid out `columns` across: `None` at an edge, where it stays.
pub fn step(at: usize, len: usize, columns: usize, by: Move) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let columns = columns.max(1);
    let to = match by {
        Move::Home => 0,
        Move::End => len - 1,
        Move::Left => at.checked_sub(1)?,
        Move::Right => at + 1,
        Move::Up => at.checked_sub(columns)?,
        Move::Down => at + columns,
    };
    (to < len && to != at).then_some(to)
}

/// The system Alt with Up or Down opens from `open`: the one before or after it in `order`, wrapping round. With no
/// system open, or one the filter hides, the first or the last.
pub fn neighbour<'a>(order: &[&'a str], open: Option<&str>, down: bool) -> Option<&'a str> {
    let len = order.len();
    if len == 0 {
        return None;
    }
    let at = open.and_then(|o| order.iter().position(|n| *n == o));
    let to = match (at, down) {
        (Some(i), true) => (i + 1) % len,
        (Some(i), false) => (i + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    };
    (Some(order[to]) != open).then_some(order[to])
}

/// A key pressed anywhere on the page, as the panel's shortcuts see it.
#[derive(Debug, Clone, Copy, Default)]
pub struct KeyPress<'a> {
    pub key: &'a str,
    pub alt: bool,
    pub ctrl: bool,
    pub meta: bool,
    /// Pressed in a form control (input, select, textarea, or editable text), which keeps its own keys.
    pub in_control: bool,
    /// A modal overlay is open, so the page beneath it takes no keys.
    pub modal_open: bool,
    /// Something nearer the focus already handled it.
    pub handled: bool,
}

/// What a panel shortcut does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    /// `[`: hide or show the panel.
    Collapse,
    /// Alt with Up or Down: open the next or previous system.
    Step { down: bool },
}

/// The panel shortcut `press` asks for, if any. None fires while a modal is open, from inside a form control, or
/// once something else has handled the key, so a drawer's dropdown keeps Alt with Down and its draft.
pub fn shortcut(press: &KeyPress) -> Option<Shortcut> {
    if press.modal_open || press.in_control || press.handled || press.ctrl || press.meta {
        return None;
    }
    match (press.key, press.alt) {
        ("[", false) => Some(Shortcut::Collapse),
        ("ArrowDown", true) => Some(Shortcut::Step { down: true }),
        ("ArrowUp", true) => Some(Shortcut::Step { down: false }),
        _ => None,
    }
}

/// One row of the panel's body: a group's heading in the list view, or a system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Head(Group, usize),
    System(String),
}

impl Row {
    /// What keeps a row's element across updates: a system by its Source Set's name, so a system that moves keeps
    /// its link, and the focus on it.
    pub fn key(&self) -> String {
        match self {
            Row::Head(group, n) => format!("head:{}:{n}", group.label()),
            Row::System(name) => format!("system:{name}"),
        }
    }
}

/// The rows showing `shown`, in order; `grouped` heads each group, in group order, as the list view does.
pub fn rows(shown: &[System], grouped: bool) -> Vec<Row> {
    if !grouped {
        return shown.iter().map(|s| Row::System(s.name.clone())).collect();
    }
    Group::ALL
        .into_iter()
        .flat_map(|g| {
            let names: Vec<Row> = shown
                .iter()
                .filter(|s| s.status.group() == g)
                .map(|s| Row::System(s.name.clone()))
                .collect();
            let head = (!names.is_empty()).then_some(Row::Head(g, names.len()));
            head.into_iter().chain(names)
        })
        .collect()
}

/// The panel's one tab stop: the open system, or the first shown when the filter hides it.
pub fn tab_stop<'a>(shown: &'a [System], open: Option<&str>) -> Option<&'a str> {
    shown
        .iter()
        .find(|s| Some(s.name.as_str()) == open)
        .or(shown.first())
        .map(|s| s.name.as_str())
}

/// Where a scroller `view` tall, scrolled to `scroll`, scrolls so the item at `top`, `height` tall, shows with `pad`
/// around it: the least move, or `None` when it already shows. An item taller than the view shows from its top.
pub fn scroll_to_show(top: f64, height: f64, scroll: f64, view: f64, pad: f64) -> Option<f64> {
    let (from, to) = (top - pad, top + height + pad);
    if from < scroll || to - from > view {
        Some(from.max(0.0)).filter(|&s| s != scroll)
    } else if to > scroll + view {
        Some(to - view)
    } else {
        None
    }
}

/// A system's page.
pub fn system_href(name: &str) -> String {
    format!("/systems/{}", crate::parts::url_state::encode(name))
}

/// Where an old link lands: `/source-sets` on `/systems` and `/source-sets/<name>…` on `/systems/<name>…`, keeping
/// `search`, the query with its `?`, so the page opens as the link left it. `None` for any other path.
pub fn redirect(pathname: &str, search: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/source-sets")?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    let rest = rest.trim_end_matches('/');
    let search = match search {
        "" | "?" => String::new(),
        s if s.starts_with('?') => s.to_string(),
        s => format!("?{s}"),
    };
    Some(format!("/systems{rest}{search}"))
}

/// Where `/systems` alone lands: the first system the panel shows (`shown`, in its order, after its filter), else,
/// when the filter leaves none, the first of `all`. `None` when there are no systems, and `/systems` stays.
pub fn landing(all: &[System], shown: &[System]) -> Option<String> {
    shown.first().or(all.first()).map(|s| system_href(&s.name))
}

/// The system `pathname` opens: the Source Set name after `/systems/`, percent-decoded. `None` on `/systems` itself.
pub fn open_system(pathname: &str) -> Option<String> {
    let rest = pathname.strip_prefix("/systems/")?;
    let name = rest.split('/').next().unwrap_or_default();
    (!name.is_empty()).then(|| decode(name))
}

/// Percent-decodes a path segment; a `%` not followed by two hex digits stays as it is.
fn decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&h), Some(&l)) if hex(h).is_some() && hex(l).is_some() => {
                out.push((hex(h).unwrap() * 16 + hex(l).unwrap()) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use stage_select_api::build::LibraryFolderStatus;
    use stage_select_api::{AuditEvidence, AuditSummary, BoundFolder, SourceSetRecord};

    use super::*;

    #[test]
    fn a_system_shows_the_most_urgent_status_by_tone() {
        use LibraryStatus as L;
        use SourceSetStatus as S;
        assert_eq!(
            SystemStatus::of(S::Verified, []),
            SystemStatus::SourceSet(S::Verified)
        );
        // Review beats good.
        assert_eq!(
            SystemStatus::of(S::Verified, [L::Current, L::Drift]),
            SystemStatus::LibraryFolder(L::Drift)
        );
        // Failed beats review.
        assert_eq!(
            SystemStatus::of(S::NeedsReview, [L::FolderUnusable]),
            SystemStatus::LibraryFolder(L::FolderUnusable)
        );
        // Review beats active: an open plan waits on you, a running job doesn't.
        assert_eq!(
            SystemStatus::of(S::Running, [L::PlanOpen]),
            SystemStatus::LibraryFolder(L::PlanOpen)
        );
        // Active beats good, and good beats neutral.
        assert_eq!(
            SystemStatus::of(S::Verified, [L::Running]),
            SystemStatus::LibraryFolder(L::Running)
        );
        assert_eq!(
            SystemStatus::of(S::NeverAudited, [L::Current]),
            SystemStatus::LibraryFolder(L::Current)
        );
        assert_eq!(
            SystemStatus::of(S::Verified, [L::NeverBuilt]),
            SystemStatus::SourceSet(S::Verified)
        );
    }

    #[test]
    fn on_a_tie_of_tone_the_source_sets_own_status_shows() {
        use LibraryStatus as L;
        use SourceSetStatus as S;
        assert_eq!(
            SystemStatus::of(S::OnClaims, [L::PlanOpen]),
            SystemStatus::SourceSet(S::OnClaims)
        );
        assert_eq!(
            SystemStatus::of(S::FolderUnusable, [L::FolderUnusable]),
            SystemStatus::SourceSet(S::FolderUnusable)
        );
        // Between folders of one tone, the higher precedence.
        assert_eq!(
            SystemStatus::of(S::Verified, [L::Stale, L::PlanOpen, L::Drift]),
            SystemStatus::LibraryFolder(L::PlanOpen)
        );
    }

    #[test]
    fn an_open_repair_or_build_plan_puts_a_system_with_what_waits_on_you() {
        assert_eq!(
            SystemStatus::of(SourceSetStatus::RepairOpen, []).group(),
            Group::Waiting
        );
        assert_eq!(
            SystemStatus::of(SourceSetStatus::Verified, [LibraryStatus::PlanOpen]).group(),
            Group::Waiting
        );
        assert_eq!(
            SystemStatus::of(SourceSetStatus::Running, []).group(),
            Group::Running
        );
        assert_eq!(
            SystemStatus::of(SourceSetStatus::NeverAudited, []).group(),
            Group::NotStarted
        );
        assert_eq!(
            SystemStatus::of(SourceSetStatus::Verified, []).group(),
            Group::Verified
        );
    }

    fn summary(name: &str, dat: &str) -> SourceSetSummary {
        SourceSetSummary {
            set: SourceSetRecord {
                name: name.into(),
                root: "sets".into(),
                path: name.into(),
                dat: dat.into(),
                added_at: "2026-01-01T00:00:00Z".into(),
                last_verified_against: None,
                follow: false,
                stale: vec![],
                unconfirmed: 0,
                coverage: None,
                repairs_may_change: true,
                folder_created: None,
            },
            latest: None,
            repair: None,
            outside_coverage: None,
            covered_entries: None,
            coverage_unavailable: false,
            folder_problem: None,
            library_folders: vec![],
        }
    }

    fn audited(mut s: SourceSetSummary, complete: usize, missing: usize) -> SourceSetSummary {
        s.latest = Some(AuditSummary {
            id: 1,
            source_set: s.set.name.clone(),
            started_at: "2026-01-01T00:00:00Z".into(),
            finished_at: "2026-01-01T00:01:00Z".into(),
            dat_revision_sha256: "ab".repeat(32),
            dat_revision_version: "1".into(),
            findings: BTreeMap::new(),
            games: BTreeMap::from([
                (GameStatus::Complete, complete),
                (GameStatus::Missing, missing),
            ]),
            nothing_to_check_found: 0,
            pruned: false,
            earlier_report: false,
            evidence: AuditEvidence::Full,
            claimed: Some(0),
            warnings: BTreeMap::new(),
            header_rule: None,
        });
        s
    }

    fn folder(status: LibraryFolderStatus) -> BoundFolder {
        BoundFolder {
            id: 1,
            root: "play".into(),
            path: "gb".into(),
            profile: "Everyday".into(),
            status,
            placed: None,
        }
    }

    #[test]
    fn what_waits_on_you_is_ordered_first_then_running_not_started_and_verified() {
        let mut plan = audited(summary("Atari - 2600", "No-Intro/Atari - 2600"), 6, 0);
        plan.library_folders = vec![folder(LibraryFolderStatus::PlanOpen)];
        let summaries = [
            audited(summary("Amiga", "No-Intro/Commodore - Amiga"), 3, 0),
            summary(
                "Nintendo - Game Boy",
                "No-Intro/Nintendo - Game Boy (Headered)",
            ),
            plan,
            audited(
                summary("Bandai - WonderSwan", "No-Intro/Bandai - WonderSwan"),
                1,
                0,
            ),
        ];
        let all = systems(&summaries, &[], &[]);
        let names: Vec<&str> = all.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Atari - 2600",
                "Nintendo - Game Boy",
                "Amiga",
                "Bandai - WonderSwan"
            ]
        );
        assert_eq!(
            all[0].status,
            SystemStatus::LibraryFolder(LibraryStatus::PlanOpen)
        );
        assert_eq!(all[1].code, Some("GB"), "a qualifier doesn't hide the code");
        assert_eq!(all[0].code, None, "a DAT outside the table has no code");
        assert_eq!(all[2].code, Some("AMI"));
        assert_eq!(all[1].games, None);
        assert_eq!(
            all[2].games,
            Some(GameCounts {
                complete: 3,
                incomplete: 0,
                missing: 0
            })
        );
    }

    #[test]
    fn two_source_sets_of_one_dat_are_two_systems_sharing_a_code() {
        let all = systems(
            &[
                summary("GB", "No-Intro/Nintendo - Game Boy"),
                summary("GB spare", "No-Intro/Nintendo - Game Boy"),
            ],
            &[],
            &[],
        );
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|s| s.code == Some("GB")));
    }

    #[test]
    fn a_system_whose_latest_audit_job_failed_shows_audit_failed_until_an_audit_finishes() {
        use crate::system_model::tests::job;
        use stage_select_api::{JobKind, JobState};
        let set = audited(
            summary("NES", "No-Intro/Nintendo - Entertainment System"),
            3,
            0,
        );
        let failed = job(7, JobKind::Audit, JobState::Failed, "2026-01-02T00:00:00Z");
        let status = |summaries: &[SourceSetSummary], failed: &[Job]| {
            systems(summaries, &[], failed)[0].status
        };
        assert_eq!(
            status(std::slice::from_ref(&set), std::slice::from_ref(&failed)),
            SystemStatus::SourceSet(SourceSetStatus::AuditFailed)
        );
        assert_eq!(
            status(std::slice::from_ref(&set), &[]),
            SystemStatus::SourceSet(SourceSetStatus::Verified)
        );
        let mut since = set.clone();
        since.latest.as_mut().unwrap().finished_at = "2026-01-03T00:00:00Z".into();
        assert_eq!(
            status(&[since], &[failed]),
            SystemStatus::SourceSet(SourceSetStatus::Verified),
            "an audit finished since clears it"
        );
    }

    fn system(name: &str, status: SystemStatus) -> System {
        System {
            name: name.into(),
            provider: "No-Intro".into(),
            code: Some("GB"),
            status,
            games: None,
        }
    }

    #[test]
    fn the_filter_matches_name_code_or_status_and_the_chips_by_group() {
        let all = [
            system(
                "Nintendo - Game Boy",
                SystemStatus::SourceSet(SourceSetStatus::Stale),
            ),
            system(
                "Sega - Game Gear",
                SystemStatus::SourceSet(SourceSetStatus::Verified),
            ),
        ];
        let names = |v: Vec<&System>| v.into_iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(visible(&all, "game", None)).len(), 2);
        assert_eq!(
            names(visible(&all, "  BOY ", None)),
            ["Nintendo - Game Boy"]
        );
        assert_eq!(names(visible(&all, "stale", None)), ["Nintendo - Game Boy"]);
        assert_eq!(names(visible(&all, "gb", None)).len(), 2);
        assert_eq!(
            names(visible(&all, "", Some(Group::Verified))),
            ["Sega - Game Gear"]
        );
        assert!(visible(&all, "boy", Some(Group::Verified)).is_empty());
        assert_eq!(
            group_counts(&all),
            BTreeMap::from([(Group::Waiting, 1), (Group::Verified, 1)])
        );
    }

    #[test]
    fn a_system_says_its_status_and_counts_in_words() {
        let mut s = system(
            "Nintendo - Game Boy",
            SystemStatus::LibraryFolder(LibraryStatus::Drift),
        );
        assert_eq!(s.label(), "Nintendo - Game Boy: Drift in a library folder");
        assert_eq!(s.counts_text(), "No counts yet");
        s.games = Some(GameCounts {
            complete: 5,
            incomplete: 1,
            missing: 3,
        });
        assert_eq!(
            s.label(),
            "Nintendo - Game Boy: Drift in a library folder, 5 complete, 1 incomplete, 3 missing"
        );
        assert_eq!(s.counts_text(), "5 / 1 / 3");
        assert_eq!(s.maker_and_name(), ("Nintendo", "Game Boy"));
        let plain = system("MAME", SystemStatus::SourceSet(SourceSetStatus::Verified));
        assert_eq!(plain.maker_and_name(), ("No-Intro", "MAME"));
    }

    #[test]
    fn the_view_is_remembered_as_its_name_and_defaults_by_count() {
        for v in PanelView::ALL {
            assert_eq!(v.to_string().parse::<PanelView>(), Ok(v));
        }
        assert!("".parse::<PanelView>().is_err());
        assert_eq!(PanelView::default_for(12), PanelView::Cells);
        assert_eq!(PanelView::default_for(13), PanelView::Tiles);
    }

    #[test]
    fn arrow_keys_step_through_the_grid_and_stop_at_its_edges() {
        // Ten systems, five across: two rows.
        assert_eq!(step(0, 10, 5, Move::Right), Some(1));
        assert_eq!(step(0, 10, 5, Move::Left), None);
        assert_eq!(step(2, 10, 5, Move::Down), Some(7));
        assert_eq!(step(7, 10, 5, Move::Down), None);
        assert_eq!(step(7, 10, 5, Move::Up), Some(2));
        assert_eq!(step(2, 10, 5, Move::Up), None);
        assert_eq!(step(9, 10, 5, Move::Right), None);
        assert_eq!(step(4, 10, 5, Move::Home), Some(0));
        assert_eq!(step(4, 10, 5, Move::End), Some(9));
        assert_eq!(step(9, 10, 5, Move::End), None);
        // A list is one column.
        assert_eq!(step(3, 10, 1, Move::Down), Some(4));
        assert_eq!(step(0, 0, 1, Move::Down), None);
        assert_eq!(Move::of_key("ArrowDown"), Some(Move::Down));
        assert_eq!(Move::of_key("Enter"), None);
    }

    #[test]
    fn alt_with_up_or_down_steps_systems_wrapping_round() {
        let order = ["a", "b", "c"];
        assert_eq!(neighbour(&order, Some("a"), true), Some("b"));
        assert_eq!(neighbour(&order, Some("c"), true), Some("a"));
        assert_eq!(neighbour(&order, Some("a"), false), Some("c"));
        assert_eq!(neighbour(&order, None, true), Some("a"));
        assert_eq!(neighbour(&order, Some("hidden"), false), Some("c"));
        assert_eq!(neighbour(&["a"], Some("a"), true), None);
        assert_eq!(neighbour(&[], None, true), None);
    }

    #[test]
    fn an_old_link_to_a_source_set_lands_on_its_system_with_its_query() {
        assert_eq!(redirect("/source-sets", ""), Some("/systems".into()));
        assert_eq!(redirect("/source-sets/", "?"), Some("/systems".into()));
        assert_eq!(
            redirect("/source-sets", "?status=stale"),
            Some("/systems?status=stale".into())
        );
        assert_eq!(
            redirect("/source-sets/Atari%202600", "?tab=repair&plan=9"),
            Some("/systems/Atari%202600?tab=repair&plan=9".into())
        );
        assert_eq!(redirect("/source-setsx", ""), None);
        assert_eq!(redirect("/libraries/3", ""), None);
    }

    #[test]
    fn systems_alone_lands_on_the_first_system_the_panel_shows() {
        let all = [
            system(
                "Nintendo - Game Boy",
                SystemStatus::SourceSet(SourceSetStatus::Stale),
            ),
            system(
                "Sega - Game Gear",
                SystemStatus::SourceSet(SourceSetStatus::Verified),
            ),
        ];
        let shown = |query: &str, only| -> Vec<System> {
            visible(&all, query, only).into_iter().cloned().collect()
        };
        // Unfiltered, the first in the panel's order: what waits on you.
        assert_eq!(
            landing(&all, &shown("", None)),
            Some("/systems/Nintendo%20-%20Game%20Boy".into())
        );
        // Filtered, the first the filter leaves.
        assert_eq!(
            landing(&all, &shown("", Some(Group::Verified))),
            Some("/systems/Sega%20-%20Game%20Gear".into())
        );
        // A filter that leaves none falls back to the first of every system.
        assert_eq!(
            landing(&all, &shown("nothing matches", None)),
            Some("/systems/Nintendo%20-%20Game%20Boy".into())
        );
        // No systems: `/systems` stays.
        assert_eq!(landing(&[], &[]), None);
    }

    #[test]
    fn the_path_names_the_open_system_decoded() {
        assert_eq!(open_system("/systems"), None);
        assert_eq!(open_system("/systems/"), None);
        assert_eq!(
            open_system("/systems/Nintendo%20-%20Game%20Boy%20%28Color%29"),
            Some("Nintendo - Game Boy (Color)".into())
        );
        assert_eq!(
            open_system("/systems/Nintendo - Game Boy (Color)/audit"),
            Some("Nintendo - Game Boy (Color)".into())
        );
        assert_eq!(open_system("/systems/100%"), Some("100%".into()));
        assert_eq!(open_system("/source-sets/GB"), None);
        let name = "Sega - Mega Drive - Genesis (Ünïcode)";
        assert_eq!(open_system(&system_href(name)), Some(name.into()));
    }

    #[test]
    fn panel_shortcuts_leave_form_controls_dialogs_and_handled_keys_alone() {
        let key = |key| KeyPress {
            key,
            ..Default::default()
        };
        let alt = |key| KeyPress {
            key,
            alt: true,
            ..Default::default()
        };
        assert_eq!(shortcut(&key("[")), Some(Shortcut::Collapse));
        assert_eq!(
            shortcut(&alt("ArrowDown")),
            Some(Shortcut::Step { down: true })
        );
        assert_eq!(
            shortcut(&alt("ArrowUp")),
            Some(Shortcut::Step { down: false })
        );
        assert_eq!(shortcut(&key("ArrowDown")), None);
        assert_eq!(shortcut(&alt("[")), None);
        for press in [key("["), alt("ArrowDown"), alt("ArrowUp")] {
            let in_control = KeyPress {
                in_control: true,
                ..press
            };
            let modal_open = KeyPress {
                modal_open: true,
                ..press
            };
            let handled = KeyPress {
                handled: true,
                ..press
            };
            let ctrl = KeyPress {
                ctrl: true,
                ..press
            };
            let meta = KeyPress {
                meta: true,
                ..press
            };
            for quiet in [in_control, modal_open, handled, ctrl, meta] {
                assert_eq!(shortcut(&quiet), None, "{quiet:?}");
            }
        }
    }

    #[test]
    fn a_systems_row_is_keyed_by_its_name_so_a_reorder_keeps_its_link() {
        let a = system(
            "Atari - 2600",
            SystemStatus::SourceSet(SourceSetStatus::Verified),
        );
        let b = system(
            "Nintendo - Game Boy",
            SystemStatus::SourceSet(SourceSetStatus::RepairOpen),
        );
        let keys = |shown: &[System]| rows(shown, false).iter().map(Row::key).collect::<Vec<_>>();
        assert_eq!(
            keys(&[a.clone(), b.clone()]),
            ["system:Atari - 2600", "system:Nintendo - Game Boy"]
        );
        assert_eq!(
            keys(&[b.clone(), a.clone()]),
            ["system:Nintendo - Game Boy", "system:Atari - 2600"]
        );
        assert_eq!(
            rows(&[b.clone(), a.clone()], true),
            [
                Row::Head(Group::Waiting, 1),
                Row::System(b.name.clone()),
                Row::Head(Group::Verified, 1),
                Row::System(a.name.clone()),
            ]
        );
        assert_eq!(
            tab_stop(&[b.clone(), a.clone()], Some("Atari - 2600")),
            Some("Atari - 2600")
        );
        assert_eq!(
            tab_stop(&[b.clone(), a.clone()], Some("Gone")),
            Some("Nintendo - Game Boy")
        );
        assert_eq!(tab_stop(&[], Some("Gone")), None);
    }

    #[test]
    fn the_open_system_scrolls_into_the_panel_by_the_least_move() {
        // A 400px view scrolled to 0: an item at 100 shows; one at 900 scrolls up from below; one above comes down.
        assert_eq!(scroll_to_show(100.0, 38.0, 0.0, 400.0, 6.0), None);
        assert_eq!(scroll_to_show(900.0, 38.0, 0.0, 400.0, 6.0), Some(544.0));
        assert_eq!(scroll_to_show(100.0, 38.0, 300.0, 400.0, 6.0), Some(94.0));
        assert_eq!(scroll_to_show(2.0, 38.0, 0.0, 400.0, 6.0), None);
        assert_eq!(scroll_to_show(100.0, 500.0, 0.0, 400.0, 6.0), Some(94.0));
    }

    #[test]
    fn a_systems_page_escapes_its_name() {
        assert_eq!(system_href("Atari 2600"), "/systems/Atari%202600");
    }
}
