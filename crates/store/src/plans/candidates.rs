//! The Entries a plan may read from (#490): those of its Source Set's latest Audit that hold a ROM of its Selection.
//! A Source Set's Audit may list hundreds of thousands, and even those of a small Selection may be many, as a
//! device's ROM is in the ZIP of each Game that uses it: so the Audit's Entries are read one at a time, and of each
//! that holds such a ROM only what a plan reads is kept, its payload once for all the Entries that share it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rusqlite::Connection;
use stage_select_api::report::{EvidenceLevel, Finding, RomRef};
use stage_select_engine::dat::{Dat, DumpStatus, Rom};
use stage_select_engine::matched::{
    Holding, Payload, holds_under, matched, name_held_under, roms_named, roms_under,
};
use stage_select_engine::{entry_name, named_chd};

use crate::Result;
use crate::audits::{
    ENTRY_COLUMNS, StampedReads, corrupt, entry_from_row, payloads_as_stamped, read_of,
};

/// The ROMs of a DAT a plan looks for Entries of, each payload once under each name.
pub(super) struct Wanted<'d> {
    dat: &'d Dat,
    roms: HashSet<usize>,
    alike: HashSet<Alike<'d>>,
    /// The names of them all.
    names: HashSet<&'d str>,
    /// Each under its name, for an Entry that holds ROMs under its own name alone, and under none, for any other.
    by_key: HashMap<(Option<&'d str>, Key<'d>), Vec<usize>>,
}

