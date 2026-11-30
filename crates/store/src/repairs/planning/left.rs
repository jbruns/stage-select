//! Why a Game is left Incomplete: each ROM it lacks that no source holds, where Stage Select looked, and what would
//! fill it. A repair plan gives these reasons for the Games it leaves so, and a Source Set's summary gives the same
//! reasons before you plan one ([`unfillable`]), from the stored Audit, cue packs and assessed Ingest Folder items
//! alone, reading no file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use stage_select_api::build::{ExpectedRom, invalid_name};
use stage_select_api::repair::{Fill, LackedRom, LeftIncomplete};
use stage_select_api::storage::{Placement, Storage, is_reserved_name, release_of};
use stage_select_api::{Finding, GameStatus, Report, report};
use stage_select_engine::dat::{Dat, Rom};

use super::{
    CueSheet, LayoutIndex, Located, OneRom, RomKey, Scopes, attributes, base_name, fills_disks,
    is_cue, name_is_zip, placements_of, wanted_roms,
};
use crate::ingest::FillCandidate;

/// What a reason a Game is left Incomplete is made of: what the Audit found, and where a ROM no file of the Source Set
/// holds was looked for.
pub(in crate::repairs) struct Looked<'a> {
    pub dat: &'a Dat,
    /// The Source Set's DAT, by its name in the store.
    pub dat_name: &'a str,
    /// Every cue pack of the Source Set's DAT whose file is kept, by its file name, as imported.
    pub cue_packs: &'a [String],
    /// Every Ingest Folder, by its Root's name.
    pub ingest_folders: &'a [String],
    /// Where each Placed Game is, by its name ([`super::Inputs::placed`]).
    pub placed: &'a HashMap<String, Located>,
    /// Each Game the Audit found Incomplete, by its name.
    incomplete: HashMap<&'a str, &'a report::Game>,
}

impl<'a> Looked<'a> {
    pub fn new(
        report: &'a Report,
        dat: &'a Dat,
        dat_name: &'a str,
        cue_packs: &'a [String],
        ingest_folders: &'a [String],
        placed: &'a HashMap<String, Located>,
    ) -> Self {
        Looked {
            dat,
            dat_name,
            cue_packs,
            ingest_folders,
            placed,
            incomplete: (report.games.iter())
                .filter(|g| g.status == GameStatus::Incomplete)
                .map(|g| (g.name.as_str(), g))
                .collect(),
        }
    }

    /// Game `game` as the Audit found it, when Incomplete: only such a Game is given a reason it is left so, and only
    /// for a ROM the Audit found missing. A Complete one lacks nothing it needs, whatever optional ROM it lacks, and a
    /// Missing one has no file at all.
    fn reported_incomplete(&self, game: &str) -> Option<&'a report::Game> {
        self.incomplete.get(game).copied()
    }

    /// A Game left Incomplete lacking `lacks`, which no source holds, with where Stage Select looked.
    fn reason(
        &self,
        game: &str,
        lacks: Vec<LackedRom>,
        placed: bool,
        whole: bool,
        item: Option<String>,
    ) -> LeftIncomplete {
        LeftIncomplete {
            game: game.to_owned(),
            dat: self.dat_name.to_owned(),
            lacks,
            placed,
            ingest_folders: self.ingest_folders.to_vec(),
            cue_packs: self.cue_packs.to_vec(),
            whole,
            item,
        }
    }
}

