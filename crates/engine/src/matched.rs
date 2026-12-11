//! What an Entry's payload is, and every ROM of its DAT Revision that payload matches, looked up in the DAT by size and
//! checksums (ADR 0017's amendment of 2026-12-07). An Entry's ROMs need list only those it Counts Towards: a reader that
//! needs every Game listing an identical ROM, such as a Repair looking for each file a Game's ROM can be copied from,
//! asks the DAT here, as the Audit matched the payload ([`crate::audit_with`]'s `classify`), never the Entry.

use std::collections::{HashMap, HashSet};

use crate::dat::{Dat, DumpStatus, Rom, Text};
use crate::payload::Checksums;
use crate::{Entry, EvidenceLevel, Finding, entry_name};

/// What an Entry's payload is, as far as an Audit's Evidence and the ROMs the Entry lists tell it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Payload {
    /// Read: its size, with each checksum known, lowercase.
    Read {
        size: u64,
        crc: Option<String>,
        md5: Option<String>,
        sha1: Option<String>,
        sha256: Option<String>,
    },
    /// Claimed from an archive's directory: its size and CRC32, lowercase. A claim matches by those alone.
    Claim { size: u64, crc: String },
    /// A CHD read as a Disk: its combined SHA-1, lowercase.
    Disk { sha1: String },
}

impl Payload {
    /// A read payload, with every checksum `sums` give.
    pub fn read(sums: &Checksums) -> Payload {
        Payload::Read {
            size: sums.size,
            crc: Some(sums.crc.to_ascii_lowercase()),
            md5: Some(sums.md5.to_ascii_lowercase()),
            sha1: Some(sums.sha1.to_ascii_lowercase()),
            sha256: Some(sums.sha256.to_ascii_lowercase()),
        }
    }

    /// What the payload of `entry` is: as the ROMs it lists give it, each of which it matched, or, when it lists none,
    /// as `read` gives it, the Audit's read of it: its members' checksums, or a CHD's proved SHA-1. None for an Entry
    /// whose payload matches no ROM, and for one that lists no ROM whose read isn't given.
    pub fn of(dat: &Dat, entry: &Entry, read: Option<Payload>) -> Option<Payload> {
        if !matched(entry.finding) {
            return None;
        }
        let claim = (entry.evidence.as_ref()).is_some_and(|e| e.level == EvidenceLevel::Claim);
        let listed = listed(dat, entry);
        let Some(first) = listed.first() else {
            return read;
        };
        let lower = |s: &Option<Text>| s.as_ref().map(|s| s.to_ascii_lowercase());
        // The first ROM listed that gives each checksum: every ROM listed agrees with the payload on each it gives.
        let given = |of: fn(&Rom) -> &Option<Text>| listed.iter().find_map(|r| lower(of(r)));
        if first.disk {
            return given(|r| &r.sha1).map(|sha1| Payload::Disk { sha1 });
        }
        if claim {
            return given(|r| &r.crc).map(|crc| Payload::Claim {
                size: first.size,
                crc,
            });
        }
        Some(Payload::Read {
            size: first.size,
            crc: given(|r| &r.crc),
            md5: given(|r| &r.md5),
            sha1: given(|r| &r.sha1),
            sha256: given(|r| &r.sha256),
        })
    }

    /// Whether this payload is `rom`, as an Audit matches one: for a read, the same size and every checksum both give
    /// alike; for a claim, the same size and CRC32; for a Disk, its SHA-1. A nodump ROM is never any payload
    /// (ADR 0025).
    pub fn is(&self, rom: &Rom) -> bool {
        #[cfg(feature = "test-seams")]
        CHECKS.with(|n| n.set(n.get() + 1));
        let same = |ours: &Option<String>, its: &Option<Text>| match (ours, its) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true,
        };
        rom.status != DumpStatus::NoDump
            && match self {
                Payload::Read {
                    size,
                    crc,
                    md5,
                    sha1,
                    sha256,
                } => {
                    !rom.disk
                        && rom.size == *size
                        && same(crc, &rom.crc)
                        && same(md5, &rom.md5)
                        && same(sha1, &rom.sha1)
                        && same(sha256, &rom.sha256)
                }
                Payload::Claim { size, crc } => {
                    !rom.disk
                        && rom.size == *size
                        && rom
                            .crc
                            .as_deref()
                            .is_some_and(|c| c.eq_ignore_ascii_case(crc))
                }
                Payload::Disk { sha1 } => {
                    rom.disk
                        && rom
                            .sha1
                            .as_deref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(sha1))
                }
            }
    }

    /// The key [`Holding`] files it under, and finds a ROM by.
    fn key(&self) -> Key {
        match self {
            Payload::Read { size, crc, .. } => Key::Sized(*size, crc.clone()),
            Payload::Claim { size, crc } => Key::Sized(*size, Some(crc.clone())),
            Payload::Disk { sha1 } => Key::Disk(sha1.clone()),
        }
    }
}

