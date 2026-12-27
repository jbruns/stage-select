//! What a repair proposes, from an Audit's Payload Evidence and the assessed items of Ingest Folders, and the steps
//! that carry out what you choose. Nothing here touches a file.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use stage_select_api::additions::NewAddition;
use stage_select_api::build::{ExpectedRom, invalid_name, kept_name};
use stage_select_api::planning::PlanStep;
use stage_select_api::repair::{
    LeftIncomplete, PlannedStep, RepairChoice, RepairItem, RepairKind, RepairRom, RepairStep,
    SeenFile,
};
use stage_select_api::storage::{
    ARCADE_STAYS_ZIP, MULTI_ROM_STAYS_ZIP, Placement, RELEASE_STAYS_ZIP, Storage, StorageFormat,
    is_reserved_name, placed_path, placement_writing, release_of, split_placed,
};
use stage_select_api::{Entry, EvidenceLevel, Finding, NOT_DUMPED, Report};
use stage_select_engine::dat::{Dat, DumpStatus, Laid, Rom, SetLayout};
use stage_select_engine::matched::{Holding, Matches, matched, roms_named};
use stage_select_engine::payload::Checksums;
use stage_select_engine::{FileStamp, Holders, entry_name};

use super::{as_read, seen_file};
use crate::checks::Seen;
use crate::ingest::FillCandidate;
use crate::kept::name_key;
use crate::plan_meter::PlanMeter;
use crate::{Error, Result};

mod left;

pub(super) use left::{Looked, Stored, unfillable};
use left::{add_left, disk_reasons, holds_disk, left_incomplete, missing_disks};

pub(super) struct Inputs<'a> {
    pub report: &'a Report,
    pub dat: &'a Dat,
    /// What each Entry of `report` holds, looked up in `dat` (ADR 0017's amendment of 2026-12-07): never read from an
    /// Entry's ROMs, which list only what it Counts Towards.
    pub matches: &'a Matches<'a>,
    /// Every regular file in the Source Set now, by path relative to its folder.
    pub files: &'a BTreeMap<String, Seen>,
    pub stamps: &'a HashMap<String, FileStamp>,
    /// The stamp of each file the Audit could not read every payload of, when it could stat it.
    pub unreadable: &'a HashMap<String, FileStamp>,
    /// The checksums of each payload the Audit read, by member (none for a loose file), of each file holding a
    /// Mismatched Entry, or an Entry whose payload matched a ROM but that lists none, while the read on record is the one
    /// that Audit stamped.
    pub payloads: &'a crate::audits::StampedReads,
    /// Whether the file at a path is stored as TorrentZip.
    pub torrentzip: &'a dyn Fn(&str) -> bool,
    pub candidates: &'a [FillCandidate],
    pub choices: &'a BTreeMap<String, RepairChoice>,
    /// What the Storage Policy says for the Source Set's system.
    pub storage: Storage,
    /// What to add each file chosen to be added as an Addition as, by its item's key.
    pub additions: &'a BTreeMap<String, NewAddition>,
    /// Every `.cue` sheet in the cue packs of the Source Set's DAT.
    pub cues: &'a [CueSheet],
    /// The Source Set's DAT, by its name in the store.
    pub dat_name: &'a str,
    /// Every cue pack of the Source Set's DAT whose file is kept, by its file name, as imported.
    pub cue_packs: &'a [String],
    /// Every Ingest Folder, by its Root's name.
    pub ingest_folders: &'a [String],
    /// Whether the Source Set's Coverage covers a Game: a Game outside it is never filled (ADR 0021).
    pub covers: &'a dyn Fn(&str) -> bool,
    /// Where each Placed Game is (ADR 0023), by its name: the Library Folder holding it and the folder its files are
    /// in there.
    pub placed: &'a HashMap<String, Located>,
    /// The Game each Placed Game's file is a file of, by its path in the Audit: never a source for another.
    pub placed_files: &'a HashMap<String, String>,
    /// The Placed Games' files that are CHDs, by their paths in the Audit.
    pub placed_chds: &'a HashSet<String>,
    /// The files a build laid out beside each release's placed CHDs, such as its `.m3u`, by release: each by its path
    /// as the Audit would name it, as seen now. A release is released with them.
    pub beside: &'a BTreeMap<String, Vec<(String, Seen)>>,
    /// Counts each Game planned, and the steps around them.
    pub meter: &'a PlanMeter,
}

/// Where a file, or a Game's files, are: a Library Folder, by its id, and the folder in it holding them (empty for
/// its top), for a Placed Game; none for the Source Set's own folder.
pub(super) type Located = Option<(i64, String)>;

/// Where a file or a Game is, for a repair: the Source Set's own folder, or one of its Placements (ADR 0023). A repair of
/// the Source Set's folder reads, counts and keeps aside only the files there: a Placed Game's files are a Library
/// Folder's self-contained Game, touched only by a repair of that Game where it is placed, or by the release of its
/// placed CHDs, and they never hold a surviving copy of a ROM for the Source Set's folder. A Library Folder file of no
/// Placed Game is in neither: it is [`Scope::Elsewhere`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Scope<'a> {
    /// The Source Set's own folder.
    Source,
    /// Where the Placed Game it names is placed.
    Placed(&'a str),
    /// A Library Folder file the Audit named that is no Placed Game's file now, such as one of a Game returned home
    /// since: no item a repair plans reads it, counts it as a copy or keeps it aside.
    Elsewhere,
}

impl Scope<'_> {
    /// The scope of a path that is no Placed Game's file: the Source Set's folder, unless it is in a Library Folder.
    fn of_unplaced(path: &str) -> Self {
        match split_placed(path) {
            Some(_) => Scope::Elsewhere,
            None => Scope::Source,
        }
    }

    /// Whether a copy of a ROM in this scope survives for a file in scope `of`: one of its own scope, or of the Source
    /// Set's folder, which every Placed Game returns home to; never one of a Library Folder file of no Placed Game.
    fn survives_for(self, of: Scope) -> bool {
        self != Scope::Elsewhere && (self == of || self == Scope::Source)
    }
}

/// The scope of every file and Game a repair plans for, worked out once ([`Scope`]).
struct Scopes<'a> {
    /// Every file the Audit found or the walk sees now, by its path.
    files: HashMap<&'a str, Scope<'a>>,
    /// Where each Placed Game is ([`Inputs::placed`]).
    placed: &'a HashMap<String, Located>,
}

impl<'a> Scopes<'a> {
    /// The scope of every file the Audit found or the walk sees now, and of the Games `i` places.
    fn of(i: &Inputs<'a>) -> Self {
        let paths = (i.files.keys().map(String::as_str))
            .chain(i.report.entries.iter().map(|e| e.path.as_str()));
        Scopes::new(paths, i.placed_files, i.placed)
    }

    /// The scope of each of `paths`, and of each Game `placed` places, by the Placed Game each of `placed_files` is a
    /// file of.
    fn new(
        paths: impl IntoIterator<Item = &'a str>,
        placed_files: &'a HashMap<String, String>,
        placed: &'a HashMap<String, Located>,
    ) -> Self {
        let scope = |path: &'a str| match placed_files.get(path) {
            Some(game) => Scope::Placed(game.as_str()),
            None => Scope::of_unplaced(path),
        };
        Scopes {
            files: paths.into_iter().map(|path| (path, scope(path))).collect(),
            placed,
        }
    }

    /// The scope of the file at `path`: where the Placed Game it is a file of is placed, or else the Source Set's folder,
    /// or for a Library Folder path of no Placed Game, neither.
    fn file(&self, path: &str) -> Scope<'a> {
        (self.files.get(path).copied()).unwrap_or_else(|| Scope::of_unplaced(path))
    }

    /// The scope of Game `game`: where it is placed, when the Audit found a file of it there, or else the Source Set's
    /// folder, where a Placed Game whose every file is gone is filled.
    fn game(&self, game: &str) -> Scope<'a> {
        match self.placed.get_key_value(game) {
            Some((game, _)) => Scope::Placed(game.as_str()),
            None => Scope::Source,
        }
    }
}

/// Why a repair leaves a Placed Game it would have to convert.
const PLACED_WRITES: &str = "it is placed in a play library folder, where a repair renames, repacks, replaces or \
     completes its files but doesn't yet convert them";

/// Why a repair leaves a Game placed as a healthy CHD, and every file of it.
const PLACED_CHD: &str = "it is placed as a CHD in a play library folder, verified by the audit, and a repair \
     doesn't change a healthy CHD";

/// Why a repair leaves a Game placed as a CHD that the Audit didn't read as it is now.
const PLACED_CHD_UNVERIFIED: &str = "it is placed as a CHD in a play library folder, and the audit didn't read every \
     CHD of it as it is now, so it needs review. Run a full audit. A placed CHD is your only copy of its game, and no \
     repair can fix one in place: if one doesn't verify, the next repair sets the game's CHDs aside in your source \
     set's kept files. Then, with a good copy of the game in an ingest folder, the repair after the audit rebuilds it in \
     your source set";

/// Why a repair leaves an item that would keep aside the only copy of a ROM.
const ONLY_COPY: &str =
    "left as it is: it would set aside the only copy of a ROM no repair in this plan writes";

/// Why a repair leaves an item that would keep a file aside before another item writes the copy that file holds.
const WAITS_ON_LATER: &str = "left as it is: it would set aside a copy of a ROM before another item of this repair \
     writes it, so it couldn't wait for that file to be written and verified; you can repair it once this repair is \
     done";

/// Why a repair leaves, by default, a file holding only copies of ROMs another file holds or this plan writes.
const SPARE_COPY: &str = "left as it is: a repair sets a copy of a ROM aside only when you choose to. If you do, it \
     is set aside only once every file this repair reads from it, or writes with a copy of what it holds, is written \
     and verified";

/// Why a repair sets aside, by default, a file holding only copies of ROMs whole files hold that stay as they are.
const DUPLICATE: &str = "set aside by default: every ROM it holds is also in a correctly named file that stays as \
     it is, and nothing in this repair reads it. You can restore it from the kept files";

/// What becomes of each disc of a placed release a repair releases (ADR 0023): every CHD of it is set aside, never
/// split from the rest, and nothing of it is extracted or deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freed {
    /// Its CHD, which the Audit found damaged, is set aside in the Source Set's kept files.
    Damaged,
    /// Its CHD, which the Audit verified, is set aside with the rest of its release, which is never split.
    Healthy,
    /// Its CHD is gone: nothing is set aside, and its placement is forgotten as another disc's CHD is set aside.
    Gone,
}

/// A disc of a placed release a repair releases.
#[derive(Debug, Clone)]
struct Released {
    release: String,
    /// Its CHD, by its path in the Audit.
    chd: String,
    freed: Freed,
    /// Whether the release has more than one disc.
    several: bool,
    /// The files laid out beside the release's CHDs, set aside with its first disc.
    beside: Vec<String>,
    /// Whether the Audit proved each CHD of the release it found damaged so, by reading what it holds: one that
    /// couldn't be read for another reason, as when it was stopped or short of space, may be whole, so it is released
    /// only by the Operator's choice.
    proven: bool,
}

/// A `.cue` sheet in a cue pack in the store, with the checksums it was read as.
#[derive(Debug, Clone)]
pub(crate) struct CueSheet {
    /// The cue pack's SHA-256, which names its file in the store.
    pub pack: String,
    /// The cue pack's file name, as imported.
    pub file: String,
    /// The member of the cue pack it is.
    pub member: String,
    pub sums: Checksums,
}

impl CueSheet {
    /// Whether it is `rom`: its size and every checksum the DAT gives.
    fn is(&self, rom: &ExpectedRom) -> bool {
        stage_select_engine::build::matches(&self.sums, rom)
    }
}

pub(super) struct Planned {
    pub items: Vec<RepairItem>,
    pub steps: Vec<PlannedStep>,
    pub notes: Vec<String>,
    /// Each Game left Incomplete because no source holds a ROM it lacks.
    pub left_incomplete: Vec<LeftIncomplete>,
    /// The items that release a disc of a placed release, by key, unless the Operator chose to leave them.
    pub released: BTreeSet<String>,
}

/// A ROM, by its Game and name.
type RomKey = (String, String);

/// Where the Set Layout keeps each ROM (ADR 0026): the ROMs each Game's ZIP or folder holds, and which ROMs are one ROM
/// shared through `merge=`. Only a ListXML DAT has a Set Layout; for any other, each Game holds the ROMs it lists and
/// every ROM is only itself. The layout is the Source Set's, for the files in its folder: a Placed Game is a Library
/// Folder's self-contained Game, laid out apart ([`Dat::laid_out_apart`]), so no repair strips the BIOS or device ROMs
/// it runs with, adds its clones' to it, or puts its ROMs in its merged parent's ZIP, and it is repacked with no family.
/// Its clones are laid out non-merged too, with no parent beside them.
struct LayoutIndex<'a> {
    dat: &'a Dat,
    layout: Option<SetLayout>,
    laid: Laid,
    /// Each ROM's index, by its Game and name.
    index: HashMap<(&'a str, &'a str), usize>,
}

impl<'a> LayoutIndex<'a> {
    fn of(dat: &'a Dat, storage: Storage, placed: &HashMap<String, Located>) -> Self {
        let layout = storage.of_dat(dat.is_arcade()).set_layout;
        LayoutIndex {
            dat,
            layout,
            laid: dat.laid_out_apart(layout, |g| placed.contains_key(&dat.games[g])),
            index: dat
                .roms
                .iter()
                .enumerate()
                .map(|(r, rom)| ((dat.games[rom.game].as_str(), rom.name.as_str()), r))
                .collect(),
        }
    }

    /// Whether a Set Layout says what each container holds; without one, each holds its own Game's ROMs.
    fn has_layout(&self) -> bool {
        self.layout.is_some()
    }

    /// Under a Set Layout, the nodump ROM named `name` that the ZIP or folder of Game `holder` may hold in whichever
    /// layout it was stored in: one of a Game of its family, as a merged ZIP holds its clones', or of one of its
    /// Dependencies, as a non-merged ZIP holds a device's. [`Holders::nodump_named`] gives no device's, and none of a
    /// clone's when `holder` lists a dumped ROM of that name, as it gives the ROM of the nearest Game.
    fn nodump_listed(&self, holder: Option<usize>, name: &str) -> Option<usize> {
        let holder = holder.filter(|_| self.has_layout())?;
        let dependencies = self.dat.dependencies(holder);
        (self.dat.roms_named(name).iter().copied()).find(|&r| {
            let rom = &self.dat.roms[r];
            rom.status == DumpStatus::NoDump
                && !rom.disk
                && (self.family(rom.game) == self.family(holder)
                    || dependencies.contains(&rom.game))
        })
    }

    /// The ROM `rom` of Game `game` is one with ([`Laid::roots`]).
    fn root(&self, game: &str, rom: &str) -> Option<usize> {
        self.index.get(&(game, rom)).map(|&r| self.laid.roots[r])
    }

    /// Whether ROM `a` and ROM `b`, each by its Game and name, are one ROM.
    fn same(&self, a: (&str, &str), b: (&str, &str)) -> bool {
        a == b
            || (self.has_layout()
                && self
                    .root(a.0, a.1)
                    .is_some_and(|r| self.root(b.0, b.1) == Some(r)))
    }

    /// The ROMs the container of Game `game` lists under the layout, whether or not a repair writes them.
    fn listed(&self, game: usize) -> Vec<&'a str> {
        self.laid.roms[game]
            .iter()
            .flatten()
            .map(|&r| self.dat.roms[r].name.as_str())
            .collect()
    }

    /// The one ROM the ROM `a`, by its Game and name, is: two ROMs are [`LayoutIndex::same`] exactly when this is.
    fn one_rom<'k>(&self, a: (&'k str, &'k str)) -> OneRom<'k> {
        match self.root(a.0, a.1).filter(|_| self.has_layout()) {
            Some(r) => OneRom::Root(r),
            None => OneRom::Named(a.0, a.1),
        }
    }

    /// The parent of the family Game `game` is repacked with, or itself for a parent ([`Dat::family_parent`]); none for
    /// a Game laid out apart ([`LayoutIndex::apart`]) or one the DAT doesn't list.
    fn family_of(&self, game: &str) -> Option<usize> {
        let g = self.dat.game_index(game).filter(|&g| !self.apart(g))?;
        Some(self.family(g))
    }

    /// Whether Game `g` is laid out apart from its family, non-merged ([`Laid::apart`]): under a Set Layout, it is placed,
    /// or its parent is; without one, never.
    fn apart(&self, g: usize) -> bool {
        self.laid.apart[g]
    }

    /// The layout Game `g`'s ZIP is laid out in: the Set Layout, or non-merged for a Game laid out apart.
    fn layout_of(&self, g: usize) -> Option<SetLayout> {
        match self.apart(g) {
            true => self.layout.map(|_| SetLayout::NonMerged),
            false => self.layout,
        }
    }

    /// The parent of the family of Game `g`, by its index, or itself for a parent.
    fn family(&self, g: usize) -> usize {
        self.dat.family_parent(g).unwrap_or(g)
    }

    /// The Game and name of ROM `r`.
    fn key(&self, r: usize) -> (&'a str, &'a str) {
        let rom = &self.dat.roms[r];
        (self.dat.games[rom.game].as_str(), rom.name.as_str())
    }
}

/// A ROM as [`LayoutIndex::one_rom`] gives it: the ROM a Set Layout shares it as, or else its Game and name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OneRom<'a> {
    Root(usize),
    Named(&'a str, &'a str),
}

/// The files the Audit read, by the Game an entry of each holds or is named for: every file a Game's ROMs may be
/// in, so a search for a Game's files reads those and the unreadable ones, not every file the Audit read.
struct GameFiles<'a> {
    by_path: &'a BTreeMap<&'a str, Vec<&'a Entry>>,
    dat: &'a Dat,
    /// Each file with a Matched or Misnamed entry, by its payload: one holding a ROM of the Game ([`Matches::holds`]).
    holding: Holding<&'a str>,
    /// Each file with a Mismatched entry named for a ROM of the Game, by the Game.
    named: HashMap<&'a str, BTreeSet<&'a str>>,
    /// Each file with an Unreadable entry, which may be any Game's.
    unreadable: BTreeSet<&'a str>,
}

impl<'a> GameFiles<'a> {
    fn of(by_path: &'a BTreeMap<&'a str, Vec<&'a Entry>>, matches: &Matches<'a>) -> Self {
        let mut named: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        let mut unreadable = BTreeSet::new();
        let mut holds = Vec::new();
        for (path, entries) in by_path {
            for e in entries {
                match e.finding {
                    Finding::Matched | Finding::Misnamed => holds.push((*e, *path)),
                    Finding::Mismatched => {
                        if let Some(r) = &e.named_rom {
                            named.entry(r.game.as_str()).or_default().insert(path);
                        }
                    }
                    Finding::Unreadable => {
                        unreadable.insert(*path);
                    }
                    _ => {}
                }
            }
        }
        GameFiles {
            by_path,
            dat: matches.dat(),
            holding: matches.holding(holds),
            named,
            unreadable,
        }
    }

    /// The files the Audit read that may be game `game`'s, and those of `also` it read, in path order.
    fn candidates<'b>(
        &self,
        game: &str,
        also: impl IntoIterator<Item = &'b str>,
    ) -> Vec<(&'a &'a str, &'a Vec<&'a Entry>)>
    where
        'a: 'b,
    {
        let mut paths: BTreeSet<&str> = self.unreadable.iter().copied().collect();
        paths.extend(self.named.get(game).into_iter().flatten().copied());
        if let Some(g) = self.dat.game_index(game) {
            let roms = &self.dat.roms;
            let (from, to) = (
                roms.partition_point(|rom| rom.game < g),
                roms.partition_point(|rom| rom.game <= g),
            );
            for rom in &roms[from..to] {
                paths.extend(self.holding.of(rom).copied());
            }
        }
        paths.extend(also);
        let by_path = self.by_path;
        paths
            .into_iter()
            .filter_map(|path| by_path.get_key_value(path))
            .collect()
    }
}

/// Each Entry of the readable files of `usable` that `source` takes, by its payload, in the order of the files and
/// their entries: a Game's item looks up each ROM's copies here ([`CopiesByRom::of`]), not reading every file for each
/// Game.
fn copies_by_rom<'a>(
    usable: &BTreeMap<&'a str, Usable<'a>>,
    layout_index: &'a LayoutIndex<'a>,
    matches: &Matches,
    source: impl Fn(&'a str, &'a Entry) -> bool,
) -> CopiesByRom<'a, (&'a str, &'a Entry)> {
    let taken = (usable.iter().filter(|(_, file)| !file.unreadable)).flat_map(|(path, file)| {
        (file.entries.iter())
            .filter(|e| source(path, e))
            .map(|&entry| (entry, (*path, entry)))
    });
    CopiesByRom::new(layout_index, matches, taken)
}

/// What is filed with each Entry, by its payload, found by each ROM the Entry holds as [`LayoutIndex::one_rom`] gives
/// it: what a map from each ROM to each Entry holding it gives, without listing an Entry under every ROM it holds.
struct CopiesByRom<'a, T> {
    layout_index: &'a LayoutIndex<'a>,
    holding: Holding<(usize, T)>,
    /// Under a Set Layout, what is filed with each Entry, in the order filed, under each ROM a ROM it holds is one as
    /// ([`OneRom::Root`]): an Entry holding a ROM every Game of a family lists is filed once, under the one ROM they
    /// are, so that looking it up doesn't look up each of them.
    by_root: HashMap<usize, Vec<T>>,
}