/// The Games left Incomplete as Game `index` is planned, lacking the ROMs `lacked` of its container, each by its index
/// in `owners` (the ROMs it holds, [`wanted_roms`]), which no source holds, with what would fill each: a cue pack for
/// a `.cue` sheet, a file of the Source Set for a merged clone's ROM, an Ingest Folder item for any other ROM. Each ROM
/// is the reason of the Game whose ROM it is, the Game itself or, in a merged parent's ZIP, its clone, and only when
/// that Game needs it, as one not optional and dumped, and the Audit found that Game Incomplete. A Dependency's ROM,
/// which a non-merged ZIP holds too, is the Dependency's own to fill. `placed` when Game `index` is a Placed Game, read
/// only where it is placed; `whole` when it is stored as an Ingest Folder item fills it only whole; `item` is the
/// plan's item that fills what it can of it.
#[allow(clippy::too_many_arguments)]
pub(super) fn left_incomplete(
    l: &Looked,
    layout_index: &LayoutIndex,
    index: usize,
    owners: &[usize],
    lacked: impl IntoIterator<Item = usize>,
    placed: bool,
    whole: bool,
    item: Option<String>,
) -> Vec<LeftIncomplete> {
    // A clone's ROM in its parent's merged ZIP comes from a file of the Source Set: no ingest item fills a clone there.
    let fill = |name: &str, clone: bool| match (is_cue(name), l.cue_packs.is_empty()) {
        (false, _) if clone => Fill::SourceSetFile,
        (false, _) => Fill::IngestItem,
        (true, true) => Fill::ImportCuePack,
        (true, false) => Fill::NotInCuePacks,
    };
    let mut by_game: BTreeMap<usize, Vec<LackedRom>> = BTreeMap::new();
    for n in lacked {
        let rom = &l.dat.roms[owners[n]];
        let owner = rom.game;
        if !rom.needed() || (owner != index && layout_index.family(owner) != index) {
            continue;
        }
        let missing = l
            .reported_incomplete(&l.dat.games[owner])
            .is_some_and(|g| g.missing_roms.contains(&rom.name));
        if missing {
            by_game.entry(owner).or_default().push(LackedRom {
                name: rom.name.clone(),
                fill: fill(&rom.name, owner != index),
            });
        }
    }
    by_game
        .into_iter()
        .map(|(g, lacks)| {
            let game = &l.dat.games[g];
            match g == index {
                true => l.reason(game, lacks, placed, whole, item.clone()),
                false => {
                    let placed = l.placed.get(game).is_some_and(|p| p.is_some());
                    l.reason(game, lacks, placed, whole, None)
                }
            }
        })
        .collect()
}

/// Each Disk the Audit found missing that a covered Game needs, grouped by the file it would be in the Source Set
/// ([`Dat::disk_home`]), in DAT order.
pub(super) fn missing_disks<'d>(
    report: &Report,
    dat: &'d Dat,
    covers: &dyn Fn(&str) -> bool,
) -> Vec<(String, Vec<&'d Rom>)> {
    let missing: HashSet<(&str, &str)> = (report.games.iter())
        .flat_map(|g| g.missing_roms.iter().map(|r| (g.name.as_str(), r.as_str())))
        .collect();
    let mut targets: Vec<(String, Vec<&Rom>)> = Vec::new();
    for rom in dat.roms.iter().filter(|r| r.disk && r.needed()) {
        let game = &dat.games[rom.game];
        if !missing.contains(&(game.as_str(), rom.name.as_str())) || !covers(game) {
            continue;
        }
        let target = dat.disk_home(rom);
        match targets.iter_mut().find(|(t, _)| *t == target) {
            Some((_, disks)) => disks.push(rom),
            None => targets.push((target, vec![rom])),
        }
    }
    targets
}

/// Whether the Ingest Folder item `c` holds any of `disks`.
pub(super) fn holds_disk(dat: &Dat, c: &FillCandidate, disks: &[&Rom]) -> bool {
    disks.iter().any(|d| {
        c.matched.game == dat.games[d.game] && c.matched.roms.iter().any(|m| m.rom == d.name)
    })
}

/// The Games left Incomplete by `disks`, which no Ingest Folder item holds: each says so, and what would fill it.
pub(super) fn disk_reasons(l: &Looked, disks: &[&Rom]) -> Vec<LeftIncomplete> {
    let mut left = Vec::new();
    for d in disks {
        let game = &l.dat.games[d.game];
        if l.reported_incomplete(game).is_some() {
            let lacks = vec![LackedRom {
                name: d.name.clone(),
                fill: Fill::IngestDisk,
            }];
            add_left(&mut left, [l.reason(game, lacks, false, false, None)]);
        }
    }
    left
}

/// Adds `found` to the Games left Incomplete `into`, in one reason per Game.
pub(super) fn add_left(
    into: &mut Vec<LeftIncomplete>,
    found: impl IntoIterator<Item = LeftIncomplete>,
) {
    for l in found {
        match into.iter_mut().find(|o| o.game == l.game) {
            Some(o) => {
                o.lacks.extend(l.lacks);
                o.placed |= l.placed;
                o.whole |= l.whole;
                o.item = o.item.take().or(l.item);
            }
            None => into.push(l),
        }
    }
}