/// The ROMs `entry` lists, each the first that isn't nodump of those its Game lists under its name: what it matched.
/// Its ROMs are grouped by name and each name's ROMs found once, so that an Entry listing the ROM every Game of a
/// family lists costs as many steps as it lists, not that many for each.
fn listed<'d>(dat: &'d Dat, entry: &Entry) -> Vec<&'d Rom> {
    let mut games_by_name: Vec<(&str, HashSet<&str>)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for r in &entry.roms {
        let n = *at.entry(&r.name).or_insert_with(|| {
            games_by_name.push((&r.name, HashSet::new()));
            games_by_name.len() - 1
        });
        games_by_name[n].1.insert(&r.game);
    }
    let mut listed = Vec::new();
    for (name, games) in games_by_name {
        let mut found: HashSet<usize> = HashSet::new();
        for &r in dat.roms_named(name) {
            let rom = &dat.roms[r];
            if rom.status != DumpStatus::NoDump
                && games.contains(dat.games[rom.game].as_str())
                && found.insert(rom.game)
            {
                listed.push(rom);
            }
        }
    }
    listed
}

#[cfg(feature = "test-seams")]
thread_local! {
    /// How many times [`Payload::is`] has run on this thread.
    static CHECKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many times [`Payload::is`] has run on this thread: what a test bounds the growth of a lookup by. Only with the
/// `test-seams` feature.
#[cfg(feature = "test-seams")]
#[doc(hidden)]
pub fn payload_checks_on_this_thread() -> u64 {
    CHECKS.with(std::cell::Cell::get)
}

/// Whether a Finding says the Entry's payload matched a ROM.
pub fn matched(finding: Finding) -> bool {
    matches!(
        finding,
        Finding::Matched | Finding::Misnamed | Finding::Conflicting
    )
}

/// Each ROM of `dat` that Game `game` lists as `name`, in DAT order: what an Entry listing that Game and name may be.
pub fn roms_named<'d>(
    dat: &'d Dat,
    game: &'d str,
    name: &'d str,
) -> impl Iterator<Item = usize> + 'd {
    // Whichever is fewer: the ROMs with the name, or the Game's.
    let named = dat.roms_named(name);
    let of_game = dat.game_index(game).map(|g| dat.roms_of_game(g));
    let (by_name, by_game) = match of_game {
        Some(of_game) if of_game.len() < named.len() => (None, Some(of_game)),
        Some(_) => (Some(named), None),
        None => (None, None),
    };
    let by_name = (by_name.into_iter().flatten().copied())
        .filter(move |&r| dat.games[dat.roms[r].game] == game);
    let by_game = (by_game.into_iter().flatten()).filter(move |&r| dat.roms[r].name == name);
    by_name.chain(by_game)
}

/// Whether `entry`, whose payload is `payload`, holds ROM `rom` of `dat` as the Audit matched it: its payload is the
/// ROM's and, for a Matched Entry, it has the ROM's name, as a Matched Entry is the ROMs with its name and payload.
pub fn holds(entry: &Entry, payload: &Payload, rom: &Rom) -> bool {
    holds_under(
        name_held_under(entry.finding, &entry.path, entry.member.as_deref()),
        payload,
        rom,
    )
}