impl<'a, T: Copy> CopiesByRom<'a, T> {
    fn new(
        layout_index: &'a LayoutIndex<'a>,
        matches: &Matches,
        entries: impl IntoIterator<Item = (&'a Entry, T)>,
    ) -> Self {
        let entries: Vec<(&Entry, T)> = entries.into_iter().collect();
        let mut by_root: HashMap<usize, Vec<T>> = HashMap::new();
        if layout_index.has_layout() {
            for &(entry, at) in &entries {
                let roots: BTreeSet<usize> = (matches.roms(entry).into_iter())
                    .filter_map(|r| {
                        let (game, name) = layout_index.key(r);
                        layout_index.root(game, name)
                    })
                    .collect();
                for root in roots {
                    by_root.entry(root).or_default().push(at);
                }
            }
        }
        CopiesByRom {
            layout_index,
            holding: matches.holding(
                (entries.into_iter().enumerate()).map(|(n, (entry, at))| (entry, (n, at))),
            ),
            by_root,
        }
    }

    /// What is filed with each Entry holding a ROM that is one with `game`'s ROM `rom` ([`LayoutIndex::same`]), once
    /// each, in the order filed.
    fn of(&self, (game, rom): (&str, &str)) -> Vec<T> {
        let dat = self.layout_index.dat;
        match self.layout_index.one_rom((game, rom)) {
            OneRom::Root(root) => self.by_root.get(&root).cloned().unwrap_or_default(),
            OneRom::Named(..) => {
                let mut found: Vec<(usize, T)> = roms_named(dat, game, rom)
                    .flat_map(|r| self.holding.of(&dat.roms[r]).copied())
                    .collect();
                found.sort_by_key(|(n, _)| *n);
                found.dedup_by_key(|(n, _)| *n);
                found.into_iter().map(|(_, at)| at).collect()
            }
        }
    }
}

/// Every file the Audit found holding each ROM ([`Matches::holds`]): a Matched, Misnamed or Conflicting Entry's.
struct FoundIn<'a> {
    dat: &'a Dat,
    holding: Holding<&'a str>,
}

impl<'a> FoundIn<'a> {
    fn new(matches: &Matches<'a>, entries: impl IntoIterator<Item = &'a Entry>) -> Self {
        FoundIn {
            dat: matches.dat(),
            holding: matches.holding(entries.into_iter().map(|e| (e, e.path.as_str()))),
        }
    }

    /// The files holding a ROM with ROM `r`'s Game and name, in path order; none when no file holds one.
    fn of(&self, r: usize) -> Option<BTreeSet<&'a str>> {
        let rom = &self.dat.roms[r];
        self.named(&self.dat.games[rom.game], &rom.name)
    }

    /// The files holding a ROM that `game` lists as `rom`, in path order; none when no file holds one.
    fn named(&self, game: &str, rom: &str) -> Option<BTreeSet<&'a str>> {
        let paths: BTreeSet<&str> = roms_named(self.dat, game, rom)
            .flat_map(|r| self.holding.of(&self.dat.roms[r]).copied())
            .collect();
        (!paths.is_empty()).then_some(paths)
    }
}

/// A file the Audit read the payload of, unchanged since.
struct Usable<'a> {
    entries: Vec<&'a Entry>,
    unreadable: bool,
}

/// For each Entry of `entries` whose payload the Audit matched, the ROMs that payload is ([`Matches::roms`]).
fn payloads<'e>(
    matches: &'e Matches,
    entries: &'e [&Entry],
) -> impl Iterator<Item = Vec<RomKey>> + 'e {
    let dat = matches.dat();
    entries.iter().filter(|e| matched(e.finding)).map(move |e| {
        (matches.roms(e).into_iter())
            .map(|r| {
                (
                    dat.games[dat.roms[r].game].clone(),
                    dat.roms[r].name.to_string(),
                )
            })
            .collect()
    })
}

/// Every payload the files `paths` hold, each by its Entries, by its checksums ([`Sums`]): its copy in that file.
fn copies_in<'a>(
    matches: &Matches,
    paths: impl Iterator<Item = (&'a str, &'a [&'a Entry])>,
    dat: &HashMap<RomKey, &Rom>,
) -> Copies<&'a str> {
    let mut copies = Copies::new();
    for (path, entries) in paths {
        for roms in payloads(matches, entries) {
            if let Some(sums) = Sums::of_payload(roms.iter().filter_map(|r| dat.get(r).copied())) {
                copies.insert(sums, path);
            }
        }
    }
    copies
}

/// Every ROM an applied item of `proposed` writes, exactly as its steps write it ([`writes_of`]), by the scope it
/// writes it in: its Game's.
fn produced_by<'a>(i: &Inputs, proposed: &[Proposed], scopes: &Scopes<'a>) -> Copies<Scope<'a>> {
    let mut produced = Copies::new();
    for p in proposed
        .iter()
        .filter(|p| p.item.chosen != RepairChoice::Leave)
    {
        let Some(game) = p.item.game.as_deref() else {
            continue;
        };
        for rom in writes_of(i, p).roms() {
            produced.insert(Sums::of_expected(&rom), scopes.game(game));
        }
    }
    produced
}

/// What the plan keeps of the ROMs the files it keeps aside hold.
struct Preserved<'a> {
    /// Every ROM of the DAT, by its Game and name.
    dat: &'a HashMap<RomKey, &'a Rom>,
    /// Every payload a usable file holds, by its checksums: one gone or changed since the Audit, or read only by its
    /// claim, holds none.
    held: &'a Copies<&'a str>,
    /// The scope of each file ([`Scope`]), which decides where a copy survives for it.
    scopes: &'a Scopes<'a>,
    /// Every ROM an applied item writes, by the scope it writes it in ([`produced_by`]).
    produced: Copies<Scope<'a>>,
    /// The files an applied item keeps aside.
    displaced: BTreeSet<&'a str>,
}

impl<'a> Preserved<'a> {
    /// What `proposed`, as chosen now, keeps.
    fn of(
        i: &Inputs,
        proposed: &'a [Proposed],
        dat: &'a HashMap<RomKey, &'a Rom>,
        held: &'a Copies<&'a str>,
        scopes: &'a Scopes<'a>,
    ) -> Self {
        Preserved {
            dat,
            held,
            scopes,
            produced: produced_by(i, proposed, scopes),
            displaced: proposed
                .iter()
                .filter(|p| p.item.chosen != RepairChoice::Leave)
                .flat_map(|p| p.displaces.iter().map(|(path, _)| path.as_str()))
                .collect(),
        }
    }

    /// The ROMs the file at `path` holds that would have no copy left in its scope once it is kept aside
    /// ([`Scope::survives_for`]): no file there that stays holds its payload, and no applied item writes it there, as a
    /// ROM of whichever Game, under whichever name.
    fn lost(&self, matches: &Matches, path: &str, file: &Usable) -> BTreeSet<RomKey> {
        let scope = self.scopes.file(path);
        let mut lost = BTreeSet::new();
        for rom in payloads(matches, &file.entries).flatten() {
            let kept = self.stays_beside(path, &rom)
                || (self.dat.get(&rom)).is_some_and(|r| {
                    self.produced
                        .any_where(&Sums::of(r), |at| at.survives_for(scope))
                });
            if !kept {
                lost.insert(rom);
            }
        }
        lost
    }

    /// Whether a file other than `path` that stays, where a copy survives for the file at `path`
    /// ([`Scope::survives_for`]), holds a copy of `rom`, as a ROM of whichever Game, under whichever name.
    fn stays_beside(&self, path: &str, rom: &RomKey) -> bool {
        let scope = self.scopes.file(path);
        self.dat.get(rom).is_some_and(|r| {
            self.held.any_where(&Sums::of(r), |p| {
                p != path && !self.displaced.contains(p) && self.scopes.file(p).survives_for(scope)
            })
        })
    }
}

/// Keeps every file holding a ROM of a present Game outside the Coverage where it is (ADR 0021): no other Game's item
/// keeps it aside, moves it, or deletes it once converted. Such a Game is never filled, so the file may be all it has.
/// An item that reads it copies from it instead; one that must put its Game where the file is is dropped, with why.
fn keep_uncovered(
    i: &Inputs,
    by_path: &BTreeMap<&str, Vec<&Entry>>,
    reported: &HashMap<&str, &stage_select_api::report::Game>,
    proposed: &mut Vec<Proposed>,
    notes: &mut Vec<String>,
) {
    let present_outside = |g: &str| {
        !(i.covers)(g)
            && reported
                .get(g)
                .is_some_and(|r| r.status != stage_select_api::GameStatus::Missing)
    };
    if !reported.keys().any(|g| present_outside(g)) {
        return;
    }
    let dat = i.matches.dat();
    // The Games outside the Coverage, present, of the ROMs the file at `path` holds, worked out for each file asked
    // about rather than for every file.
    let kept_for = |path: &str| -> BTreeSet<&str> {
        (by_path.get(path).into_iter().flatten())
            .flat_map(|e| i.matches.roms(e))
            .map(|r| dat.games[dat.roms[r].game].as_str())
            .filter(|g| present_outside(g))
            .collect()
    };
    proposed.retain_mut(|p| {
        let Some(game) = p.item.game.clone() else {
            return true;
        };
        let others = |path: &str| -> Vec<&str> {
            (kept_for(path).into_iter())
                .filter(|g| *g != game)
                .collect()
        };
        let mut kept: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        let mut keep = |path: &str| {
            let games = others(path);
            let found = !games.is_empty();
            if found {
                kept.insert(path.to_owned(), games);
            }
            found
        };
        // Where the item puts its Game: a file there that must stay leaves it nowhere to go.
        let mut targets: Vec<&str> = p.target.iter().map(|(t, _)| t.as_str()).collect();
        if let Some(Proposal::Folder { parts }) = &p.proposal {
            targets.extend(parts.iter().map(|part| match part {
                Part::Build { target, .. } | Part::Fill { target, .. } => target.as_str(),
                Part::Rename { to, .. } => to.as_str(),
            }));
        }
        if let Some(path) = targets.into_iter().find(|t| keep(t)) {
            notes.push(format!(
                "{game} is left as it is: {path} is in the way, and {} still holds it, outside your coverage",
                kept[path].join(", ")
            ));
            return false;
        }
        p.displaces.retain(|(path, _)| !keep(path));
        p.converts.retain(|path| !keep(path));
        let member_of = |from: &str, rom: &ExpectedRom| {
            by_path.get(from).and_then(|entries| {
                entries
                    .iter()
                    .find(|e| roms_named(dat, &game, &rom.name).any(|r| i.matches.holds(e, r)))
                    .and_then(|e| e.member.clone())
            })
        };
        let mut copied = None;
        match &mut p.proposal {
            Some(Proposal::Rename { from, roms }) if keep(from) => {
                copied = Some(from.clone());
                let roms = roms
                    .iter()
                    .map(|rom| RepairRom {
                        rom: rom.clone(),
                        from: from.clone(),
                        member: member_of(from, rom),
                        cue_pack: None,
                    })
                    .collect();
                p.proposal = Some(Proposal::Build { roms });
            }
            Some(Proposal::Folder { parts }) => {
                for part in parts.iter_mut() {
                    if let Part::Rename { from, to, rom } = part
                        && keep(from)
                    {
                        *part = Part::Build {
                            target: to.clone(),
                            rom: RepairRom {
                                rom: rom.clone(),
                                from: from.clone(),
                                member: None,
                                cue_pack: None,
                            },
                        };
                    }
                }
            }
            _ => {}
        }
        if let (Some(from), Some((target, _))) = (copied, &p.target) {
            p.item.summary = format!("write {target} from {from}");
        }
        if !kept.is_empty() {
            let stays: Vec<String> = kept
                .iter()
                .map(|(path, games)| format!("{path} stays for {}", games.join(", ")))
                .collect();
            p.item.summary = format!(
                "{}; {}, outside your coverage",
                p.item.summary,
                stays.join("; ")
            );
        }
        true
    });
}

/// What a payload is, whatever ROM it is named or matched as: its size and the checksums the DAT gives for it, each
/// lowercase. A copy of a ROM is any payload with its checksums, as a ROM of whichever Game, under whichever name.
#[derive(Debug, Clone)]
struct Sums {
    size: u64,
    crc: Option<String>,
    md5: Option<String>,
    sha1: Option<String>,
    sha256: Option<String>,
}

/// One checksum of a [`Sums`], by which [`Copies`] finds a copy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Sum {
    Crc(String),
    Md5(String),
    Sha1(String),
    Sha256(String),
}

impl Sums {
    fn of(rom: &Rom) -> Self {
        Self::new(
            rom.size,
            [&rom.crc, &rom.md5, &rom.sha1, &rom.sha256].map(Option::as_deref),
        )
    }

    fn of_expected(rom: &ExpectedRom) -> Self {
        Self::new(
            rom.size,
            [&rom.crc, &rom.md5, &rom.sha1, &rom.sha256].map(Option::as_deref),
        )
    }

    fn new(size: u64, [crc, md5, sha1, sha256]: [Option<&str>; 4]) -> Self {
        let lower = |s: Option<&str>| s.map(str::to_ascii_lowercase);
        Sums {
            size,
            crc: lower(crc),
            md5: lower(md5),
            sha1: lower(sha1),
            sha256: lower(sha256),
        }
    }

    /// The bytes of a payload the Audit matched as each of `roms`: their size, with every checksum any of them gives.
    fn of_payload<'r>(roms: impl IntoIterator<Item = &'r Rom>) -> Option<Self> {
        roms.into_iter().map(Sums::of).reduce(|mut a, b| {
            a.crc = a.crc.or(b.crc);
            a.md5 = a.md5.or(b.md5);
            a.sha1 = a.sha1.or(b.sha1);
            a.sha256 = a.sha256.or(b.sha256);
            a
        })
    }

    /// Every checksum it gives.
    fn keys(&self) -> Vec<Sum> {
        [
            self.crc.clone().map(Sum::Crc),
            self.md5.clone().map(Sum::Md5),
            self.sha1.clone().map(Sum::Sha1),
            self.sha256.clone().map(Sum::Sha256),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// Whether bytes that are these are also `rom`, as the DAT pins it: the same size, with every checksum `rom` gives
    /// also given here, and alike.
    fn pins(&self, rom: &Sums) -> bool {
        let covered = |here: &Option<String>, its: &Option<String>| its.is_none() || here == its;
        self.size == rom.size
            && covered(&self.crc, &rom.crc)
            && covered(&self.md5, &rom.md5)
            && covered(&self.sha1, &rom.sha1)
            && covered(&self.sha256, &rom.sha256)
    }
}

/// Copies of payloads, each with where it is, found by their checksums ([`Sums`]).
struct Copies<T> {
    copies: Vec<(Sums, T)>,
    /// Each copy, by its index, under each checksum it gives.
    by_key: HashMap<Sum, Vec<usize>>,
}

impl<T: Copy> Copies<T> {
    fn new() -> Self {
        Copies {
            copies: Vec::new(),
            by_key: HashMap::new(),
        }
    }

    fn insert(&mut self, sums: Sums, at: T) {
        for sum in sums.keys() {
            self.by_key.entry(sum).or_default().push(self.copies.len());
        }
        self.copies.push((sums, at));
    }

    /// Whether a copy of `rom` is where `at` accepts ([`Copies::of`]).
    fn any_where(&self, rom: &Sums, at: impl Fn(T) -> bool) -> bool {
        self.of(rom).any(at)
    }

    /// Where each copy of `rom` is ([`Copies::of`]).
    fn all_where(&self, rom: &Sums) -> Vec<T> {
        self.of(rom).collect()
    }

    /// Where each copy of `rom` is, in turn. A ROM the DAT gives no checksum for has none: no bytes are known to be it.
    fn of<'s>(&'s self, rom: &'s Sums) -> impl Iterator<Item = T> + 's {
        // A copy of it gives every checksum it gives, the first among them included.
        let first = rom.keys().into_iter().next();
        (first
            .and_then(|first| self.by_key.get(&first))
            .into_iter()
            .flatten())
        .map(|&n| &self.copies[n])
        .filter(|(sums, _)| sums.pins(rom))
        .map(|(_, here)| *here)
    }
}

/// How a Game is repaired.
enum Proposal {
    /// Written from ROMs read in the Source Set.
    Build { roms: Vec<RepairRom> },
    /// A file already as it should be but for its name, renamed once it is read again as the Game's ROMs.
    Rename {
        from: String,
        roms: Vec<ExpectedRom>,
    },
    /// A loose folder, written file by file: each ROM's file built or renamed into place, unless it is already.
    Folder { parts: Vec<Part> },
    /// Filled from the ingest candidate at this index.
    Fill { candidate: usize },
}

/// How one file of a loose folder is put in place.
enum Part {
    /// Written from a ROM read in the Source Set or a cue pack.
    Build { target: String, rom: RepairRom },
    /// A loose file that is the ROM, renamed into place once it is read again as it.
    Rename {
        from: String,
        to: String,
        rom: ExpectedRom,
    },
    /// Moved or extracted into place from the ingest candidate at this index.
    Fill {
        target: String,
        rom: ExpectedRom,
        candidate: usize,
    },
}

/// A loose file that is a Game's one ROM under another name, holding nothing another Game needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MisnamedLoose {
    /// Exactly the ROM: renamed into place.
    Exact,
    /// The ROM after a Header of this many bytes, which the DAT leaves out: written again, Header and all.
    Headered(u64),
}

/// A proposed change, with the files it keeps aside.
struct Proposed {
    item: RepairItem,
    proposal: Option<Proposal>,
    /// The files it keeps aside, each with why.
    displaces: Vec<(String, String)>,
    /// The Game it makes whole.
    produces: Option<String>,
    /// Whether the files it displaces must leave a copy of each ROM they hold.
    checked: bool,
    /// Where it writes its Game, and whether as a loose file; none for a loose folder, whose parts say.
    target: Option<(String, bool)>,
    /// The originals a conversion reads, which it may delete once its converted files are verified.
    converts: Vec<String>,
    /// The disc of a placed release it releases, and what becomes of its CHD.
    release: Option<Released>,
}

