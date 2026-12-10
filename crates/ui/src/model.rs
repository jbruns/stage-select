//! The Audit screen's pure logic: the derived Verified and Needs Review states, and filtering and sorting of an
//! Audit's Entries and Game Statuses. It runs on every keystroke, so filtering works on precomputed keys.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use stage_select_api::dat::shown_version;
use stage_select_api::{
    ALGORITHMS, AuditEvidence, AuditSummary, Dat, DatRevisionRecord, Entry, EntryRow,
    EvidenceLevel, Finding, Game, GameRow, GameStatus, GameWarning, HeaderRule, ImportOutcome,
    NamedHeaderRule, Reuse,
};

use crate::arcade_model::Needs;
use crate::parts::status::{Placement, Status};

/// The glossary's name for a Finding.
pub fn finding_label(finding: Finding) -> &'static str {
    match finding {
        Finding::Matched => "Matched",
        Finding::Misnamed => "Misnamed",
        Finding::Conflicting => "Conflicting",
        Finding::Mismatched => "Mismatched",
        Finding::Unmatched => "Unmatched",
        Finding::Unreadable => "Unreadable",
    }
}

/// The glossary's name for a Game Status.
pub fn game_status_label(status: GameStatus) -> &'static str {
    match status {
        GameStatus::Complete => "Complete",
        GameStatus::Incomplete => "Incomplete",
        GameStatus::Missing => "Missing",
        GameStatus::NothingToCheck => "Nothing to check",
    }
}

/// Why a Game's Dependencies don't change its Game Status.
pub const DEPENDENCIES_NOTE: &str = "The BIOS and devices it needs to run, each with its own game status. None of them \
changes this game's status: a play library lacking one is incomplete.";

/// What Nothing to Check means for a Game, and why it is counted apart.
pub const NOTHING_TO_CHECK_NOTE: &str = "It lists no ROM you need that a file can match, such as a device with no ROMs, \
so there is nothing to check. It is counted apart from complete, incomplete and missing games, and satisfies any game \
that needs it.";

/// A Game Status, saying when it rests, for some ROM, on Claim Evidence alone.
pub fn status_text(status: GameStatus, claimed: bool) -> String {
    if claimed {
        format!("{} (claim evidence only)", game_status_label(status))
    } else {
        game_status_label(status).to_string()
    }
}

/// Whether `game` need not have its ROM `rom` (ADR 0025): it has no good dump known, or is optional, so its absence
/// never lowers the Game's Game Status.
pub fn unneeded(game: &Game, rom: &str) -> bool {
    let named = |roms: &[String]| roms.iter().any(|r| r == rom);
    named(&game.not_dumped) || named(&game.optional_roms)
}

/// A Game's absent ROMs, each saying when it is not dumped (no good dump known) or optional, which keeps the Game from
/// no Game Status, or a known bad dump, and each Available Elsewhere one naming the Games whose ZIP or folder holds it.
pub fn absent_roms(game: &Game) -> Vec<String> {
    game.missing_roms
        .iter()
        .map(|rom| {
            let notes = absent_notes(game, rom);
            match notes.is_empty() {
                true => rom.clone(),
                false => format!("{rom}: {}", notes.join("; ")),
            }
        })
        .collect()
}

/// What a Game's absent ROM or Disk `rom` is, as [`absent_roms`] says of it.
fn absent_notes(game: &Game, rom: &str) -> Vec<String> {
    let has = |roms: &[String]| roms.iter().any(|r| r == rom);
    let elsewhere = game.available_elsewhere.iter().find(|a| a.rom == rom);
    [
        has(&game.not_dumped)
            .then(|| "not dumped: no good dump known, so no file can match it".to_owned()),
        has(&game.optional_roms).then(|| "optional".to_owned()),
        has(&game.bad_dumps).then(|| "known bad dump".to_owned()),
        elsewhere.map(elsewhere_note),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Where an absent ROM Available Elsewhere is: "available in Pong (USA)", "available in Pong (USA) and 2 other games".
fn elsewhere_note(a: &stage_select_api::AvailableElsewhere) -> String {
    match a.other_games {
        0 => format!("available in {}", a.game),
        1 => format!("available in {} and 1 other game", a.game),
        n => format!("available in {} and {n} other games", a.game),
    }
}

/// A Game's Dependencies summed up in one line, "Needs 2 dependencies: 1 missing, 1 complete", with how many rest on
/// claim evidence alone, as `claimed` says of each; nothing when it has none (ADR 0025).
pub fn dependency_line(game: &Game, claimed: impl Fn(&str) -> bool) -> Option<String> {
    let mut needs = Needs::default();
    for d in &game.dependencies {
        needs.add(Some(d.status), claimed(&d.game));
    }
    needs.summary().map(|line| format!("Needs {line}"))
}

/// Whether `entry` is a CHD matched as a Disk: a `.chd` file whose Evidence rests on its SHA-1 alone, as only a Disk's
/// does.
pub fn is_disk(entry: &Entry) -> bool {
    entry.member.is_none()
        && names_disk(&entry.path)
        && entry
            .evidence
            .as_ref()
            .is_some_and(|e| e.algorithms.len() == 1 && e.algorithms[0] == "sha1")
}

/// Whether `entry` is a delta CHD, Unreadable because it can't be read without its parent CHD.
pub fn is_delta_chd(entry: &Entry) -> bool {
    entry.finding == Finding::Unreadable && entry.parent_sha1.is_some()
}

/// What a Disk's CHD rests on, or that a delta CHD needs its parent; nothing for any other Entry.
pub fn disk_text(entry: &Entry) -> Option<String> {
    if is_delta_chd(entry) {
        return Some(
            "A delta CHD: it needs its parent CHD to be read, so replace it with a self-contained CHD.".into(),
        );
    }
    if !is_disk(entry) {
        return None;
    }
    Some(match entry.evidence.as_ref()?.level {
        EvidenceLevel::Payload => {
            "A disk's CHD: every hunk of it was read, its CRCs checked, and its data and metadata hash to the SHA-1 its header records.".into()
        }
        EvidenceLevel::Claim => {
            "A disk's CHD, claimed by the SHA-1 its header records: a full audit proves it by reading every hunk of it."
                .into()
        }
    })
}

/// Whether a file name may be a Disk's: a ListXML lists each Disk as `<disk>.chd`.
fn names_disk(name: &str) -> bool {
    name.ends_with(".chd")
}

/// The file name an Entry's path ends in.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// One Disk of a Game, as an Audit found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameDisk {
    /// Its name in the DAT, `<disk>.chd`.
    pub name: String,
    /// The CHD the Audit counted present for it.
    pub held: Option<Entry>,
    /// For an absent Disk, the CHDs named for it that the Audit could match to no Disk, such as a delta CHD. By name
    /// only: a CHD the Audit can't read names no Game.
    pub unusable: Vec<Entry>,
    /// Whether its Game needs it: absent, it is missing only when it isn't nodump or optional (ADR 0025).
    pub needed: bool,
    /// For an absent Disk, what it is, as [`absent_roms`] says of an absent ROM.
    pub notes: Vec<String>,
}

/// An Audit's CHDs, by the Disks they count for, and those it matched to no Disk, by file name.
#[derive(Debug, Clone, Default)]
pub struct Disks {
    /// By Game, then Disk name.
    held: HashMap<String, HashMap<String, Entry>>,
    unusable: HashMap<String, Vec<Entry>>,
}

impl Disks {
    pub fn of(entries: &[EntryRow]) -> Disks {
        let mut disks = Disks::default();
        for row in entries {
            let entry = &row.entry;
            for disk in &entry.disks {
                disks
                    .held
                    .entry(disk.game.clone())
                    .or_default()
                    .insert(disk.name.clone(), entry.clone());
            }
            if entry.member.is_none() && entry.roms.is_empty() && names_disk(&entry.path) {
                disks
                    .unusable
                    .entry(file_name(&entry.path).to_owned())
                    .or_default()
                    .push(entry.clone());
            }
        }
        disks
    }

    /// `game`'s Disks, in DAT order: each with the CHD the Audit counted for it, or, absent, with what it is and the
    /// CHDs named for it that match no Disk.
    pub fn of_game(&self, game: &Game) -> Vec<GameDisk> {
        let held = self.held.get(&game.name);
        game.disks
            .iter()
            .map(|name| {
                let held = held.and_then(|h| h.get(name)).cloned();
                let absent = held.is_none();
                GameDisk {
                    name: name.clone(),
                    unusable: match absent {
                        true => self.unusable.get(name).cloned().unwrap_or_default(),
                        false => Vec::new(),
                    },
                    needed: !unneeded(game, name),
                    notes: match absent {
                        true => absent_notes(game, name),
                        false => Vec::new(),
                    },
                    held,
                }
            })
            .collect()
    }
}

/// The states the glossary derives from an Entry's Finding and Evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Derived {
    /// Matched with Payload Evidence.
    Verified,
    /// Misnamed, Conflicting, Mismatched, Unmatched or Unreadable.
    NeedsReview,
}