/// The name an Entry holds ROMs under alone, its own, when it is Matched; none for any other, which holds a ROM
/// whatever its name.
pub fn name_held_under<'e>(
    finding: Finding,
    path: &'e str,
    member: Option<&'e str>,
) -> Option<&'e str> {
    (finding == Finding::Matched).then(|| entry_name(path, member))
}

/// Whether an Entry whose payload is `payload` holds ROM `rom`, as [`holds`] says, where it holds ROMs under `name`
/// alone ([`name_held_under`]).
pub fn holds_under(name: Option<&str>, payload: &Payload, rom: &Rom) -> bool {
    name.is_none_or(|name| name == rom.name) && payload.is(rom)
}

/// Every ROM of `dat` that `entry`, whose payload is `payload`, holds ([`holds`]), in the order an Audit that listed
/// them all listed them: a Matched Entry's in the order the DAT gives the ROMs with its name, any other's in the order
/// its payload's size and CRC32, or SHA-1 for a Disk, find them.
pub fn roms_of(dat: &Dat, entry: &Entry, payload: &Payload) -> Vec<usize> {
    let name = name_held_under(entry.finding, &entry.path, entry.member.as_deref());
    roms_under(dat, name, payload)
}

/// As [`roms_of`], of an Entry that holds ROMs under `name` alone ([`name_held_under`]).
pub fn roms_under(dat: &Dat, name: Option<&str>, payload: &Payload) -> Vec<usize> {
    let found: Vec<usize> = match (name, payload) {
        (Some(name), _) => dat.roms_named(name).to_vec(),
        (_, Payload::Disk { sha1 }) => dat.disks_with_sha1(sha1).to_vec(),
        (
            _,
            Payload::Read {
                size,
                crc: Some(crc),
                ..
            }
            | Payload::Claim { size, crc },
        ) => dat.candidates(*size, crc).collect(),
        (_, Payload::Read { .. }) => (0..dat.roms.len()).collect(),
    };
    (found.into_iter())
        .filter(|&r| holds_under(name, payload, &dat.roms[r]))
        .collect()
}

/// What [`Holding`] files a payload under: its size and CRC32, or a Disk's SHA-1.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Sized(u64, Option<String>),
    Disk(String),
}

/// Entries, or anything about them, by their payloads: what finds every Entry holding a ROM ([`holds`]) without
/// listing each Entry under every ROM it holds, which would grow as the square of a family sharing a ROM.
#[derive(Debug)]
pub struct Holding<T> {
    /// Each Entry's payload, the name a Matched Entry holds ROMs under alone, and what it is filed with, in the order
    /// given.
    held: Vec<(Payload, Option<String>, T)>,
    /// Each of `held`, by its index, under its payload's key.
    by_key: HashMap<Key, Filed>,
    /// Each of `held` that isn't a Disk, by its index, under its payload's size: what a ROM the DAT gives no CRC32 may
    /// be.
    by_size: HashMap<u64, Filed>,
}

/// Indices into [`Holding::held`] under one key: a Matched Entry's under the name it holds ROMs under alone, so that a
/// ROM finds only those with its name among the many a ROM every Game of a family lists may be.
#[derive(Debug, Default)]
struct Filed {
    any_name: Vec<usize>,
    named: HashMap<String, Vec<usize>>,
}

impl Filed {
    fn push(&mut self, name: Option<&str>, n: usize) {
        match name {
            Some(name) => self.named.entry(name.to_owned()).or_default().push(n),
            None => self.any_name.push(n),
        }
    }

    /// Those that may hold a ROM named `name`.
    fn of<'s>(&'s self, name: &str) -> impl Iterator<Item = usize> + 's {
        (self.any_name.iter())
            .chain(self.named.get(name).into_iter().flatten())
            .copied()
    }
}

impl<T> Default for Holding<T> {
    fn default() -> Self {
        Holding {
            held: Vec::new(),
            by_key: HashMap::new(),
            by_size: HashMap::new(),
        }
    }
}

impl<T> Holding<T> {
    /// Nothing filed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Files `at` under the payload of `entry`, `payload`.
    pub fn insert(&mut self, entry: &Entry, payload: Payload, at: T) {
        let name = name_held_under(entry.finding, &entry.path, entry.member.as_deref());
        self.insert_under(name, payload, at);
    }

