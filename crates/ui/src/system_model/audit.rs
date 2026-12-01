//! The Audit stage: its block, and the one games list that replaces the old Overview, Games and Entries tabs. Each
//! row is a Game, its Finding column summarising the Entries that belong to it; the Entries of no Game have their own
//! count.

use std::collections::HashMap;

use stage_select_api::{EntryRow, EvidenceLevel, Finding, GameRow, GameStatus};

use super::{NO_FIGURE, StageBlock, SystemFacts, count, first_line};
use crate::model::{
    COVERED, COVERED_YES, Derived, FINDING, NO_GAME, STATE, STATUS, derive, entry_name, when,
};
use crate::parts::status::{FindingStatus, GameCount, SourceSetStatus, Status};
use crate::system_model::{OLD_ENTRY, OLD_GAME};

/// Waits on you when never audited, after a failed audit, when stale, on claims or needing review.
pub fn block(facts: &SystemFacts) -> StageBlock {
    let status = audit_status(facts);
    let latest = facts.summary.latest.as_ref();
    let figure = latest.map_or(NO_FIGURE.to_string(), |a| {
        let n = |s: GameStatus| a.games.get(&s).copied().unwrap_or(0);
        format!(
            "{} / {} / {}",
            n(GameStatus::Complete),
            n(GameStatus::Incomplete),
            n(GameStatus::Missing)
        )
    });
    let from = latest.map_or("Audit it to see what you hold".to_string(), |a| {
        format!("Audit #{}, {}", a.id, when(&a.finished_at))
    });
    let first = match status {
        SourceSetStatus::Running => "Audit running".to_string(),
        SourceSetStatus::AuditFailed => facts
            .failed_audit
            .as_ref()
            .map_or("The latest audit failed".to_string(), |j| {
                format!("Audit job #{} failed", j.id)
            }),
        SourceSetStatus::NeverAudited => "Never audited".to_string(),
        SourceSetStatus::Stale => "Stale since this audit".to_string(),
        SourceSetStatus::OnClaims => "Rests on claims".to_string(),
        SourceSetStatus::NeedsReview => latest.map_or(String::new(), |a| {
            let n = crate::model::needs_review_from_counts(&a.findings);
            format!(
                "{} {} review",
                count(n, "entry", "entries"),
                if n == 1 { "needs" } else { "need" }
            )
        }),
        _ => latest.map_or(String::new(), |a| {
            let n = |s: GameStatus| a.games.get(&s).copied().unwrap_or(0);
            format!(
                "{} complete, {} missing",
                n(GameStatus::Complete),
                n(GameStatus::Missing)
            )
        }),
    };
    let waits = matches!(
        status,
        SourceSetStatus::NeverAudited
            | SourceSetStatus::AuditFailed
            | SourceSetStatus::Stale
            | SourceSetStatus::OnClaims
            | SourceSetStatus::NeedsReview
    );
    // An audit can't start while the folder can't be used, so it waits on the Source stage instead.
    let blocked = facts.summary.folder_problem.is_some() && latest.is_none();
    StageBlock::new(status, figure)
        .facts(first, from)
        .waits(waits && !blocked)
        .off(blocked)
}

/// The Audit stage's own status: the Source Set's, leaving out what other stages show (its folder, its repair) and
/// counting only an audit as running.
pub fn audit_status(facts: &SystemFacts) -> SourceSetStatus {
    let mut f = crate::source_set_model::facts(&facts.summary, facts.auditing.is_some());
    f.folder_problem = false;
    f.repair_open = false;
    f.audit_failed = facts.failed_audit.is_some();
    SourceSetStatus::of(f)
}

/// What the counts above the games list say they are from: the audit, and after a failed one, what failed.
pub fn from_line(facts: &SystemFacts) -> Option<String> {
    let latest = facts.summary.latest.as_ref();
    let failed = facts.failed_audit.as_ref().map(|job| {
        let why = first_line(job.error.as_deref()).map_or(String::new(), |e| format!(": {e}"));
        format!("Audit job #{} failed{why}.", job.id)
    });
    match (failed, latest) {
        (Some(failed), Some(a)) => Some(format!(
            "{failed} These counts are from audit #{}, {}, before it.",
            a.id,
            when(&a.finished_at)
        )),
        (Some(failed), None) => Some(format!(
            "{failed} No audit has finished yet, so there is nothing to count."
        )),
        (None, Some(a)) => Some(format!("From audit #{}, {}.", a.id, when(&a.finished_at))),
        (None, None) => None,
    }
}