impl Derived {
    /// Its value in the URL's `state`.
    pub fn slug(self) -> &'static str {
        match self {
            Derived::Verified => "verified",
            Derived::NeedsReview => "needs-review",
        }
    }

    pub fn parse(slug: &str) -> Option<Derived> {
        [Derived::Verified, Derived::NeedsReview]
            .into_iter()
            .find(|d| d.slug() == slug)
    }

    pub fn label(self) -> &'static str {
        match self {
            Derived::Verified => "Verified",
            Derived::NeedsReview => "Needs review",
        }
    }
}

/// Verified or Needs Review; neither for a Matched Entry with only Claim Evidence.
pub fn derive(entry: &Entry) -> Option<Derived> {
    match entry.finding {
        Finding::Matched => entry
            .evidence
            .as_ref()
            .filter(|e| e.level == EvidenceLevel::Payload)
            .map(|_| Derived::Verified),
        _ => Some(Derived::NeedsReview),
    }
}

/// How many Entries are in each derived state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DerivedCounts {
    pub verified: usize,
    pub needs_review: usize,
}

impl DerivedCounts {
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> DerivedCounts {
        let mut counts = DerivedCounts::default();
        for entry in entries {
            match derive(entry) {
                Some(Derived::Verified) => counts.verified += 1,
                Some(Derived::NeedsReview) => counts.needs_review += 1,
                None => {}
            }
        }
        counts
    }
}

/// The Needs Review count from an Audit's Finding counts alone, as for a pruned Audit whose Entries are gone. Verified
/// cannot be told from counts, since it depends on each Entry's Evidence.
pub fn needs_review_from_counts(findings: &BTreeMap<Finding, usize>) -> usize {
    findings
        .iter()
        .filter(|(f, _)| **f != Finding::Matched)
        .map(|(_, n)| n)
        .sum()
}

/// An Entry's name as the workbench shows it: its path, and its member within a ZIP archive.
pub fn entry_name(entry: &Entry) -> String {
    match &entry.member {
        Some(member) => format!("{} › {member}", entry.path),
        None => entry.path.clone(),
    }
}

/// An Entry's Evidence, such as `Payload: size, crc32, sha1`, or nothing for an Unreadable Entry.
pub fn evidence_text(entry: &Entry) -> String {
    match &entry.evidence {
        Some(evidence) => {
            let algorithms = evidence.algorithms.join(", ");
            match evidence.level {
                EvidenceLevel::Payload => format!("Payload: {algorithms}"),
                EvidenceLevel::Claim => format!("Claim: {algorithms} (not payload-verified)"),
            }
        }
        None => String::new(),
    }
}

/// When an Entry's payload was last read, and whether this Audit reused that read; nothing for Claim Evidence.
pub fn payload_read_text(entry: &Entry) -> Option<String> {
    let evidence = entry.evidence.as_ref()?;
    let read_at = when(&evidence.read_at?.to_string());
    Some(match evidence.reused {
        Some(Reuse::UnchangedFileHeuristic) => {
            format!("{read_at}, reused because the file looked unchanged (a heuristic)")
        }
        None => format!("{read_at}, by this audit"),
    })
}

/// The Header an Entry's payload starts with, which matching left out; nothing when it has none.
pub fn header_text(entry: &Entry) -> Option<String> {
    let header = entry.evidence.as_ref()?.header?;
    Some(format!(
        "{} bytes, left out when matching and kept in the file",
        header.bytes
    ))
}

/// What `warning` says of a Game, for a DAT Revision naming the Header Rule `rule`.
pub fn warning_text(warning: GameWarning, rule: Option<HeaderRule>) -> String {
    match warning {
        GameWarning::HeaderMissing => match rule {
            Some(HeaderRule::Nes) => "may not play: most NES emulators need the iNES header".into(),
            Some(HeaderRule::Atari7800) => {
                "may not play: most Atari 7800 emulators need its header".into()
            }
            _ => "may not play: most emulators need its header".into(),
        },
    }
}

/// How many of `audit`'s Games carry each Game Warning, and what it says of them; `None` when none do.
pub fn warning_counts(audit: &AuditSummary) -> Option<String> {
    let rule = audit.header_rule.as_ref().and_then(|r| r.rule);
    let said: Vec<String> = audit
        .warnings
        .iter()
        .map(|(warning, n)| {
            let games = if *n == 1 { "game" } else { "games" };
            format!("{n} {games} {}", warning_text(*warning, rule))
        })
        .collect();
    (!said.is_empty()).then(|| said.join("; "))
}

/// What a DAT Revision's Header Rule does to matching, in words.
pub fn header_rule_text(named: &NamedHeaderRule) -> String {
    match named.rule {
        Some(rule) => format!(
            "{} ({} bytes): left out when matching, never stripped",
            match rule {
                HeaderRule::Nes => "iNES header",
                HeaderRule::Fds => "FDS header",
                HeaderRule::Atari7800 => "Atari 7800 header",
                HeaderRule::Lynx => "Lynx header",
            },
            rule.size()
        ),
        None => format!(
            "{}: an unknown header rule, so no header is left out when matching",
            named.name
        ),
    }
}

/// How an Audit got its Entries' checksums, in words.
pub fn audit_evidence_label(evidence: AuditEvidence) -> &'static str {
    match evidence {
        AuditEvidence::Quick => {
            "Quick: claim evidence from ZIP directories without reading their payloads; other files read, \
             and earlier payload reads reused for files that looked unchanged (a heuristic)"
        }
        AuditEvidence::Incremental => {
            "Incremental: payload reads reused for files that looked unchanged (a heuristic)"
        }
        AuditEvidence::Full => "Full: every payload read",
    }
}

fn algorithm_bit(name: &str) -> u8 {
    ALGORITHMS
        .iter()
        .position(|a| *a == name)
        .map_or(0, |i| 1 << i)
}

fn status_bit(status: GameStatus) -> u8 {
    match status {
        GameStatus::Complete => 1,
        GameStatus::Incomplete => 2,
        GameStatus::Missing => 4,
        GameStatus::NothingToCheck => 8,
    }
}

/// How many other Games list a ROM identical to an Entry's, as its detail says it: unknown when it can't be told.
pub fn identical_roms_text(other_games: Option<u64>) -> String {
    match other_games {
        None => "Unknown: its payload matched no ROM, or its DAT revision's file is no longer kept"
            .into(),
        Some(0) => "No other game lists an identical ROM".into(),
        Some(1) => "1 other game lists an identical ROM".into(),
        Some(n) => format!("{n} other games list an identical ROM"),
    }
}

/// Whether an Entry with `finding` has a payload that matched a ROM, so that other Games may list an identical one.
pub fn payload_matched(finding: Finding) -> bool {
    matches!(
        finding,
        Finding::Matched | Finding::Misnamed | Finding::Conflicting
    )
}

/// An Audit's Entries with the keys filtering and sorting use, computed once when they load.
#[derive(Debug, Default)]
pub struct AuditEntries {
    pub rows: Vec<EntryRow>,
    /// The Audit they are of, which an Entry's detail asks for the other Games listing an identical ROM; none on the
    /// bench, which has no service to ask.
    pub audit: Option<i64>,
    /// The lowercase text the filter searches: the name, member and the Games the Entry counts towards.
    search: Vec<String>,
    /// The lowercase name, for sorting.
    name: Vec<String>,
    /// The Game Statuses of the Games the Entry counts towards, as a bit set.
    statuses: Vec<u8>,
    /// The Game Status of the first Game the Entry counts towards, for sorting.
    primary_status: Vec<Option<GameStatus>>,
    /// The algorithms its Evidence compared, as a bit set over [`ALGORITHMS`].
    algorithms: Vec<u8>,
    derived: Vec<Option<Derived>>,
}