impl Proposed {
    /// The files it takes from where they are: those it keeps aside or converts, and those it renames into place.
    fn takes(&self) -> impl Iterator<Item = &str> {
        let renames: Vec<&str> = match &self.proposal {
            Some(Proposal::Rename { from, .. }) => vec![from.as_str()],
            Some(Proposal::Folder { parts }) => parts
                .iter()
                .filter_map(|p| match p {
                    Part::Rename { from, .. } => Some(from.as_str()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        self.displaces
            .iter()
            .map(|(path, _)| path.as_str())
            .chain(self.converts.iter().map(String::as_str))
            .chain(renames)
    }
}

fn entry_key(entry: &Entry) -> String {
    match &entry.member {
        Some(member) => format!("entry:{}#{member}", entry.path),
        None => format!("entry:{}", entry.path),
    }
}

fn entry_label(entry: &Entry) -> String {
    match &entry.member {
        Some(member) => format!("{} ({member})", entry.path),
        None => entry.path.clone(),
    }
}

pub(super) fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder holding `path`, relative to the Source Set's folder.
fn base_name_dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Whether a ROM named `name` is a `.cue` sheet.
pub(crate) fn is_cue(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("cue"))
}

/// How a repair stores each Game of the DAT, by its index, writing `wanted` of it as [`placement_writing`] says (ADR
/// 0010), with why it is not stored as the policy says; none for a Game with no ROMs in `wanted` to write. Every disc
/// of a release is stored alike, whatever the policy: when one can't be stored as it says, as when one disc has more
/// ROMs than a loose file holds, every disc stays TorrentZip.
fn placements_of(
    dat: &Dat,
    storage: Storage,
    layout_index: &LayoutIndex,
    wanted: &[Vec<ExpectedRom>],
) -> Vec<Option<(Placement, Option<&'static str>)>> {
    let storage = storage.of_dat(dat.is_arcade());
    let mut placed: Vec<Option<(Placement, Option<&'static str>)>> = (0..dat.games.len())
        .map(|index| {
            let roms = &wanted[index];
            let listed = layout_index.listed(index);
            let written: Vec<&str> = roms.iter().map(|r| r.name.as_str()).collect();
            (!roms.is_empty())
                .then(|| placement_writing(storage, &dat.games[index], &listed, &written))
        })
        .collect();
    let mut formats: BTreeMap<String, HashSet<StorageFormat>> = BTreeMap::new();
    for (p, game) in placed.iter().zip(&dat.games) {
        if let Some((placed, _)) = p {
            formats
                .entry(release_of(game))
                .or_default()
                .insert(placed.format());
        }
    }
    for (p, game) in placed.iter_mut().zip(&dat.games) {
        if let Some((placed, _)) = p
            && placed.format() != StorageFormat::TorrentZip
            && formats[&release_of(game)].len() > 1
        {
            *p = Some((
                Placement::TorrentZip(format!("{game}.zip")),
                Some(RELEASE_STAYS_ZIP),
            ));
        }
    }
    placed
}

/// Why `items`, as chosen, would repair one disc of a release while leaving another, which would store the discs of
/// one game apart; none when every disc of each release is chosen alike.
pub(crate) fn split_release(items: &[RepairItem]) -> Option<String> {
    let mut seen: BTreeMap<String, (&str, bool)> = BTreeMap::new();
    for item in items.iter().filter(|it| it.key.starts_with("game:")) {
        let Some(game) = item.game.as_deref() else {
            continue;
        };
        let applied = item.chosen != RepairChoice::Leave;
        match seen.get(&release_of(game)) {
            Some((other, was)) if *was != applied => {
                let (repaired, left) = match applied {
                    true => (game, *other),
                    false => (*other, game),
                };
                return Some(format!(
                    "{left} would be left as it is while {repaired} is repaired, and every disc of a game is \
                     repaired alike, so they are stored alike; choose the same for both"
                ));
            }
            Some(_) => {}
            None => {
                seen.insert(release_of(game), (game, applied));
            }
        }
    }
    None
}

/// How the files holding game `game`'s ROMs, by the Audit, are stored; `None` for a file of it whose format can't
/// be told, as an unreadable one where the Game's ZIP, loose folder (the folder itself, as an Audit reports an
/// unreadable directory, or a file in it) or a ROM of it would be.
fn stored_formats(
    game_files: &GameFiles,
    matches: &Matches,
    index: usize,
) -> HashSet<Option<StorageFormat>> {
    let dat = matches.dat();
    let game = dat.games[index].as_str();
    let zip = format!("{game}.zip");
    let folder = format!("{game}/");
    let roms = roms_of(dat, index);
    game_files
        .candidates(game, [])
        .into_iter()
        .filter_map(|(path, entries)| {
            let holds = entries.iter().any(|e| match e.finding {
                Finding::Matched | Finding::Misnamed => matches.holds_of(e, index),
                Finding::Mismatched => e.named_rom.as_ref().is_some_and(|r| r.game == game),
                _ => false,
            });
            if !holds {
                let name = base_name(path);
                let unreadable = entries.iter().any(|e| e.finding == Finding::Unreadable)
                    && (name == zip
                        || name == game
                        || path.starts_with(&folder)
                        || roms.iter().any(|r| r.name == name));
                return unreadable.then_some(None);
            }
            // An archive is a ZIP wherever it is; a file nested in a folder is a loose folder's only when it is
            // the Game's.
            let archive = entries.iter().any(|e| e.member.is_some()) || name_is_zip(path);
            Some(Some(match (archive, path.contains('/')) {
                (true, _) => StorageFormat::TorrentZip,
                (false, true) if path.starts_with(&folder) => StorageFormat::LooseFolder,
                (false, true) => return Some(None),
                (false, false) => StorageFormat::Loose,
            }))
        })
        .collect()
}

/// Whether `path` names a ZIP archive.
fn name_is_zip(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("zip"))
}

/// A game item, by its index in `proposed`, that would store its disc otherwise than another disc of its release no
/// applied item repairs, which stays stored as it is, with that other disc's name; none when no release is split. A
/// disc already stored as the policy says, `good`, is taken as stored so.
fn release_split_by_unrepaired(
    i: &Inputs,
    layout_index: &LayoutIndex,
    wanted: &[Vec<ExpectedRom>],
    game_files: &GameFiles,
    good: &BTreeSet<String>,
    proposed: &[Proposed],
    released: &BTreeMap<String, Vec<(String, Released)>>,
) -> Option<(usize, String)> {
    let placements = placements_of(i.dat, i.storage, layout_index, wanted);
    let repaired: HashMap<&str, usize> = proposed
        .iter()
        .enumerate()
        .filter(|(_, p)| p.item.key.starts_with("game:") && p.item.chosen != RepairChoice::Leave)
        .filter_map(|(n, p)| Some((p.produces.as_deref()?, n)))
        .collect();
    // Each disc of each release: the item repairing it, if any, its name, and how it is stored once repaired.
    type Disc<'a> = (Option<usize>, &'a str, HashSet<Option<StorageFormat>>);
    let mut releases: BTreeMap<String, Vec<Disc>> = BTreeMap::new();
    for (index, game) in i.dat.games.iter().enumerate() {
        // A release released from where it is placed is released whole.
        if released.contains_key(&release_of(game)) {
            continue;
        }
        let formats = match (repaired.get(game.as_str()), &placements[index]) {
            (Some(_), Some((placed, _))) => HashSet::from([Some(placed.format())]),
            (None, Some((placed, _))) if good.contains(game) => {
                HashSet::from([Some(placed.format())])
            }
            _ => stored_formats(game_files, i.matches, index),
        };
        if !formats.is_empty() {
            releases.entry(release_of(game)).or_default().push((
                repaired.get(game.as_str()).copied(),
                game,
                formats,
            ));
        }
    }
    releases.values().find_map(|discs| {
        discs.iter().find_map(|(repairing, _, formats)| {
            let repairing = (*repairing)?;
            discs
                .iter()
                .find(|(other, _, stays)| other.is_none() && stays != formats)
                .map(|(_, stays, _)| (repairing, stays.to_string()))
        })
    })
}

/// Leaves every other disc of the release of game item `left`, which is left, saying why.
fn leave_release(proposed: &mut [Proposed], left: usize) {
    leave_alike(
        proposed,
        left,
        |a, b| release_of(a) == release_of(b),
        |game| {
            format!(
                "left as it is: {game}, another disc of the same game, is left as it is, and every disc of a game is \
             repaired alike"
            )
        },
    );
}

/// Leaves what must be left with game item `left`, which is left: every other disc of its release, and under a Set
/// Layout every other Game of its family, which is repacked towards its layout whole (ADR 0026), never left half in
/// one layout and half in another.
fn leave_together(proposed: &mut [Proposed], layout_index: &LayoutIndex, left: usize) {
    leave_release(proposed, left);
    leave_family(proposed, layout_index, left);
}

/// Under a Set Layout, leaves every other Game of the family of game item `left`, which is left; the items it left.
fn leave_family(proposed: &mut [Proposed], layout_index: &LayoutIndex, left: usize) -> Vec<usize> {
    if !layout_index.has_layout() {
        return Vec::new();
    }
    let family = |game: &str| layout_index.family_of(game);
    leave_alike(
        proposed,
        left,
        |a, b| family(a).is_some() && family(a) == family(b),
        |game| {
            format!(
                "left as it is: {game}, of the same family, is left as it is, and a family is repacked into your set \
                 layout whole"
            )
        },
    )
}

/// Under a Set Layout, the refusal when a Game you chose to repair (`chose`, by its item's key) is of the family of a
/// left item among `left`, which would leave the family half in one layout; none otherwise.
fn split_family(
    proposed: &[Proposed],
    layout_index: &LayoutIndex,
    chose: impl Fn(&str) -> bool,
    mut left: impl Iterator<Item = usize>,
) -> Option<String> {
    if !layout_index.has_layout() {
        return None;
    }
    let family = |p: &Proposed| {
        p.item
            .game
            .as_deref()
            .and_then(|g| layout_index.family_of(g))
    };
    left.find_map(|n| {
        let kept = &proposed[n];
        if kept.item.chosen != RepairChoice::Leave {
            return None;
        }
        let of = family(kept)?;
        let repaired = proposed.iter().find(|p| {
            p.item.key.starts_with("game:")
                && p.item.chosen != RepairChoice::Leave
                && chose(&p.item.key)
                && family(p) == Some(of)
        })?;
        Some(format!(
            "{} would be left as it is while {} is repaired, and a family is repacked into your set layout whole; \
             choose the same for both",
            kept.item.game.as_deref()?,
            repaired.item.game.as_deref()?,
        ))
    })
}

/// Leaves every other game item whose Game is `alike` the Game of game item `left`, which is left, with the note
/// `why` gives for it; the items it left.
fn leave_alike(
    proposed: &mut [Proposed],
    left: usize,
    alike: impl Fn(&str, &str) -> bool,
    why: impl Fn(&str) -> String,
) -> Vec<usize> {
    let Some(game) = proposed[left].item.game.clone() else {
        return Vec::new();
    };
    let mut changed = Vec::new();
    for (n, p) in proposed.iter_mut().enumerate() {
        if n != left
            && p.item.key.starts_with("game:")
            && p.item.chosen != RepairChoice::Leave
            && p.item.game.as_deref().is_some_and(|g| alike(g, &game))
        {
            p.item.chosen = RepairChoice::Leave;
            p.item.note = Some(why(&game));
            changed.push(n);
        }
    }
    changed
}

/// Whether the placed CHD at `path` is healthy: every Entry of it Matched on Payload Evidence, and its Game Complete
/// on them.
fn healthy_chd(i: &Inputs, path: &str) -> bool {
    healthy_placed_chd(i.report, i.placed_files, path)
}

/// Whether the placed CHD at `path` is healthy as `report` found it ([`healthy_chd`]), the Game each placed file is of
/// by its path being `placed_files`.
fn healthy_placed_chd(report: &Report, placed_files: &HashMap<String, String>, path: &str) -> bool {
    let mut entries = report.entries.iter().filter(|e| e.path == path).peekable();
    entries.peek().is_some()
        && entries.all(|e| {
            e.finding == Finding::Matched
                && e.evidence
                    .as_ref()
                    .is_some_and(|ev| ev.level == EvidenceLevel::Payload)
        })
        && placed_files.get(path).is_some_and(|game| {
            report.games.iter().any(|g| {
                g.name == *game
                    && g.status == stage_select_api::GameStatus::Complete
                    && g.claimed_roms.is_empty()
            })
        })
}

/// The placed releases a repair releases (ADR 0023), each disc of each with what becomes of its CHD: every release
/// one of whose CHDs the Audit read as it is now and found damaged, or one of whose CHDs is gone, while each other CHD
/// of it the Audit read as it is now. A release is released whole: every CHD of it still there is set aside, healthy
/// or not, and a gone one leaves nothing to set aside; one every CHD of which is gone is released for the files laid
/// out beside them, and only when there are some. A release one of whose CHDs the Audit didn't read as it is now, as
/// when it changed since or was read only by its claim, is not released, and needs review.
fn releases(
    i: &Inputs,
    by_path: &BTreeMap<&str, Vec<&Entry>>,
    usable: &BTreeMap<&str, Usable>,
) -> BTreeMap<String, Vec<(String, Released)>> {
    let mut discs: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for path in i.placed_chds {
        if let Some(game) = i.placed_files.get(path) {
            discs
                .entry(release_of(game))
                .or_default()
                .push((game.clone(), path.clone()));
        }
    }
    let mut released = BTreeMap::new();
    for (release, mut chds) in discs {
        chds.sort();
        let mut freed = Vec::new();
        let mut proven = true;
        for (game, path) in &chds {
            let read = by_path.contains_key(path.as_str());
            let how = match (read, usable.contains_key(path.as_str())) {
                (false, _) if !i.files.contains_key(path) => Some(Freed::Gone),
                (true, true) if healthy_chd(i, path) => Some(Freed::Healthy),
                (true, true) => {
                    proven &= usable.get(path.as_str()).is_some_and(|u| !u.unreadable);
                    Some(Freed::Damaged)
                }
                _ => None,
            };
            freed.push((game, path, how));
        }
        let how: Vec<Option<Freed>> = freed.iter().map(|(_, _, how)| *how).collect();
        let found = Release {
            release: &release,
            discs: &chds,
            how: &how,
            beside: i.beside.contains_key(&release),
        };
        if !found.released(i.dat, i.report, i.placed_files) {
            continue;
        }
        let several = i
            .dat
            .games
            .iter()
            .filter(|g| release_of(g) == release)
            .count()
            > 1;
        let mut beside = i
            .beside
            .get(&release)
            .map(|files| files.iter().map(|(path, _)| path.clone()).collect())
            .unwrap_or_default();
        let discs = freed
            .into_iter()
            .map(|(game, chd, how)| {
                (
                    game.clone(),
                    Released {
                        release: release.clone(),
                        chd: chd.clone(),
                        freed: how.expect("settled"),
                        several,
                        beside: std::mem::take(&mut beside),
                        proven,
                    },
                )
            })
            .collect();
        released.insert(release, discs);
    }
    released
}

/// A placed release as a repair finds it, for whether it releases it ([`releases`]).
struct Release<'a> {
    release: &'a str,
    /// Each placed CHD of it, by its Game and path.
    discs: &'a [(String, String)],
    /// What becomes of each of them once released, in the same order: `None` for one the Audit didn't read as it is
    /// now.
    how: &'a [Option<Freed>],
    /// Whether a file is laid out beside its CHDs.
    beside: bool,
}

impl Release<'_> {
    /// Whether a repair releases it: every CHD of it read as it is now, and one damaged or gone, or a disc of it set
    /// aside before, and a CHD of it there or a file beside them. `report` is the Audit, and `placed_files` the Game
    /// each placed file is of, by its path in it.
    fn released(&self, dat: &Dat, report: &Report, placed_files: &HashMap<String, String>) -> bool {
        let unsettled = self.how.iter().any(Option::is_none);
        // A disc of the release placed no longer, and missing from the Source Set, was set aside by a repair that
        // stopped short of the rest of it: the release is released again, whole.
        let parted = dat.games.iter().any(|g| {
            release_of(g) == self.release
                && !self.discs.iter().any(|(game, _)| game == g)
                && !placed_files.values().any(|placed| placed == g)
                && (report.games.iter())
                    .any(|s| s.name == *g && s.status == stage_select_api::GameStatus::Missing)
        });
        let damaged = parted
            || (self.how.iter()).any(|how| matches!(how, Some(Freed::Damaged | Freed::Gone)));
        // A release every CHD of which is gone is released only for what is laid out beside them: its records are
        // dropped as the last of that is set aside. With nothing beside them, each disc is filled as any Placed Game
        // with no file left is.
        let present =
            (self.how.iter()).any(|how| matches!(how, Some(Freed::Damaged | Freed::Healthy)));
        !unsettled && damaged && (present || self.beside)
    }
}

/// What releasing disc `game` of a placed release, as `r` says, means for the Operator.
fn released_note(game: &str, r: &Released) -> String {
    let (chd, release) = (&r.chd, &r.release);
    let found = match r.freed {
        Freed::Damaged if !r.proven => format!(
            "{chd} is the only copy of {game}, and the audit couldn't read every track of it. A damaged CHD does \
             that, but so does a file that can't be read for another reason, such as its permissions or a failing \
             disk, so it is left as it is unless you choose otherwise. Audit it fully again once that is put right; if \
             it still can't be read, choose to set it aside."
        ),
        Freed::Damaged => format!("{chd} is the only copy of {game}, and it didn't verify."),
        Freed::Healthy if !r.proven => format!(
            "{chd} is the only copy of {game}. It verified, but the audit couldn't read another disc of {release}, so \
             every disc is left as it is unless you choose otherwise."
        ),
        Freed::Healthy => format!(
            "{chd} is the only copy of {game}. It verified, but another disc of {release} didn't, or is gone."
        ),
        Freed::Gone => {
            format!("{chd}, the only copy of {game}, is gone: there is nothing of it to set aside.")
        }
    };
    // Left by default unless the damage is proven, so what setting aside does is said as the Operator's choice.
    let (this, then) = match r.proven {
        true => (
            "this sets",
            format!("This repair only sets files aside, so {game} is then missing"),
        ),
        false => (
            "if you choose to, this sets",
            format!("A repair only sets files aside, so once they are, {game} is missing"),
        ),
    };
    let aside = match (r.several, r.freed) {
        // A release of one disc whose CHD is gone is released only for the files laid out beside it, and by default.
        (false, Freed::Gone) => {
            "This sets the files laid out beside it aside in your source set's kept files, where you can delete \
             them once you no longer need them"
                .to_owned()
        }
        (false, _) => format!(
            "A repair can't fix a CHD in place, so {this} it aside in your source set's kept files, where you can \
             delete it once you no longer need it"
        ),
        (true, _) => format!(
            "A repair can't fix a CHD in place, and a repair never sets one disc of a game aside alone, so {this} \
             every disc of {release} aside in your source set's kept files, each CHD as it is, with the files laid out beside them, \
             where you can delete them once you no longer need them"
        ),
    };
    // An ingest folder's copy of a healthy disc was assessed as already held while its CHD was placed.
    let rescan = match r.freed {
        Freed::Healthy => {
            " A copy of it in an ingest folder found while it was placed counts as already held, so scan that folder \
             again after the audit."
        }
        _ => "",
    };
    format!(
        "{found} {aside}. {then}: with a good copy of it in an ingest folder, the next repair after the audit this one \
         queues rebuilds it in your source set, and the next build places it again.{rescan}"
    )
}

/// Whether the ingest candidate `c` holds Disks of its Game: a CHD of a folder of Disks, which fills only them.
fn fills_disks(dat: &Dat, c: &FillCandidate) -> bool {
    c.matched
        .roms
        .iter()
        .any(|m| dat.lists_disk(&c.matched.game, &m.rom))
}

/// Proposes filling each Disk the Audit found missing from an Ingest Folder item that holds it, a CHD its read proved
/// when it was assessed (ADR 0026, ADR 0035): moved as it is into a family's folder, `<parent>/<disk>.chd`, that of the
/// furthest of its ancestors that lists it, its parent or its BIOS, under that one's name for it. A file there that
/// holds nothing of it, such as a delta or an older CHD, is kept aside for it; one the Audit didn't read as it is now
/// leaves it as it is. One Ingest Folder item may fill several Disks, each its own plan item: every fill from it but
/// the last copies it ([`leave_for_later_fills`]). Each Ingest Folder item a Disk is filled from goes into `used`, so
/// that no Game's fill reads it too, and each that would fill a Disk left as it is into `held_back`.
/// Returns each Game a missing Disk no item holds leaves Incomplete, with what would fill it.
#[allow(clippy::too_many_arguments)]
fn disk_fills<'p>(
    i: &Inputs,
    looked: &Looked,
    usable: &BTreeMap<&'p str, Usable>,
    left_conflicts: &BTreeSet<&str>,
    used: &mut BTreeSet<i64>,
    held_back: &mut BTreeSet<i64>,
    referenced: &mut BTreeSet<&'p str>,
    proposed: &mut Vec<Proposed>,
    notes: &mut Vec<String>,
) -> Vec<LeftIncomplete> {
    let mut left = Vec::new();
    for (target, disks) in missing_disks(i.report, i.dat, i.covers) {
        let disks = &disks;
        // An item already filling another Disk may fill this one too, as a Disk's item is never a Game's.
        let Some(candidate) = (i.candidates.iter()).position(|c| holds_disk(i.dat, c, disks))
        else {
            // Nothing holds it: each Game it leaves Incomplete says so, and what would fill it.
            add_left(&mut left, disk_reasons(looked, disks));
            continue;
        };
        let c = &i.candidates[candidate];
        let rom = disks
            .iter()
            .find(|d| c.matched.game == i.dat.games[d.game])
            .expect("the disk it matched");
        let game = &i.dat.games[rom.game];
        let mut displaces = Vec::new();
        if i.files.contains_key(&target) {
            match usable.get_key_value(target.as_str()) {
                Some((path, _)) if !left_conflicts.contains(path) => {
                    referenced.insert(path);
                    displaces.push((target.clone(), format!("{target} was written in its place")));
                }
                Some(_) => {
                    notes.push(format!(
                        "{target} is left as it is: it holds a conflicting entry you chose to leave; choose to keep \
                         that entry aside to fill it"
                    ));
                    held_back.insert(c.item.id);
                    continue;
                }
                None => {
                    notes.push(format!(
                        "{target} is left as it is: the audit did not read it as it is now, so it isn't filled from \
                         {} in ingest folder {}",
                        c.item.name, c.root
                    ));
                    held_back.insert(c.item.id);
                    continue;
                }
            }
        }
        used.insert(c.item.id);
        let from = format!("{} in ingest folder {}", c.item.name, c.root);
        let (kind, summary) = match displaces.is_empty() {
            true => (RepairKind::Fill, format!("write {target} from {from}")),
            false => (
                RepairKind::Replace,
                format!("set {target} aside, and write it from {from}"),
            ),
        };
        proposed.push(Proposed {
            item: RepairItem {
                key: format!("disk:{target}"),
                ..game_item(game, &target, kind, summary)
            },
            proposal: Some(Proposal::Folder {
                parts: vec![Part::Fill {
                    target: target.clone(),
                    rom: ExpectedRom {
                        name: target.rsplit('/').next().unwrap_or(&target).to_owned(),
                        ..i.dat.expected(rom)
                    },
                    candidate,
                }],
            }),
            displaces,
            produces: None,
            checked: true,
            target: None,
            converts: Vec::new(),
            release: None,
        });
    }
    left
}

/// The ROMs each Game's ZIP or folder holds once repaired, by the Game's index, as the Set Layout lays them out (ADR
/// 0026), and each one's index in the DAT: each it needs, and each other one (ADR 0025) that a file holds where a copy
/// survives for the Game's scope ([`Scope::survives_for`]), or an Ingest Folder item or a cue pack holds. One it
/// doesn't need that none holds never keeps the Game from being repaired. A Game the layout gives no container of its
/// own, a merged clone, has none. A Disk is never one: it stays a CHD of its own in its family's folder (ADR 0026),
/// filled there by [`disk_fills`].
fn wanted_roms(
    dat: &Dat,
    layout_index: &LayoutIndex,
    scopes: &Scopes,
    found_in: &FoundIn,
    candidates: &[FillCandidate],
    cues: &[CueSheet],
) -> (Vec<Vec<ExpectedRom>>, Vec<Vec<usize>>) {
    let mut wanted = vec![Vec::new(); dat.games.len()];
    let mut owners = vec![Vec::new(); dat.games.len()];
    for (index, laid) in layout_index.laid.roms.iter().enumerate() {
        // A file holds a ROM for this Game only where a copy there survives for its scope ([`Scope::survives_for`]).
        let scope = scopes.game(&dat.games[index]);
        for &r in laid.iter().flatten().filter(|&&r| !dat.roms[r].disk) {
            let rom = &dat.roms[r];
            let expected = dat.expected(rom);
            let game = &dat.games[rom.game];
            let held = || {
                (found_in.of(r))
                    .is_some_and(|by| by.iter().any(|p| scopes.file(p).survives_for(scope)))
                    || candidates.iter().any(|c| {
                        c.matched.game == *game && c.matched.roms.iter().any(|m| rom.name == m.rom)
                    })
                    || cues.iter().any(|c| c.is(&expected))
            };
            if rom.needed() || held() {
                wanted[index].push(expected);
                owners[index].push(r);
            }
        }
    }
    (wanted, owners)
}