/// An Entry's Finding as its status: payload Evidence alone makes a Matched Entry Verified.
pub fn finding_status(row: &EntryRow) -> FindingStatus {
    let payload = row
        .entry
        .evidence
        .as_ref()
        .is_some_and(|e| e.level == EvidenceLevel::Payload);
    FindingStatus::of(row.entry.finding, payload)
}

fn finding_bit(finding: Finding) -> u8 {
    1 << (Finding::ALL.iter().position(|f| *f == finding).unwrap_or(0) as u8)
}

/// Which Entries belong to each Game of an Audit, and which to none, worked out once as the Audit loads. An Entry
/// belongs to each Game its payload matches a ROM of, or else to the Game its name gives; an Entry with neither
/// belongs to no Game.
#[derive(Debug, Default)]
pub struct GameEntries {
    /// For each Game, by its index in the Audit's games, its Entries' indices in the Audit's entries.
    of_game: Vec<Vec<u32>>,
    /// For each Game, its Entries' Findings, as a bit set over `Finding::ALL`.
    findings: Vec<u8>,
    /// For each Game, whether it has an Entry Verified, and one that needs review.
    states: Vec<(bool, bool)>,
    /// For each Game, the worst of its Entries' Findings.
    worst: Vec<Option<FindingStatus>>,
    /// For each Game, its Entries' names, lowercase, for the filter.
    search: Vec<String>,
    /// The Entries that belong to no Game.
    no_game: Vec<u32>,
}

impl GameEntries {
    pub fn new(games: &[GameRow], entries: &[EntryRow]) -> GameEntries {
        let index: HashMap<&str, usize> = games
            .iter()
            .enumerate()
            .map(|(i, g)| (g.game.name.as_str(), i))
            .collect();
        let n = games.len();
        let mut out = GameEntries {
            of_game: vec![Vec::new(); n],
            findings: vec![0; n],
            states: vec![(false, false); n],
            worst: vec![None; n],
            search: vec![String::new(); n],
            no_game: Vec::new(),
        };
        for (e, row) in entries.iter().enumerate() {
            let mut of: Vec<usize> = row
                .entry
                .roms
                .iter()
                .filter_map(|r| index.get(r.game.as_str()).copied())
                .collect();
            if of.is_empty()
                && let Some(named) = &row.entry.named_rom
                && let Some(&g) = index.get(named.game.as_str())
            {
                of.push(g);
            }
            of.sort_unstable();
            of.dedup();
            if of.is_empty() {
                out.no_game.push(e as u32);
                continue;
            }
            let status = finding_status(row);
            let state = derive(&row.entry);
            let name = entry_name(&row.entry).to_lowercase();
            for g in of {
                out.of_game[g].push(e as u32);
                out.findings[g] |= finding_bit(row.entry.finding);
                match state {
                    Some(Derived::Verified) => out.states[g].0 = true,
                    Some(Derived::NeedsReview) => out.states[g].1 = true,
                    None => {}
                }
                out.worst[g] = Some(match out.worst[g] {
                    Some(w) if w.rank() >= status.rank() => w,
                    _ => status,
                });
                out.search[g].push('\n');
                out.search[g].push_str(&name);
            }
        }
        out
    }

    /// The Entries of Game `game`.
    pub fn of(&self, game: usize) -> &[u32] {
        &self.of_game[game]
    }

    /// Game `game`'s Finding column: the worst Finding of its Entries, and how many it has. None when it has none.
    pub fn summary(&self, game: usize) -> Option<(FindingStatus, usize)> {
        self.worst[game].map(|w| (w, self.of_game[game].len()))
    }

    /// Whether Game `game` has an Entry of `finding`.
    pub fn has(&self, game: usize, finding: Finding) -> bool {
        self.findings[game] & finding_bit(finding) != 0
    }

    /// Whether Game `game` has an Entry in `state`.
    pub fn has_state(&self, game: usize, state: Derived) -> bool {
        let (verified, needs_review) = self.states[game];
        match state {
            Derived::Verified => verified,
            Derived::NeedsReview => needs_review,
        }
    }

    /// Game `game`'s Entries' names, lowercase, each on a line of its own.
    pub fn search(&self, game: usize) -> &str {
        &self.search[game]
    }

    /// The Entries that belong to no Game.
    pub fn no_game(&self) -> &[u32] {
        &self.no_game
    }
}