impl AuditEntries {
    /// Indexes the Entries, looking up each Game Status by the Game's name.
    pub fn new(rows: Vec<EntryRow>, games: &[GameRow]) -> AuditEntries {
        let status: HashMap<&str, GameStatus> = games
            .iter()
            .map(|g| (g.game.name.as_str(), g.game.status))
            .collect();
        let n = rows.len();
        let mut index = AuditEntries {
            search: Vec::with_capacity(n),
            name: Vec::with_capacity(n),
            statuses: Vec::with_capacity(n),
            primary_status: Vec::with_capacity(n),
            algorithms: Vec::with_capacity(n),
            derived: Vec::with_capacity(n),
            rows: Vec::new(),
            audit: None,
        };
        for row in &rows {
            let entry = &row.entry;
            let name = entry_name(entry).to_lowercase();
            let mut search = name.clone();
            let mut statuses = 0;
            for rom in &entry.roms {
                search.push('\n');
                search.push_str(&rom.game.to_lowercase());
                if let Some(s) = status.get(rom.game.as_str()) {
                    statuses |= status_bit(*s);
                }
            }
            index.search.push(search);
            index.name.push(name);
            index.statuses.push(statuses);
            index.primary_status.push(
                entry
                    .roms
                    .first()
                    .and_then(|r| status.get(r.game.as_str()).copied()),
            );
            index.algorithms.push(
                entry
                    .evidence
                    .iter()
                    .flat_map(|e| &e.algorithms)
                    .fold(0, |bits, a| bits | algorithm_bit(a)),
            );
            index.derived.push(derive(entry));
        }
        index.rows = rows;
        index
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn primary_status(&self, i: usize) -> Option<GameStatus> {
        self.primary_status[i]
    }

    pub fn counts(&self) -> DerivedCounts {
        DerivedCounts::of(self.rows.iter().map(|r| &r.entry))
    }

    /// The lowercase text the filter searches for Entry `i`.
    pub fn search(&self, i: usize) -> &str {
        &self.search[i]
    }

    /// The order of Entries `a` and `b` by `key`, ascending.
    pub fn compare(&self, key: EntryColumn, a: usize, b: usize) -> Ordering {
        let (ea, eb) = (&self.rows[a].entry, &self.rows[b].entry);
        match key {
            EntryColumn::Name => self.name[a].cmp(&self.name[b]),
            EntryColumn::Finding => ea.finding.cmp(&eb.finding),
            EntryColumn::GameStatus => {
                cmp_none_last(self.primary_status[a], self.primary_status[b])
            }
            EntryColumn::Evidence => (self.algorithms[a].count_ones(), self.algorithms[a])
                .cmp(&(self.algorithms[b].count_ones(), self.algorithms[b])),
        }
    }

    /// The order of every Entry under `sort`; Entries that compare equal keep the report's order.
    #[cfg(test)]
    pub fn sorted(&self, sort: Option<Sort<EntryColumn>>) -> Vec<u32> {
        let mut order: Vec<u32> = (0..self.len() as u32).collect();
        if let Some(sort) = sort {
            order.sort_by(|&a, &b| {
                let ord = self.compare(sort.column, a as usize, b as usize);
                if sort.descending { ord.reverse() } else { ord }
            });
        }
        order
    }

    /// The Entries of `order` that pass `filter`, in that order.
    #[cfg(test)]
    pub fn filtered(&self, order: &[u32], filter: &EntryFilter) -> Vec<u32> {
        let text = filter.text.trim().to_lowercase();
        order
            .iter()
            .copied()
            .filter(|&i| {
                let i = i as usize;
                self.keeps(i, filter) && (text.is_empty() || self.search[i].contains(&text))
            })
            .collect()
    }

    /// Whether Entry `i` passes every part of `filter` but its text.
    pub fn keeps(&self, i: usize, filter: &EntryFilter) -> bool {
        filter
            .finding
            .is_none_or(|f| self.rows[i].entry.finding == f)
            && filter.state.is_none_or(|s| self.derived[i] == Some(s))
            && match filter.game_status {
                None => true,
                Some(StatusFilter::None) => self.statuses[i] == 0,
                Some(StatusFilter::Is(s)) => self.statuses[i] & status_bit(s) != 0,
            }
            && filter
                .algorithm
                .as_deref()
                .is_none_or(|a| self.algorithms[i] & algorithm_bit(a) != 0)
    }
}

fn cmp_none_last<T: Ord>(a: Option<T>, b: Option<T>) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// A sortable column of the Entries table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntryColumn {
    Name,
    Finding,
    GameStatus,
    Evidence,
}

/// A sortable column of the Game Statuses table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GameColumn {
    Name,
    Status,
    Absent,
    Placement,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sort<C> {
    pub column: C,
    pub descending: bool,
}

/// Filters Entries by a Game Status, or by counting towards no Game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusFilter {
    Is(GameStatus),
    None,
}

/// What the Operator narrowed the Entries to. Every part that is set must match.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryFilter {
    /// Case-insensitive text in the Entry's name or the names of the Games it counts towards.
    pub text: String,
    pub finding: Option<Finding>,
    pub state: Option<Derived>,
    pub game_status: Option<StatusFilter>,
    /// An algorithm the Evidence compared, such as `sha256`.
    pub algorithm: Option<String>,
}

/// The URL keys of the Entries' and Game Statuses' filters beside the list's text.
pub const FINDING: &str = "finding";
pub const STATE: &str = "state";
pub const STATUS: &str = "status";
pub const ALGORITHM: &str = "algorithm";
/// The Game Statuses' key that narrows them to the Games the Source Set's Coverage covers, and its one value.
pub const COVERED: &str = "covered";
pub const COVERED_YES: &str = "yes";
/// The `status` that narrows Entries to those counting towards no Game.
pub const NO_GAME: &str = "none";

impl EntryFilter {
    /// The filter the URL's keys hold, `get` giving each key's value; the text is the list's own `q`. A value it
    /// doesn't know narrows nothing.
    pub fn from_query<'a>(get: impl Fn(&str) -> Option<&'a str>) -> EntryFilter {
        EntryFilter {
            text: String::new(),
            finding: get(FINDING).and_then(Finding::parse),
            state: get(STATE).and_then(Derived::parse),
            game_status: get(STATUS).and_then(|v| match v {
                NO_GAME => Some(StatusFilter::None),
                v => GameStatus::parse(v).map(StatusFilter::Is),
            }),
            algorithm: get(ALGORITHM)
                .filter(|a| ALGORITHMS.contains(a))
                .map(str::to_string),
        }
    }
}

impl GameFilter {
    /// The filter the URL's `status` and `covered` hold, as `EntryFilter::from_query` reads it.
    pub fn from_query<'a>(get: impl Fn(&str) -> Option<&'a str>) -> GameFilter {
        GameFilter {
            text: String::new(),
            status: get(STATUS).and_then(GameStatus::parse),
            covered: get(COVERED) == Some(COVERED_YES),
        }
    }
}

/// What the Operator narrowed the Game Statuses to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameFilter {
    /// Case-insensitive text in the Game's name or its absent ROMs.
    pub text: String,
    pub status: Option<GameStatus>,
    /// Only the Games the Source Set's Coverage covers.
    pub covered: bool,
}

/// An Audit's Game Statuses with lowercase keys for filtering and sorting.
#[derive(Debug, Default)]
pub struct AuditGames {
    pub rows: Vec<GameRow>,
    name: Vec<String>,
    search: Vec<String>,
    /// The Games the Audit found placed under Single Copy, with the Library Folder each is placed in.
    placed: HashMap<String, i64>,
    /// The Games the Audit found any of their own files of.
    found: HashSet<String>,
    /// The Audit's CHDs, for each Game's Disks.
    disks: Disks,
}

/// The Games of `games` the Audit found any of their own files of, among `entries`, as
/// [`stage_select_api::report::games_found`] finds them.
pub fn games_found(entries: &[EntryRow], games: &[GameRow]) -> HashSet<String> {
    stage_select_api::report::games_found(
        entries.iter().map(|row| &row.entry),
        games.iter().map(|row| &row.game),
    )
    .into_iter()
    .map(str::to_owned)
    .collect()
}

impl AuditGames {
    pub fn new(rows: Vec<GameRow>) -> AuditGames {
        let name: Vec<String> = rows.iter().map(|g| g.game.name.to_lowercase()).collect();
        let search = rows
            .iter()
            .zip(&name)
            .map(|(g, name)| {
                let mut s = name.clone();
                for rom in &g.game.missing_roms {
                    s.push('\n');
                    s.push_str(&rom.to_lowercase());
                }
                s
            })
            .collect();
        AuditGames {
            rows,
            name,
            search,
            placed: HashMap::new(),
            found: HashSet::new(),
            disks: Disks::default(),
        }
    }

    /// The Games, with those the Audit found placed under Single Copy and the Library Folder each is placed in.
    pub fn with_placements(self, placed: HashMap<String, i64>) -> AuditGames {
        AuditGames { placed, ..self }
    }

    /// The Games, with `found`, those the Audit found any of their own files of, as [`games_found`] gives them.
    pub fn with_found(self, found: HashSet<String>) -> AuditGames {
        AuditGames { found, ..self }
    }

    /// The Games, with the Audit's CHDs for their Disks.
    pub fn with_disks(self, disks: Disks) -> AuditGames {
        AuditGames { disks, ..self }
    }

    /// Game `i`'s Disks, as [`Disks::of_game`] gives them.
    pub fn disks(&self, i: usize) -> Vec<GameDisk> {
        self.disks.of_game(&self.rows[i].game)
    }

    /// Whether the Game named `name` rests, for some ROM, on Claim Evidence alone.
    pub fn claimed(&self, name: &str) -> bool {
        self.rows
            .iter()
            .any(|r| r.game.name == name && !r.game.claimed_roms.is_empty())
    }

    /// The Library Folder the Audit found Game `i` placed in, if it was placed.
    pub fn placed_in(&self, i: usize) -> Option<i64> {
        self.placed.get(&self.rows[i].game.name).copied()
    }