/// The nodump ROM, by its name and Game, whose name `entry` has, when no file can match that ROM (ADR 0025): the
/// ROM [`Holders::nodump_named`] gives, or one the ZIP or folder holding it may hold in whichever Set Layout it was
/// stored in ([`LayoutIndex::nodump_listed`]), whatever the Entry's payload is, even when it matches another ROM of
/// that name; or else the one a Mismatched Entry is named for, when the Audit found it has no good dump known.
fn not_dumped<'a>(
    dat: &'a Dat,
    holders: &Holders,
    layout_index: &LayoutIndex,
    entry: &'a Entry,
) -> Option<(&'a str, &'a str)> {
    let name = entry_name(&entry.path, entry.member.as_deref());
    let container = holders.container(&entry.path, entry.member.as_deref());
    let own = (holders.nodump_named(container, name))
        .or_else(|| layout_index.nodump_listed(container, name))
        .map(|r| &dat.roms[r])
        .map(|r| (r.name.as_str(), dat.games[r.game].as_str()));
    own.or_else(|| {
        entry
            .named_rom
            .as_ref()
            .filter(|_| {
                entry.finding == Finding::Mismatched && entry.reason.as_deref() == Some(NOT_DUMPED)
            })
            .map(|r| (r.name.as_str(), r.game.as_str()))
    })
}

/// What an item left by default for a file under a nodump ROM's name would do if the Operator chose it.
#[derive(Clone, Copy)]
enum IfChosen {
    /// A Game item: move the file, or keep it aside.
    Repair,
    /// A file holding nothing a Game needs: keep it aside.
    KeepAside,
}

/// Why an item that would take `files` from where they are, as `if_chosen` says, is left by default, when one holds an
/// Entry under a nodump ROM's name: it matches no ROM, but an emulator may load it (ADR 0025). The Operator can still
/// choose it.
fn left_for_nodump<'a>(
    dat: &Dat,
    holders: &Holders,
    layout_index: &LayoutIndex,
    files: impl IntoIterator<Item = &'a Usable<'a>>,
    if_chosen: IfChosen,
) -> Option<String> {
    let (result, choose) = match if_chosen {
        IfChosen::Repair => ("repairing would move it or set it aside", "repair"),
        IfChosen::KeepAside => ("this would set it aside", "set it aside"),
    };
    let (entry, (rom, of)) = files
        .into_iter()
        .flat_map(|file| file.entries.iter().copied())
        .find_map(|e| Some((e, not_dumped(dat, holders, layout_index, e)?)))?;
    Some(format!(
        "left as it is by default: {} has the name of {rom} of {of}, which has no good dump known, and {result}. An \
         emulator may still load it, so choose whether to {choose}.",
        entry_label(entry),
    ))
}