    /// As [`Holding::insert`], of an Entry that holds ROMs under `name` alone ([`name_held_under`]).
    pub fn insert_under(&mut self, name: Option<&str>, payload: Payload, at: T) {
        let n = self.held.len();
        let name = name.map(str::to_owned);
        let key = payload.key();
        if let Key::Sized(size, _) = key {
            self.by_size
                .entry(size)
                .or_default()
                .push(name.as_deref(), n);
        }
        self.by_key.entry(key).or_default().push(name.as_deref(), n);
        self.held.push((payload, name, at));
    }

    /// What is filed with each Entry holding `rom` ([`holds`]), in the order filed.
    pub fn of<'s>(&'s self, rom: &'s Rom) -> impl Iterator<Item = &'s T> + 's {
        let under = |filed: Option<&'s Filed>| filed.into_iter().flat_map(|f| f.of(&rom.name));
        let mut found: Vec<usize> = match (rom.disk, &rom.crc) {
            // A nodump ROM is no payload.
            _ if rom.status == DumpStatus::NoDump => Vec::new(),
            (true, _) => {
                let sha1 = rom.sha1.as_deref().unwrap_or_default().to_ascii_lowercase();
                under(self.by_key.get(&Key::Disk(sha1))).collect()
            }
            // A ROM with no CRC32 may be any payload of its size.
            (false, None) => under(self.by_size.get(&rom.size)).collect(),
            // A payload read with no CRC32 may be any ROM of its size.
            (false, Some(crc)) => {
                let crc = Key::Sized(rom.size, Some(crc.to_ascii_lowercase()));
                (under(self.by_key.get(&crc)))
                    .chain(under(self.by_key.get(&Key::Sized(rom.size, None))))
                    .collect()
            }
        };
        found.sort_unstable();
        found.dedup();
        found
            .into_iter()
            .map(|n| &self.held[n])
            .filter_map(move |(payload, name, at)| {
                holds_under(name.as_deref(), payload, rom).then_some(at)
            })
    }
}

/// The payload of each of an Audit's Entries ([`Payload::of`]), worked out once, with what it holds as `dat` gives it.
pub struct Matches<'d> {
    dat: &'d Dat,
    /// Each Entry's payload, by the Entry's address: the Entries given are asked about by reference, never a copy.
    /// What each holds is looked up as asked, never kept, as keeping it would grow as the square of a family sharing a
    /// ROM.
    payloads: HashMap<usize, Payload>,
}

impl<'d> Matches<'d> {
    /// The payload of each of `entries`, of an Audit against `dat`: each with the Audit's read of it, `read`, for one
    /// that lists no ROM ([`Payload::of`]).
    pub fn new<'e>(
        dat: &'d Dat,
        entries: impl IntoIterator<Item = &'e Entry>,
        read: impl Fn(&Entry) -> Option<Payload>,
    ) -> Self {
        let payloads = (entries.into_iter())
            .filter(|e| matched(e.finding))
            .filter_map(|e| {
                let listed = !e.roms.is_empty();
                let payload = Payload::of(dat, e, if listed { None } else { read(e) })?;
                Some((address(e), payload))
            })
            .collect();
        Matches { dat, payloads }
    }

    /// The DAT Revision the Entries' Audit was against.
    pub fn dat(&self) -> &'d Dat {
        self.dat
    }

    /// The payload of `entry`, one of those given; none for one whose payload matches no ROM, or isn't known.
    pub fn payload(&self, entry: &Entry) -> Option<&Payload> {
        self.payloads.get(&address(entry))
    }

    /// Every ROM `entry` holds ([`roms_of`]).
    pub fn roms(&self, entry: &Entry) -> Vec<usize> {
        self.payload(entry)
            .map(|p| roms_of(self.dat, entry, p))
            .unwrap_or_default()
    }

    /// Whether `entry` holds ROM `r` ([`holds`]).
    pub fn holds(&self, entry: &Entry, r: usize) -> bool {
        self.payload(entry)
            .is_some_and(|p| holds(entry, p, &self.dat.roms[r]))
    }

    /// Whether `entry` holds a ROM of Game `game`, by its index.
    pub fn holds_of(&self, entry: &Entry, game: usize) -> bool {
        self.payload(entry).is_some_and(|p| {
            self.dat
                .roms_of_game(game)
                .any(|r| holds(entry, p, &self.dat.roms[r]))
        })
    }

    /// Whether `entry` holds a ROM of the Game named `game` ([`Matches::holds_of`]).
    pub fn holds_of_named(&self, entry: &Entry, game: &str) -> bool {
        self.dat
            .game_index(game)
            .is_some_and(|g| self.holds_of(entry, g))
    }

    /// Whether every ROM `entry` holds is of the Game named `game`.
    pub fn holds_only_of(&self, entry: &Entry, game: &str) -> bool {
        (self.roms(entry).iter()).all(|&r| self.dat.games[self.dat.roms[r].game] == game)
    }

    /// Files `at` for each of `entries` with a payload, under it.
    pub fn holding<'e, T>(&self, entries: impl IntoIterator<Item = (&'e Entry, T)>) -> Holding<T> {
        let mut holding = Holding::new();
        for (entry, at) in entries {
            if let Some(payload) = self.payload(entry) {
                holding.insert(entry, payload.clone(), at);
            }
        }
        holding
    }
}

