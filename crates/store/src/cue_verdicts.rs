//! What the CHD maker says of each CD's cue sheet (ADR 0035, #520), so that a plan lays out as CHD only a disc its
//! Build would make one of, and keeps any other TorrentZip, saying why. The maker's verdict depends only on the cue
//! sheet's bytes, on the names and sizes of the disc's files, and on the maker itself: so it is recorded by a key of
//! those, the bytes by the SHA-256 of what was read, never by the checksums a DAT happens to list. A plan judges the
//! cue sheet of each disc its Library Folder selects, and no other: what it records only saves reading or judging a
//! sheet again, never changes an answer. Each folder's latest plan records which of its discs are refused, for its
//! folder checks and cleanups to lay out alike.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use stage_select_api::build::ExpectedRom;
use stage_select_api::storage::{Laid, RELEASE_STAYS_ZIP, StorageFormat, release_of};

use crate::Result;

/// The maker's revision: raised whenever what it makes, or refuses, changes, or how a verdict is keyed, so that no
/// verdict an earlier one recorded is read.
const MAKER_REVISION: u32 = 3;

/// The SHA-256 of `bytes`, in hex.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The key of the verdict on the cue sheet whose bytes hash to `cue_sha256`, of the disc whose ROMs are `roms`: the
/// maker's revision, that SHA-256, and the name and size of each of the disc's other files, which the sheet names.
pub(crate) fn key(cue_sha256: &str, roms: &[ExpectedRom]) -> String {
    let mut hash = Sha256::new();
    hash.update(format!("maker {MAKER_REVISION}\ncue {cue_sha256}\n"));
    let cue = cue_of(roms).map(|c| c.name.as_str());
    for r in roms.iter().filter(|r| Some(r.name.as_str()) != cue) {
        hash.update(format!("{}\t{}\n", r.name, r.size));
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

/// Every cue sheet read recorded, by the file that holds it: the file's stamp as it was read, and the sheet's SHA-256.
pub(crate) fn reads(c: &Connection) -> Result<HashMap<String, (String, String)>> {
    let mut stmt = c.prepare("SELECT holder, stamp, sha256 FROM cue_reads")?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Records each of `found`: a file holding a cue sheet, its stamp as it was read, and the sheet's SHA-256.
pub(crate) fn record_reads(c: &Connection, found: &[(String, String, String)]) -> Result<()> {
    let mut stmt =
        c.prepare("INSERT OR REPLACE INTO cue_reads (holder, stamp, sha256) VALUES (?1, ?2, ?3)")?;
    for (holder, stamp, sha256) in found {
        stmt.execute(params![holder, stamp, sha256])?;
    }
    Ok(())
}

/// Records `refused`, the discs Library Folder `folder`'s plan selected that the maker refuses, with why, in place of
/// what its last plan recorded.
pub(crate) fn record_folder(
    c: &Connection,
    folder: i64,
    refused: &HashMap<String, String>,
) -> Result<()> {
    c.execute(
        "DELETE FROM folder_cue_refusals WHERE folder_id = ?1",
        [folder],
    )?;
    let mut stmt = c.prepare(
        "INSERT INTO folder_cue_refusals (folder_id, game, refused) VALUES (?1, ?2, ?3)",
    )?;
    for (game, why) in refused {
        stmt.execute(params![folder, game, why])?;
    }
    Ok(())
}

/// The discs Library Folder `folder`'s latest plan selected that the maker refuses, with why: those `laid` stores as
/// CHD.
pub(crate) fn of_folder(
    c: &Connection,
    folder: i64,
    laid: &BTreeMap<String, Laid>,
) -> Result<HashMap<String, String>> {
    let mut stmt =
        c.prepare("SELECT game, refused FROM folder_cue_refusals WHERE folder_id = ?1")?;
    let rows = stmt.query_map([folder], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?;
    let mut refused = HashMap::new();
    for row in rows {
        let (game, why) = row?;
        if laid
            .get(&game)
            .is_some_and(|l| l.format == StorageFormat::Chd)
        {
            refused.insert(game, why);
        }
    }
    Ok(refused)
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