    /// Where the Audit found Game `i`'s files: placed in a Library Folder, or in its Source Set's folder; neither for
    /// a Game it found none of, whatever its Game Status.
    pub fn placement(&self, i: usize) -> Option<Placement> {
        match self.placed_in(i) {
            Some(_) => Some(Placement::Placed),
            None => self
                .found
                .contains(&self.rows[i].game.name)
                .then_some(Placement::SourceSet),
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[cfg(test)]
    pub fn sorted(&self, sort: Option<Sort<GameColumn>>) -> Vec<u32> {
        let mut order: Vec<u32> = (0..self.len() as u32).collect();
        if let Some(sort) = sort {
            order.sort_by(|&a, &b| {
                let ord = self.compare(sort.column, a as usize, b as usize);
                if sort.descending { ord.reverse() } else { ord }
            });
        }
        order
    }

    /// The order of Games `a` and `b` by `key`, ascending.
    pub fn compare(&self, key: GameColumn, a: usize, b: usize) -> Ordering {
        let (ga, gb) = (&self.rows[a].game, &self.rows[b].game);
        match key {
            GameColumn::Name => self.name[a].cmp(&self.name[b]),
            GameColumn::Status => ga.status.cmp(&gb.status),
            GameColumn::Absent => ga.missing_roms.len().cmp(&gb.missing_roms.len()),
            GameColumn::Placement => cmp_none_last(
                self.placement(a).map(|p| p.rank()),
                self.placement(b).map(|p| p.rank()),
            ),
        }
    }

    /// The lowercase text the filter searches for Game `i`: its name and absent ROMs.
    pub fn search(&self, i: usize) -> &str {
        &self.search[i]
    }

    /// The Games of `order` that pass `filter`, `outside` naming those outside the Coverage once known.
    #[cfg(test)]
    pub fn filtered(
        &self,
        order: &[u32],
        filter: &GameFilter,
        outside: Option<&HashSet<String>>,
    ) -> Vec<u32> {
        let text = filter.text.trim().to_lowercase();
        order
            .iter()
            .copied()
            .filter(|&i| {
                let i = i as usize;
                self.keeps(i, filter, outside)
                    && (text.is_empty() || self.search[i].contains(&text))
            })
            .collect()
    }

    /// Whether Game `i` passes `filter`'s status and, asked for covered Games, isn't among those `outside` the
    /// Coverage. Until those are known, no Game passes as covered.
    pub fn keeps(&self, i: usize, filter: &GameFilter, outside: Option<&HashSet<String>>) -> bool {
        let game = &self.rows[i].game;
        filter.status.is_none_or(|s| game.status == s)
            && (!filter.covered || outside.is_some_and(|o| !o.contains(&game.name)))
    }
}

/// Parses the bulk Entries endpoint's body: one JSON Entry per line.
pub fn parse_ndjson(text: &str) -> Result<Vec<EntryRow>, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
        .map(|(n, line)| {
            serde_json::from_str(line).map_err(|e| format!("Entry on line {}: {e}", n + 1))
        })
        .collect()
}

/// The DAT Revisions an Audit of a Source Set can be started against: the one `POST /audits` defaults to, which is the
/// latest Audit's DAT Revision or else the newest, and those newer than it. `revisions` are the bound DAT's, oldest
/// first by header version.
pub fn audit_choices<'a>(
    history: &[AuditSummary],
    revisions: &'a [DatRevisionRecord],
) -> (Option<&'a DatRevisionRecord>, Vec<&'a DatRevisionRecord>) {
    let latest = history.first().and_then(|audit| {
        revisions
            .iter()
            .position(|r| r.sha256 == audit.dat_revision_sha256)
    });
    match latest.or(revisions.len().checked_sub(1)) {
        Some(i) => (Some(&revisions[i]), revisions[i + 1..].iter().collect()),
        None => (None, Vec::new()),
    }
}

/// The Start audit picker's options: the default's label, then each newer revision's SHA-256 and label, as
/// [`audit_choices`] chooses them. Each names its revision by [`revision_choice`], so two builds of one MAME version stay
/// apart.
pub fn audit_options(
    history: &[AuditSummary],
    revisions: &[DatRevisionRecord],
) -> (String, Vec<(String, String)>) {
    let (default, newer) = audit_choices(history, revisions);
    let default = match default {
        Some(r) => format!("{}, the default", revision_choice(r)),
        None => "The default".to_string(),
    };
    let newer = (newer.into_iter())
        .map(|r| (r.sha256.clone(), format!("{}, newer", revision_choice(r))))
        .collect();
    (default, newer)
}

/// What importing a DAT did, naming the DAT and its provider as the DAT gives them, and its version, a MAME build by
/// its version alone.
pub fn imported_message(outcome: ImportOutcome, r: &DatRevisionRecord) -> String {
    let what = match outcome {
        ImportOutcome::Added => "Imported ",
        ImportOutcome::AlreadyImported => "Already imported: ",
        ImportOutcome::Restored => "Restored the kept file of ",
    };
    let provider = match &r.provider {
        Some(provider) => format!(" from {provider}"),
        None => ", provider unknown".to_owned(),
    };
    let version = match r.shown_version() {
        "" => "no version".to_owned(),
        version => format!("version {version}"),
    };
    format!("{what}{}{provider}, {version}.", r.name)
}

/// A DAT Revision as the Operator knows it: its DAT's name and version, a MAME build by its version alone, or else the
/// header's date, or else when it was imported. Never its SHA-256, which stays an internal identity.
pub fn revision_label(r: &DatRevisionRecord) -> String {
    match (r.shown_version(), r.date.as_deref()) {
        ("", Some(date)) if !date.is_empty() => format!("{}, dated {date}", r.name),
        ("", _) => format!("{}, imported {}", r.name, when(&r.imported_at)),
        (version, _) => format!("{} {version}", r.name),
    }
}

/// A DAT Revision as a choice or a deletion names it: as [`revision_label`], but by its version as recorded, such as
/// `MAME 0.289 (unknown)`, where that is shown shortened, so two builds of one MAME version never read the same where
/// you choose between them.
pub fn revision_choice(r: &DatRevisionRecord) -> String {
    match r.recorded_version() {
        Some(recorded) => format!("{} {recorded}", r.name),
        None => revision_label(r),
    }
}

/// The DAT Revision `sha256` names, found in `dats` once loaded, or else by the `version` a record gave with it.
pub fn revision_named(dats: Option<&[Dat]>, sha256: &str, version: Option<&str>) -> String {
    let found = dats.and_then(|dats| {
        dats.iter()
            .flat_map(|d| &d.revisions)
            .find(|r| r.sha256 == sha256)
    });
    match (found, version) {
        (Some(r), _) => revision_label(r),
        (None, Some(v)) if !v.is_empty() => format!("version {}", shown_version(v)),
        (None, _) if dats.is_some() => "a DAT revision no longer in the store".to_string(),
        (None, _) => "…".to_string(),
    }
}

/// The first 12 hex digits of a SHA-256, enough to tell DAT Revisions apart on screen.
pub fn short_sha(sha256: &str) -> &str {
    sha256.get(..12).unwrap_or(sha256)
}

/// A timestamp from the API, such as `2026-10-29T15:04:05.123Z`, to the second and in UTC.
pub fn when(timestamp: &str) -> String {
    match timestamp.get(..19) {
        Some(seconds) if timestamp.ends_with('Z') => {
            format!("{} UTC", seconds.replacen('T', " ", 1))
        }
        _ => timestamp.to_string(),
    }
}

/// How long ago something happened, `elapsed_ms` milliseconds before now, in the largest whole unit.
pub fn age(elapsed_ms: f64) -> String {
    let minutes = (elapsed_ms / 60_000.0).floor();
    let (n, unit) = if minutes < 1.0 {
        return "just now".to_string();
    } else if minutes < 60.0 {
        (minutes, "minute")
    } else if minutes < 24.0 * 60.0 {
        ((minutes / 60.0).floor(), "hour")
    } else {
        ((minutes / (24.0 * 60.0)).floor(), "day")
    };
    let plural = if n == 1.0 { "" } else { "s" };
    format!("{n} {unit}{plural} ago")
}

pub use stage_select_api::earlier;