/// What tells one of the Entries given apart from the others: where it is.
fn address(entry: &Entry) -> usize {
    std::ptr::from_ref(entry) as usize
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{Evidence, RomRef};

    const SHA1_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA1_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    /// Four Games of one ROM each, all of size 4 and CRC32 `11111111`: A's and C's ROMs are one payload under one name,
    /// B's that payload under another, and D's another payload under A's name.
    fn dat() -> Dat {
        let rom = |game: &str, name: &str, sha1: &str| {
            format!(
                r#"<game name="{game}"><rom name="{name}" size="4" crc="11111111" sha1="{sha1}"/></game>"#
            )
        };
        let xml = format!(
            r#"<?xml version="1.0"?><datafile><header><name>T</name><version>1</version></header>{}{}{}{}</datafile>"#,
            rom("A", "a.bin", SHA1_A),
            rom("B", "b.bin", SHA1_A),
            rom("C", "a.bin", SHA1_A),
            rom("D", "a.bin", SHA1_B),
        );
        Dat::parse(xml.as_bytes(), Path::new("t.dat")).unwrap()
    }

    fn entry(path: &str, finding: Finding, roms: &[(&str, &str)], claim: bool) -> Entry {
        Entry {
            path: path.into(),
            member: None,
            finding,
            roms: (roms.iter())
                .map(|(game, name)| RomRef {
                    game: (*game).into(),
                    name: (*name).into(),
                })
                .collect(),
            named_rom: None,
            evidence: Some(Evidence {
                level: match claim {
                    true => EvidenceLevel::Claim,
                    false => EvidenceLevel::Payload,
                },
                algorithms: Vec::new(),
                read_at: None,
                reused: None,
                header: None,
            }),
            reason: None,
            disks: Vec::new(),
            parent_sha1: None,
            complete_in: None,
        }
    }

    fn games(dat: &Dat, roms: Vec<usize>) -> Vec<&str> {
        (roms.into_iter())
            .map(|r| dat.games[dat.roms[r].game].as_str())
            .collect()
    }

    #[test]
    fn a_matched_entry_holds_each_rom_with_its_name_and_payload_whichever_it_lists() {
        let dat = dat();
        let e = entry("C/a.bin", Finding::Matched, &[("C", "a.bin")], false);
        let matches = Matches::new(&dat, [&e], |_| None);
        assert_eq!(games(&dat, matches.roms(&e)), ["A", "C"]);
    }

    #[test]
    fn a_misnamed_entry_holds_each_rom_with_its_payload() {
        let dat = dat();
        let e = entry("x.bin", Finding::Misnamed, &[("B", "b.bin")], false);
        let matches = Matches::new(&dat, [&e], |_| None);
        assert_eq!(games(&dat, matches.roms(&e)), ["A", "B", "C"]);
    }

    #[test]
    fn a_claim_holds_each_rom_with_its_size_and_crc32() {
        let dat = dat();
        let e = entry("x.bin", Finding::Misnamed, &[("A", "a.bin")], true);
        let matches = Matches::new(&dat, [&e], |_| None);
        assert_eq!(games(&dat, matches.roms(&e)), ["A", "B", "C", "D"]);
    }

    #[test]
    fn an_entry_listing_no_rom_holds_what_its_read_gives_or_nothing_without_one() {
        let dat = dat();
        let e = entry("B/a.bin", Finding::Matched, &[], false);
        let read = Checksums {
            size: 4,
            crc: "11111111".into(),
            md5: "00".into(),
            sha1: SHA1_B.into(),
            sha256: "00".into(),
            header: None,
        };
        let read_only = Matches::new(&dat, [&e], |_| Some(Payload::read(&read)));
        assert_eq!(games(&dat, read_only.roms(&e)), ["D"]);
        let unread = Matches::new(&dat, [&e], |_| None);
        assert!(unread.roms(&e).is_empty());
    }

    #[test]
    fn a_chd_listing_no_disk_holds_the_disk_its_proved_sha1_gives() {
        let xml = format!(
            r#"<?xml version="1.0"?>
<mame build="0.289">
  <machine name="blaster"><description>B</description><disk name="blaster" sha1="{a}"/></machine>
  <machine name="rival"><description>R</description><disk name="rival" sha1="{b}"/></machine>
</mame>"#,
            a = "a".repeat(40),
            b = "b".repeat(40)
        );
        let dat = Dat::parse(xml.as_bytes(), std::path::Path::new("mame.xml")).unwrap();
        let e = entry("blaster/rival.chd", Finding::Matched, &[], false);
        let disk = Payload::Disk {
            sha1: "b".repeat(40),
        };
        let matches = Matches::new(&dat, [&e], |_| Some(disk.clone()));
        assert_eq!(games(&dat, matches.roms(&e)), ["rival"]);
    }

    #[test]
    fn entries_are_found_by_a_rom_they_hold_and_a_matched_one_only_under_its_name() {
        let dat = dat();
        let matched = entry("A/a.bin", Finding::Matched, &[("A", "a.bin")], false);
        let misnamed = entry("x.bin", Finding::Misnamed, &[("B", "b.bin")], false);
        let matches = Matches::new(&dat, [&matched, &misnamed], |_| None);
        let holding = matches.holding([(&matched, "matched"), (&misnamed, "misnamed")]);
        let of = |game: &str| {
            let r = (0..dat.roms.len())
                .find(|&r| dat.games[dat.roms[r].game] == game)
                .unwrap();
            holding.of(&dat.roms[r]).copied().collect::<Vec<_>>()
        };
        assert_eq!(of("A"), ["matched", "misnamed"]);
        assert_eq!(of("B"), ["misnamed"]);
        assert_eq!(of("C"), ["matched", "misnamed"]);
        assert!(of("D").is_empty());
    }

    #[test]
    fn a_rom_without_a_crc32_is_found_by_its_size_and_a_nodump_rom_holds_nothing() {
        let xml = format!(
            r#"<?xml version="1.0"?><datafile><header><name>T</name><version>1</version></header>
            <game name="A"><rom name="a.bin" size="4" crc="11111111" sha1="{SHA1_A}"/></game>
            <game name="B"><rom name="b.bin" size="4" sha1="{SHA1_A}"/></game>
            <game name="C"><rom name="a.bin" size="4" status="nodump"/></game></datafile>"#
        );
        let dat = Dat::parse(xml.as_bytes(), Path::new("t.dat")).unwrap();
        let e = entry("x.bin", Finding::Misnamed, &[("A", "a.bin")], false);
        let matches = Matches::new(&dat, [&e], |_| None);
        let holding = matches.holding([(&e, "x.bin")]);
        let found: Vec<Vec<&str>> = (dat.roms.iter())
            .map(|rom| holding.of(rom).copied().collect())
            .collect();
        assert_eq!(found, [vec!["x.bin"], vec!["x.bin"], vec![]]);
    }
}