/// What the games list is narrowed to, beside its text: a count chosen (a Game Status, or the Entries of no Game), the
/// coverage, a Finding, and an Entry's derived state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamesFilter {
    pub count: Option<GameCount>,
    pub covered: bool,
    pub finding: Option<Finding>,
    pub state: Option<Derived>,
}

impl GamesFilter {
    /// The filter the URL's `status`, `covered`, `finding` and `state` hold, `get` giving each key's value.
    pub fn from_query<'a>(get: impl Fn(&str) -> Option<&'a str>) -> GamesFilter {
        GamesFilter {
            count: get(STATUS).and_then(|v| match v {
                NO_GAME => Some(GameCount::NoGame),
                v => GameStatus::parse(v).map(GameCount::of),
            }),
            covered: get(COVERED) == Some(COVERED_YES),
            finding: get(FINDING).and_then(Finding::parse),
            state: get(STATE).and_then(Derived::parse),
        }
    }

    /// Whether the list shows the Entries of no Game, one row each, in place of the Games.
    pub fn no_game(&self) -> bool {
        self.count == Some(GameCount::NoGame)
    }

    /// Whether an Entry of no Game passes: its Finding and derived state, as the games list's Finding and State filters
    /// narrow the games to those with such an Entry.
    pub fn keeps_no_game(&self, row: &EntryRow) -> bool {
        self.finding.is_none_or(|f| row.entry.finding == f)
            && self.state.is_none_or(|s| derive(&row.entry) == Some(s))
    }

    /// Whether the Entries of no Game that pass show beside the games: while a Finding or state narrows the games, so
    /// a Finding counted only among the Entries of no Game (an unmatched file, say) still shows them, and not in the
    /// view of the Entries of no Game itself.
    pub fn no_game_beside(&self) -> bool {
        !self.no_game() && (self.finding.is_some() || self.state.is_some())
    }

    /// Whether a Game of `status` with the Entries `entries` has passes, its coverage aside.
    pub fn keeps(&self, status: GameStatus, game: usize, entries: &GameEntries) -> bool {
        self.count.is_none_or(|c| c.status() == Some(status))
            && self.finding.is_none_or(|f| entries.has(game, f))
            && self.state.is_none_or(|s| entries.has_state(game, s))
    }
}

/// How the games list keys a Game: by its name, which another Audit of the same DAT keeps, so a checked or open Game
/// stays that Game, and one gone leaves the list's checks.
pub fn game_key(row: &GameRow) -> String {
    row.game.name.clone()
}

/// The URL changes that open an old link's row, once the Audit loads: `entry`, an Entry by its number, opens its first
/// Game, or itself among the Entries of no Game; `game`, a Game by its number, opens it by its name. A number the Audit
/// doesn't have opens nothing rather than another row. Both keys go; nothing changes when neither is given.
pub fn old_row(
    entry: Option<&str>,
    game: Option<&str>,
    games: &[GameRow],
    entries: &[EntryRow],
    index: &GameEntries,
) -> Vec<(&'static str, Option<String>)> {
    if entry.is_none() && game.is_none() {
        return Vec::new();
    }
    let mut edit = vec![(OLD_ENTRY, None), (OLD_GAME, None)];
    let by_seq = |seq: Option<&str>| seq.and_then(|s| s.parse::<u64>().ok());
    if let Some(seq) = by_seq(entry) {
        let found = entries.iter().position(|r| r.seq == seq);
        let owner =
            found.and_then(|e| (0..games.len()).find(|&g| index.of(g).contains(&(e as u32))));
        match (found, owner) {
            (Some(_), Some(g)) => edit.push(("row", Some(game_key(&games[g])))),
            (Some(_), None) => {
                edit.push((STATUS, Some(NO_GAME.to_string())));
                edit.push(("row", Some(seq.to_string())));
            }
            (None, _) => edit.push(("row", None)),
        }
    } else if let Some(seq) = by_seq(game) {
        edit.push(("row", games.iter().find(|g| g.seq == seq).map(game_key)));
    } else {
        edit.push(("row", None));
    }
    edit
}

/// The URL changes picking `count` makes: it narrows to it, or shows every game for none, clearing the open row and
/// checked rows of the list it leaves. `covered` when the counts are of covered games only.
pub fn pick_count(count: Option<GameCount>, covered: bool) -> Vec<(&'static str, Option<String>)> {
    let value = count.map(|c| match c.status() {
        Some(status) => status.as_str().to_string(),
        None => NO_GAME.to_string(),
    });
    let covered =
        (covered && count.is_some_and(|c| c != GameCount::NoGame)).then(|| COVERED_YES.to_string());
    vec![
        (STATUS, value),
        (COVERED, covered),
        ("row", None),
        ("sel", None),
        ("all", None),
    ]
}