/// Whether a response is a plain-text file. The Service answers a path it has no file for with the workbench's
/// HTML page, so a missing licence text arrives as `200 text/html`.
pub fn is_plain_text(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|t| {
        t.split(';')
            .next()
            .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/plain"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use stage_select_api::report::{DELTA_CHD, Dependency};
    use stage_select_api::{AvailableElsewhere, Evidence, RomRef};
    use std::borrow::Cow;

    #[test]
    fn a_missing_header_warning_names_the_system_whose_emulators_need_it() {
        let warning = GameWarning::HeaderMissing;
        assert_eq!(
            warning_text(warning, Some(HeaderRule::Nes)),
            "may not play: most NES emulators need the iNES header"
        );
        assert_eq!(
            warning_text(warning, Some(HeaderRule::Atari7800)),
            "may not play: most Atari 7800 emulators need its header"
        );
        assert_eq!(
            warning_text(warning, None),
            "may not play: most emulators need its header"
        );
    }

    #[test]
    fn an_audit_counts_its_games_that_may_not_play_and_says_so_of_an_unknown_rule() {
        let mut summary = audit("a");
        assert_eq!(warning_counts(&summary), None);
        summary.header_rule = Some(NamedHeaderRule::new("No-Intro_NES.xml"));
        summary.warnings = BTreeMap::from([(GameWarning::HeaderMissing, 2)]);
        assert_eq!(
            warning_counts(&summary).as_deref(),
            Some("2 games may not play: most NES emulators need the iNES header")
        );
        summary.warnings = BTreeMap::from([(GameWarning::HeaderMissing, 1)]);
        assert_eq!(
            warning_counts(&summary).as_deref(),
            Some("1 game may not play: most NES emulators need the iNES header")
        );

        assert_eq!(
            header_rule_text(&NamedHeaderRule::new("No-Intro_NES.xml")),
            "iNES header (16 bytes): left out when matching, never stripped"
        );
        assert_eq!(
            header_rule_text(&NamedHeaderRule::new("No-Intro_SNES.xml")),
            "No-Intro_SNES.xml: an unknown header rule, so no header is left out when matching"
        );
    }

    fn entry(path: &str, finding: Finding, games: &[&str], algorithms: &[&'static str]) -> Entry {
        Entry {
            path: path.into(),
            member: None,
            finding,
            roms: games
                .iter()
                .map(|g| RomRef {
                    game: (*g).into(),
                    name: format!("{g}.a26"),
                })
                .collect(),
            named_rom: None,
            evidence: (finding != Finding::Unreadable).then(|| Evidence {
                level: EvidenceLevel::Payload,
                algorithms: algorithms.iter().map(|a| Cow::Borrowed(*a)).collect(),
                read_at: None,
                reused: None,
                header: None,
            }),
            reason: (finding == Finding::Unreadable).then(|| "permission denied".into()),
            disks: vec![],
            parent_sha1: None,
            complete_in: None,
        }
    }

    fn rows(entries: Vec<Entry>) -> Vec<EntryRow> {
        entries
            .into_iter()
            .enumerate()
            .map(|(seq, entry)| EntryRow {
                seq: seq as u64,
                entry,
            })
            .collect()
    }

    fn game(name: &str, status: GameStatus) -> GameRow {
        GameRow {
            seq: 0,
            game: Game {
                name: name.into(),
                status,
                missing_roms: if status == GameStatus::Complete {
                    vec![]
                } else {
                    vec![format!("{name}.a26")]
                },
                claimed_roms: vec![],
                warnings: vec![],
                available_elsewhere: vec![],
                dependencies: vec![],
                not_dumped: vec![],
                bad_dumps: vec![],
                optional_roms: vec![],
                disks: vec![],
            },
        }
    }

    #[test]
    fn a_game_status_resting_on_claims_says_so() {
        let mut claimed = game("Pong (USA)", GameStatus::Complete).game;
        claimed.claimed_roms = vec!["Pong (USA).a26".into()];

        let text = |game: &Game| status_text(game.status, !game.claimed_roms.is_empty());
        assert_eq!(text(&claimed), "Complete (claim evidence only)");
        assert_eq!(
            text(&game("Combat (USA)", GameStatus::Complete).game),
            "Complete"
        );
    }

    #[test]
    fn nothing_to_check_says_it_is_counted_apart_and_satisfies_what_needs_it() {
        for said in [
            "nothing to check",
            "counted apart from complete, incomplete and missing games",
            "satisfies any game that needs it",
        ] {
            assert!(NOTHING_TO_CHECK_NOTE.contains(said), "{said}");
        }
    }

    #[test]
    fn an_entrys_other_games_with_an_identical_rom_are_counted_in_a_sentence() {
        assert_eq!(
            identical_roms_text(Some(0)),
            "No other game lists an identical ROM"
        );
        assert_eq!(
            identical_roms_text(Some(1)),
            "1 other game lists an identical ROM"
        );
        assert_eq!(
            identical_roms_text(Some(3)),
            "3 other games list an identical ROM"
        );
        assert!(identical_roms_text(None).starts_with("Unknown"));
        assert!(payload_matched(Finding::Misnamed));
        assert!(!payload_matched(Finding::Unmatched));
    }

    #[test]
    fn an_absent_rom_available_elsewhere_names_the_first_game_holding_it_and_counts_the_others() {
        let mut b = game("Game B (Europe)", GameStatus::Missing).game;
        b.missing_roms = vec![
            "Track 1.bin".into(),
            "Track 2.bin".into(),
            "Track 3.bin".into(),
        ];
        let elsewhere = |rom: &str, other_games| AvailableElsewhere {
            rom: rom.into(),
            game: "Game A (USA)".into(),
            other_games,
        };
        b.available_elsewhere = vec![elsewhere("Track 2.bin", 1), elsewhere("Track 3.bin", 0)];

        assert_eq!(
            absent_roms(&b),
            [
                "Track 1.bin",
                "Track 2.bin: available in Game A (USA) and 1 other game",
                "Track 3.bin: available in Game A (USA)"
            ]
        );
    }

    #[test]
    fn an_absent_rom_says_when_it_is_not_dumped_a_known_bad_dump_or_optional() {
        let mut game = game("pacman", GameStatus::Complete).game;
        game.missing_roms = vec![
            "pal.u1".into(),
            "snd.u2".into(),
            "both.u3".into(),
            "bad.u4".into(),
        ];
        game.not_dumped = vec!["pal.u1".into(), "both.u3".into()];
        game.optional_roms = vec!["snd.u2".into(), "both.u3".into()];
        game.bad_dumps = vec!["bad.u4".into()];

        assert_eq!(
            absent_roms(&game),
            [
                "pal.u1: not dumped: no good dump known, so no file can match it",
                "snd.u2: optional",
                "both.u3: not dumped: no good dump known, so no file can match it; optional",
                "bad.u4: known bad dump"
            ]
        );
        assert!(unneeded(&game, "pal.u1") && unneeded(&game, "snd.u2"));
        assert!(!unneeded(&game, "pong.a26"));
    }

    const FULL: &[&str] = &["size", "crc32", "md5", "sha1", "sha256"];

    fn fixture() -> AuditEntries {
        AuditEntries::new(
            rows(vec![
                entry("Pong (USA).zip", Finding::Matched, &["Pong (USA)"], FULL),
                entry(
                    "breakout.zip",
                    Finding::Misnamed,
                    &["Breakout (Europe)"],
                    FULL,
                ),
                entry(
                    "Combat (USA).zip",
                    Finding::Matched,
                    &["Combat (USA)"],
                    &["size", "crc32"],
                ),
                entry("junk.bin", Finding::Unmatched, &[], &["size", "crc32"]),
                entry("broken.zip", Finding::Unreadable, &[], &[]),
            ]),
            &[
                game("Pong (USA)", GameStatus::Complete),
                game("Breakout (Europe)", GameStatus::Complete),
                game("Combat (USA)", GameStatus::Incomplete),
                game("Adventure (USA)", GameStatus::Missing),
            ],
        )
    }

    fn names(index: &AuditEntries, order: &[u32]) -> Vec<String> {
        order
            .iter()
            .map(|&i| index.rows[i as usize].entry.path.clone())
            .collect()
    }

    #[test]
    fn verified_is_matched_with_payload_evidence_and_every_other_finding_needs_review() {
        let matched = entry("a", Finding::Matched, &["A"], FULL);
        assert_eq!(derive(&matched), Some(Derived::Verified));
        for finding in &Finding::ALL[1..] {
            assert_eq!(
                derive(&entry("a", *finding, &[], &["size"])),
                Some(Derived::NeedsReview),
                "{finding:?}"
            );
        }
        let no_evidence = Entry {
            evidence: None,
            ..matched
        };
        assert_eq!(
            derive(&no_evidence),
            None,
            "Matched without Payload Evidence is not Verified"
        );
    }

    #[test]
    fn counts_derive_verified_and_needs_review() {
        let index = fixture();
        assert_eq!(
            index.counts(),
            DerivedCounts {
                verified: 2,
                needs_review: 3
            }
        );
        let findings = BTreeMap::from([
            (Finding::Matched, 2),
            (Finding::Misnamed, 1),
            (Finding::Unmatched, 4),
        ]);
        assert_eq!(needs_review_from_counts(&findings), 5);
    }

    #[test]
    fn text_filter_is_case_insensitive_and_searches_game_names() {
        let index = fixture();
        let order = index.sorted(None);
        let by = |text: &str| {
            names(
                &index,
                &index.filtered(
                    &order,
                    &EntryFilter {
                        text: text.into(),
                        ..Default::default()
                    },
                ),
            )
        };
        assert_eq!(by("PONG"), ["Pong (USA).zip"]);
        assert_eq!(
            by("europe"),
            ["breakout.zip"],
            "found by the Game it counts towards"
        );
        assert_eq!(
            by("  "),
            names(&index, &order),
            "blank text matches everything"
        );
        assert!(by("nothing like this").is_empty());
    }

    #[test]
    fn filters_combine_finding_state_game_status_and_algorithm() {
        let index = fixture();
        let order = index.sorted(None);
        let by = |filter: EntryFilter| names(&index, &index.filtered(&order, &filter));
        assert_eq!(
            by(EntryFilter {
                finding: Some(Finding::Matched),
                ..Default::default()
            }),
            ["Pong (USA).zip", "Combat (USA).zip"]
        );
        assert_eq!(
            by(EntryFilter {
                state: Some(Derived::NeedsReview),
                ..Default::default()
            }),
            ["breakout.zip", "junk.bin", "broken.zip"]
        );
        assert_eq!(
            by(EntryFilter {
                game_status: Some(StatusFilter::Is(GameStatus::Incomplete)),
                ..Default::default()
            }),
            ["Combat (USA).zip"]
        );
        assert_eq!(
            by(EntryFilter {
                game_status: Some(StatusFilter::None),
                ..Default::default()
            }),
            ["junk.bin", "broken.zip"]
        );
        assert_eq!(
            by(EntryFilter {
                algorithm: Some("sha256".into()),
                ..Default::default()
            }),
            ["Pong (USA).zip", "breakout.zip"]
        );
        assert_eq!(
            by(EntryFilter {
                text: "usa".into(),
                finding: Some(Finding::Matched),
                algorithm: Some("sha256".into()),
                ..Default::default()
            }),
            ["Pong (USA).zip"]
        );
    }

    #[test]
    fn sorting_by_each_column_and_direction_keeps_report_order_for_ties() {
        let index = fixture();
        let sorted =
            |column, descending| names(&index, &index.sorted(Some(Sort { column, descending })));
        assert_eq!(
            sorted(EntryColumn::Name, false),
            [
                "breakout.zip",
                "broken.zip",
                "Combat (USA).zip",
                "junk.bin",
                "Pong (USA).zip"
            ],
            "case-insensitive"
        );
        assert_eq!(
            sorted(EntryColumn::Finding, false),
            [
                "Pong (USA).zip",
                "Combat (USA).zip",
                "breakout.zip",
                "junk.bin",
                "broken.zip"
            ]
        );
        assert_eq!(
            sorted(EntryColumn::Finding, true),
            [
                "broken.zip",
                "junk.bin",
                "breakout.zip",
                "Pong (USA).zip",
                "Combat (USA).zip"
            ]
        );
        assert_eq!(
            sorted(EntryColumn::GameStatus, false),
            [
                "Pong (USA).zip",
                "breakout.zip",
                "Combat (USA).zip",
                "junk.bin",
                "broken.zip"
            ],
            "Entries counting towards no Game go last"
        );
        assert_eq!(
            sorted(EntryColumn::Evidence, true)[..2],
            ["Pong (USA).zip", "breakout.zip"],
            "the most algorithms compared first"
        );
    }

    #[test]
    fn entry_and_game_filters_live_in_the_url() {
        let pairs = [
            ("q", "usa"),
            ("finding", "misnamed"),
            ("state", "needs-review"),
            ("status", "none"),
            ("algorithm", "sha256"),
        ];
        let get = |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
        let filter = EntryFilter::from_query(get);
        assert_eq!(
            filter,
            EntryFilter {
                text: String::new(),
                finding: Some(Finding::Misnamed),
                state: Some(Derived::NeedsReview),
                game_status: Some(StatusFilter::None),
                algorithm: Some("sha256".into()),
            },
            "the list keeps the text itself"
        );
        assert_eq!(
            EntryFilter::from_query(|k| (k == "status").then_some("incomplete")).game_status,
            Some(StatusFilter::Is(GameStatus::Incomplete))
        );
        assert_eq!(
            EntryFilter::from_query(|_| Some("nonsense")),
            EntryFilter::default(),
            "a value it doesn't know narrows nothing"
        );
        assert_eq!(
            GameFilter::from_query(|k| (k == "status").then_some("missing")).status,
            Some(GameStatus::Missing)
        );
        assert!(GameFilter::from_query(|k| (k == "covered").then_some("yes")).covered);
        assert!(
            !GameFilter::from_query(|k| (k == "covered").then_some("no")).covered,
            "a value it doesn't know narrows nothing"
        );
    }

    #[test]
    fn filtering_keeps_the_sorted_order() {
        let index = fixture();
        let order = index.sorted(Some(Sort {
            column: EntryColumn::Name,
            descending: true,
        }));
        let filter = EntryFilter {
            text: "usa".into(),
            ..Default::default()
        };
        assert_eq!(
            names(&index, &index.filtered(&order, &filter)),
            ["Pong (USA).zip", "Combat (USA).zip"]
        );
    }

    #[test]
    fn games_say_where_the_audit_found_them_and_sort_placed_first() {
        let mut extras = game("Extras (USA)", GameStatus::NothingToCheck);
        extras.game.missing_roms.clear();
        let games = vec![
            game("Pong (USA)", GameStatus::Complete),
            game("Combat (USA)", GameStatus::Complete),
            game("Adventure (USA)", GameStatus::Missing),
            extras,
            game("Device (USA)", GameStatus::NothingToCheck),
        ];
        // Adventure's ROM is only in Pong's ZIP, so it is still among its missing ROMs.
        let entries = rows(vec![
            entry(
                "Pong (USA).zip",
                Finding::Matched,
                &["Pong (USA)", "Adventure (USA)"],
                &["size"],
            ),
            entry(
                "Combat (USA).zip",
                Finding::Matched,
                &["Combat (USA)"],
                &["size"],
            ),
            entry(
                "Extras (USA).zip",
                Finding::Matched,
                &["Extras (USA)"],
                &["size"],
            ),
        ]);
        let found = games_found(&entries, &games);
        let games = AuditGames::new(games)
            .with_placements(HashMap::from([("Combat (USA)".to_string(), 7)]))
            .with_found(found);
        assert_eq!(games.placed_in(1), Some(7));
        assert_eq!(
            [0, 1, 2, 3, 4].map(|i| games.placement(i)),
            [
                Some(Placement::SourceSet),
                Some(Placement::Placed),
                None,
                Some(Placement::SourceSet),
                None
            ],
            "a game is where its files are, whatever its status"
        );
        let order = games.sorted(Some(Sort {
            column: GameColumn::Placement,
            descending: false,
        }));
        assert_eq!(
            order,
            [1, 0, 3, 2, 4],
            "placed first, a game found nowhere last"
        );
    }

    #[test]
    fn games_filter_by_status_and_absent_rom_and_sort() {
        let games = AuditGames::new(vec![
            game("Pong (USA)", GameStatus::Complete),
            game("Combat (USA)", GameStatus::Incomplete),
            game("Adventure (USA)", GameStatus::Missing),
        ]);
        let order = games.sorted(Some(Sort {
            column: GameColumn::Name,
            descending: false,
        }));
        let shown = |filter: GameFilter| -> Vec<String> {
            games
                .filtered(&order, &filter, None)
                .iter()
                .map(|&i| games.rows[i as usize].game.name.clone())
                .collect()
        };
        assert_eq!(
            shown(GameFilter::default()),
            ["Adventure (USA)", "Combat (USA)", "Pong (USA)"]
        );
        assert_eq!(
            shown(GameFilter {
                status: Some(GameStatus::Missing),
                ..Default::default()
            }),
            ["Adventure (USA)"]
        );
        assert_eq!(
            shown(GameFilter {
                text: "combat (usa).a26".into(),
                ..Default::default()
            }),
            ["Combat (USA)"],
            "found by an absent ROM"
        );
    }

    #[test]
    fn games_filter_to_those_in_your_coverage() {
        let games = AuditGames::new(vec![
            game("Pong (USA)", GameStatus::Missing),
            game("Tennis (Europe)", GameStatus::Missing),
            game("Golf (World)", GameStatus::Complete),
        ]);
        let order = games.sorted(None);
        let covered = GameFilter {
            status: Some(GameStatus::Missing),
            covered: true,
            ..Default::default()
        };
        let outside = HashSet::from(["Tennis (Europe)".to_owned()]);
        let shown = |outside| -> Vec<String> {
            games
                .filtered(&order, &covered, outside)
                .iter()
                .map(|&i| games.rows[i as usize].game.name.clone())
                .collect()
        };
        assert_eq!(shown(Some(&outside)), ["Pong (USA)"]);
        assert!(
            shown(None).is_empty(),
            "until it's known which games are outside your coverage, none is shown as covered"
        );
    }

    #[test]
    fn ndjson_parses_each_line_and_names_a_bad_one() {
        let text = concat!(
            r#"{"seq":0,"path":"a.zip","finding":"unmatched","evidence":{"level":"payload","algorithms":["size","crc32"]}}"#,
            "\n\n",
            r#"{"seq":1,"path":"b.zip","finding":"unreadable","reason":"denied"}"#,
            "\n"
        );
        let rows = parse_ndjson(text).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].entry.reason.as_deref(), Some("denied"));
        assert!(parse_ndjson("{}\n").unwrap_err().contains("line 1"));
    }

    fn revision(sha: &str) -> DatRevisionRecord {
        DatRevisionRecord {
            sha256: sha.repeat(64),
            dat: "No-Intro/Atari - 2600".into(),
            format: stage_select_api::DatFormat::Logiqx,
            provider: Some("No-Intro".into()),
            name: "Atari - 2600".into(),
            description: None,
            author: None,
            homepage: None,
            header_url: None,
            version: sha.into(),
            date: None,
            file: format!("{sha}.dat"),
            imported_at: "2026-01-01T00:00:00Z".into(),
            source_url: None,
            blob_present: true,
            cue_sheets: None,
            cue_sheets_uncovered: None,
            blockers: None,
        }
    }

    #[test]
    fn an_import_names_the_dat_its_provider_and_version_and_says_what_is_unknown() {
        let known = revision("a");
        assert_eq!(
            imported_message(ImportOutcome::Added, &known),
            "Imported Atari - 2600 from No-Intro, version a."
        );
        let unknown = DatRevisionRecord {
            dat: "unknown-logiqx/Atari - 2600".into(),
            provider: None,
            version: String::new(),
            ..revision("b")
        };
        assert_eq!(
            imported_message(ImportOutcome::AlreadyImported, &unknown),
            "Already imported: Atari - 2600, provider unknown, no version."
        );
        assert_eq!(
            imported_message(ImportOutcome::Restored, &known),
            "Restored the kept file of Atari - 2600 from No-Intro, version a."
        );
    }

    #[test]
    fn a_dat_revision_is_named_by_its_dat_and_version_or_date_never_its_sha256() {
        let versioned = revision("a");
        assert_eq!(revision_label(&versioned), "Atari - 2600 a");
        let dated = DatRevisionRecord {
            version: String::new(),
            date: Some("2026-02-03".into()),
            ..revision("b")
        };
        assert_eq!(revision_label(&dated), "Atari - 2600, dated 2026-02-03");
        let bare = DatRevisionRecord {
            version: String::new(),
            ..revision("c")
        };
        assert_eq!(
            revision_label(&bare),
            "Atari - 2600, imported 2026-01-01 00:00:00 UTC"
        );
    }

    #[test]
    fn a_mame_build_is_named_by_its_version_alone() {
        let listxml = DatRevisionRecord {
            dat: "MAME/MAME".into(),
            format: stage_select_api::DatFormat::Listxml,
            provider: Some("MAME".into()),
            name: "MAME".into(),
            version: "0.289 (unknown)".into(),
            ..revision("m")
        };
        assert_eq!(
            imported_message(ImportOutcome::Added, &listxml),
            "Imported MAME from MAME, version 0.289."
        );
        assert_eq!(revision_label(&listxml), "MAME 0.289");
        let m = "m".repeat(64);
        assert_eq!(
            revision_named(None, &m, Some("0.289 (mame0289)")),
            "version 0.289"
        );
    }

    #[test]
    fn a_dat_revision_found_by_its_sha256_or_else_its_version() {
        let dats = vec![Dat {
            dat: "No-Intro/Atari - 2600".into(),
            format: stage_select_api::DatFormat::Logiqx,
            provider: Some("No-Intro".into()),
            name: "Atari - 2600".into(),
            revisions: vec![revision("a"), revision("b")],
        }];
        let b = "b".repeat(64);
        let z = "z".repeat(64);
        assert_eq!(revision_named(Some(&dats), &b, Some("b")), "Atari - 2600 b");
        assert_eq!(revision_named(Some(&dats), &z, Some("9")), "version 9");
        assert_eq!(
            revision_named(Some(&dats), &z, None),
            "a DAT revision no longer in the store"
        );
        assert_eq!(revision_named(None, &b, Some("b")), "version b");
        assert_eq!(revision_named(None, &b, None), "…");
        for text in [
            revision_named(Some(&dats), &z, None),
            revision_named(None, &b, None),
        ] {
            assert!(!text.contains(&z) && !text.contains(&b[..12]), "{text}");
        }
    }

    fn audit(sha: &str) -> AuditSummary {
        AuditSummary {
            id: 1,
            source_set: "Atari 2600".into(),
            started_at: "2026-01-01T00:00:00Z".into(),
            finished_at: "2026-01-01T00:01:00Z".into(),
            dat_revision_sha256: sha.repeat(64),
            dat_revision_version: sha.into(),
            findings: BTreeMap::new(),
            games: BTreeMap::new(),
            nothing_to_check_found: 0,
            pruned: false,
            earlier_report: false,
            evidence: AuditEvidence::Incremental,
            claimed: Some(0),
            warnings: BTreeMap::new(),
            header_rule: None,
        }
    }

    #[test]
    fn a_headered_entry_says_how_big_its_header_is() {
        let mut headered = entry("a.nes", Finding::Matched, &["Zelda"], &["sha1"]);
        assert_eq!(header_text(&headered), None);
        headered.evidence.as_mut().unwrap().header = Some(stage_select_api::Header { bytes: 16 });
        assert_eq!(
            header_text(&headered).as_deref(),
            Some("16 bytes, left out when matching and kept in the file")
        );
    }

    #[test]
    fn claim_evidence_never_reads_as_payload_verified() {
        let mut claimed = entry("a.zip", Finding::Matched, &["Pong"], &["size", "crc32"]);
        claimed.evidence.as_mut().unwrap().level = EvidenceLevel::Claim;

        assert_eq!(
            evidence_text(&claimed),
            "Claim: size, crc32 (not payload-verified)"
        );
        assert_eq!(payload_read_text(&claimed), None);
    }

    #[test]
    fn a_reused_payload_read_says_when_it_was_read_and_that_reuse_is_a_heuristic() {
        let mut read = entry("a.zip", Finding::Matched, &["Pong"], &["size", "crc32"]);
        read.evidence.as_mut().unwrap().read_at = Some("2026-01-02T03:04:05Z".parse().unwrap());
        let mut reused = read.clone();
        reused.evidence.as_mut().unwrap().reused = Some(Reuse::UnchangedFileHeuristic);

        assert_eq!(
            payload_read_text(&read).as_deref(),
            Some("2026-01-02 03:04:05 UTC, by this audit")
        );
        assert_eq!(
            payload_read_text(&reused).as_deref(),
            Some("2026-01-02 03:04:05 UTC, reused because the file looked unchanged (a heuristic)")
        );
    }

    #[test]
    fn the_audit_picker_tells_two_builds_of_one_mame_version_apart() {
        let listxml = |sha: &str, version: &str| DatRevisionRecord {
            dat: "MAME/MAME".into(),
            format: stage_select_api::DatFormat::Listxml,
            name: "MAME".into(),
            version: version.into(),
            ..revision(sha)
        };
        let revisions = [
            listxml("a", "0.288 (mame0288)"),
            listxml("b", "0.289 (unknown)"),
            listxml("c", "0.289 (mame0289)"),
        ];
        let (default, newer) = audit_options(&[audit("a")], &revisions);
        assert_eq!(default, "MAME 0.288 (mame0288), the default");
        assert_eq!(
            newer,
            [
                ("b".repeat(64), "MAME 0.289 (unknown), newer".to_string()),
                ("c".repeat(64), "MAME 0.289 (mame0289), newer".to_string()),
            ]
        );
        // With none, the picker offers the service's default.
        assert_eq!(
            audit_options(&[], &[]),
            ("The default".to_string(), Vec::new())
        );
        // A version shown as recorded reads as everywhere else.
        assert_eq!(
            revision_choice(&revision("a")),
            revision_label(&revision("a"))
        );
    }

    #[test]
    fn audit_choices_default_to_the_latest_audits_revision_and_offer_newer_ones() {
        let revisions = [revision("a"), revision("b"), revision("c")];
        let versions = |(default, newer): (Option<&DatRevisionRecord>, Vec<&DatRevisionRecord>)| {
            (
                default.map(|r| r.version.clone()),
                newer.iter().map(|r| r.version.clone()).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            versions(audit_choices(&[audit("a"), audit("b")], &revisions)),
            (Some("a".into()), vec!["b".to_string(), "c".into()])
        );
        assert_eq!(
            versions(audit_choices(&[], &revisions)),
            (Some("c".into()), vec![]),
            "never audited: the newest import"
        );
        assert_eq!(versions(audit_choices(&[], &[])), (None, vec![]));
    }

    #[test]
    fn timestamps_show_to_the_second_in_utc() {
        assert_eq!(
            when("2026-10-29T15:04:05.123456Z"),
            "2026-10-29 15:04:05 UTC"
        );
        assert_eq!(when("2026-10-29T15:04:05Z"), "2026-10-29 15:04:05 UTC");
        assert_eq!(when("yesterday"), "yesterday");
        assert_eq!(short_sha(&"ab".repeat(32)), "abababababab");
    }

    #[test]
    fn ages_round_down_to_the_largest_whole_unit() {
        let minute = 60_000.0;
        assert_eq!(age(-5_000.0), "just now", "a clock slightly behind");
        assert_eq!(age(59_000.0), "just now");
        assert_eq!(age(minute), "1 minute ago");
        assert_eq!(age(59.0 * minute), "59 minutes ago");
        assert_eq!(age(60.0 * minute), "1 hour ago");
        assert_eq!(age(47.0 * 60.0 * minute), "1 day ago");
        assert_eq!(age(30.0 * 24.0 * 60.0 * minute), "30 days ago");
    }

    #[test]
    fn earlier_compares_instants_whatever_their_fractional_seconds() {
        assert!(earlier("2026-10-29T15:04:05Z", "2026-10-29T15:04:05.1Z"));
        assert!(!earlier(
            "2026-10-29T15:04:05.5Z",
            "2026-10-29T15:04:05.123456Z"
        ));
        assert!(earlier("2026-10-29T15:04:05.999Z", "2026-10-29T15:04:06Z"));
        assert!(!earlier("2026-10-29T15:04:05Z", "2026-10-29T15:04:05Z"));
        assert!(
            !earlier("yesterday", "2026-10-29T15:04:05Z"),
            "not a timestamp"
        );
    }

    #[test]
    fn a_licence_text_is_plain_text_and_the_workbench_page_is_not() {
        assert!(is_plain_text(Some("text/plain; charset=utf-8")));
        assert!(is_plain_text(Some("text/plain")));
        assert!(!is_plain_text(Some("text/html")));
        assert!(!is_plain_text(None));
    }

    /// A CHD at `path` that counts for the Disks `disks`, each `(game, name)`, and matches the first.
    fn disk(path: &str, disks: &[(&str, &str)], level: EvidenceLevel) -> Entry {
        let refs: Vec<RomRef> = disks
            .iter()
            .map(|(game, name)| RomRef {
                game: (*game).into(),
                name: (*name).into(),
            })
            .collect();
        Entry {
            path: path.into(),
            member: None,
            finding: Finding::Matched,
            roms: refs[..1].to_vec(),
            disks: refs,
            parent_sha1: None,
            complete_in: None,
            named_rom: None,
            evidence: Some(Evidence {
                level,
                algorithms: vec![Cow::Borrowed("sha1")],
                read_at: None,
                reused: None,
                header: None,
            }),
            reason: None,
        }
    }

    fn delta(path: &str) -> Entry {
        Entry {
            path: path.into(),
            member: None,
            finding: Finding::Unreadable,
            roms: vec![],
            named_rom: None,
            evidence: None,
            reason: Some(format!(
                "{DELTA_CHD}, which can't be read without its parent CHD, kinst.chd of kinst (SHA-1 81a4); \
                 replace it with a self-contained CHD"
            )),
            disks: vec![],
            parent_sha1: Some("81a4".into()),
            complete_in: None,
        }
    }

    #[test]
    fn a_disk_says_what_its_evidence_rests_on_and_a_delta_chd_that_it_needs_its_parent() {
        let proved = disk(
            "kinst/kinst.chd",
            &[("kinst", "kinst.chd")],
            EvidenceLevel::Payload,
        );
        let claimed = disk(
            "kinst/kinst.chd",
            &[("kinst", "kinst.chd")],
            EvidenceLevel::Claim,
        );
        assert!(is_disk(&proved) && is_disk(&claimed));
        assert_eq!(
            disk_text(&proved).as_deref(),
            Some(
                "A disk's CHD: every hunk of it was read, its CRCs checked, and its data and metadata hash to the SHA-1 its header records."
            )
        );
        assert_eq!(
            disk_text(&claimed).as_deref(),
            Some(
                "A disk's CHD, claimed by the SHA-1 its header records: a full audit proves it by reading every hunk of it."
            )
        );
        let delta = delta("kinst/kinst2.chd");
        assert!(is_delta_chd(&delta) && !is_disk(&delta));
        // An Unreadable CHD is a delta CHD by its parent's SHA-1, whatever its reason says.
        let mut unsure = delta.clone();
        unsure.reason = Some("permission denied".into());
        assert!(is_delta_chd(&unsure));
        unsure.parent_sha1 = None;
        unsure.reason = delta.reason.clone();
        assert!(!is_delta_chd(&unsure));
        assert_eq!(
            disk_text(&delta).as_deref(),
            Some(
                "A delta CHD: it needs its parent CHD to be read, so replace it with a self-contained CHD."
            )
        );
        // A ROM in a ZIP is no Disk, and says nothing of Disks.
        let rom = entry(
            "Pong (USA).zip",
            Finding::Matched,
            &["Pong (USA)"],
            &["size", "sha1"],
        );
        assert!(!is_disk(&rom) && !is_delta_chd(&rom));
        assert_eq!(disk_text(&rom), None);
    }

    #[test]
    fn a_games_disks_are_those_the_audit_counted_for_it_and_those_absent_with_any_chd_named_for_them()
     {
        // blaster/blaster.chd counts for the parent's Disk, and for its clone's under its own name and another.
        let entries = rows(vec![
            disk(
                "blaster/blaster.chd",
                &[
                    ("blaster", "blaster.chd"),
                    ("blasterj", "blaster.chd"),
                    ("blasterj", "blasterj-alt.chd"),
                ],
                EvidenceLevel::Payload,
            ),
            disk(
                "blaster/blasterj.chd",
                &[("blasterj", "blasterj.chd")],
                EvidenceLevel::Claim,
            ),
            delta("kinst/kinst2.chd"),
            entry(
                "kinst.zip",
                Finding::Matched,
                &["kinst"],
                &["size", "crc32"],
            ),
        ]);
        let disks = Disks::of(&entries);
        let mut clone = game("blasterj", GameStatus::Complete).game;
        clone.disks = vec![
            "blaster.chd".into(),
            "blasterj.chd".into(),
            "blasterj-alt.chd".into(),
        ];
        let of_clone = disks.of_game(&clone);
        let held: Vec<(&str, Option<&str>)> = of_clone
            .iter()
            .map(|d| (d.name.as_str(), d.held.as_ref().map(|e| e.path.as_str())))
            .collect();
        assert_eq!(
            held,
            [
                ("blaster.chd", Some("blaster/blaster.chd")),
                ("blasterj.chd", Some("blaster/blasterj.chd")),
                ("blasterj-alt.chd", Some("blaster/blaster.chd")),
            ]
        );

        let mut kinst2 = game("kinst2", GameStatus::Incomplete).game;
        kinst2.disks = vec!["kinst2.chd".into()];
        kinst2.missing_roms = vec!["kinst2.chd".into(), "u98.l2".into()];
        let absent = disks.of_game(&kinst2);
        assert_eq!(absent.len(), 1, "only a Disk the DAT lists is a Disk");
        assert_eq!(absent[0].name, "kinst2.chd");
        assert!(absent[0].held.is_none() && absent[0].needed);
        assert!(absent[0].notes.is_empty());
        assert_eq!(
            absent[0]
                .unusable
                .iter()
                .map(|e| e.path.as_str())
                .collect::<Vec<_>>(),
            ["kinst/kinst2.chd"]
        );
        assert!(
            disks
                .of_game(&game("Pong (USA)", GameStatus::Complete).game)
                .is_empty()
        );
    }

    #[test]
    fn an_absent_disk_says_when_it_is_not_dumped_optional_or_a_known_bad_dump_and_only_a_needed_one_is_missing()
     {
        let mut blaster = game("blaster", GameStatus::Complete).game;
        blaster.disks = vec!["nodump.chd".into(), "extra.chd".into(), "bad.chd".into()];
        blaster.missing_roms = blaster.disks.clone();
        blaster.not_dumped = vec!["nodump.chd".into()];
        blaster.optional_roms = vec!["extra.chd".into()];
        blaster.bad_dumps = vec!["bad.chd".into()];

        let disks = Disks::default().of_game(&blaster);
        let seen: Vec<(String, bool, Vec<String>)> = disks
            .into_iter()
            .map(|d| (d.name, d.needed, d.notes))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    "nodump.chd".into(),
                    false,
                    vec!["not dumped: no good dump known, so no file can match it".into()]
                ),
                ("extra.chd".into(), false, vec!["optional".into()]),
                ("bad.chd".into(), true, vec!["known bad dump".into()]),
            ]
        );
    }

    #[test]
    fn a_games_dependencies_sum_up_in_one_line() {
        let mut blaster = game("blaster", GameStatus::Complete).game;
        assert_eq!(dependency_line(&blaster, |_| false), None);
        blaster.dependencies = vec![
            Dependency {
                game: "acmesnd".into(),
                status: GameStatus::Missing,
            },
            Dependency {
                game: "z80".into(),
                status: GameStatus::NothingToCheck,
            },
        ];
        assert_eq!(
            dependency_line(&blaster, |_| false).as_deref(),
            Some("Needs 2 dependencies: 1 missing, 1 nothing to check")
        );
        blaster.dependencies[0].status = GameStatus::Complete;
        assert_eq!(
            dependency_line(&blaster, |g| g == "acmesnd").as_deref(),
            Some(
                "Needs 2 dependencies, all satisfied: 1 complete, 1 nothing to check (1 on claim evidence only)"
            )
        );
    }
}