/// What finds the ROMs a payload may be, as [`Dat::candidates`] and [`Dat::disks_with_sha1`] do.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'a> {
    /// A size and CRC32; with none, of a ROM the DAT gives none.
    Crc(u64, Option<&'a str>),
    /// A size alone, of any ROM: what a payload read with no CRC32 is found by.
    Size(u64),
    /// A Disk's SHA-1.
    Disk(&'a str),
}

/// What ROMs held by the same Entries have in common, all a payload is matched by ([`holds_under`]): a name, whether a
/// Disk, a size and checksums. A nodump ROM, which no payload is, is never wanted.
type Alike<'d> = (&'d str, bool, u64, [Option<&'d str>; 4]);

impl<'d> Wanted<'d> {
    pub fn new(dat: &'d Dat) -> Self {
        Wanted {
            dat,
            roms: HashSet::new(),
            alike: HashSet::new(),
            names: HashSet::new(),
            by_key: HashMap::new(),
        }
    }

    /// Wants the ROMs of Game `title` that `of` says, under every Game and name an Audit may have found each under:
    /// for a Game of an Arcade DAT, also those of the Dependencies its self-contained ZIP holds, and the ROM each
    /// shares at the top of its `merge=` chain ([`super::Sources`]'s `keys`).
    pub fn game(&mut self, title: &str, of: impl Fn(&Rom) -> bool) {
        let dat = self.dat;
        let Some(game) = dat.game_index(title) else {
            return;
        };
        let mut roms: Vec<usize> = dat.roms_of_game(game).collect();
        if dat.is_arcade() {
            roms.extend(dat.self_contained(game));
        }
        for r in roms.into_iter().filter(|&r| of(&dat.roms[r])) {
            self.rom(r);
            if dat.is_arcade() {
                self.rom(dat.shared_root(r));
            }
        }
    }

    /// Wants ROM `r`, and each other its Game lists under its name.
    fn rom(&mut self, r: usize) {
        let dat = self.dat;
        let rom = &dat.roms[r];
        for r in roms_named(dat, &dat.games[rom.game], &rom.name).chain([r]) {
            let rom = &dat.roms[r];
            let sums = [&rom.crc, &rom.md5, &rom.sha1, &rom.sha256];
            let alike = (&*rom.name, rom.disk, rom.size, sums.map(Option::as_deref));
            if rom.status == DumpStatus::NoDump || !self.roms.insert(r) || !self.alike.insert(alike)
            {
                continue;
            }
            let keys = match (rom.disk, &rom.sha1) {
                (true, None) => continue,
                (true, Some(sha1)) => vec![Key::Disk(sha1)],
                (false, _) => vec![Key::Crc(rom.size, rom.crc.as_deref()), Key::Size(rom.size)],
            };
            self.names.insert(&rom.name);
            for key in keys {
                for name in [Some(&*rom.name), None] {
                    self.by_key.entry((name, key)).or_default().push(r);
                }
            }
        }
    }

    /// Each wanted Disk among `roms`, what a CHD's Entry Counts Towards, by its index.
    fn disks_counted(&self, roms: &[RomRef]) -> Vec<usize> {
        let dat = self.dat;
        let mut found: Vec<usize> = (roms.iter())
            .flat_map(|c| roms_named(dat, &c.game, &c.name))
            .filter(|r| dat.roms[*r].disk && self.roms.contains(r))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Whether an Entry that holds ROMs under `name` alone, or any, whose payload is `payload`, holds one of these.
    fn holds(&self, name: Option<&str>, payload: &Payload) -> bool {
        let keys = match payload {
            Payload::Read {
                size,
                crc: Some(crc),
                ..
            }
            | Payload::Claim { size, crc } => {
                vec![Key::Crc(*size, Some(crc)), Key::Crc(*size, None)]
            }
            Payload::Read { size, .. } => vec![Key::Size(*size)],
            Payload::Disk { sha1 } => vec![Key::Disk(sha1)],
        };
        (keys
            .into_iter()
            .filter_map(|key| self.by_key.get(&(name, key)))
            .flatten())
        .any(|&r| holds_under(name, payload, &self.dat.roms[r]))
    }
}

/// One Entry that holds a ROM a plan looks for, as far as a plan reads it.
pub(super) struct Held {
    pub path: Arc<str>,
    pub member: Option<Box<str>>,
    pub finding: Finding,
    pub evidence: Option<EvidenceLevel>,
    /// What it holds, an index into [`Candidates::what`].
    what: usize,
}

impl Held {
    /// Whether its payload was read.
    fn read(&self) -> bool {
        self.evidence == Some(EvidenceLevel::Payload)
    }
}

/// A payload Entries hold, the name they hold ROMs under alone, if they do, and those Entries, in the Audit's order.
struct What {
    payload: Payload,
    name: Option<Box<str>>,
    /// Those whose payload was read: the only sources.
    read: Vec<usize>,
    /// Those whose payload is only claimed.
    claimed: Vec<usize>,
}

/// A file holding a candidate.
#[derive(Default)]
pub(super) struct File {
    /// How many Entries the Audit found in it, candidates or not.
    pub entries: usize,
    /// Whether every one of those is Matched on its payload.
    pub sound: bool,
    /// Its candidates, in the Audit's order.
    pub held: Vec<usize>,
}

/// The Entries a plan may read from, with the files they are in.
#[derive(Default)]
pub(super) struct Candidates {
    held: Vec<Held>,
    what: Vec<What>,
    /// Each of `what` by its payload.
    by_payload: Holding<usize>,
    /// For each wanted Disk, by its index, the candidates whose CHD the Audit counted it present by, under any name, in
    /// the Audit's order: a source beside those found by the Disk's name and SHA-1, so that a Build finds every CHD the
    /// Audit counts for a Disk (#539).
    counted: HashMap<usize, Vec<usize>>,
    files: HashMap<Arc<str>, File>,
}

impl Candidates {
    /// Those of Audit `audit` of Source Set `set`, against `dat`, that hold one of `wanted`; with the files at `also`,
    /// where the Audit found any Entry in them.
    pub fn load(
        c: &Connection,
        set: i64,
        audit: i64,
        dat: &Dat,
        wanted: &Wanted,
        also: impl IntoIterator<Item = String>,
    ) -> Result<Candidates> {
        let mut out = Candidates::default();
        let mut kinds: HashMap<(Payload, Option<Box<str>>), usize> = HashMap::new();
        // The read of the last file an Entry listing no ROM was in.
        let mut last: Option<(String, StampedReads)> = None;
        // Whether a `.chd` file is read as a Disk, asked of the DAT once: the answer walks every ROM of it.
        let lists_disks = dat.has_disks();
        let mut entries = c.prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM audit_entries WHERE audit_id = ?1 ORDER BY seq"
        ))?;
        let mut rows = entries.query([audit])?;
        while let Some(row) = rows.next()? {
            let finding = finding(row.get_ref(2)?.as_str().map_err(corrupt)?)?;
            if !matched(finding) {
                continue;
            }
            // Most are passed over by their names alone, unread. A CHD that Counts Towards anything isn't: it may
            // Count Towards a Disk under another name.
            let path = row.get_ref(0)?.as_str().map_err(corrupt)?;
            let member = row.get_ref(1)?.as_str_or_null().map_err(corrupt)?;
            let counting_chd = || -> Result<bool> {
                Ok(lists_disks
                    && member.is_none()
                    && named_chd(path)
                    && row.get_ref(3)?.as_str().map_err(corrupt)? != "[]")
            };
            if finding == Finding::Matched
                && !wanted.names.contains(entry_name(path, member))
                && !counting_chd()?
            {
                continue;
            }
            let entry = entry_from_row(row)?;
            let read = match entry.roms.is_empty() {
                true => {
                    if last.as_ref().is_none_or(|(path, _)| *path != entry.path) {
                        let reads = reads_of(c, set, audit, &entry.path, dat)?;
                        last = Some((entry.path.clone(), reads));
                    }
                    last.as_ref().and_then(|(_, reads)| read_of(reads, &entry))
                }
                false => None,
            };
            let Some(payload) = Payload::of(dat, &entry, read) else {
                continue;
            };
            let name = name_held_under(finding, &entry.path, entry.member.as_deref());
            // A CHD holds each wanted Disk the Audit counted it for, under any name (ADR 0025).
            let disks: Vec<usize> = match payload {
                Payload::Disk { .. } => wanted.disks_counted(&entry.roms),
                _ => Vec::new(),
            };
            if disks.is_empty() && !wanted.holds(name, &payload) {
                continue;
            }
            let name: Option<Box<str>> = name.map(Into::into);
            let what = *kinds
                .entry((payload, name))
                .or_insert_with_key(|(payload, name)| {
                    let n = out.what.len();
                    out.by_payload
                        .insert_under(name.as_deref(), payload.clone(), n);
                    out.what.push(What {
                        payload: payload.clone(),
                        name: name.clone(),
                        read: Vec::new(),
                        claimed: Vec::new(),
                    });
                    n
                });
            let path = match out.files.get_key_value(entry.path.as_str()) {
                Some((path, _)) => path.clone(),
                None => entry.path.into(),
            };
            let held = Held {
                path: path.clone(),
                member: entry.member.map(Into::into),
                finding,
                evidence: entry.evidence.map(|e| e.level),
                what,
            };
            let n = out.held.len();
            match held.read() {
                true => out.what[what].read.push(n),
                false => out.what[what].claimed.push(n),
            }
            for r in disks {
                out.counted.entry(r).or_default().push(n);
            }
            out.files.entry(path).or_default().held.push(n);
            out.held.push(held);
        }
        for path in also {
            out.files.entry(path.into()).or_default();
        }
        out.count(c, audit)?;
        Ok(out)
    }

    /// Counts every Entry Audit `audit` found in each of the files, and drops a file it found none in.
    fn count(&mut self, c: &Connection, audit: i64) -> Result<()> {
        for file in self.files.values_mut() {
            file.sound = true;
        }
        let mut every = c.prepare(
            "SELECT path, finding, evidence_level FROM audit_entries WHERE audit_id = ?1",
        )?;
        let mut rows = every.query([audit])?;
        while let Some(row) = rows.next()? {
            let path = row.get_ref(0)?.as_str().map_err(corrupt)?;
            if let Some(file) = self.files.get_mut(path) {
                file.entries += 1;
                file.sound &= row.get_ref(1)?.as_str().map_err(corrupt)?
                    == Finding::Matched.as_str()
                    && row.get_ref(2)?.as_str_or_null().map_err(corrupt)?
                        == Some(EvidenceLevel::Payload.as_str());
            }
        }
        self.files.retain(|_, file| file.entries > 0);
        Ok(())
    }

    /// Candidate `n`, as the Audit's order numbers them.
    pub fn held(&self, n: usize) -> &Held {
        &self.held[n]
    }

    /// The candidates whose payload the Audit read that hold ROM `r` of `dat`: by its name and payload, or, for a
    /// Disk, a CHD the Audit counted it present by, under any name.
    pub fn holding<'s>(&'s self, dat: &'s Dat, r: usize) -> impl Iterator<Item = usize> + 's {
        let by_payload = self.by_payload.of(&dat.roms[r]);
        let by_payload = by_payload.flat_map(|&what| self.what[what].read.iter().copied());
        by_payload.chain(self.counted_for(r).filter(|&n| self.held[n].read()))
    }

    /// Whether a candidate whose payload the Audit didn't read is claimed to hold ROM `r` of `dat`, as
    /// [`Candidates::holding`] finds one.
    pub fn claimed(&self, dat: &Dat, r: usize) -> bool {
        (self.by_payload.of(&dat.roms[r])).any(|&what| !self.what[what].claimed.is_empty())
            || self.counted_for(r).any(|n| !self.held[n].read())
    }

    /// The candidates whose CHD the Audit counted Disk `r` present by.
    fn counted_for(&self, r: usize) -> impl Iterator<Item = usize> + '_ {
        self.counted.get(&r).into_iter().flatten().copied()
    }

    /// Whether `held` holds `rom`.
    pub fn holds(&self, held: &Held, rom: &Rom) -> bool {
        let what = &self.what[held.what];
        holds_under(what.name.as_deref(), &what.payload, rom)
    }

    /// Every ROM of `dat` that `held` holds.
    pub fn roms(&self, dat: &Dat, held: &Held) -> Vec<usize> {
        let what = &self.what[held.what];
        roms_under(dat, what.name.as_deref(), &what.payload)
    }

    /// The file at `path`, where it holds a candidate, or was asked for and holds any Entry.
    pub fn file(&self, path: &str) -> Option<&File> {
        self.files.get(path)
    }

    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(|path| &**path)
    }

    /// The files of the candidates that hold a ROM of `dat` that `of` says.
    pub fn paths_holding<'s>(&'s self, dat: &Dat, of: impl Fn(&Rom) -> bool) -> HashSet<&'s str> {
        let mut paths = HashSet::new();
        for what in &self.what {
            let roms = roms_under(dat, what.name.as_deref(), &what.payload);
            if roms.into_iter().any(|r| of(&dat.roms[r])) {
                let held = what.read.iter().chain(&what.claimed);
                paths.extend(held.map(|&n| &*self.held[n].path));
            }
        }
        paths
    }

    /// Leaves out every candidate in a file at one of `paths`.
    pub fn forget(&mut self, paths: &[String]) {
        for path in paths {
            for n in self.files.remove(path.as_str()).unwrap_or_default().held {
                let what = &mut self.what[self.held[n].what];
                what.read.retain(|&held| held != n);
                what.claimed.retain(|&held| held != n);
                for held in self.counted.values_mut() {
                    held.retain(|&held| held != n);
                }
            }
        }
    }
}

fn finding(text: &str) -> Result<Finding> {
    Finding::parse(text).ok_or_else(|| corrupt(text))
}

/// What Audit `audit` of Source Set `set` read of the file at `path`, while it is the read on record: what an Entry of
/// it that lists no ROM holds, as one that Counts Towards none lists none (ADR 0017's amendment of 2026-12-07).
fn reads_of(c: &Connection, set: i64, audit: i64, path: &str, dat: &Dat) -> Result<StampedReads> {
    let Some(stamp) = crate::repairs::audit_stamp(c, audit, path)? else {
        return Ok(StampedReads::new());
    };
    let stamps = HashMap::from([(path.to_owned(), stamp)]);
    payloads_as_stamped(c, set, [path], &stamps, dat.header())
}