/// The counts above the games list: its games by status, `games` (complete, incomplete and missing always, nothing to
/// check when there are some), then the Entries of no Game when there are some.
pub fn counts(
    games: &std::collections::BTreeMap<GameStatus, usize>,
    no_game: usize,
) -> Vec<(GameCount, usize)> {
    let mut counts: Vec<(GameCount, usize)> = crate::summary_model::game_counts(games)
        .into_iter()
        .map(|(s, n)| (GameCount::of(s), n))
        .collect();
    if no_game > 0 {
        counts.push((GameCount::NoGame, no_game));
    }
    counts
}

/// The name a download is saved as, from its `Content-Disposition`: the RFC 5987 `filename*` when there is one, else
/// the plain `filename`.
pub fn attachment_name(disposition: &str) -> Option<String> {
    let mut plain = None;
    for part in disposition.split(';').map(str::trim) {
        if let Some(encoded) = part.strip_prefix("filename*=") {
            let encoded = encoded.split_once("''").map_or(encoded, |(_, v)| v);
            if let Some(name) = percent_decode(encoded) {
                return Some(name);
            }
        } else if let Some(name) = part.strip_prefix("filename=") {
            plain = Some(name.trim_matches('"').to_string());
        }
    }
    plain
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use stage_select_api::{Evidence, RomRef};

    use super::super::tests::{facts, job, verified};
    use super::*;
    use stage_select_api::{JobKind, JobState};

    fn game(name: &str, status: GameStatus) -> GameRow {
        serde_json::from_value(serde_json::json!({
            "seq": 0,
            "name": name,
            "status": status,
        }))
        .unwrap()
    }

    fn entry(path: &str, finding: Finding, games: &[&str], payload: bool) -> EntryRow {
        let mut row: EntryRow = serde_json::from_value(serde_json::json!({
            "seq": 0,
            "path": path,
            "finding": finding,
        }))
        .unwrap();
        row.entry.roms = games
            .iter()
            .map(|g| RomRef {
                game: g.to_string(),
                name: format!("{g}.bin"),
            })
            .collect();
        if payload {
            row.entry.evidence = Some(
                serde_json::from_value::<Evidence>(serde_json::json!({
                    "level": "payload",
                    "algorithms": ["sha256"],
                }))
                .unwrap(),
            );
        }
        row
    }

    #[test]
    fn a_games_finding_is_the_worst_of_its_entries_with_how_many_it_has() {
        let games = [
            game("Pong", GameStatus::Complete),
            game("Yars", GameStatus::Incomplete),
            game("Adventure", GameStatus::Missing),
        ];
        let entries = [
            entry("Pong.zip", Finding::Matched, &["Pong"], true),
            entry("Yars.zip", Finding::Matched, &["Yars"], true),
            entry("Yars (alt).zip", Finding::Misnamed, &["Yars"], true),
            entry("Both.zip", Finding::Matched, &["Pong", "Yars"], false),
            entry("junk.txt", Finding::Unmatched, &[], false),
        ];
        let index = GameEntries::new(&games, &entries);

        assert_eq!(index.summary(0), Some((FindingStatus::Matched, 2)));
        assert_eq!(index.summary(1), Some((FindingStatus::Misnamed, 3)));
        assert_eq!(index.summary(2), None, "a missing game has no entries");
        assert_eq!(index.of(1), [1, 2, 3]);
        assert!(index.has(1, Finding::Misnamed));
        assert!(!index.has(0, Finding::Misnamed));
        assert!(index.search(1).contains("yars (alt).zip"));
        assert_eq!(index.no_game(), [4]);
    }

    #[test]
    fn an_entry_whose_payload_matches_nothing_belongs_to_the_game_its_name_gives() {
        let games = [game("Pong", GameStatus::Incomplete)];
        let mut mismatched = entry("Pong.zip", Finding::Mismatched, &[], true);
        mismatched.entry.named_rom = Some(RomRef {
            game: "Pong".into(),
            name: "Pong.bin".into(),
        });
        let mut elsewhere = entry("Gone.zip", Finding::Mismatched, &[], true);
        elsewhere.entry.named_rom = Some(RomRef {
            game: "Not in this DAT".into(),
            name: "x.bin".into(),
        });
        let index = GameEntries::new(&games, &[mismatched, elsewhere]);
        assert_eq!(index.summary(0), Some((FindingStatus::Mismatched, 1)));
        assert_eq!(index.no_game(), [1]);
    }

    #[test]
    fn the_no_game_count_follows_the_game_counts_only_when_there_are_some() {
        let games = BTreeMap::from([(GameStatus::Complete, 3), (GameStatus::Missing, 1)]);
        assert_eq!(
            counts(&games, 2),
            [
                (GameCount::Complete, 3),
                (GameCount::Incomplete, 0),
                (GameCount::Missing, 1),
                (GameCount::NoGame, 2),
            ]
        );
        assert_eq!(counts(&games, 0).len(), 3);
    }

    #[test]
    fn the_games_filter_reads_a_count_the_coverage_and_a_finding_from_the_url() {
        let q = |pairs: &'static [(&'static str, &'static str)]| {
            GamesFilter::from_query(move |k| {
                pairs.iter().find(|(key, _)| *key == k).map(|(_, v)| *v)
            })
        };
        assert_eq!(q(&[]), GamesFilter::default());
        let missing = q(&[("status", "missing"), ("covered", "yes")]);
        assert_eq!(missing.count, Some(GameCount::Missing));
        assert!(missing.covered);
        assert!(q(&[("status", "none")]).no_game());
        assert_eq!(
            q(&[("finding", "misnamed")]).finding,
            Some(Finding::Misnamed)
        );

        let games = [game("Pong", GameStatus::Complete)];
        let entries = [entry("Pong.zip", Finding::Misnamed, &["Pong"], true)];
        let index = GameEntries::new(&games, &entries);
        assert!(q(&[("finding", "misnamed")]).keeps(GameStatus::Complete, 0, &index));
        assert!(!q(&[("finding", "unmatched")]).keeps(GameStatus::Complete, 0, &index));
        assert!(!q(&[("status", "missing")]).keeps(GameStatus::Complete, 0, &index));
    }

    #[test]
    fn the_state_filter_keeps_the_games_with_an_entry_in_that_state() {
        let q =
            |state: &'static str| GamesFilter::from_query(move |k| (k == "state").then_some(state));
        let games = [
            game("Pong", GameStatus::Complete),
            game("Tank", GameStatus::Complete),
        ];
        let entries = [
            entry("Pong.zip", Finding::Matched, &["Pong"], true),
            entry("Tank.zip", Finding::Matched, &["Tank"], true),
            entry("Tank (bad).zip", Finding::Misnamed, &["Tank"], true),
        ];
        let index = GameEntries::new(&games, &entries);
        assert_eq!(q("needs-review").state, Some(Derived::NeedsReview));
        assert!(!q("needs-review").keeps(GameStatus::Complete, 0, &index));
        assert!(q("needs-review").keeps(GameStatus::Complete, 1, &index));
        assert!(q("verified").keeps(GameStatus::Complete, 0, &index));
        assert!(q("verified").keeps(GameStatus::Complete, 1, &index));
    }

    #[test]
    fn a_finding_or_state_filter_shows_the_entries_of_no_game_that_match_it_too() {
        let q = |pairs: &'static [(&'static str, &'static str)]| {
            GamesFilter::from_query(move |k| {
                pairs.iter().find(|(key, _)| *key == k).map(|(_, v)| *v)
            })
        };
        let unknown = entry("readme.txt", Finding::Unmatched, &[], true);
        assert!(q(&[("finding", "unmatched")]).keeps_no_game(&unknown));
        assert!(!q(&[("finding", "misnamed")]).keeps_no_game(&unknown));
        assert!(q(&[("state", "needs-review")]).keeps_no_game(&unknown));
        assert!(!q(&[("state", "verified")]).keeps_no_game(&unknown));
        assert!(q(&[]).keeps_no_game(&unknown));
        // Beside the games: only while a finding or state narrows them, and not in the no game view itself.
        assert!(q(&[("finding", "unmatched")]).no_game_beside());
        assert!(q(&[("state", "needs-review")]).no_game_beside());
        assert!(!q(&[]).no_game_beside());
        assert!(!q(&[("status", "none"), ("finding", "unmatched")]).no_game_beside());
    }

    #[test]
    fn an_old_links_row_opens_its_game_or_its_entry_of_no_game_or_nothing() {
        let mut pong = game("Pong", GameStatus::Complete);
        pong.seq = 10;
        let mut tank = game("Tank", GameStatus::Missing);
        tank.seq = 11;
        let games = [pong, tank];
        let mut a = entry("Pong.zip", Finding::Matched, &["Pong"], true);
        a.seq = 20;
        let mut b = entry("readme.txt", Finding::Unmatched, &[], true);
        b.seq = 21;
        let entries = [a, b];
        let index = GameEntries::new(&games, &entries);
        let row = |entry: Option<&str>, game: Option<&str>| {
            old_row(entry, game, &games, &entries, &index)
        };
        let has = |edit: &[(&str, Option<String>)], k: &str, v: Option<&str>| {
            edit.contains(&(k, v.map(str::to_string)))
        };
        // An entry of a game opens that game.
        let edit = row(Some("20"), None);
        assert!(has(&edit, "row", Some("Pong")) && has(&edit, OLD_ENTRY, None));
        // An entry of no game opens it among the entries of no game.
        let edit = row(Some("21"), None);
        assert!(has(&edit, "row", Some("21")) && has(&edit, STATUS, Some("none")));
        // A game by its number opens it by its name.
        let edit = row(None, Some("11"));
        assert!(has(&edit, "row", Some("Tank")) && has(&edit, OLD_GAME, None));
        // One the audit doesn't have opens nothing, rather than another row.
        let edit = row(Some("99"), None);
        assert!(has(&edit, "row", None) && has(&edit, OLD_ENTRY, None));
        assert!(row(None, None).is_empty());
    }

    #[test]
    fn a_games_row_is_keyed_by_its_name_so_a_check_survives_another_audit() {
        assert_eq!(game_key(&game("Pong", GameStatus::Complete)), "Pong");
    }

    #[test]
    fn picking_a_count_narrows_the_list_and_clears_its_open_and_checked_rows() {
        let edit = pick_count(Some(GameCount::Missing), true);
        assert!(edit.contains(&(STATUS, Some("missing".into()))));
        assert!(edit.contains(&(COVERED, Some("yes".into()))));
        assert!(edit.contains(&("row", None)) && edit.contains(&("sel", None)));
        let edit = pick_count(Some(GameCount::NoGame), true);
        assert!(edit.contains(&(STATUS, Some("none".into()))));
        assert!(edit.contains(&(COVERED, None)), "no game has no coverage");
        assert!(pick_count(None, true).contains(&(STATUS, None)));
    }

    #[test]
    fn the_audit_stage_waits_when_never_audited_failed_stale_on_claims_or_needing_review() {
        let never = block(&facts());
        assert!(never.waits);
        assert_eq!(never.state.label, "Never audited");
        let fine = block(&verified());
        assert!(!fine.waits);
        assert_eq!(fine.figure, "3 / 0 / 0");
        assert_eq!(fine.second, "Audit #4, 2026-11-30 03:45:00 UTC");

        let mut failed = verified();
        failed.failed_audit = Some(job(
            9,
            JobKind::Audit,
            JobState::Failed,
            "2026-11-30T03:58:00Z",
        ));
        let b = block(&failed);
        assert!(b.waits);
        assert_eq!(b.state.label, "Audit failed");
        assert_eq!(b.first, "Audit job #9 failed");
        assert_eq!(
            from_line(&failed).unwrap(),
            "Audit job #9 failed: the folder can't be read. These counts are from audit #4, \
             2026-11-30 03:45:00 UTC, before it."
        );

        let mut review = verified();
        review
            .summary
            .latest
            .as_mut()
            .unwrap()
            .findings
            .insert(Finding::Misnamed, 2);
        let b = block(&review);
        assert!(b.waits);
        assert_eq!(b.first, "2 entries need review");

        // Its repair is the Repair stage's, its folder the Source stage's.
        let mut repairing = verified();
        repairing.summary.repair = Some(stage_select_api::OpenRepair {
            id: 3,
            audit: 4,
            approved: false,
            job: None,
        });
        assert!(!block(&repairing).waits);

        let mut gone = facts();
        gone.summary.folder_problem = Some("it is gone".into());
        let b = block(&gone);
        assert!(!b.waits && b.off, "it waits on the source stage");
    }

    #[test]
    fn a_download_is_saved_under_the_name_its_disposition_gives() {
        assert_eq!(
            attachment_name(
                "attachment; filename=\"fixdat_NES (2026-11-30).dat\"; filename*=UTF-8''fixdat_NES%20%282026-11-30%29.dat"
            )
            .as_deref(),
            Some("fixdat_NES (2026-11-30).dat")
        );
        assert_eq!(
            attachment_name("attachment; filename=\"a.csv\"").as_deref(),
            Some("a.csv")
        );
        assert_eq!(attachment_name("inline"), None);
    }
}