/// What a Source Set's summary reads to say which Games no repair can fill: all of it stored, none of it a file.
pub(in crate::repairs) struct Stored<'a> {
    pub report: &'a Report,
    pub looked: Looked<'a>,
    /// What the Storage Policy says for the Source Set's system.
    pub storage: Storage,
    /// Every `.cue` sheet in the cue packs of the Source Set's DAT.
    pub cues: &'a [CueSheet],
    /// The assessed Ingest Folder items that match the Source Set.
    pub candidates: &'a [FillCandidate],
    /// Whether the Source Set's Coverage covers a Game: a Game outside it is never filled (ADR 0021).
    pub covers: &'a dyn Fn(&str) -> bool,
    /// The Game each Placed Game's file is a file of, by its path in the Audit.
    pub placed_files: &'a HashMap<String, String>,
    /// The Placed Games' files that are CHDs, by their paths in the Audit.
    pub placed_chds: &'a HashSet<String>,
}

/// The Games a repair planned now would leave Incomplete, with each one's reason, as [`super::plan`] gives them, but
/// from the Audit as it was stored: what its files held then, not what they hold now, so no file is read or walked.
/// A plan names the item that fills what it can of a Game; this names none.
pub(in crate::repairs) fn unfillable(s: &Stored) -> Vec<LeftIncomplete> {
    let l = &s.looked;
    let mut left = Vec::new();
    if l.incomplete.is_empty() {
        return left;
    }
    let scopes = Scopes::new(
        s.report.entries.iter().map(|e| e.path.as_str()),
        s.placed_files,
        l.placed,
    );
    let layout_index = LayoutIndex::of(l.dat, s.storage, l.placed);
    // Every file holding a Conflicting Entry, which a plan leaves as it is unless you choose otherwise, and reads no
    // copy from.
    let conflicted: HashSet<&str> = (s.report.entries.iter())
        .filter(|e| e.finding == Finding::Conflicting)
        .map(|e| e.path.as_str())
        .collect();
    // Every file the Audit found holding each ROM, as a plan finds them, and every copy a Game's item may read: a
    // Matched or Misnamed Entry's, in a file holding no Conflicting Entry.
    let mut found_in: HashMap<RomKey, BTreeSet<&str>> = HashMap::new();
    let mut copies_of: HashMap<OneRom, Vec<&str>> = HashMap::new();
    for entry in &s.report.entries {
        if !matches!(
            entry.finding,
            Finding::Matched | Finding::Misnamed | Finding::Conflicting
        ) {
            continue;
        }
        for rom in &entry.roms {
            found_in
                .entry((rom.game.clone(), rom.name.clone()))
                .or_default()
                .insert(&entry.path);
            if entry.finding != Finding::Conflicting && !conflicted.contains(entry.path.as_str()) {
                copies_of
                    .entry(layout_index.one_rom((&rom.game, &rom.name)))
                    .or_default()
                    .push(&entry.path);
            }
        }
    }
    let (wanted, owners) = wanted_roms(
        l.dat,
        &layout_index,
        &scopes,
        &found_in,
        s.candidates,
        s.cues,
    );
    let placements = placements_of(l.dat, s.storage, &layout_index, &wanted);
    // Under a Set Layout, the Game each file a repair puts a Game in is, by its path: another Game's is never this
    // one's file.
    let target_of: HashMap<String, usize> = (placements.iter().enumerate())
        .filter_map(|(g, p)| Some((g, p.as_ref()?)))
        .flat_map(|(g, (placed, _))| placed.files().into_iter().map(move |f| (f, g)))
        .collect();
    let others_target = |path: &str, g: usize| {
        layout_index.has_layout() && target_of.get(path).is_some_and(|t| *t != g)
    };
    // Every file holding an Entry the Audit couldn't read.
    let unreadable: HashSet<&str> = (s.report.entries.iter())
        .filter(|e| e.finding == Finding::Unreadable)
        .map(|e| e.path.as_str())
        .collect();
    // A release placed as CHDs is released by a repair, or left placed, and never filled.
    let chd_releases: HashSet<String> = (s.placed_chds.iter())
        .filter_map(|path| s.placed_files.get(path))
        .map(|game| release_of(game))
        .collect();
    // Only an Incomplete Game, or the parent whose merged ZIP holds one, can be left Incomplete.
    let mut reached = BTreeSet::new();
    for (g, game) in l.dat.games.iter().enumerate() {
        if l.incomplete.contains_key(game.as_str()) {
            reached.insert(g);
            reached.insert(layout_index.family(g));
        }
    }
    for index in reached {
        let game = &l.dat.games[index];
        let roms = &wanted[index];
        let Some((placed, _)) = &placements[index] else {
            continue;
        };
        if !(s.covers)(game) || chd_releases.contains(&release_of(game)) {
            continue;
        }
        let scope = scopes.game(game);
        let location: Located = l.placed.get(game).cloned().flatten();
        // A Placed Game stays stored as it is placed: a TorrentZip when one ZIP holds it, its one ROM loose, or its
        // ROMs loose together.
        let folder = match &location {
            None => matches!(placed, Placement::Folder { .. }),
            Some(_) => {
                let held: BTreeSet<&str> = roms
                    .iter()
                    .filter_map(|r| found_in.get(&(game.clone(), r.name.clone())))
                    .flatten()
                    .copied()
                    .filter(|p| scopes.file(p) == scope)
                    .collect();
                let zipped = held.len() == 1 && held.iter().all(|p| name_is_zip(p));
                !zipped && roms.len() != 1
            }
        };
        if !folder {
            let target = placed.files().into_iter().next().unwrap_or_default();
            let own = match &location {
                Some(_) => base_name(&target),
                None => target.as_str(),
            };
            if invalid_name(own).is_some() || is_reserved_name(own) {
                continue;
            }
        }
        // A file of the Game holding a Conflicting Entry is left as it is by default, and the Game with it.
        let targets = placed.files();
        if targets.iter().any(|t| conflicted.contains(t.as_str())) {
            continue;
        }
        let keys: Vec<(&str, &str)> = owners[index].iter().map(|&r| layout_index.key(r)).collect();
        let in_set = |n: usize| {
            copies_of
                .get(&layout_index.one_rom(keys[n]))
                .is_some_and(|at| at.iter().any(|p| scopes.file(p) == scope))
        };
        let ingested =
            |n: usize| folder && !in_set(n) && ingest_holds(s.candidates, game, &roms[n]);
        let unsourced = |n: usize| !in_set(n) && !cue_holds(s.cues, &roms[n]) && !ingested(n);
        // With some ROM nowhere, and no Ingest Folder item to take a ROM from, the Game is filled only from its files
        // in its scope, and from an item holding it whole when it is stored whole: a plan gives it a reason only when
        // it has a file, or is placed, and no item holds it whole.
        let unfilled = (0..roms.len()).any(unsourced) && !(0..roms.len()).any(ingested);
        if !unfilled {
            // An unreadable file where a ROM held elsewhere goes is in the way: only an Ingest Folder item replaces it.
            let blocked = (targets.iter().enumerate()).any(|(n, t)| {
                unreadable.contains(t.as_str()) && !(folder && unsourced(n)) && !ingested(n)
            });
            if blocked {
                continue;
            }
        } else {
            let is_target = |path: &str| targets.iter().any(|t| t == path);
            let attributable: BTreeSet<&str> = (s.report.entries.iter())
                .filter(|e| scopes.file(&e.path) == scope)
                .filter(|e| is_target(&e.path) || attributes(e, game, &is_target, roms))
                .map(|e| e.path.as_str())
                .filter(|path| !others_target(path, index))
                .collect();
            if attributable.iter().any(|p| conflicted.contains(p)) {
                continue;
            }
            let whole_item = s
                .candidates
                .iter()
                .any(|c| c.matched.game == *game && c.matched.complete && !fills_disks(l.dat, c));
            let has_file = !attributable.is_empty() || (!folder && location.is_some());
            if !has_file || (!folder && whole_item) {
                continue;
            }
        }
        let lacked = (0..roms.len()).filter(|&n| unsourced(n));
        let found = left_incomplete(
            l,
            &layout_index,
            index,
            &owners[index],
            lacked,
            location.is_some(),
            !folder,
            None,
        );
        add_left(&mut left, found);
    }
    for (_, disks) in missing_disks(s.report, l.dat, s.covers) {
        if !s.candidates.iter().any(|c| holds_disk(l.dat, c, &disks)) {
            add_left(&mut left, disk_reasons(l, &disks));
        }
    }
    left
}

/// Whether a cue pack holds `rom`, a `.cue` sheet.
fn cue_holds(cues: &[CueSheet], rom: &ExpectedRom) -> bool {
    is_cue(&rom.name) && cues.iter().any(|c| c.is(rom))
}

/// Whether an assessed Ingest Folder item holds `rom` of `game`, as a loose folder takes it.
fn ingest_holds(candidates: &[FillCandidate], game: &str, rom: &ExpectedRom) -> bool {
    candidates
        .iter()
        .any(|c| c.matched.game == game && c.matched.roms.iter().any(|m| m.rom == rom.name))
}