/// The item for a file in the Source Set's folder holding a Mismatched Entry no item replaces: set aside by default,
/// as a file holding nothing a Game needs is, since the DAT says its bytes are no ROM. It is left by default when an
/// Entry has a nodump ROM's name, or the name of a Game outside the Coverage; and only ever left when the file also
/// holds an Entry the Audit matched, which setting it aside whole would set aside too.
fn mismatched_aside(
    i: &Inputs,
    holders: &Holders,
    layout_index: &LayoutIndex,
    dat_roms: &HashMap<RomKey, &Rom>,
    path: &str,
    file: &Usable,
) -> Result<Proposed> {
    let key = format!("file:{path}");
    let whole = (file.entries.iter())
        .all(|e| matches!(e.finding, Finding::Mismatched | Finding::Unmatched));
    let outside: BTreeSet<&str> = (file.entries.iter())
        .filter(|e| e.finding == Finding::Mismatched)
        .filter_map(|e| e.named_rom.as_ref())
        .map(|r| r.game.as_str())
        .filter(|game| !(i.covers)(game))
        .collect();
    let (choices, default, note) = if !whole {
        (
            vec![RepairChoice::Leave],
            RepairChoice::Leave,
            Some(format!(
                "left as it is: {path} also holds ROMs the audit matched, and setting it aside would set them \
                 aside too"
            )),
        )
    } else if let Some(why) =
        left_for_nodump(i.dat, holders, layout_index, [file], IfChosen::KeepAside)
    {
        (
            vec![RepairChoice::KeepAside, RepairChoice::Leave],
            RepairChoice::Leave,
            Some(why),
        )
    } else if !outside.is_empty() {
        let games: Vec<&str> = outside.into_iter().collect();
        (
            vec![RepairChoice::KeepAside, RepairChoice::Leave],
            RepairChoice::Leave,
            Some(format!(
                "left as it is by default: {} {} outside your coverage, and a repair changes a game outside it only \
                 by renaming or repacking it. Choose whether to set it aside.",
                games.join(", "),
                if games.len() == 1 { "is" } else { "are" },
            )),
        )
    } else {
        (
            vec![RepairChoice::KeepAside, RepairChoice::Leave],
            RepairChoice::KeepAside,
            None,
        )
    };
    let chosen = i.choices.get(&key).copied().unwrap_or(default);
    if !choices.contains(&chosen) {
        return Err(Error::Refused(format!(
            "{key} cannot be set to {}",
            chosen.label()
        )));
    }
    if i.additions.contains_key(&key) {
        return Err(Error::Refused(format!(
            "{key} is not chosen to be added as an addition"
        )));
    }
    let read = i.payloads.get(path);
    let summary = (file.entries.iter())
        .filter(|e| e.finding == Finding::Mismatched)
        .map(|e| {
            let sums = read.and_then(|read| {
                (read.members.iter())
                    .find(|(member, _)| member.as_deref() == e.member.as_deref())
                    .map(|(_, sums)| sums)
            });
            let rom = (e.named_rom.as_ref())
                .and_then(|r| dat_roms.get(&(r.game.clone(), r.name.clone())))
                .copied();
            let named = (e.named_rom.as_ref())
                .map(|r| format!("{} of {}", r.name, r.game))
                .unwrap_or_else(|| "a ROM".into());
            format!(
                "{} has the name of {named}, but its bytes match no ROM: {}",
                entry_label(e),
                mismatch_evidence(sums, rom)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    Ok(Proposed {
        item: RepairItem {
            key,
            kind: RepairKind::KeepAside,
            game: None,
            path: Some(path.to_owned()),
            member: None,
            summary: summary.clone(),
            choices,
            default,
            chosen,
            note,
            addition: None,
            addition_rom: None,
            addition_target: None,
            from: Vec::new(),
            from_outside: Vec::new(),
        },
        proposal: None,
        displaces: vec![(path.to_owned(), summary)],
        produces: None,
        checked: false,
        target: None,
        converts: Vec::new(),
        release: None,
    })
}

/// A Mismatched Entry's size and checksums, as the Audit read them, against those the DAT gives the ROM it is named
/// for: what tells a Header the DAT leaves out, or another revision's dump, from a damaged file.
fn mismatch_evidence(read: Option<&Checksums>, rom: Option<&Rom>) -> String {
    let ours = match read {
        Some(c) => format!(
            "it is {} bytes, CRC32 {}, SHA-1 {}{}",
            c.size,
            c.crc,
            c.sha1,
            c.header
                .map(|n| format!(", leaving out a {n}-byte header"))
                .unwrap_or_default()
        ),
        None => "its checksums aren't on record; audit it again to see them".into(),
    };
    let dat = match rom {
        Some(r) if r.crc.is_some() || r.sha1.is_some() => format!(
            "the DAT gives {} bytes, CRC32 {}, SHA-1 {}",
            r.size,
            r.crc.as_deref().unwrap_or("none"),
            r.sha1.as_deref().unwrap_or("none")
        ),
        _ => "the DAT gives no checksums for it".into(),
    };
    format!("{ours}, where {dat}")
}

fn roms_of(dat: &Dat, game: usize) -> Vec<ExpectedRom> {
    dat.roms
        .iter()
        .filter(|r| r.game == game)
        .map(|rom| dat.expected(rom))
        .collect()
}

/// Whether `e` makes the file it is in one of Game `game`'s, whose ROMs are `roms` and whose files `is_target` names:
/// it holds a ROM of the Game, Matched or Misnamed, or is named for one and Mismatched, or it is unreadable under the
/// name of a file or ROM of the Game.
fn attributes(
    matches: &Matches,
    e: &Entry,
    game: &str,
    is_target: &dyn Fn(&str) -> bool,
    roms: &[ExpectedRom],
) -> bool {
    match e.finding {
        Finding::Matched | Finding::Misnamed => matches.holds_of_named(e, game),
        Finding::Mismatched => e.named_rom.as_ref().is_some_and(|r| r.game == game),
        Finding::Unreadable => {
            let name = base_name(&e.path);
            is_target(name) || roms.iter().any(|r| r.name == name)
        }
        _ => false,
    }
}

fn game_item(game: &str, target: &str, kind: RepairKind, summary: String) -> RepairItem {
    RepairItem {
        key: format!("game:{game}"),
        kind,
        game: Some(game.to_owned()),
        path: Some(target.to_owned()),
        from: Vec::new(),
        from_outside: Vec::new(),
        member: None,
        summary,
        choices: vec![RepairChoice::Apply, RepairChoice::Leave],
        default: RepairChoice::Apply,
        chosen: RepairChoice::Apply,
        note: None,
        addition: None,
        addition_rom: None,
        addition_target: None,
    }
}

/// What the Game `p` repairs is read from now: the Source Set's files ([`RepairItem::from`]), as `<folder>/` when there
/// are several and all are in one folder, and each ingest item or cue pack ([`RepairItem::from_outside`]). A loose
/// folder's files are every file in it now, those it leaves as they are too; a fill's are those of the Game's own it
/// sets aside. Both are empty for an item that repairs no Game.
fn read_from(i: &Inputs, p: &Proposed) -> (Vec<String>, Vec<String>) {
    let ingest = |candidate: usize| {
        let c = &i.candidates[candidate];
        format!("{} in ingest folder {}", c.item.name, c.root)
    };
    let mut files: Vec<String> = Vec::new();
    let mut outside: Vec<String> = Vec::new();
    let read = |rom: &RepairRom| (rom.from.clone(), rom.cue_pack.is_none());
    let sources: Vec<(String, bool)> = match &p.proposal {
        None => return (Vec::new(), Vec::new()),
        Some(Proposal::Build { roms }) => roms.iter().map(read).collect(),
        Some(Proposal::Rename { from, .. }) => vec![(from.clone(), true)],
        Some(Proposal::Fill { candidate }) => vec![(ingest(*candidate), false)],
        Some(Proposal::Folder { parts }) => parts
            .iter()
            .map(|part| match part {
                Part::Build { rom, .. } => read(rom),
                Part::Rename { from, .. } => (from.clone(), true),
                Part::Fill { candidate, .. } => (ingest(*candidate), false),
            })
            .collect(),
    };
    for (source, in_set) in sources {
        match in_set {
            true => files.push(source),
            false => outside.push(source),
        }
    }
    // A Build displaces its sources, and maybe another's file in its way; a fill or a loose folder its own files.
    if matches!(
        p.proposal,
        Some(Proposal::Fill { .. } | Proposal::Folder { .. })
    ) {
        files.extend(p.displaces.iter().map(|(path, _)| path.clone()));
    }
    // A Game's loose folder is its path; a disc's fill names its one file, under a `disk:` key.
    if matches!(p.proposal, Some(Proposal::Folder { .. }))
        && p.item.key.starts_with("game:")
        && let Some(path) = &p.item.path
    {
        let folder = format!("{}/", path.trim_end_matches('/'));
        files.extend(
            (i.files.range(folder.clone()..))
                .take_while(|(path, _)| path.starts_with(&folder))
                .map(|(path, _)| path.clone()),
        );
    }
    let unique = |list: Vec<String>| {
        let mut out: Vec<String> = Vec::new();
        for f in list {
            if !out.contains(&f) {
                out.push(f);
            }
        }
        out
    };
    let files = unique(files);
    let folders: BTreeSet<Option<&str>> = files
        .iter()
        .map(|f| f.rsplit_once('/').map(|(d, _)| d))
        .collect();
    let files = match folders.into_iter().collect::<Vec<_>>().as_slice() {
        [Some(folder)] if files.len() > 1 => vec![format!("{folder}/")],
        _ => files,
    };
    (files, unique(outside))
}

pub(super) fn plan(i: &Inputs) -> Result<Planned> {
    let mut notes = Vec::new();
    let mut incomplete = Vec::new();
    let looked = Looked::new(
        i.report,
        i.dat,
        i.dat_name,
        i.cue_packs,
        i.ingest_folders,
        i.placed,
    );
    let scopes = Scopes::of(i);
    let mut by_path: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in &i.report.entries {
        by_path.entry(&entry.path).or_default().push(entry);
    }
    // Every file the Audit found holding each ROM, whether or not a repair may change it, and whether or not it is
    // still as the Audit read it: where a Game may still hold a ROM. That makes the ROM wanted, keeps a Placed Game
    // stored as it was found and refuses a fill that would set the ROM aside, each of which errs towards leaving the
    // Game.
    let found_in = FoundIn::new(i.matches, &i.report.entries);
    let mut usable: BTreeMap<&str, Usable> = BTreeMap::new();
    for (path, entries) in &by_path {
        let Some(seen) = i.files.get(*path) else {
            notes.push(format!(
                "{path} is gone since the audit; audit again to repair what it held"
            ));
            continue;
        };
        if entries.iter().any(|e| {
            e.evidence
                .as_ref()
                .is_some_and(|ev| ev.level == EvidenceLevel::Claim)
        }) {
            notes.push(format!(
                "{path} was read only by its claim, so it is left as it is; run an incremental or full audit to \
                 repair it"
            ));
            continue;
        }
        // A CHD the Audit read as a Disk and found can match none, as an older CHD can't, is left as one it couldn't
        // read: it holds nothing a repair writes from, and only a Disk filled in its place moves it.
        let unreadable = entries.iter().any(|e| {
            e.finding == Finding::Unreadable
                || (e.finding == Finding::Unmatched && e.reason.is_some())
        });
        let stamp = match unreadable {
            true => i.unreadable.get(*path),
            false => i.stamps.get(*path),
        };
        let unchanged = stamp.is_some_and(|stamp| as_read(seen, stamp));
        if unreadable && stamp.is_none() {
            notes.push(format!(
                "{path} could not be read by the audit, which could not tell what it was then, so it is left as it \
                 is; audit again to repair it"
            ));
            continue;
        }
        if !unchanged {
            notes.push(format!(
                "{path} changed since the audit read it, so it is left as it is; audit again to repair it"
            ));
            continue;
        }
        usable.insert(
            path,
            Usable {
                entries: entries.clone(),
                unreadable,
            },
        );
    }
    let dat_roms: HashMap<RomKey, &Rom> = i
        .dat
        .roms
        .iter()
        .map(|r| ((i.dat.games[r.game].clone(), r.name.to_string()), r))
        .collect();
    // Every payload a usable file holds, by its checksums: the copies that survive a file kept aside, whatever ROM they
    // are named or matched as. A file gone or changed since the Audit, or read only by its claim, holds none.
    let held = copies_in(
        i.matches,
        usable
            .iter()
            .map(|(path, file)| (*path, file.entries.as_slice())),
        &dat_roms,
    );
    // Every payload the Audit found, by its checksums, in a file as read then: what a file may still hold under
    // whichever name, which refuses a fill that would set it aside.
    let found = copies_in(
        i.matches,
        by_path
            .iter()
            .map(|(path, entries)| (*path, entries.as_slice())),
        &dat_roms,
    );
    for path in i.files.keys() {
        if !by_path.contains_key(path.as_str()) {
            notes.push(format!(
                "{path} is new since the audit, so it is left as it is; audit again to repair it"
            ));
        }
    }

    let mut proposed: Vec<Proposed> = Vec::new();
    // The files a Game item or a Conflicting Entry is about, which are never kept aside as holding nothing.
    let mut referenced: BTreeSet<&str> = BTreeSet::new();
    // The placed releases released, for which nothing else is planned: a repair that releases one only sets its files
    // aside, and nothing is ever read from their CHDs or filled for any Game of one, which the next repair does.
    let released = releases(i, &by_path, &usable);
    let game_files = GameFiles::of(&by_path, i.matches);
    let released_paths: HashSet<&str> = released
        .values()
        .flatten()
        .map(|(_, r)| r.chd.as_str())
        .collect();
    referenced.extend(
        usable
            .keys()
            .copied()
            .filter(|path| released_paths.contains(path)),
    );

    // Conflicting Entries first: what you choose for each decides what a Game may be written from.
    let mut applied_conflicts: BTreeSet<(&str, Option<&str>)> = BTreeSet::new();
    let mut kept_conflicts: BTreeSet<&str> = BTreeSet::new();
    // Files holding a Conflicting Entry you left: never read from, displaced or kept aside by anything else.
    let mut left_conflicts: BTreeSet<&str> = BTreeSet::new();
    for (path, file) in &usable {
        for entry in file
            .entries
            .iter()
            .filter(|e| e.finding == Finding::Conflicting)
        {
            let key = entry_key(entry);
            let held = i.matches.roms(entry);
            let holds: Vec<String> = (held.iter())
                .map(|&r| {
                    format!(
                        "{} of {}",
                        i.dat.roms[r].name, i.dat.games[i.dat.roms[r].game]
                    )
                })
                .collect();
            let named = entry
                .named_rom
                .as_ref()
                .map(|r| format!("{} of {}", r.name, r.game))
                .unwrap_or_else(|| "another ROM".into());
            let default = RepairChoice::Leave;
            let chosen = i.choices.get(&key).copied().unwrap_or(default);
            match chosen {
                RepairChoice::Apply => {
                    applied_conflicts.insert((path, entry.member.as_deref()));
                }
                RepairChoice::KeepAside => {
                    kept_conflicts.insert(path);
                }
                RepairChoice::Leave => {
                    left_conflicts.insert(path);
                }
                RepairChoice::AddAddition => {
                    return Err(Error::Refused(format!(
                        "{key} cannot be set to {}",
                        chosen.label()
                    )));
                }
            }
            referenced.insert(path);
            proposed.push(Proposed {
                item: RepairItem {
                    key,
                    kind: RepairKind::Conflict,
                    game: (held.first()).map(|&r| i.dat.games[i.dat.roms[r].game].clone()),
                    path: Some(path.to_string()),
                    from: Vec::new(),
                    from_outside: Vec::new(),
                    member: entry.member.clone(),
                    summary: format!(
                        "{} holds {} while its name gives {named}",
                        entry_label(entry),
                        holds.join(", ")
                    ),
                    choices: vec![
                        RepairChoice::Leave,
                        RepairChoice::Apply,
                        RepairChoice::KeepAside,
                    ],
                    default,
                    chosen: default,
                    note: None,
                    addition: None,
                    addition_rom: None,
                    addition_target: None,
                },
                proposal: None,
                displaces: match chosen {
                    RepairChoice::KeepAside => vec![(
                        path.to_string(),
                        "you chose to set its conflicting entry aside".into(),
                    )],
                    _ => Vec::new(),
                },
                produces: None,
                checked: false,
                target: None,
                converts: Vec::new(),
                release: None,
            });
        }
    }

    let (mut stays_zip, mut arcade_zip) = (0, 0);
    let mut used_candidates: BTreeSet<i64> = BTreeSet::new();
    // Each Ingest Folder item a Disk left as it is would be filled from, which stays where it is for that Disk.
    let mut held_back: BTreeSet<i64> = BTreeSet::new();
    // A file holding a Disk stays where it is, whatever else a repair does: it is never kept aside as holding nothing a
    // Game needs, since no repair writes a Disk anywhere else (ADR 0026).
    referenced.extend(by_path.iter().filter_map(|(path, entries)| {
        entries
            .iter()
            .any(|e| {
                matches!(
                    e.finding,
                    Finding::Matched | Finding::Misnamed | Finding::Conflicting
                ) && (i.matches.roms(e).iter()).any(|&r| i.dat.roms[r].disk)
            })
            .then_some(*path)
    }));
    // The Games left Incomplete by a Disk nothing holds, told after any ROM each lacks.
    let disk_left = disk_fills(
        i,
        &looked,
        &usable,
        &left_conflicts,
        &mut used_candidates,
        &mut held_back,
        &mut referenced,
        &mut proposed,
        &mut notes,
    );
    let mut good: BTreeSet<String> = BTreeSet::new();
    // The files of the Games in `good`, which stay as they are.
    let mut stays_whole: Vec<&str> = Vec::new();
    let layout_index = LayoutIndex::of(i.dat, i.storage, i.placed);
    for &(game, r) in &layout_index.laid.left_out {
        let (owner, name) = layout_index.key(r);
        notes.push(format!(
            "{} keeps {name} of {owner} out: another ROM it holds has that name",
            i.dat.games[game]
        ));
    }
    let (wanted, owners) = wanted_roms(
        i.dat,
        &layout_index,
        &scopes,
        &found_in,
        i.candidates,
        i.cues,
    );
    let placements = placements_of(i.dat, i.storage, &layout_index, &wanted);
    // The Game each file a repair puts a Game in is, by its path: under a Set Layout, a file another Game is put in is
    // never kept aside as a copy this Game was written from, as that Game's own item rewrites it or leaves it.
    let target_of: HashMap<String, usize> = placements
        .iter()
        .enumerate()
        .filter_map(|(g, p)| Some((g, p.as_ref()?)))
        .flat_map(|(g, (placed, _))| placed.files().into_iter().map(move |f| (f, g)))
        .collect();
    let reported: HashMap<&str, &stage_select_api::report::Game> = i
        .report
        .games
        .iter()
        .map(|g| (g.name.as_str(), g))
        .collect();
    // Every Entry a Game's item may read a ROM from: Matched or Misnamed, or Conflicting where you chose to take it as
    // the ROM it matches, in a file still as the Audit read it and holding no Conflicting Entry you left or set aside.
    let copies_of = copies_by_rom(&usable, &layout_index, i.matches, |path, entry| {
        !kept_conflicts.contains(path)
            && !left_conflicts.contains(path)
            && match entry.finding {
                Finding::Matched | Finding::Misnamed => true,
                Finding::Conflicting => {
                    applied_conflicts.contains(&(path, entry.member.as_deref()))
                }
                _ => false,
            }
    });
    i.meter.start(PlanStep::Planning, i.dat.games.len() as u64);
    for (index, game) in i.dat.games.iter().enumerate() {
        i.meter.tick();
        let roms = &wanted[index];
        // The Game and name of each of `roms`: one of another Game where the layout puts it here.
        let keys: Vec<(&str, &str)> = owners[index].iter().map(|&r| layout_index.key(r)).collect();
        let holds = |e: &Entry, n: usize| {
            (i.matches.roms(e).into_iter()).any(|r| layout_index.same(layout_index.key(r), keys[n]))
        };
        // Whether the file at `path` is another Game's to be put in, which under a Set Layout this Game's item reads but
        // never keeps aside: there a sibling's ZIP is where a shared ROM is read from.
        let others_target = |path: &str| {
            layout_index.has_layout() && target_of.get(path).is_some_and(|g| *g != index)
        };
        let Some((placed, why_zip)) = &placements[index] else {
            continue;
        };
        if released.contains_key(&release_of(game)) {
            continue;
        }
        // Where the Game is, and the scope of the files its item reads and keeps aside: where it is placed, or else
        // the Source Set's folder, whatever copies of its ROMs another Placed Game holds.
        let scope = scopes.game(game);
        let location: Located = i.placed.get(game).cloned().flatten();
        // A Placed Game stays stored as it is placed, under the names the DAT gives: a TorrentZip, its one ROM loose,
        // or its ROMs loose together, in the folder of the Library Folder it is in.
        let placed_as;
        let (placed, why_zip) = match &location {
            None => (placed, why_zip),
            Some((folder, dir)) => {
                let at = |name: &str| match dir.is_empty() {
                    true => placed_path(*folder, name),
                    false => placed_path(*folder, &format!("{dir}/{name}")),
                };
                // Only the files placed as it, not its Dependencies' files, which hold the ROMs of them it holds too.
                let held: BTreeSet<&str> = roms
                    .iter()
                    .filter_map(|r| found_in.named(game, &r.name))
                    .flatten()
                    .filter(|p| scopes.file(p) == scope)
                    .collect();
                placed_as = match (held.iter().next(), roms.as_slice()) {
                    (Some(only), _) if held.len() == 1 && name_is_zip(only) => {
                        Placement::TorrentZip(at(&format!("{game}.zip")))
                    }
                    (_, [rom]) => Placement::Loose(at(&rom.name)),
                    _ => Placement::Folder {
                        folder: at("").trim_end_matches('/').to_owned(),
                        files: roms.iter().map(|r| at(&r.name)).collect(),
                    },
                };
                (&placed_as, &None)
            }
        };
        match why_zip {
            Some(MULTI_ROM_STAYS_ZIP) => stays_zip += 1,
            Some(ARCADE_STAYS_ZIP) => arcade_zip += 1,
            Some(why) => notes.push(format!("{game}: {why}")),
            None => {}
        }
        let targets = placed.files();
        let folder = match placed {
            Placement::Folder { folder, .. } => Some(folder.as_str()),
            _ => None,
        };
        let loose = matches!(placed, Placement::Loose(_));
        // What a game item names: its file, or its loose folder.
        let target = match folder {
            Some(folder) => format!("{folder}/"),
            None => targets[0].clone(),
        };
        // A Placed Game's target is named as one in the Source Set's folder is, in the folder it is placed in.
        let own = match &location {
            Some(_) => base_name(&target),
            None => target.as_str(),
        };
        if folder.is_none()
            && let Some(why) = invalid_name(own).or_else(|| {
                is_reserved_name(own)
                    .then(|| format!("{own} is a name Stage Select keeps its own work under"))
            })
        {
            notes.push(format!("{game} is left as it is: {why}"));
            continue;
        }
        let is_target = |path: &str| targets.iter().any(|t| t == path);
        // A Game outside the Coverage keeps what it has, renamed and repacked, but none of its missing ROMs is filled:
        // not from another Game's file, a cue pack or an Ingest Folder.
        let outside = !(i.covers)(game);
        let withheld = |rom: &str| {
            outside
                && reported.get(game.as_str()).is_none_or(|g| {
                    g.status == stage_select_api::GameStatus::Missing
                        || g.missing_roms.iter().any(|m| m == rom)
                })
        };
        // Each ROM's best copy: matched in the Game's own file first, then matched elsewhere, then misnamed, then a
        // conflicting entry you chose to take as the ROM it matches.
        let mut sources: Vec<Option<(u8, &str, &Entry)>> = vec![None; roms.len()];
        for (n, rom) in roms.iter().enumerate() {
            if withheld(&rom.name) {
                continue;
            }
            for (path, entry) in copies_of.of(keys[n]) {
                if scopes.file(path) != scope {
                    continue;
                }
                let rank = match entry.finding {
                    Finding::Matched if is_target(path) => 0,
                    Finding::Matched => 1,
                    Finding::Misnamed => 2,
                    _ => 3,
                };
                if sources[n].is_none_or(|(best, ..)| rank < best) {
                    sources[n] = Some((rank, path, entry));
                }
            }
        }
        // A `.cue` sheet no file of the Source Set holds, from a cue pack.
        let cues: Vec<Option<&CueSheet>> = roms
            .iter()
            .zip(&sources)
            .map(|(rom, source)| match source {
                None if is_cue(&rom.name) && !withheld(&rom.name) => {
                    i.cues.iter().find(|c| c.is(rom))
                }
                _ => None,
            })
            .collect();
        // For a loose folder, each ROM neither the Source Set nor a cue pack holds, from an Ingest Folder item that holds
        // it, with its payload read: a disc's tracks may arrive one by one.
        let ingested: Vec<Option<usize>> = roms
            .iter()
            .enumerate()
            .map(|(n, rom)| {
                if folder.is_none() || sources[n].is_some() || cues[n].is_some() || outside {
                    return None;
                }
                i.candidates.iter().position(|c| {
                    c.matched.game == *game
                        && !used_candidates.contains(&c.item.id)
                        && c.matched.roms.iter().any(|m| rom.name == m.rom)
                })
            })
            .collect();
        // Whether ROM `n` of the Game has nowhere to come from.
        let unsourced =
            |n: usize| sources[n].is_none() && cues[n].is_none() && ingested[n].is_none();
        let occupants: Vec<&str> = targets
            .iter()
            .filter(|t| i.files.contains_key(*t))
            .map(String::as_str)
            .collect();
        let occupant = occupants.first().copied().filter(|_| folder.is_none());
        let left_in_way = |path: &str| {
            format!(
                "{game} is left as it is: {path} is in the way, and it holds a conflicting entry you chose to leave; \
                 choose to set that entry aside to repair it"
            )
        };
        if let Some(occupant) = occupants.iter().find(|o| left_conflicts.contains(**o)) {
            notes.push(left_in_way(occupant));
            continue;
        }
        if (0..roms.len()).all(|n| !unsourced(n)) || ingested.iter().any(Option::is_some) {
            let names: BTreeSet<&str> = roms.iter().map(|r| r.name.as_str()).collect();
            // A file holding exactly the Game's ROMs, each Matched under its name, stored as TorrentZip; or, `loose`,
            // a loose file that is the Game's one ROM, Matched under its name.
            let exact_as = |path: &str, loose: bool| {
                usable.get(path).is_some_and(|file| {
                    if loose {
                        return matches!(
                            (roms.as_slice(), file.entries.as_slice()),
                            ([_], [e]) if e.member.is_none()
                                && e.finding == Finding::Matched
                                && holds(e, 0)
                        );
                    }
                    let members: BTreeSet<Option<&str>> =
                        file.entries.iter().map(|e| e.member.as_deref()).collect();
                    file.entries.len() == roms.len()
                        && members.len() == roms.len()
                        && file.entries.iter().all(|e| {
                            e.finding == Finding::Matched
                                && e.member.as_deref().is_some_and(|m| {
                                    names.contains(m)
                                        && roms
                                            .iter()
                                            .position(|r| r.name == m)
                                            .is_some_and(|n| holds(e, n))
                                })
                        })
                        && (i.torrentzip)(path)
                })
            };
            // A loose file that is exactly ROM `n` of the Game, Matched under its name.
            let exact_loose = |path: &str, n: usize| {
                usable.get(path).is_some_and(|file| {
                    matches!(file.entries.as_slice(), [e] if e.member.is_none()
                        && e.finding == Finding::Matched
                        && holds(e, n))
                })
            };
            let exact = |path: &str| exact_as(path, loose);
            // Stored loose, a file that is the Game's one ROM under another name, holding nothing another Game needs.
            let misnamed_loose = |path: &str| -> Option<MisnamedLoose> {
                let file = usable.get(path).filter(|_| loose)?;
                match (roms.as_slice(), file.entries.as_slice()) {
                    ([_], [e])
                        if e.member.is_none()
                            && e.finding == Finding::Misnamed
                            && holds(e, 0)
                            && i.matches.holds_only_of(e, game) =>
                    {
                        Some(match e.evidence.as_ref()?.header {
                            None => MisnamedLoose::Exact,
                            Some(header) => MisnamedLoose::Headered(header.bytes),
                        })
                    }
                    _ => None,
                }
            };
            // A misnamed loose file that is exactly its ROM is renamed into place, like one matched under its name.
            let renames =
                |path: &str| exact(path) || misnamed_loose(path) == Some(MisnamedLoose::Exact);
            // Stored as TorrentZip, a TorrentZip in the Source Set's folder whose members are exactly the Game's ROMs,
            // some under other names, holding nothing another Game needs: rewritten with only its members renamed,
            // the same ROMs before and after, so a Conversion (ADR 0032). A Placed Game's is rewritten where it is
            // placed, as before.
            let members_renamed = |path: &str| {
                !loose
                    && location.is_none()
                    && (i.torrentzip)(path)
                    && usable.get(path).is_some_and(|file| {
                        file.entries.len() == roms.len()
                            && file.entries.iter().all(|e| {
                                e.member.is_some()
                                    && matches!(e.finding, Finding::Matched | Finding::Misnamed)
                                    && !i.matches.roms(e).is_empty()
                                    && i.matches.holds_only_of(e, game)
                            })
                            && (0..roms.len()).all(|n| file.entries.iter().any(|e| holds(e, n)))
                    })
            };
            let in_place = match folder {
                Some(_) => (0..roms.len())
                    .zip(&targets)
                    .all(|(n, t)| exact_loose(t, n)),
                None => exact(&target),
            };
            if in_place {
                good.insert(game.clone());
                for t in &targets {
                    let (path, _) = usable.get_key_value(t.as_str()).expect("usable");
                    referenced.insert(path);
                    stays_whole.push(*path);
                }
                continue;
            }
            let local: Vec<(u8, &str, &Entry)> = sources.iter().flatten().copied().collect();
            let files: BTreeSet<&str> = local.iter().map(|(_, path, _)| *path).collect();
            referenced.extend(files.iter().copied());
            // Each file in the way: kept aside, unless it is already the ROM a loose folder holds there.
            let mut blocked = None;
            for (n, t) in targets.iter().enumerate() {
                if !i.files.contains_key(t)
                    || (folder.is_some() && (exact_loose(t, n) || unsourced(n)))
                {
                    continue;
                }
                match usable.get_key_value(t.as_str()) {
                    Some((key, file)) if file.unreadable && ingested[n].is_some() => {
                        referenced.insert(key);
                    }
                    None => {
                        blocked = Some(format!(
                            "{game} is left as it is: {t} is in the way, and the audit did not read it as it is \
                             now"
                        ));
                    }
                    Some((_, file)) if file.unreadable => {
                        blocked = Some(format!(
                            "{game} is left as it is: {t} is in the way, and it is unreadable; it is replaced \
                             only from an ingest folder"
                        ));
                    }
                    Some((key, _)) => {
                        referenced.insert(key);
                    }
                }
            }
            if let Some(why) = blocked {
                notes.push(why);
                continue;
            }
            let rom_from = |n: usize| -> RepairRom {
                match (sources[n], cues[n]) {
                    (Some((_, path, entry)), _) => RepairRom {
                        rom: roms[n].clone(),
                        from: path.to_string(),
                        member: entry.member.clone(),
                        cue_pack: None,
                    },
                    (None, Some(cue)) => RepairRom {
                        rom: roms[n].clone(),
                        from: format!("cue pack {}", cue.file),
                        member: Some(cue.member.clone()),
                        cue_pack: Some(cue.pack.clone()),
                    },
                    (None, None) => unreachable!("a ROM written from the source set or a cue pack"),
                }
            };
            // A `.cue` sheet from a cue pack fills one the Source Set lacks, or replaces one that is not the DAT's.
            let cued: Vec<&str> = roms
                .iter()
                .zip(&cues)
                .filter(|(_, c)| c.is_some())
                .map(|(rom, _)| rom.name.as_str())
                .collect();
            let packs: BTreeSet<&str> = cues.iter().flatten().map(|c| c.file.as_str()).collect();
            let cue_kind = || {
                let mismatched = i.report.entries.iter().any(|e| {
                    e.finding == Finding::Mismatched
                        && e.named_rom
                            .as_ref()
                            .is_some_and(|r| r.game == *game && cued.contains(&r.name.as_str()))
                });
                let packs = packs.iter().copied().collect::<Vec<_>>().join(", ");
                match mismatched {
                    true => (
                        RepairKind::Replace,
                        format!(
                            "replace {} of {target} from cue pack {packs}",
                            cued.join(", ")
                        ),
                    ),
                    false => (
                        RepairKind::Fill,
                        format!("fill {} of {target} from cue pack {packs}", cued.join(", ")),
                    ),
                }
            };
            if let Some(folder) = folder {
                let mut parts = Vec::new();
                let mut displaces: Vec<(String, String)> = Vec::new();
                let mut renamed: BTreeSet<&str> = BTreeSet::new();
                let mut missing: Vec<&str> = Vec::new();
                for (n, rom) in roms.iter().enumerate() {
                    let to = &targets[n];
                    if exact_loose(to, n) {
                        continue;
                    }
                    if unsourced(n) {
                        missing.push(&rom.name);
                        continue;
                    }
                    if i.files.contains_key(to) {
                        displaces.push((to.clone(), format!("{to} was written in its place")));
                    }
                    if let Some(candidate) = ingested[n] {
                        parts.push(Part::Fill {
                            target: to.clone(),
                            rom: rom.clone(),
                            candidate,
                        });
                        continue;
                    }
                    match sources[n] {
                        // A loose file that is this ROM and holds nothing another Game needs is moved, not copied.
                        Some((_, path, entry))
                            if entry.member.is_none()
                                && matches!(
                                    entry.finding,
                                    Finding::Matched | Finding::Misnamed
                                )
                                && !is_target(path)
                                && !renamed.contains(path)
                                && usable[path].entries.len() == 1
                                && i.matches.holds_only_of(entry, game) =>
                        {
                            renamed.insert(path);
                            parts.push(Part::Rename {
                                from: path.to_string(),
                                to: to.clone(),
                                rom: rom.clone(),
                            });
                        }
                        _ => parts.push(Part::Build {
                            target: to.clone(),
                            rom: rom_from(n),
                        }),
                    }
                }
                let read: BTreeSet<&str> = parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Build { rom, .. } if rom.cue_pack.is_none() => {
                            Some(rom.from.as_str())
                        }
                        _ => None,
                    })
                    .filter(|path| !renamed.contains(path))
                    .collect();
                let fills: Vec<&FillCandidate> = parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Fill { candidate, .. } => Some(&i.candidates[*candidate]),
                        _ => None,
                    })
                    .fold(Vec::new(), |mut found, c| {
                        if !found.iter().any(|f| f.item.id == c.item.id) {
                            found.push(c);
                        }
                        found
                    });
                // Exactly the Game as one TorrentZip, every file of the folder written from it.
                let converts: Vec<String> = match read.iter().next() {
                    Some(&zip)
                        if read.len() == 1
                            && fills.is_empty()
                            && cued.is_empty()
                            && parts.len() == roms.len()
                            && renamed.is_empty()
                            && exact_as(zip, false) =>
                    {
                        vec![zip.to_owned()]
                    }
                    _ => Vec::new(),
                };
                for path in read.iter().filter(|path| !others_target(path)) {
                    if !displaces.iter().any(|(p, _)| p == path) {
                        let why = match converts.is_empty() {
                            true => format!("its ROMs were written to {target}"),
                            false => {
                                format!("it was converted to {target}, stored as a loose folder")
                            }
                        };
                        displaces.push((path.to_string(), why));
                    }
                }
                let from: Vec<&str> = files.iter().copied().collect();
                let (kind, mut summary) = if !converts.is_empty() {
                    (
                        RepairKind::Convert,
                        format!(
                            "convert {} to {target}, stored as a loose folder",
                            converts[0]
                        ),
                    )
                } else if !fills.is_empty() {
                    let items: Vec<String> = fills
                        .iter()
                        .map(|c| format!("{} in ingest folder {}", c.item.name, c.root))
                        .collect();
                    let filled: Vec<&str> = parts
                        .iter()
                        .filter_map(|p| match p {
                            Part::Fill { rom, .. } => Some(rom.name.as_str()),
                            _ => None,
                        })
                        .collect();
                    match displaces.is_empty() {
                        true => (
                            RepairKind::Fill,
                            format!(
                                "write {} into {target} from {}",
                                filled.join(", "),
                                items.join(", ")
                            ),
                        ),
                        false => (
                            RepairKind::Replace,
                            format!(
                                "set {} aside, and write {} into {target} from {}",
                                displaces
                                    .iter()
                                    .map(|(path, _)| path.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", "),
                                filled.join(", "),
                                items.join(", ")
                            ),
                        ),
                    }
                } else if !cued.is_empty() {
                    cue_kind()
                } else if parts.iter().all(|p| matches!(p, Part::Rename { .. })) {
                    // Only the files renamed: one already under its name stays where it is.
                    let moved: Vec<&str> = from
                        .iter()
                        .copied()
                        .filter(|f| {
                            parts
                                .iter()
                                .any(|p| matches!(p, Part::Rename { from, .. } if from == f))
                        })
                        .collect();
                    (
                        RepairKind::Rename,
                        format!("move {} into {target}", moved.join(", ")),
                    )
                } else if local.iter().any(|(rank, ..)| *rank >= 2) {
                    (
                        RepairKind::Rename,
                        format!(
                            "write {target}, under the names the DAT gives, from {}",
                            from.join(", ")
                        ),
                    )
                } else {
                    (
                        RepairKind::Repack,
                        format!(
                            "repack {} as {target}, stored as a loose folder",
                            from.join(", ")
                        ),
                    )
                };
                let item = game_item(game, folder, kind, String::new());
                if !missing.is_empty() {
                    summary = format!(
                        "{summary}; {} still missing: no file of the source set, cue pack or ingest folder holds it",
                        missing.join(", ")
                    );
                    let lacked =
                        (0..roms.len()).filter(|&n| !exact_loose(&targets[n], n) && unsourced(n));
                    add_left(
                        &mut incomplete,
                        left_incomplete(
                            &looked,
                            &layout_index,
                            index,
                            &owners[index],
                            lacked,
                            location.is_some(),
                            false,
                            Some(item.key.clone()),
                        ),
                    );
                }
                used_candidates.extend(fills.iter().map(|c| c.item.id));
                proposed.push(Proposed {
                    item: RepairItem { summary, ..item },
                    proposal: Some(Proposal::Folder { parts }),
                    displaces,
                    produces: missing.is_empty().then(|| game.clone()),
                    checked: true,
                    target: None,
                    converts,
                    release: None,
                });
                continue;
            }
            let single = files
                .iter()
                .next()
                .filter(|_| files.len() == 1 && cued.is_empty())
                .copied();
            let format = match loose {
                true => StorageFormat::Loose,
                false => StorageFormat::TorrentZip,
            };
            let all_roms = || (0..roms.len()).map(rom_from).collect::<Vec<_>>();
            // The files of the Game as a loose folder, when that is what the Source Set holds it as, each exactly
            // its ROM: converted into this format.
            let as_folder: Vec<String> = {
                let listed = layout_index.listed(index);
                let names: Vec<&str> = roms.iter().map(|r| r.name.as_str()).collect();
                // Recognised whatever the Set Layout, which would store the Game as a ZIP.
                let folder_storage = Storage {
                    format: StorageFormat::LooseFolder,
                    set_layout: None,
                    ..i.storage
                };
                match placement_writing(folder_storage, game, &listed, &names).0 {
                    Placement::Folder { files: f, .. }
                        if f.len() > 1
                            && cued.is_empty()
                            && f.iter().map(String::as_str).collect::<BTreeSet<_>>() == files
                            && (0..roms.len())
                                .zip(&f)
                                .all(|(n, path)| exact_loose(path, n)) =>
                    {
                        f
                    }
                    _ => Vec::new(),
                }
            };
            let mut converts = Vec::new();
            let (proposal, kind, summary, mut displaces) = match single {
                Some(from) if from != target && !others_target(from) && renames(from) => (
                    Proposal::Rename {
                        from: from.to_owned(),
                        roms: roms.clone(),
                    },
                    RepairKind::Rename,
                    format!("rename {from} to {target}"),
                    Vec::new(),
                ),
                // Exactly the Game, but stored as the other format: rewritten in this one.
                Some(from) if from != target && !others_target(from) && exact_as(from, !loose) => {
                    converts = vec![from.to_owned()];
                    (
                        Proposal::Build { roms: all_roms() },
                        RepairKind::Convert,
                        format!("convert {from} to {target}, stored {}", format.label()),
                        vec![(
                            from.to_owned(),
                            format!("it was converted to {target}, stored {}", format.label()),
                        )],
                    )
                }
                // Exactly the Game, only its members misnamed: rewritten with their deflated data copied.
                Some(from) if !others_target(from) && members_renamed(from) => {
                    converts = vec![from.to_owned()];
                    let summary = match from == target {
                        true => {
                            format!("rename the members of {target} to the names the DAT gives")
                        }
                        false => format!(
                            "rename {from} to {target}, and its members to the names the DAT gives"
                        ),
                    };
                    (
                        Proposal::Build { roms: all_roms() },
                        RepairKind::Rename,
                        summary,
                        vec![(
                            from.to_owned(),
                            format!(
                                "its members were renamed to the names the DAT gives, in {target}"
                            ),
                        )],
                    )
                }
                _ if !as_folder.is_empty() => {
                    converts = as_folder.clone();
                    let folder = base_name_dir(&as_folder[0]);
                    (
                        Proposal::Build { roms: all_roms() },
                        RepairKind::Convert,
                        format!("convert {folder}/ to {target}, stored {}", format.label()),
                        as_folder
                            .iter()
                            .map(|path| {
                                (
                                    path.clone(),
                                    format!(
                                        "it was converted to {target}, stored {}",
                                        format.label()
                                    ),
                                )
                            })
                            .collect(),
                    )
                }
                _ => {
                    let from: Vec<&str> = files.iter().copied().collect();
                    let (kind, summary) = if !cued.is_empty() {
                        cue_kind()
                    } else if local.iter().any(|(rank, ..)| *rank >= 2) {
                        (
                            RepairKind::Rename,
                            format!(
                                "write {target}, under the names the DAT gives, from {}",
                                from.join(", ")
                            ),
                        )
                    } else {
                        (
                            RepairKind::Repack,
                            format!(
                                "repack {} as {target}, stored {}",
                                from.join(", "),
                                format.label()
                            ),
                        )
                    };
                    let summary = match layout_index.layout_of(index) {
                        Some(layout) if kind == RepairKind::Repack => {
                            format!("{summary}, as a {} set", layout.label())
                        }
                        _ => summary,
                    };
                    // A misnamed loose file that is its ROM but for a Header is written again, Header and all.
                    let summary = match single.and_then(misnamed_loose) {
                        Some(MisnamedLoose::Headered(bytes))
                            if cued.is_empty() && kind == RepairKind::Rename =>
                        {
                            format!(
                                "{summary}, rather than renaming it: it starts with a {bytes}-byte header the DAT \
                             leaves out, which the new file keeps"
                            )
                        }
                        _ => summary,
                    };
                    let displaces = files
                        .iter()
                        .filter(|path| !others_target(path))
                        .map(|path| {
                            (
                                path.to_string(),
                                format!("its ROMs were written to {target}"),
                            )
                        })
                        .collect();
                    (
                        Proposal::Build { roms: all_roms() },
                        kind,
                        summary,
                        displaces,
                    )
                }
            };
            if let Some(occupant) = occupant
                && !displaces.iter().any(|(path, _)| path == occupant)
            {
                displaces.push((
                    occupant.to_owned(),
                    format!("{target} was written in its place"),
                ));
            }
            proposed.push(Proposed {
                item: game_item(game, &target, kind, summary),
                proposal: Some(proposal),
                displaces,
                produces: Some(game.clone()),
                checked: true,
                target: Some((target.clone(), loose)),
                converts,
                release: None,
            });
            continue;
        }

        // Some ROM is not in the Source Set: filled from an Ingest Folder, when an item holds the Game whole, in place of
        // the files of the Game's scope that hold a ROM of it.
        let attributable: Vec<&str> = game_files
            .candidates(game, targets.iter().map(String::as_str))
            .into_iter()
            .filter(|(path, _)| scopes.file(path) == scope)
            .filter(|(path, entries)| {
                is_target(path)
                    || entries
                        .iter()
                        .any(|e| attributes(i.matches, e, game, &is_target, roms))
            })
            .map(|(path, _)| *path)
            .filter(|path| {
                !kept_conflicts.contains(path)
                    && !released_paths.contains(path)
                    && !others_target(path)
            })
            .collect();
        if let Some(path) = attributable.iter().find(|p| left_conflicts.contains(**p)) {
            notes.push(left_in_way(path));
            continue;
        }
        if outside {
            if !attributable.is_empty() || !occupants.is_empty() {
                notes.push(format!(
                    "{game} is left as it is: it is outside your coverage, so nothing fills the ROMs it is missing"
                ));
            }
            continue;
        }
        // The Games left Incomplete by the ROMs nothing holds.
        let left = || {
            let lacked = (0..roms.len()).filter(|&n| unsourced(n));
            let whole = folder.is_none();
            let placed = location.is_some();
            left_incomplete(
                &looked,
                &layout_index,
                index,
                &owners[index],
                lacked,
                placed,
                whole,
                None,
            )
        };
        if folder.is_some() {
            if !attributable.is_empty() || !occupants.is_empty() {
                add_left(&mut incomplete, left());
            }
            continue;
        }
        // Each unused item holding every ROM the Game needs, with each ROM of `roms` it doesn't hold, and whether a file
        // the fill keeps aside holds its payload, under whichever name. One lacking a ROM held there never fills it, so
        // that the ROM is never set aside with the file it is in; of the others, the one lacking fewest fills it. A
        // copy elsewhere stays, and [`Preserved`] counts only what the fill writes.
        let fillers: Vec<(usize, Vec<(&str, bool)>)> = i
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.matched.game == *game
                    && c.matched.complete
                    && !used_candidates.contains(&c.item.id)
                    && !fills_disks(i.dat, c)
            })
            .map(|(n, c)| {
                let lacks = roms
                    .iter()
                    .filter(|rom| c.matched.rom(&rom.name).is_none())
                    .map(|rom| {
                        let held =
                            found.any_where(&Sums::of_expected(rom), |p| attributable.contains(&p));
                        (rom.name.as_str(), held)
                    })
                    .collect();
                (n, lacks)
            })
            .collect();
        let Some(candidate) = fillers
            .iter()
            .filter(|(_, lacks)| lacks.iter().all(|(_, held)| !held))
            .min_by_key(|(_, lacks)| lacks.len())
            .map(|(n, _)| *n)
        else {
            if let Some((n, lacks)) = fillers.first() {
                let c = &i.candidates[*n];
                let set_aside: Vec<&str> = lacks
                    .iter()
                    .filter(|(_, held)| *held)
                    .map(|(rom, _)| *rom)
                    .collect();
                let them = match set_aside.len() {
                    1 => "it",
                    _ => "them",
                };
                notes.push(format!(
                    "{game} is left as it is: {item} in ingest folder {} holds every ROM the game needs, but not {}, \
                     which your source set holds and a repair would set aside; add {them} to {item} to repair the game",
                    c.root,
                    set_aside.join(", "),
                    item = c.item.name,
                ));
            } else if location.is_some() || !attributable.is_empty() || !occupants.is_empty() {
                add_left(&mut incomplete, left());
            }
            continue;
        };
        if let Some(blocked) = attributable
            .iter()
            .chain(occupant.as_ref())
            .find(|path| !usable.contains_key(**path))
        {
            notes.push(format!(
                "{game} is left as it is: {blocked} is in the way, and the audit did not read it as it is now"
            ));
            continue;
        }
        let c = &i.candidates[candidate];
        used_candidates.insert(c.item.id);
        referenced.extend(attributable.iter().copied());
        let (kind, summary) = match attributable.is_empty() {
            true => (
                RepairKind::Fill,
                format!(
                    "write {target} from {} in ingest folder {}",
                    c.item.name, c.root
                ),
            ),
            false => (
                RepairKind::Replace,
                format!(
                    "set {} aside, and write {target} from {} in ingest folder {}",
                    attributable.join(", "),
                    c.item.name,
                    c.root
                ),
            ),
        };
        proposed.push(Proposed {
            item: game_item(game, &target, kind, summary),
            target: Some((target.clone(), loose)),
            converts: Vec::new(),
            release: None,
            proposal: Some(Proposal::Fill { candidate }),
            displaces: attributable
                .iter()
                .map(|path| {
                    (
                        path.to_string(),
                        format!("{game} was written from an ingest folder in its place"),
                    )
                })
                .collect(),
            produces: Some(game.clone()),
            checked: true,
        });
    }
    i.meter.start(PlanStep::Finishing, 0);

    keep_uncovered(i, &by_path, &reported, &mut proposed, &mut notes);

    // A Placed Game is renamed, repacked, replaced or completed where it is placed, never converted. One with a file
    // still there is completed there, from an ingest folder too, so that a Game is never split between two folders;
    // one with none left is no Placed Game here, and is filled in the Source Set's folder.
    let writes_placed: Vec<usize> = proposed
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.item.key.starts_with("game:")
                && p.item
                    .path
                    .as_deref()
                    .is_some_and(|t| split_placed(t).is_some())
                && !(p.converts.is_empty() && p.proposal.is_some())
        })
        .map(|(n, _)| n)
        .collect();
    for n in writes_placed {
        let item = &mut proposed[n].item;
        item.choices = vec![RepairChoice::Leave];
        item.default = RepairChoice::Leave;
        item.chosen = RepairChoice::Leave;
        item.note = Some(format!("left as it is: {PLACED_WRITES}"));
        leave_together(&mut proposed, &layout_index, n);
    }

    // A healthy CHD, every Entry of it Matched on Payload Evidence and its Game Complete on them, is left as it is:
    // a repair would only repack it into the files the Source Set stores. A disc placed as a CHD is never completed
    // where it is placed, since that would place it as files of two formats: a Game one of whose CHDs is damaged or
    // gone is released whole, below, and one the Audit didn't read as it is now is left as it is, and needs review.
    let healthy: HashSet<&str> = i
        .placed_chds
        .iter()
        .map(String::as_str)
        .filter(|path| healthy_chd(i, path))
        .collect();
    // The CHDs the Audit found where they are placed, any of their Entries reported.
    let present: HashSet<&str> = i
        .placed_chds
        .iter()
        .map(String::as_str)
        .filter(|path| i.report.entries.iter().any(|e| e.path == *path))
        .collect();
    let chd_games: HashSet<&str> = present
        .iter()
        .filter_map(|path| i.placed_files.get(*path))
        .map(String::as_str)
        .collect();
    // Of those, the Games each of whose CHDs is there and healthy; each other one needs review.
    let healthy_games: HashSet<&str> = chd_games
        .iter()
        .copied()
        .filter(|game| {
            i.placed_chds
                .iter()
                .filter(|path| i.placed_files.get(*path).is_some_and(|g| g == game))
                .all(|path| healthy.contains(path.as_str()))
        })
        .collect();
    // The releases not released here one of whose CHDs is recorded placed and is there, each with one such CHD: no
    // Game of one is filled, rebuilt or written in the Source Set's folder, whatever the Audit read, since that would
    // split it. The next Repair after a Full Audit releases it, or leaves it placed.
    let mut placed_releases: BTreeMap<String, &str> = BTreeMap::new();
    for path in i
        .placed_chds
        .iter()
        .filter(|path| i.files.contains_key(*path))
    {
        if let Some(game) = i.placed_files.get(path)
            && !released.contains_key(&release_of(game))
        {
            let chd = placed_releases.entry(release_of(game)).or_insert(path);
            *chd = (*chd).min(path.as_str());
        }
    }
    let touches_chd: Vec<usize> = proposed
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.item.game.as_deref().is_some_and(|g| {
                chd_games.contains(g) || placed_releases.contains_key(&release_of(g))
            }) || p.item.path.as_deref().is_some_and(|t| present.contains(t))
                || p.displaces
                    .iter()
                    .any(|(d, _)| present.contains(d.as_str()))
        })
        .map(|(n, _)| n)
        .collect();
    for n in touches_chd {
        let p = &proposed[n];
        // The Game whose CHD the item touches, by its own name or by the file's.
        let game = p
            .item
            .game
            .as_deref()
            .filter(|g| chd_games.contains(g))
            .or_else(|| {
                p.item
                    .path
                    .as_deref()
                    .into_iter()
                    .chain(p.displaces.iter().map(|(d, _)| d.as_str()))
                    .find_map(|t| i.placed_files.get(t).map(String::as_str))
            });
        // A Game none of whose CHDs the Audit found, of a release one of whose CHDs is still placed.
        let sibling = p
            .item
            .game
            .clone()
            .filter(|_| game.is_none())
            .and_then(|g| Some((placed_releases.get(&release_of(&g)).copied()?, g)));
        let note = match sibling {
            Some((chd, game)) => format!(
                "left as it is: {chd}, a disc of {}, is still placed as a CHD in a play library folder. A repair \
                 never splits a game's discs, so {game} isn't repaired in your source set while one is placed. Run a full \
                 audit: if a placed CHD of the game doesn't verify or is gone, the next repair sets the game's CHDs \
                 aside in your source set's kept files, and the repair after the audit rebuilds the game",
                release_of(&game)
            ),
            None => match game.is_some_and(|g| healthy_games.contains(g)) {
                true => format!("left as it is: {PLACED_CHD}"),
                false => format!("left as it is: {PLACED_CHD_UNVERIFIED}"),
            },
        };
        let item = &mut proposed[n].item;
        item.choices = vec![RepairChoice::Leave];
        item.default = RepairChoice::Leave;
        item.chosen = RepairChoice::Leave;
        item.note = Some(note);
        leave_together(&mut proposed, &layout_index, n);
    }

    // Each disc of a release released: its CHD set aside, damaged or healthy, and a gone one's placement dropped.
    for discs in released.values() {
        for (game, r) in discs {
            let chd = r.chd.as_str();
            let mut p = Proposed {
                item: game_item(
                    game,
                    chd,
                    RepairKind::KeepAside,
                    match r.freed {
                        Freed::Gone if r.beside.is_empty() => {
                            format!("forget {chd}, which is gone; nothing is kept")
                        }
                        Freed::Gone => format!(
                            "forget {chd}, which is gone, and set the files laid out beside it aside in your \
                             source set's kept files"
                        ),
                        _ => format!("set {chd} aside in your source set's kept files"),
                    },
                ),
                proposal: None,
                displaces: Vec::new(),
                produces: None,
                checked: false,
                target: None,
                converts: Vec::new(),
                release: None,
            };
            p.item.note = Some(released_note(game, r));
            p.item.choices = vec![RepairChoice::KeepAside, RepairChoice::Leave];
            p.item.default = match r.proven {
                true => RepairChoice::KeepAside,
                false => RepairChoice::Leave,
            };
            p.item.chosen = p.item.default;
            p.release = Some(r.clone());
            proposed.push(p);
        }
    }

    // An item that would take a file under a nodump ROM's name from where it is, to keep it aside, convert it or
    // rename it into place, is left by default. A file is told by the Game whose file holds it, not by what its payload
    // matches, which may be another Game's ROM; the files held nothing a Game needs, kept aside below, are told alike.
    // A release's item sets only its CHDs aside, whose Disks a name never matches, and is left to its own rules.
    let holders = Holders::new(i.dat);
    let mut nodump_left = Vec::new();
    for (n, p) in proposed
        .iter_mut()
        .enumerate()
        .filter(|(_, p)| p.item.default != RepairChoice::Leave && p.release.is_none())
    {
        let takes = p.takes().filter_map(|path| usable.get(path));
        let Some(note) = left_for_nodump(i.dat, &holders, &layout_index, takes, IfChosen::Repair)
        else {
            continue;
        };
        let item = &mut p.item;
        if !item.choices.contains(&RepairChoice::Leave) {
            item.choices.push(RepairChoice::Leave);
        }
        item.default = RepairChoice::Leave;
        item.chosen = RepairChoice::Leave;
        item.note = Some(note);
        nodump_left.push(n);
    }

    // The choices the Operator made in place of the defaults; those for files holding nothing are checked below.
    for (key, choice) in i.choices {
        let Some(found) = proposed.iter_mut().find(|p| p.item.key == *key) else {
            if key.starts_with("file:") {
                continue;
            }
            return Err(Error::Refused(format!("the plan has no item {key}")));
        };
        if !found.item.choices.contains(choice) {
            return Err(Error::Refused(format!(
                "{key} cannot be set to {}",
                choice.label()
            )));
        }
        found.item.chosen = *choice;
    }
    // Every disc of a release is repaired alike: choosing to repair one and leave another is refused, and leaving one
    // leaves them all.
    let explicit: Vec<RepairItem> = proposed
        .iter()
        .filter(|p| i.choices.contains_key(&p.item.key))
        .map(|p| p.item.clone())
        .collect();
    if let Some(why) = split_release(&explicit) {
        return Err(Error::Refused(why));
    }
    let left: Vec<usize> = proposed
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            p.item.key.starts_with("game:")
                && p.item.chosen == RepairChoice::Leave
                && i.choices.contains_key(&p.item.key)
        })
        .map(|(n, _)| n)
        .collect();
    // Under a Set Layout a family is repacked whole: choosing to repair one Game of it while another is left is refused.
    let chose = |key: &str| i.choices.contains_key(key);
    let left_by = left.iter().chain(&nodump_left).copied();
    if let Some(why) = split_family(&proposed, &layout_index, chose, left_by) {
        return Err(Error::Refused(why));
    }
    for n in left {
        leave_together(&mut proposed, &layout_index, n);
    }
    // The rest of the family of each Game left for a nodump ROM's name, unless you chose to repair it, is left by
    // default too.
    for n in nodump_left {
        if proposed[n].item.chosen == RepairChoice::Leave {
            for s in leave_family(&mut proposed, &layout_index, n) {
                proposed[s].item.default = RepairChoice::Leave;
            }
        }
    }
    // Choosing to set one disc of a placed release aside sets every disc of it aside, as it is never split.
    let chosen_aside: BTreeSet<String> = proposed
        .iter()
        .filter(|p| p.item.chosen != RepairChoice::Leave && i.choices.contains_key(&p.item.key))
        .filter_map(|p| p.release.as_ref().map(|r| r.release.clone()))
        .collect();
    for p in proposed.iter_mut().filter(|p| {
        p.release
            .as_ref()
            .is_some_and(|r| chosen_aside.contains(&r.release))
    }) {
        p.item.chosen = RepairChoice::KeepAside;
    }

    // An item that would keep aside the last copy of a ROM no repair writes is left, as is, in turn, any item that
    // relied on it.
    loop {
        let preserved = Preserved::of(i, &proposed, &dat_roms, &held, &scopes);
        let lost = proposed.iter().position(|p| {
            p.checked
                && p.item.chosen != RepairChoice::Leave
                && p.displaces.iter().any(|(path, _)| {
                    usable
                        .get(path.as_str())
                        .is_some_and(|file| !preserved.lost(i.matches, path, file).is_empty())
                })
        });
        // An item that would keep aside a copy of a ROM before the only write that covers it is left too, unless a
        // file that stays holds one.
        let lost = lost.map(|n| (n, ONLY_COPY)).or_else(|| {
            let (_, ungated) = steps_of(i, &proposed, &held_back);
            let waits = ungated
                .into_iter()
                .find(|u| !preserved.stays_beside(&u.path, &u.rom))?;
            (proposed.iter())
                .position(|p| p.item.key == waits.item)
                .map(|n| (n, WAITS_ON_LATER))
        });
        let Some((lost, why)) = lost else {
            // A disc no item repairs stays stored as it is, so no other disc of its game is stored otherwise.
            let Some((repaired, stays)) = release_split_by_unrepaired(
                i,
                &layout_index,
                &wanted,
                &game_files,
                &good,
                &proposed,
                &released,
            ) else {
                break;
            };
            let game = proposed[repaired].item.game.clone().unwrap_or_default();
            for p in proposed.iter_mut().filter(|p| {
                p.item.key.starts_with("game:")
                    && p.item.chosen != RepairChoice::Leave
                    && p.item
                        .game
                        .as_deref()
                        .is_some_and(|g| release_of(g) == release_of(&game))
            }) {
                p.item.chosen = RepairChoice::Leave;
                p.item.note = Some(format!(
                    "left as it is: {stays}, another disc of the same game, can't be repaired now and stays \
                     stored as it is, and every disc of a game is stored alike"
                ));
            }
            continue;
        };
        let item = &mut proposed[lost].item;
        item.chosen = RepairChoice::Leave;
        item.note = Some(why.into());
        if proposed[lost].item.key.starts_with("game:") {
            leave_together(&mut proposed, &layout_index, lost);
        }
    }

    // A file holding nothing a Game needs: Unmatched Entries, or, in the Source Set's folder, copies of payloads that a
    // Game's own file there holds once repaired, under whichever name: one of a Game left as it is, as it is in place,
    // or one an applied item writes there, exactly as it writes it ([`produced_by`]). A Placed Game's files are of
    // another scope: they never make a file of the Source Set's folder a spare copy, and are never one themselves, as a
    // placed file holding a ROM leaves its Library Folder only when its Game returns home or is repaired there.
    let whole = copies_in(
        i.matches,
        (stays_whole.iter())
            .filter(|path| scopes.file(path) == Scope::Source)
            .map(|path| (*path, usable[path].entries.as_slice())),
        &dat_roms,
    );
    let written = produced_by(i, &proposed, &scopes);
    let covered_rom = |r: usize| {
        let sums = Sums::of(&i.dat.roms[r]);
        whole.any_where(&sums, |_| true) || written.any_where(&sums, |at| at == Scope::Source)
    };
    // Only by files that are there now and stay as they are, never by this repair's writes, which can fail.
    let covered_whole_rom = |r: usize| whole.any_where(&Sums::of(&i.dat.roms[r]), |_| true);
    // Every file an applied item reads.
    let read: HashSet<String> = (proposed.iter())
        .filter(|p| p.item.chosen != RepairChoice::Leave)
        .flat_map(|p| read_from(i, p).0)
        .collect();
    let mut aside = Vec::new();
    for (path, file) in &usable {
        if referenced.contains(path) || file.unreadable || file.entries.is_empty() {
            continue;
        }
        let source = scopes.file(path) == Scope::Source;
        // A file holding a Mismatched Entry that no item replaces: in the Source Set's folder, set aside like one
        // holding nothing a Game needs, as the DAT says its bytes are no ROM. A Placed Game's file is left as it is.
        if file
            .entries
            .iter()
            .any(|e| e.finding == Finding::Mismatched)
        {
            if source {
                aside.push(mismatched_aside(
                    i,
                    &holders,
                    &layout_index,
                    &dat_roms,
                    path,
                    file,
                )?);
            }
            continue;
        }
        // An Entry whose payload isn't known, as one listing no ROM whose read isn't on record, holds what nothing
        // tells: never spare, as an empty list of what it holds would be covered by anything.
        let spare = file.entries.iter().all(|e| match e.finding {
            Finding::Unmatched => true,
            Finding::Matched | Finding::Misnamed => {
                source
                    && i.matches.payload(e).is_some()
                    && (i.matches.roms(e).into_iter()).all(&covered_rom)
            }
            _ => false,
        });
        if !spare {
            continue;
        }
        let key = format!("file:{path}");
        // A file holding a copy of a ROM is kept aside only once the Operator chooses it, as what makes it spare may be
        // another item's write, which can fail, unless whole files that stay as they are hold every ROM it holds and
        // nothing reads it, such as a duplicate of a Game under an older name. One holding nothing a Game needs
        // is kept aside by default.
        let copies = (file.entries.iter())
            .any(|e| matches!(e.finding, Finding::Matched | Finding::Misnamed));
        let duplicate = copies
            && !read.contains(*path)
            && (file.entries.iter())
                .filter(|e| matches!(e.finding, Finding::Matched | Finding::Misnamed))
                .all(|e| {
                    i.matches.payload(e).is_some()
                        && (i.matches.roms(e).into_iter()).all(&covered_whole_rom)
                });
        let nodump = left_for_nodump(i.dat, &holders, &layout_index, [file], IfChosen::KeepAside);
        let (default, note) = match (nodump, copies, duplicate) {
            (Some(why), _, _) => (RepairChoice::Leave, Some(why)),
            (None, true, true) => (RepairChoice::KeepAside, Some(DUPLICATE.to_owned())),
            (None, true, false) => (RepairChoice::Leave, Some(SPARE_COPY.to_owned())),
            (None, false, _) => (RepairChoice::KeepAside, None),
        };
        let chosen = i.choices.get(&key).copied().unwrap_or(default);
        // A file holding one ROM no DAT knows can be added as an Addition, from where it is kept.
        let addable =
            matches!(file.entries.as_slice(), [only] if only.finding == Finding::Unmatched);
        let choices = match addable {
            true => vec![
                RepairChoice::KeepAside,
                RepairChoice::AddAddition,
                RepairChoice::Leave,
            ],
            false => vec![RepairChoice::KeepAside, RepairChoice::Leave],
        };
        if !choices.contains(&chosen) {
            return Err(Error::Refused(format!(
                "{key} cannot be set to {}",
                chosen.label()
            )));
        }
        let addition = match (chosen, i.additions.get(&key)) {
            (RepairChoice::AddAddition, Some(new)) => Some(new.clone()),
            (RepairChoice::AddAddition, None) => {
                return Err(Error::Refused(format!(
                    "{key}: choose the system and name to add it as an addition under"
                )));
            }
            (_, Some(_)) => {
                return Err(Error::Refused(format!(
                    "{key} is not chosen to be added as an addition"
                )));
            }
            (_, None) => None,
        };
        let summary = match (copies, duplicate) {
            (true, true) => format!("{path} holds only copies of ROMs other files hold"),
            (true, false) => {
                format!("{path} holds only copies of ROMs another file holds or this repair writes")
            }
            (false, _) => format!("{path} holds nothing a game needs"),
        };
        aside.push(Proposed {
            item: RepairItem {
                key,
                kind: RepairKind::KeepAside,
                game: None,
                path: Some(path.to_string()),
                from: Vec::new(),
                from_outside: Vec::new(),
                member: None,
                summary: summary.clone(),
                choices,
                default,
                chosen,
                note,
                addition,
                addition_rom: None,
                addition_target: None,
            },
            proposal: None,
            displaces: vec![(path.to_string(), summary)],
            produces: None,
            checked: false,
            target: None,
            converts: Vec::new(),
            release: None,
        });
    }
    for key in i.choices.keys().chain(i.additions.keys()) {
        if key.starts_with("file:") && !aside.iter().any(|p| p.item.key == *key) {
            return Err(Error::Refused(format!("the plan has no item {key}")));
        }
    }
    proposed.extend(aside);

    // What the Operator chose to keep aside is kept aside even when it is the last copy of a ROM, which the item then
    // says: it can be restored from the Kept Files. Nothing a Repair keeps aside by default holds a ROM that no file
    // that stays holds.
    let preserved = Preserved::of(i, &proposed, &dat_roms, &held, &scopes);
    let last: Vec<(usize, Vec<String>)> = proposed
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            !p.checked
                && matches!(
                    p.item.chosen,
                    RepairChoice::KeepAside | RepairChoice::AddAddition
                )
        })
        .filter_map(|(n, p)| {
            let lost: BTreeSet<String> = p
                .displaces
                .iter()
                .filter_map(|(path, _)| Some((path, usable.get(path.as_str())?)))
                .flat_map(|(path, file)| preserved.lost(i.matches, path, file))
                .map(|(game, name)| format!("{name} of {game}"))
                .collect();
            (!lost.is_empty()).then(|| (n, lost.into_iter().collect()))
        })
        .collect();
    for (n, lost) in last {
        proposed[n].item.note = Some(format!(
            "this sets aside the last copy in the source set of {}; you can restore it from the kept files",
            lost.join(", ")
        ));
    }

    if stays_zip > 0 {
        notes.push(format!(
            "{stays_zip} game{} with more than one ROM stay{} TorrentZip: only a game with one ROM can be stored loose",
            if stays_zip == 1 { "" } else { "s" },
            if stays_zip == 1 { "s" } else { "" },
        ));
    }
    if arcade_zip > 0 {
        notes.push(format!(
            "{arcade_zip} arcade game{} stay{} TorrentZip, whatever format you give source sets: arcade emulators \
             read each game from a ZIP",
            if arcade_zip == 1 { "" } else { "s" },
            if arcade_zip == 1 { "s" } else { "" },
        ));
    }
    let (steps, ungated) = steps_of(i, &proposed, &held_back);
    let preserved = Preserved::of(i, &proposed, &dat_roms, &held, &scopes);
    let ungated: Vec<String> = (ungated.into_iter())
        .filter(|u| !preserved.stays_beside(&u.path, &u.rom))
        .map(|u| u.item)
        .collect();
    // Every Keep of a Repair item but a release's waits for its cover, as the loop that leaves an item keeping aside a
    // last copy leaves one that can't ([`WAITS_ON_LATER`]); a file kept aside on its own is kept after every write but
    // a conversion's, which never needs waiting for.
    if let Some(item) = ungated.first() {
        return Err(Error::Refused(format!(
            "{item} would set a file aside before the copy it relies on is written; plan again"
        )));
    }
    add_left(&mut incomplete, disk_left);
    // A Game's item is named only when, as chosen, it writes something of the Game.
    for l in &mut incomplete {
        l.item = l
            .item
            .take()
            .filter(|key| steps.iter().any(|s| s.item == *key));
    }
    let releasing = proposed
        .iter()
        .filter(|p| p.release.is_some() && p.item.chosen != RepairChoice::Leave)
        .map(|p| p.item.key.clone())
        .collect();
    Ok(Planned {
        items: (proposed.iter())
            .map(|p| {
                let (from, from_outside) = read_from(i, p);
                RepairItem {
                    from,
                    from_outside,
                    ..p.item.clone()
                }
            })
            .collect(),
        steps,
        notes,
        left_incomplete: incomplete,
        released: releasing,
    })
}

