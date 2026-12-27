//! What the CHD maker says of each CD's cue sheet (ADR 0035, #520), so that a plan lays out as CHD only a disc its
//! Build would make one of, and keeps any other TorrentZip, saying why. The maker's verdict depends only on the cue
//! sheet's bytes, which the DAT's checksums fix, on the sizes of the disc's files, and on the maker itself: so it is
//! recorded once, by a key of those, when a plan first reads the cue sheet from the Source Set, and every later plan
//! and folder check reads it from there, agreeing with the plan that recorded it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use stage_select_api::build::ExpectedRom;
use stage_select_api::storage::{Laid, RELEASE_STAYS_ZIP, StorageFormat, release_of};

use crate::Result;

/// The maker's revision: raised whenever what it makes, or refuses, changes, so that no verdict an earlier one
/// recorded is read.
const MAKER_REVISION: u32 = 2;

/// The key of the verdict on the disc whose ROMs are `roms`: the maker's revision, and each ROM's name, size and
/// checksums.
pub(crate) fn key(roms: &[ExpectedRom]) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("maker {MAKER_REVISION}\n"));
    for r in roms {
        let sum = |s: &Option<String>| s.clone().unwrap_or_default();
        hash.update(format!(
            "{}\t{}\t{}\t{}\t{}\n",
            r.name,
            r.size,
            sum(&r.sha1),
            sum(&r.md5),
            sum(&r.crc)
        ));
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The cue sheet among `roms`, a CD's, if it is one.
pub(crate) fn cue_of(roms: &[ExpectedRom]) -> Option<&ExpectedRom> {
    roms.iter()
        .find(|r| r.name.to_ascii_lowercase().ends_with(".cue"))
}

/// Every verdict recorded, by its key: why the disc is refused, or none when the maker makes it.
pub(crate) fn verdicts(c: &Connection) -> Result<HashMap<String, Option<String>>> {
    let mut stmt = c.prepare("SELECT key, refused FROM cue_verdicts")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Records each of `found`, a verdict by its key.
pub(crate) fn record(c: &Connection, found: &[(String, Option<String>)]) -> Result<()> {
    let mut stmt =
        c.prepare("INSERT OR REPLACE INTO cue_verdicts (key, refused) VALUES (?1, ?2)")?;
    for (key, refused) in found {
        stmt.execute(params![key, refused])?;
    }
    Ok(())
}

/// The games among `laid` stored as CHD that the maker refuses, by the verdicts `known`, with why: `roms_of` gives
/// each game's ROMs. A game whose cue sheet has no verdict yet isn't among them.
pub(crate) fn refused(
    laid: &BTreeMap<String, Laid>,
    known: &HashMap<String, Option<String>>,
    roms_of: impl Fn(&str) -> Vec<ExpectedRom>,
) -> HashMap<String, String> {
    laid.iter()
        .filter(|(_, l)| l.format == StorageFormat::Chd)
        .filter_map(|(game, _)| {
            let roms = roms_of(game);
            cue_of(&roms)?;
            let why = known.get(&key(&roms))?.clone()?;
            Some((game.clone(), why))
        })
        .collect()
}

/// `laid`, with each game of `refused` kept TorrentZip, and every other disc of its release too, as
/// [`stage_select_api::storage::chd_targets`] keeps a release whose disc can't be a CHD: every disc of a game is stored
/// alike, so no playlist lists only some of them.
pub(crate) fn keep_refused(laid: &mut BTreeMap<String, Laid>, refused: &HashMap<String, String>) {
    let releases: BTreeSet<String> = refused.keys().map(|g| release_of(g)).collect();
    for (game, l) in laid.iter_mut() {
        if refused.contains_key(game) {
            *l = Laid::zip(game, None);
        } else if l.format == StorageFormat::Chd && releases.contains(&release_of(game)) {
            *l = Laid::zip(game, Some(RELEASE_STAYS_ZIP));
        }
    }
}

/// What a plan says of the selected game `game`, kept TorrentZip because the maker refuses its cue sheet, `why`.
pub(crate) fn note(game: &str, why: &str) -> String {
    format!("{game} stays TorrentZip, not CHD: {why}")
}