/// The steps that carry out what each item chosen does: every Build first, then every Keep of a file in the way of a
/// new one, every Rename, every Publish, every Fill, and then every Keep of an original, once all its item put in place
/// is there. A conversion that shares no file with another item then follows, each in turn: its Builds,
/// the Keep of what it displaces from its new files' names, its Publishes, the Keep of each original and, when the
/// Storage Policy deletes originals, the Delete of each original, so that a folder being converted holds at most one
/// converted Game more than it did at any time. With the steps, each Keep that can't wait for the write that covers a
/// ROM it keeps aside ([`Ungated`]).
fn steps_of(
    i: &Inputs,
    proposed: &[Proposed],
    held_back: &BTreeSet<i64>,
) -> (Vec<PlannedStep>, Vec<Ungated>) {
    let applied: Vec<&Proposed> = proposed
        .iter()
        .filter(|p| p.item.chosen != RepairChoice::Leave)
        .collect();
    // Each Ingest Folder item a fill left as it is reads, which stays where it is for it.
    let mut stays = held_back.clone();
    for p in proposed
        .iter()
        .filter(|p| p.item.chosen == RepairChoice::Leave)
    {
        match &p.proposal {
            Some(Proposal::Fill { candidate }) => {
                stays.insert(i.candidates[*candidate].item.id);
            }
            Some(Proposal::Folder { parts }) => {
                stays.extend(parts.iter().filter_map(|part| match part {
                    Part::Fill { candidate, .. } => Some(i.candidates[*candidate].item.id),
                    _ => None,
                }));
            }
            _ => {}
        }
    }
    let touches = |p: &Proposed| -> BTreeSet<String> {
        let mut paths: BTreeSet<String> =
            p.displaces.iter().map(|(path, _)| path.clone()).collect();
        let local = |r: &&RepairRom| r.cue_pack.is_none();
        match &p.proposal {
            Some(Proposal::Build { roms }) => {
                paths.extend(roms.iter().filter(local).map(|r| r.from.clone()))
            }
            Some(Proposal::Rename { from, .. }) => {
                paths.insert(from.clone());
            }
            Some(Proposal::Folder { parts }) => {
                for part in parts {
                    match part {
                        Part::Build { target, rom } => {
                            paths.insert(target.clone());
                            if rom.cue_pack.is_none() {
                                paths.insert(rom.from.clone());
                            }
                        }
                        Part::Rename { from, to, .. } => {
                            paths.insert(from.clone());
                            paths.insert(to.clone());
                        }
                        Part::Fill { target, .. } => {
                            paths.insert(target.clone());
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some((target, _)) = &p.target {
            paths.insert(target.clone());
        }
        paths
    };
    let alone = |p: &Proposed| {
        let mine = touches(p);
        applied
            .iter()
            .filter(|o| o.item.key != p.item.key)
            .all(|o| touches(o).is_disjoint(&mine))
    };
    let (turns, together): (Vec<&Proposed>, Vec<&Proposed>) = applied
        .iter()
        .partition(|p| !p.converts.is_empty() && alone(p));
    // What each applied item writes ([`writes_of`]), by its key: its Builds, Renames and Fills, each placed below.
    let (mut builds_by, mut renames_by, mut fills_by) =
        (HashMap::new(), HashMap::new(), HashMap::new());
    for p in &applied {
        let key = p.item.key.as_str();
        let writes = writes_of(i, p);
        builds_by.insert(key, writes.builds);
        renames_by.insert(key, writes.renames);
        fills_by.insert(key, writes.fills);
    }
    let mut steps = Vec::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    released_steps(i, &applied, &mut names, &mut steps);
    let mut builds: Vec<(&str, u32, String)> = Vec::new();
    for p in &together {
        for (target, step) in builds_by.remove(p.item.key.as_str()).unwrap_or_default() {
            builds.push((&p.item.key, steps.len() as u32, target));
            steps.push(step);
        }
    }
    let built_by =
        |key: &str| -> Vec<u32> { builds.iter().filter(|b| b.0 == key).map(|b| b.1).collect() };
    // Every name a file is put in place under: what is there now is in the way, and is kept aside first. Any other
    // file an item displaces, an original it reads, is kept aside only once all the item puts in place is there.
    let mut destinations: BTreeSet<&str> = builds.iter().map(|b| b.2.as_str()).collect();
    for p in &together {
        if let Some((target, _)) = &p.target {
            destinations.insert(target);
        }
        if let Some(Proposal::Folder { parts }) = &p.proposal {
            for part in parts {
                match part {
                    Part::Build { target, .. } | Part::Fill { target, .. } => {
                        destinations.insert(target);
                    }
                    Part::Rename { to, .. } => {
                        destinations.insert(to);
                    }
                }
            }
        }
    }
    let mut keeps: Vec<PlannedStep> = Vec::new();
    for p in &together {
        keeps_of(
            i,
            p,
            |path| destinations.contains(path),
            built_by(&p.item.key),
            &mut names,
            &mut keeps,
        );
    }
    steps.extend(keeps);
    for p in &together {
        steps.extend(renames_by.remove(p.item.key.as_str()).unwrap_or_default());
    }
    for (item, build, target) in &builds {
        steps.push(PlannedStep {
            item: item.to_string(),
            step: RepairStep::Publish {
                build: *build,
                target: target.clone(),
            },
        });
    }
    for p in &together {
        steps.extend(fills_by.remove(p.item.key.as_str()).unwrap_or_default());
    }
    let mut originals: Vec<PlannedStep> = Vec::new();
    for p in &together {
        let placed: Vec<u32> = steps
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.item == p.item.key
                    && matches!(
                        s.step,
                        RepairStep::Build { .. }
                            | RepairStep::Rename { .. }
                            | RepairStep::Publish { .. }
                            | RepairStep::Fill { .. }
                    )
            })
            .map(|(n, _)| n as u32)
            .collect();
        keeps_of(
            i,
            p,
            |path| !destinations.contains(path),
            placed,
            &mut names,
            &mut originals,
        );
    }
    steps.extend(originals);
    for p in turns {
        let originals = &p.converts;
        // What you approved keeping aside from the new files' names goes first; the new files are in place before
        // any original is moved, so a destination still taken leaves the originals where they are.
        let mut built = Vec::new();
        for (target, step) in builds_by.remove(p.item.key.as_str()).unwrap_or_default() {
            built.push((steps.len() as u32, target));
            steps.push(step);
        }
        assert!(!built.is_empty(), "a conversion builds");
        // It only builds, so it writes exactly what [`produced_by`] counts for it.
        assert!(
            renames_by
                .get(p.item.key.as_str())
                .is_none_or(Vec::is_empty)
                && fills_by.get(p.item.key.as_str()).is_none_or(Vec::is_empty),
            "a conversion only builds"
        );
        // An original at a new file's name, such as a TorrentZip whose members alone are renamed, is in its way: it
        // is kept aside once that file is staged and verified, before it is put in place.
        let in_way = |path: &str| built.iter().any(|(_, target)| target == path);
        let mut occupants = Vec::new();
        keeps_of(
            i,
            p,
            |path| !originals.iter().any(|o| o == path) || in_way(path),
            built.iter().map(|b| b.0).collect(),
            &mut names,
            &mut occupants,
        );
        let kept_in_way: Vec<(String, u32)> = occupants
            .iter()
            .enumerate()
            .filter_map(|(n, s)| match &s.step {
                RepairStep::Keep { path, .. } if originals.contains(path) => {
                    Some((path.clone(), (steps.len() + n) as u32))
                }
                _ => None,
            })
            .collect();
        steps.extend(occupants);
        let mut pairs = Vec::new();
        for (build, target) in built {
            pairs.push((build, steps.len() as u32));
            steps.push(PlannedStep {
                item: p.item.key.clone(),
                step: RepairStep::Publish { build, target },
            });
        }
        let needs: Vec<u32> = pairs.iter().flat_map(|&(b, p)| [b, p]).collect();
        for original in originals {
            let keep = match kept_in_way.iter().find(|(path, _)| path == original) {
                Some((_, keep)) => *keep,
                None => {
                    let keep = steps.len() as u32;
                    let mut keeps = Vec::new();
                    keeps_of(
                        i,
                        p,
                        |path| path == original,
                        needs.clone(),
                        &mut names,
                        &mut keeps,
                    );
                    assert_eq!(keeps.len(), 1, "the original is kept");
                    steps.extend(keeps);
                    keep
                }
            };
            if i.storage.delete_originals {
                let (build, publish) = pairs[0];
                steps.push(PlannedStep {
                    item: p.item.key.clone(),
                    step: RepairStep::Delete {
                        path: original.clone(),
                        build,
                        keep,
                        publish,
                        also: pairs[1..].to_vec(),
                    },
                });
            }
        }
    }
    // A file is kept aside only once every file written from it, or written with a copy of a payload it holds, is
    // written and verified, whichever item writes it: a ZIP that the layout no longer keeps a ROM in may be where a
    // sibling's copy is written from (ADR 0026), and a copy a fill writes from an ingest folder is no copy at all if the
    // fill fails. A conversion's writes are never waited for, as each reads only its own originals, kept aside once
    // they verify; nor a release's, which sets placed CHDs aside by its own rules (ADR 0023). A Keep whose file holds a
    // payload that only a later write of another item covers can't wait for it, and its item is returned, to be left.
    let mut entries_at: HashMap<&str, Vec<&Entry>> = HashMap::new();
    for e in &i.report.entries {
        entries_at.entry(e.path.as_str()).or_default().push(e);
    }
    // The ROMs the file at `path` holds, worked out for each file kept aside rather than for every file.
    let held = |path: &str| -> Vec<&Rom> {
        (entries_at.get(path).into_iter().flatten())
            .flat_map(|e| i.matches.roms(e))
            .map(|r| &i.dat.roms[r])
            .collect()
    };
    let mut written = Copies::new();
    let mut reads: Vec<(u32, BTreeSet<&str>)> = Vec::new();
    // Each Publish, by the Build whose staged file it puts in place.
    let mut published: Vec<(u32, u32)> = Vec::new();
    for (n, s) in steps.iter().enumerate() {
        if let RepairStep::Publish { build, .. } = &s.step {
            published.push((*build, n as u32));
        }
        let roms = match &s.step {
            RepairStep::Build { roms, sources, .. } => {
                reads.push((n as u32, sources.keys().map(String::as_str).collect()));
                roms.iter().map(|r| &r.rom).collect()
            }
            RepairStep::Fill { roms, .. } => roms.iter().map(|r| &r.rom).collect(),
            RepairStep::Rename { roms, .. } => roms.iter().collect(),
            _ => Vec::new(),
        };
        for rom in roms {
            written.insert(Sums::of_expected(rom), n as u32);
        }
    }
    // A conversion's steps, and a release's, which are never another Keep's cover to wait for.
    let apart: BTreeSet<&str> = (applied.iter())
        .filter(|p| !p.converts.is_empty() || p.release.is_some())
        .map(|p| p.item.key.as_str())
        .collect();
    let releases: BTreeSet<&str> = (applied.iter())
        .filter(|p| p.release.is_some())
        .map(|p| p.item.key.as_str())
        .collect();
    let mut ungated = Vec::new();
    let mut extra_needs: Vec<(usize, Vec<u32>)> = Vec::new();
    for (k, s) in steps.iter().enumerate() {
        let RepairStep::Keep { path, needs, .. } = &s.step else {
            continue;
        };
        // A release's Keeps come first, by its own rules (ADR 0023).
        let waits = !releases.contains(s.item.as_str());
        let publishes = |b: u32| {
            (published.iter())
                .filter(move |(of, _)| *of == b)
                .map(|(_, p)| *p)
        };
        // A write is there before the Keep once it comes first: a Build's file is staged and verified, and only a
        // file put at its name since can keep its Publish from putting it in place.
        let before = |b: u32| (b as usize) < k;
        let mut more: BTreeSet<u32> = BTreeSet::new();
        for rom in held(path) {
            let covers = written.all_where(&Sums::of(rom));
            // Its own item's steps are ordered as that item needs, a file in the way of its fill kept aside first.
            let own = covers.iter().any(|b| steps[*b as usize].item == s.item);
            let others: Vec<u32> = (covers.iter().copied())
                .filter(|b| !apart.contains(steps[*b as usize].item.as_str()))
                .collect();
            // Another item's write that only comes later can't be waited for, unless a file that stays holds a copy,
            // such as one a Rename moves ([`Preserved::stays_beside`]).
            if waits && !own && !others.is_empty() && !others.iter().any(|b| before(*b)) {
                ungated.push(Ungated {
                    item: s.item.clone(),
                    path: path.clone(),
                    rom: (i.dat.games[rom.game].clone(), rom.name.to_string()),
                });
            }
            more.extend(covers);
        }
        more.extend(
            (reads.iter())
                .filter(|(_, from)| from.contains(path.as_str()))
                .map(|(b, _)| *b),
        );
        // A file built is there once it is published too.
        let built: Vec<u32> = more.iter().flat_map(|b| publishes(*b)).collect();
        more.extend(built);
        more.retain(|b| (*b as usize) < k && !needs.contains(b));
        if !more.is_empty() {
            extra_needs.push((k, more.into_iter().collect()));
        }
    }
    for (k, more) in extra_needs {
        if let RepairStep::Keep { needs, .. } = &mut steps[k].step {
            needs.extend(more);
        }
    }
    leave_for_later_fills(&mut steps, stays);
    (steps, ungated)
}

/// A Keep of item `item` that can't wait for the write covering ROM `rom` of the file at `path` it keeps aside, as
/// that write comes later and is another item's.
struct Ungated {
    item: String,
    path: String,
    rom: RomKey,
}

/// A kept name for `path` whose [`name_key`] is not yet in `names`, taken.
fn kept_as(path: &str, names: &mut BTreeSet<String>) -> String {
    let base = base_name(path);
    let name = (1..)
        .map(|n| kept_name(base, n))
        .find(|name| !names.contains(&name_key(name)))
        .expect("a free name");
    names.insert(name_key(&name));
    name
}

/// Appends to `steps` the steps that release each placed release of `applied`, before any other step (ADR 0023): a
/// Keep step for each file laid out beside its CHDs, then one for each CHD of it still there, needing every one of
/// those, so that a release is found again by its CHDs until the last of them is kept, and a file beside them that
/// can't be set aside leaves the whole release placed. A release every CHD of which is gone is found again by its
/// records alone, which the last Keep of a file beside them drops: that Keep needs every one before it. Nothing of a
/// release is extracted, deleted, put home or filled, so each step ends with its file either still placed or kept: a
/// stop between them leaves a release with some discs placed and the rest kept, which the next repair releases.
fn released_steps(
    i: &Inputs,
    applied: &[&Proposed],
    names: &mut BTreeSet<String>,
    steps: &mut Vec<PlannedStep>,
) {
    let mut releases: BTreeMap<&str, Vec<&Proposed>> = BTreeMap::new();
    for p in applied {
        if let Some(r) = &p.release {
            releases.entry(r.release.as_str()).or_default().push(p);
        }
    }
    let seen = |path: &str| -> SeenFile {
        match i.files.get(path) {
            Some(seen) => seen_file(seen),
            None => i
                .beside
                .values()
                .flatten()
                .find(|(p, _)| p == path)
                .map(|(_, seen)| seen_file(seen))
                .expect("a file beside a placed release, as seen"),
        }
    };
    for discs in releases.into_values() {
        let mut keep = |p: &Proposed, path: &str, reason: String, needs: Vec<u32>| {
            steps.push(PlannedStep {
                item: p.item.key.clone(),
                step: RepairStep::Keep {
                    path: path.to_owned(),
                    kept_name: kept_as(path, names),
                    reason,
                    seen: seen(path),
                    needs,
                    affects: Vec::new(),
                },
            });
            steps.len() as u32 - 1
        };
        let gone = discs
            .iter()
            .all(|p| p.release.as_ref().is_some_and(|r| r.freed == Freed::Gone));
        let files: Vec<(&Proposed, &Released, &String)> = discs
            .iter()
            .flat_map(|p| {
                let r = p.release.as_ref().expect("a release's disc");
                r.beside.iter().map(move |path| (*p, r, path))
            })
            .collect();
        let mut beside = Vec::new();
        for (n, (p, r, path)) in files.iter().enumerate() {
            let last_of_gone = gone && n + 1 == files.len();
            let needs = match last_of_gone {
                true => beside.clone(),
                false => Vec::new(),
            };
            beside.push(keep(
                p,
                path,
                format!(
                    "it was laid out beside the CHDs of {}, set aside with them",
                    r.release
                ),
                needs,
            ));
        }
        for p in &discs {
            let r = p.release.as_ref().expect("a release's disc");
            let game = p.item.game.as_deref().unwrap_or(&r.release);
            let reason = match r.freed {
                Freed::Damaged => format!(
                    "it was the only copy of {game}, a CHD that didn't verify, set aside by a repair"
                ),
                Freed::Healthy => format!(
                    "it was the only copy of {game}, set aside by a repair with the other discs of {}, one of which \
                     didn't verify or was gone",
                    r.release
                ),
                Freed::Gone => continue,
            };
            keep(p, &r.chd, reason, beside.clone());
        }
    }
}

/// The steps that put what item `p` writes in place, as [`steps_of`] orders them: each file it builds, with its Build
/// step; its Renames; and its Fills.
#[derive(Default)]
struct Writes {
    builds: Vec<(String, PlannedStep)>,
    renames: Vec<PlannedStep>,
    fills: Vec<PlannedStep>,
}

impl Writes {
    /// Each ROM the steps write, exactly as they write it.
    fn roms(self) -> impl Iterator<Item = ExpectedRom> {
        (self.builds.into_iter().map(|(_, step)| step))
            .chain(self.renames)
            .chain(self.fills)
            .flat_map(|s| match s.step {
                RepairStep::Build { roms, .. } | RepairStep::Fill { roms, .. } => {
                    roms.into_iter().map(|r| r.rom).collect()
                }
                RepairStep::Rename { roms, .. } => roms,
                _ => Vec::new(),
            })
    }
}

/// What item `p` writes ([`Writes`]).
fn writes_of(i: &Inputs, p: &Proposed) -> Writes {
    let build_step = |target: String, loose: bool, roms: Vec<RepairRom>| {
        let sources = roms
            .iter()
            .filter(|r| r.cue_pack.is_none())
            .map(|r| (r.from.clone(), seen_file(&i.files[&r.from])))
            .collect();
        PlannedStep {
            item: p.item.key.clone(),
            step: RepairStep::Build {
                target,
                roms,
                sources,
                loose,
            },
        }
    };
    let rename = |from: &str, to: String, roms: Vec<ExpectedRom>, loose: bool| PlannedStep {
        item: p.item.key.clone(),
        step: RepairStep::Rename {
            from: from.to_owned(),
            to,
            seen: seen_file(&i.files[from]),
            roms,
            loose,
        },
    };
    let mut writes = Writes::default();
    match &p.proposal {
        Some(Proposal::Build { roms }) => {
            let (target, loose) = p.target.clone().expect("a game's target");
            (writes.builds).push((target.clone(), build_step(target, loose, roms.clone())));
        }
        Some(Proposal::Rename { from, roms }) => {
            let (to, loose) = p.target.clone().expect("a game's target");
            writes.renames.push(rename(from, to, roms.clone(), loose));
        }
        Some(Proposal::Fill { candidate }) => {
            writes.fills.push(fill_of(i, p, &i.candidates[*candidate]));
        }
        Some(Proposal::Folder { parts }) => {
            for part in parts {
                match part {
                    Part::Build { target, rom } => writes.builds.push((
                        target.clone(),
                        build_step(target.clone(), true, vec![rom.clone()]),
                    )),
                    Part::Rename { from, to, rom } => {
                        (writes.renames).push(rename(from, to.clone(), vec![rom.clone()], true));
                    }
                    Part::Fill {
                        target,
                        rom,
                        candidate,
                    } => {
                        writes.fills.push(folder_fill_of(
                            p,
                            target,
                            rom,
                            &i.candidates[*candidate],
                        ));
                    }
                }
            }
        }
        None => {}
    }
    writes
}

/// Appends to `keeps` a Keep step for each file `p` displaces whose path is `chosen`, needing the steps `needs`, under
/// a kept name whose [`name_key`] is not yet in `names`; a file another item already keeps aside is kept once, for both.
fn keeps_of(
    i: &Inputs,
    p: &Proposed,
    chosen: impl Fn(&str) -> bool,
    needs: Vec<u32>,
    names: &mut BTreeSet<String>,
    keeps: &mut Vec<PlannedStep>,
) {
    for (path, reason) in p.displaces.iter().filter(|(path, _)| chosen(path)) {
        if let Some(keep) = keeps
            .iter_mut()
            .find(|k| matches!(&k.step, RepairStep::Keep { path: at, .. } if at == path))
        {
            let RepairStep::Keep {
                needs: theirs,
                affects,
                ..
            } = &mut keep.step
            else {
                unreachable!("a keep step");
            };
            theirs.extend(needs.iter().copied());
            if keep.item != p.item.key && !affects.contains(&p.item.key) {
                affects.push(p.item.key.clone());
            }
            continue;
        }
        let name = kept_as(path, names);
        keeps.push(PlannedStep {
            item: p.item.key.clone(),
            step: RepairStep::Keep {
                path: path.clone(),
                kept_name: name,
                reason: reason.clone(),
                seen: seen_file(&i.files[path]),
                needs: needs.clone(),
                affects: Vec::new(),
            },
        });
    }
}

/// What a Fill of Game `game` from ingest candidate `c` writes: each ROM of the Game the item holds, in DAT order,
/// which is each the Game needs and maybe others (ADR 0025), and never a ROM of a Dependency.
fn fill_roms(i: &Inputs, game: &str, c: &FillCandidate) -> Vec<RepairRom> {
    let index = i.dat.game_index(game).expect("a game of the DAT");
    roms_of(i.dat, index)
        .into_iter()
        .filter_map(|rom| {
            let matched = c.matched.rom(&rom.name)?;
            Some(RepairRom {
                member: matched.member.clone(),
                rom,
                from: c.item.name.clone(),
                cue_pack: None,
            })
        })
        .collect()
}

/// The Fill step of `p`, from ingest candidate `c`.
fn fill_of(i: &Inputs, p: &Proposed, c: &FillCandidate) -> PlannedStep {
    let game = p.item.game.as_deref().expect("a game");
    let (target, loose) = p.target.clone().expect("a game's target");
    let roms = fill_roms(i, game, c);
    // The original is deleted only once what was written reads as exactly this one ROM, from a loose file.
    let exact = match roms.as_slice() {
        [only] if !c.item.assessment.zip && only.member.is_none() => Some(only.rom.clone()),
        _ => None,
    };
    PlannedStep {
        item: p.item.key.clone(),
        step: RepairStep::Fill {
            target,
            ingest_root: c.root.clone(),
            item: c.item.id,
            name: c.item.name.clone(),
            seen: seen_file(&c.seen),
            sha256: c.item.assessment.sha256.clone(),
            roms,
            exact,
            loose,
            leave: false,
        },
    }
}

/// The Fill step of `p` that writes `target`, a file of a loose folder, as `rom` from ingest candidate `c`.
fn folder_fill_of(p: &Proposed, target: &str, rom: &ExpectedRom, c: &FillCandidate) -> PlannedStep {
    let member = c
        .matched
        .roms
        .iter()
        .find(|m| rom.name == m.rom)
        .and_then(|m| m.member.clone());
    // The original is deleted only once what was written reads as exactly this ROM, from a loose file.
    let exact = (!c.item.assessment.zip && member.is_none()).then(|| rom.clone());
    PlannedStep {
        item: p.item.key.clone(),
        step: RepairStep::Fill {
            target: target.to_owned(),
            ingest_root: c.root.clone(),
            item: c.item.id,
            name: c.item.name.clone(),
            seen: seen_file(&c.seen),
            sha256: c.item.assessment.sha256.clone(),
            roms: vec![RepairRom {
                rom: rom.clone(),
                from: c.item.name.clone(),
                member,
                cue_pack: None,
            }],
            exact,
            loose: true,
            leave: false,
        },
    }
}

/// Marks every Fill step of `steps` that reads an Ingest Folder item a later Fill step reads too, or one of `stays`, as
/// leaving it in place: each but the last copies it, and the last moves it, unless a fill left as it is reads it too,
/// when every one copies it and it stays for that fill. Worked out over every plan item, whichever plan item each step
/// is of, so that leaving one plan item never moves the Ingest Folder item away before another's copy reads it, nor
/// away from a fill the Operator left. The Fill steps are built with `leave` unset, for this to set.
fn leave_for_later_fills(steps: &mut [PlannedStep], stays: BTreeSet<i64>) {
    let mut later = stays;
    for s in steps.iter_mut().rev() {
        if let RepairStep::Fill { item, leave, .. } = &mut s.step {
            *leave = !later.insert(*item);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};
    use std::path::Path;

    use stage_select_api::storage::Storage;
    use stage_select_api::{Entry, Finding, RomRef};
    use stage_select_engine::dat::{Dat, SetLayout};
    use stage_select_test_fixtures::{listxml, mame_rom_xml};

    use super::{GameFiles, LayoutIndex, Matches, Usable, copies_by_rom};

    fn entry(path: &str, finding: Finding, game: &str, name: &str) -> Entry {
        let rom = RomRef {
            game: game.into(),
            name: name.into(),
        };
        let (roms, named_rom) = match finding {
            Finding::Matched | Finding::Misnamed => (vec![rom], None),
            Finding::Mismatched => (Vec::new(), Some(rom)),
            _ => (Vec::new(), None),
        };
        Entry {
            path: path.into(),
            member: path.ends_with(".zip").then(|| name.into()),
            finding,
            roms,
            named_rom,
            evidence: None,
            reason: None,
            disks: Vec::new(),
            parent_sha1: None,
            complete_in: None,
        }
    }

    /// A ListXML of `games` parents, each with a clone sharing its ROM.
    fn families(games: usize) -> Dat {
        let machines: Vec<(String, String, String)> = (0..games)
            .flat_map(|g| {
                let payload = [g as u8, (g >> 8) as u8];
                [
                    (
                        format!("p{g}"),
                        String::new(),
                        mame_rom_xml("a.bin", None, &payload),
                    ),
                    (
                        format!("c{g}"),
                        format!(r#"cloneof="p{g}" romof="p{g}""#),
                        mame_rom_xml("a.bin", Some("a.bin"), &payload),
                    ),
                ]
            })
            .collect();
        let machines: Vec<(&str, &str, &str)> = machines
            .iter()
            .map(|(n, a, b)| (n.as_str(), a.as_str(), b.as_str()))
            .collect();
        Dat::parse(listxml(&machines).as_bytes(), Path::new("mame.xml")).unwrap()
    }

    #[test]
    fn two_roms_are_one_rom_exactly_when_the_layout_makes_them_the_same() {
        let dat = families(3);
        for layout in [None, Some(SetLayout::NonMerged), Some(SetLayout::Merged)] {
            let storage = Storage {
                set_layout: layout,
                ..Storage::default()
            };
            let index = LayoutIndex::of(&dat, storage, &HashMap::new());
            let keys: Vec<(&str, &str)> = (0..dat.roms.len()).map(|r| index.key(r)).collect();
            for &a in &keys {
                for &b in &keys {
                    assert_eq!(
                        index.one_rom(a) == index.one_rom(b),
                        index.same(a, b),
                        "{a:?} and {b:?} under {layout:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_games_files_are_looked_up_not_searched_for_among_every_file() {
        let games = 500;
        let dat = families(games);
        let mut entries: Vec<Entry> = (0..games)
            .map(|g| {
                entry(
                    &format!("p{g}.zip"),
                    Finding::Matched,
                    &format!("p{g}"),
                    "a.bin",
                )
            })
            .collect();
        entries.push(entry("stray.bin", Finding::Misnamed, "p7", "a.bin"));
        entries.push(entry("p8.zip.bad", Finding::Mismatched, "p7", "a.bin"));
        entries.push(entry("broken.zip", Finding::Unreadable, "", ""));
        let mut by_path: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for e in &entries {
            by_path.entry(&e.path).or_default().push(e);
        }

        let matches = Matches::new(&dat, &entries, |_| None);
        let files = GameFiles::of(&by_path, &matches);
        let found: Vec<&str> = files
            .candidates("p7", ["c7.zip", "p9.zip"])
            .into_iter()
            .map(|(path, _)| *path)
            .collect();
        assert_eq!(
            found,
            ["broken.zip", "p7.zip", "p8.zip.bad", "p9.zip", "stray.bin"]
        );

        let usable: BTreeMap<&str, Usable> = by_path
            .iter()
            .map(|(path, entries)| {
                let unreadable = entries.iter().any(|e| e.finding == Finding::Unreadable);
                let entries = entries.clone();
                (
                    *path,
                    Usable {
                        entries,
                        unreadable,
                    },
                )
            })
            .collect();
        let index = LayoutIndex::of(&dat, Storage::default(), &HashMap::new());
        let copies = copies_by_rom(&usable, &index, &matches, |_, _| true);
        let of_p7: Vec<&str> = (copies.of(("p7", "a.bin")).iter())
            .map(|(path, _)| *path)
            .collect();
        assert_eq!(of_p7, ["p7.zip", "stray.bin"]);
    }

    /// A BIOS of `bios` ROMs and `games` Games on it, and a non-merged Source Set of them: each Game's ZIP holds every
    /// BIOS ROM, Matched, listing what it Counts Towards, as an Audit lists them: its own Game's ROM alone, as the
    /// Game's ZIP is no ZIP of the BIOS's own or of an ancestor of it.
    fn bios_family(games: usize, bios: usize) -> (Dat, Vec<Entry>) {
        let payload = |n: usize| format!("bios rom {n}").into_bytes();
        let roms = |merge: bool| -> String {
            (0..bios)
                .map(|n| {
                    let name = format!("bios{n}.bin");
                    mame_rom_xml(&name, merge.then_some(name.as_str()), &payload(n))
                })
                .collect()
        };
        let mut machines = vec![("acmebios".to_owned(), r#"isbios="yes""#, roms(false))];
        machines.extend((0..games).map(|g| (format!("g{g}"), r#"romof="acmebios""#, roms(true))));
        let machines: Vec<(&str, &str, &str)> = (machines.iter())
            .map(|(name, attrs, body)| (name.as_str(), *attrs, body.as_str()))
            .collect();
        let dat = Dat::parse(listxml(&machines).as_bytes(), Path::new("mame.xml")).unwrap();
        let mut entries = Vec::new();
        for g in 0..games {
            for n in 0..bios {
                let name = format!("bios{n}.bin");
                let mut e = entry(
                    &format!("g{g}.zip"),
                    Finding::Matched,
                    &format!("g{g}"),
                    &name,
                );
                e.member = Some(name.clone());
                e.roms = vec![RomRef {
                    game: format!("g{g}"),
                    name: name.clone(),
                }];
                entries.push(e);
            }
        }
        (dat, entries)
    }

    /// How many payload checks working out every copy of each Game's BIOS ROMs under a Set Layout takes, as a plan
    /// does for each Game: from the Audit's Entries, to the copies of every ROM.
    fn bios_copies_checks(games: usize, bios: usize) -> u64 {
        let (dat, entries) = bios_family(games, bios);
        let from = stage_select_engine::matched::payload_checks_on_this_thread();
        let matches = Matches::new(&dat, &entries, |_| None);
        let mut by_path: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
        for e in &entries {
            by_path.entry(&e.path).or_default().push(e);
        }
        let usable: BTreeMap<&str, Usable> = (by_path.into_iter())
            .map(|(path, entries)| {
                let unreadable = false;
                (
                    path,
                    Usable {
                        entries,
                        unreadable,
                    },
                )
            })
            .collect();
        let storage = Storage {
            set_layout: Some(SetLayout::NonMerged),
            ..Storage::default()
        };
        let index = LayoutIndex::of(&dat, storage, &HashMap::new());
        let copies = copies_by_rom(&usable, &index, &matches, |_, _| true);
        for g in 0..games {
            for n in 0..bios {
                let (game, name) = (format!("g{g}"), format!("bios{n}.bin"));
                assert_eq!(copies.of((&game, &name)).len(), games);
            }
        }
        stage_select_engine::matched::payload_checks_on_this_thread() - from
    }

    #[test]
    fn every_copy_of_a_bios_rom_a_family_shares_is_found_in_time_that_grows_as_its_copies_do() {
        // Each of g Games' g BIOS ROM copies are found for each Game: g * g at best, and doubling g quadruples it.
        let (small, large) = (bios_copies_checks(20, 3), bios_copies_checks(40, 3));
        assert!(
            large < small * 5,
            "{small} checks for 20 Games, {large} for 40"
        );
    }
}
