//! Redump cue packs: ZIPs of `.cue` sheets for one DAT, kept unmodified under `cue_packs/<sha256>` in the store with
//! where they came from. A repair fills or replaces a `.cue` ROM from one, matched by the DAT's checksums. Each sheet is
//! hashed once, when its pack is imported, and indexed, so planning reads no pack; a repair reads only the sheet it
//! writes. A pack no repair plan refers to has its file deleted, as an unheld DAT blob is, once it is no longer the
//! latest imported for its DAT or, if it was fetched, the one the latest fetch of its system brought.

use std::fs::File;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

use super::blobs::{remove_blob, write_blob};
use super::dats::{named_by_sha256, split_dat};
use super::fetch::{NOT_HELD, hold_pack};
use super::repairs::planning::CueSheet;
use super::{Error, Result, Store, io_error, now};

use stage_select_api::{CuePackOrigin, CuePackRecord, ImportOutcome, RemovedCuePack};
use stage_select_engine::build::CueLimits;
use stage_select_engine::payload::Checksums;

/// The directory, in the store directory, that holds cue packs.
pub const CUE_PACKS: &str = "cue_packs";
/// The largest cue pack imported, in bytes.
pub const CUE_PACK_LIMIT: u64 = 256 << 20;
/// The bounds a cue pack is read within: a sheet of at most 1 MiB, at most 64 MiB of sheets together, and at most
/// 32768 members, well past any Redump cue pack.
pub const CUE_LIMITS: CueLimits = CueLimits {
    sheet: 1 << 20,
    total: 64 << 20,
    entries: 32768,
};

const COLUMNS: &str =
    "sha256, dat, file_name, source_url, origin, cues, imported_at, blob_dropped_at IS NULL";

fn record_from_row(row: &Row) -> rusqlite::Result<CuePackRecord> {
    let origin: String = row.get(4)?;
    Ok(CuePackRecord {
        sha256: row.get(0)?,
        dat: row.get(1)?,
        file: row.get(2)?,
        source_url: row.get(3)?,
        origin: match origin.as_str() {
            "fetch" => CuePackOrigin::Fetch,
            _ => CuePackOrigin::Import,
        },
        cues: row.get::<_, i64>(5)? as u64,
        imported_at: row.get(6)?,
        blob_present: row.get(7)?,
    })
}

fn pack_by_sha(c: &Connection, sha256: &str) -> Result<Option<CuePackRecord>> {
    let sql = format!("SELECT {COLUMNS} FROM cue_packs WHERE sha256 = ?1");
    Ok(c.query_row(&sql, [sha256], record_from_row).optional()?)
}

impl Store {
    /// Imports the cue pack at `path` for `dat`, named `<provider>/<name>`, as [`Store::import_cue_pack_bytes`].
    pub fn import_cue_pack(
        &self,
        path: &Path,
        dat: &str,
        source_url: Option<&str>,
    ) -> Result<(CuePackRecord, ImportOutcome)> {
        let size = std::fs::metadata(path)
            .map_err(|e| io_error(path, e))?
            .len();
        if size > CUE_PACK_LIMIT {
            return Err(Error::Refused(format!(
                "{}: a cue pack is at most {CUE_PACK_LIMIT} bytes",
                path.display()
            )));
        }
        let bytes = std::fs::read(path).map_err(|e| io_error(path, e))?;
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.import_cue_pack_bytes(&bytes, &file, dat, source_url, CuePackOrigin::Import)
    }

    /// Imports the unmodified bytes of a cue pack whose original filename is `file`, for `dat`, a DAT already
    /// imported, named `<provider>/<name>`: a ZIP holding `.cue` sheets. Importing bytes already imported returns the
    /// pack as it was recorded, restoring its file if it is missing. Never reads the network: a pack fetched elsewhere
    /// is imported here with origin [`CuePackOrigin::Fetch`] and where it was fetched from.
    pub fn import_cue_pack_bytes(
        &self,
        bytes: &[u8],
        file: &str,
        dat: &str,
        source_url: Option<&str>,
        origin: CuePackOrigin,
    ) -> Result<(CuePackRecord, ImportOutcome)> {
        self.import_cue_pack_held(bytes, file, dat, source_url, origin, None)
    }

    /// As [`Store::import_cue_pack_bytes`], recording the unfinished fetch `fetch`, if given, as bringing the pack as
    /// it is kept, so that no retention between deletes it before that fetch finishes.
    pub(crate) fn import_cue_pack_held(
        &self,
        bytes: &[u8],
        file: &str,
        dat: &str,
        source_url: Option<&str>,
        origin: CuePackOrigin,
        fetch: Option<i64>,
    ) -> Result<(CuePackRecord, ImportOutcome)> {
        split_dat(dat)?;
        let canonical = self.read(|c| super::dats::canonical_dat(c, dat))?;
        let dat = canonical.as_str();
        let (provider, name) = split_dat(dat)?;
        if bytes.len() as u64 > CUE_PACK_LIMIT {
            return Err(Error::Refused(format!(
                "{file}: a cue pack is at most {CUE_PACK_LIMIT} bytes"
            )));
        }
        let known: bool = self.read(|c| Ok(super::dats::find_dat(c, provider, name)?.is_some()))?;
        if !known {
            return Err(Error::Refused(format!(
                "{dat}: import the DAT before a cue pack for it"
            )));
        }
        let sha = stage_select_engine::sha256_hex(bytes);
        let packs = self.dir.join(CUE_PACKS);
        std::fs::create_dir_all(&packs).map_err(|e| io_error(&packs, e))?;
        let tmp = packs.join(format!(".{sha}.check"));
        std::fs::write(&tmp, bytes).map_err(|e| io_error(&tmp, e))?;
        let sheets = File::open(&tmp)
            .map_err(|e| io_error(&tmp, e))
            .and_then(|f| {
                stage_select_engine::build::cue_sheets(&f, &CUE_LIMITS)
                    .map_err(|why| Error::Refused(format!("{file}: not a cue pack: {why}")))
            });
        let _ = std::fs::remove_file(&tmp);
        let sheets = sheets?;
        let imported = self.with_writer(|conn| {
            if let Some(fetch) = fetch {
                hold_pack(conn, fetch, &sha)?;
            }
            if let Some(existing) = pack_by_sha(conn, &sha)? {
                if existing.dat != dat {
                    return Err(Error::Refused(format!(
                        "{file}: this cue pack is already imported for {}",
                        existing.dat
                    )));
                }
                if existing.blob_present && self.cue_pack_path(&sha).is_file() {
                    return Ok((existing, ImportOutcome::AlreadyImported));
                }
                write_blob(&packs, &sha, bytes)?;
                let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
                tx.execute(
                    "UPDATE cue_packs SET blob_dropped_at = NULL, restored_at = ?2 WHERE sha256 = ?1",
                    params![sha, now()],
                )?;
                super::dats::recount_uncovered_of(&tx, dat)?;
                let restored = pack_by_sha(&tx, &sha)?.expect("just restored");
                tx.commit()?;
                return Ok((restored, ImportOutcome::Restored));
            }
            write_blob(&packs, &sha, bytes)?;
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            // A later pack releases any restored pack of the same DAT.
            tx.execute(
                "UPDATE cue_packs SET restored_at = NULL WHERE dat = ?1",
                [dat],
            )?;
            tx.execute(
                "INSERT INTO cue_packs (sha256, dat, file_name, source_url, origin, cues, imported_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    sha,
                    dat,
                    file,
                    source_url,
                    origin.as_str(),
                    sheets.len() as i64,
                    now()
                ],
            )?;
            let id = tx.last_insert_rowid();
            for (member, sums) in &sheets {
                tx.execute(
                    "INSERT INTO cue_sheets (pack_id, member, size, crc, md5, sha1, sha256)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        id,
                        member,
                        sums.size as i64,
                        sums.crc,
                        sums.md5,
                        sums.sha1,
                        sums.sha256
                    ],
                )?;
            }
            super::dats::recount_uncovered_of(&tx, dat)?;
            let record = pack_by_sha(&tx, &sha)?.expect("just inserted");
            tx.commit()?;
            Ok((record, ImportOutcome::Added))
        })?;
        if imported.1 == ImportOutcome::Added {
            self.retain_cue_packs()?;
        }
        Ok(imported)
    }

    /// Deletes the file of every cue pack that no repair plan or step refers to and that its origin no longer holds.
    /// An imported pack is held while it is the latest added for its DAT or held as restored. A fetched pack is held
    /// while it is the one the latest successful fetch of its system's cue pack brought, or while no fetch names it
    /// yet, as it is being fetched. Either is held while a running fetch brings it. The row stays, and importing the pack again restores its file. Returns the
    /// SHA-256s whose files were deleted.
    pub fn retain_cue_packs(&self) -> Result<Vec<String>> {
        self.with_writer(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let shas = tx
                .prepare(
                    &format!(
                    "SELECT c.sha256 FROM cue_packs c
                     WHERE c.blob_dropped_at IS NULL
                       AND CASE c.origin
                           WHEN 'fetch' THEN
                               EXISTS (SELECT 1 FROM fetches f
                                       WHERE f.artifact = 'cues' AND f.pack_sha256 = c.sha256)
                               AND c.sha256 NOT IN (
                                   SELECT f.pack_sha256 FROM fetches f
                                   WHERE f.artifact = 'cues' AND f.pack_sha256 IS NOT NULL
                                     AND f.id = (SELECT max(g.id) FROM fetches g
                                                 WHERE g.provider = f.provider AND g.system = f.system
                                                   AND g.artifact = 'cues'
                                                   AND g.outcome IN ('added', 'unchanged')))
                           ELSE c.restored_at IS NULL
                               AND c.id <> (SELECT max(n.id) FROM cue_packs n WHERE n.dat = c.dat)
                           END
                       AND {not_held}
                       AND NOT EXISTS (SELECT 1 FROM repair_plans p WHERE instr(p.content, c.sha256) > 0)
                       AND NOT EXISTS (SELECT 1 FROM repair_steps s WHERE instr(s.detail, c.sha256) > 0)
                     ORDER BY c.id",
                    not_held = NOT_HELD.replace("{pack}", "c.sha256")
                ),
                )?
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            let at = now();
            let mut dats = std::collections::BTreeSet::new();
            for sha in &shas {
                tx.execute(
                    "UPDATE cue_packs SET blob_dropped_at = ?1 WHERE sha256 = ?2",
                    params![at, sha],
                )?;
                dats.insert(tx.query_row("SELECT dat FROM cue_packs WHERE sha256 = ?1", [sha], |r| {
                    r.get::<_, String>(0)
                })?);
            }
            for dat in &dats {
                super::dats::recount_uncovered_of(&tx, dat)?;
            }
            tx.commit()?;
            // The writer is still held, so no import restores one of these in between.
            for sha in &shas {
                remove_blob(&self.cue_pack_path(sha))?;
            }
            Ok(shas)
        })
    }

    /// Removes the cue pack `sha256`, its row, the index of its cue sheets and its file, whatever its origin and even
    /// the newest for its DAT: the packs before it are then its DAT's, and a repair uses those whose files are kept.
    /// Refused with [`Error::Conflict`], changing nothing, while a repair plan or step refers to it, as retention keeps
    /// it for them, naming the plans, or while a running fetch brings it. Removing a pack in the row's transaction
    /// first, then its file, with the writer held, means a crash leaves only garbage. Returns the pack as it was, and
    /// how many packs for its DAT still keep their files.
    pub fn remove_cue_pack(&self, sha256: &str) -> Result<RemovedCuePack> {
        self.with_writer(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let pack = pack_by_sha(&tx, sha256)?
                .ok_or_else(|| Error::NotFound(format!("no cue pack {sha256}")))?;
            let plans: Vec<(i64, String)> = tx
                .prepare(
                    "SELECT p.id, s.name FROM repair_plans p JOIN source_sets s ON s.id = p.source_set_id
                     WHERE instr(p.content, ?1) > 0
                        OR EXISTS (SELECT 1 FROM repair_steps t
                                   WHERE t.plan_id = p.id AND instr(t.detail, ?1) > 0)
                     ORDER BY p.id",
                )?
                .query_map([sha256], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            if !plans.is_empty() {
                let named: Vec<String> = plans
                    .iter()
                    .map(|(id, set)| format!("repair plan #{id} of {set}"))
                    .collect();
                let (refer, them) = if plans.len() == 1 {
                    ("refers", "that plan")
                } else {
                    ("refer", "those plans")
                };
                return Err(Error::Conflict(format!(
                    "You can't remove cue pack {}: {} {refer} to it, and the store keeps it for {them}. Nothing was \
                     changed.",
                    pack.file,
                    list(&named)
                )));
            }
            let fetching: bool = tx.query_row(
                &format!(
                    "SELECT NOT {}",
                    NOT_HELD.replace("{pack}", "?1")
                ),
                [sha256],
                |r| r.get(0),
            )?;
            if fetching {
                return Err(Error::Conflict(format!(
                    "You can't remove cue pack {} while a fetch is bringing it. Try again once the fetch ends. \
                     Nothing was changed.",
                    pack.file
                )));
            }
            tx.execute(
                "DELETE FROM cue_sheets WHERE pack_id = (SELECT id FROM cue_packs WHERE sha256 = ?1)",
                [sha256],
            )?;
            tx.execute("DELETE FROM cue_packs WHERE sha256 = ?1", [sha256])?;
            super::dats::recount_uncovered_of(&tx, &pack.dat)?;
            let kept: i64 = tx.query_row(
                "SELECT count(*) FROM cue_packs WHERE dat = ?1 AND blob_dropped_at IS NULL",
                [&pack.dat],
                |r| r.get(0),
            )?;
            tx.commit()?;
            // No row holds the file now, and the writer is still held, so no import can restore it in between.
            if pack.blob_present {
                remove_blob(&self.cue_pack_path(sha256))?;
            }
            Ok(RemovedCuePack {
                pack,
                kept: kept as u64,
            })
        })
    }

    /// Every cue pack, oldest import first.
    pub fn cue_packs(&self) -> Result<Vec<CuePackRecord>> {
        self.read(|c| {
            let sql = format!("SELECT {COLUMNS} FROM cue_packs ORDER BY id");
            let mut stmt = c.prepare(&sql)?;
            let rows = stmt.query_map([], record_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The cue pack whose SHA-256 is `sha256`, and its kept file opened for reading, or `None` when its file was
    /// deleted. Only a recorded pack's own file opens: a `sha256` that is not 64 lowercase hex digits is refused before
    /// any file is touched, and one no pack is recorded for is not found, whatever its directory holds. The file is
    /// opened before anything reads it, so retention deleting it meanwhile can't cut the read short.
    pub fn open_cue_pack_file(&self, sha256: &str) -> Result<(CuePackRecord, Option<File>)> {
        named_by_sha256(sha256, "a cue pack")?;
        let record = self
            .read(|c| pack_by_sha(c, sha256))?
            .ok_or_else(|| Error::NotFound(format!("no cue pack {sha256}")))?;
        if !record.blob_present {
            return Ok((record, None));
        }
        let path = self.cue_pack_path(sha256);
        match File::open(&path) {
            Ok(file) => Ok((record, Some(file))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((record, None)),
            Err(e) => Err(io_error(&path, e)),
        }
    }

    /// Where the cue pack `sha256` is kept in the store.
    pub fn cue_pack_path(&self, sha256: &str) -> PathBuf {
        self.dir.join(CUE_PACKS).join(sha256)
    }

    /// Every `.cue` sheet of the cue packs for `dat` whose file is kept, as indexed when each was imported. No pack is
    /// read.
    pub(crate) fn cue_sheets(&self, dat: &str) -> Result<Vec<CueSheet>> {
        self.read(|c| kept_cue_sheets(c, dat))
    }
}

/// Every `.cue` sheet of the cue packs for `dat` whose file is kept, as [`Store::cue_sheets`] lists them.
pub(crate) fn kept_cue_sheets(c: &Connection, dat: &str) -> Result<Vec<CueSheet>> {
    let mut stmt = c.prepare(
        "SELECT p.sha256, p.file_name, s.member, s.size, s.crc, s.md5, s.sha1, s.sha256
         FROM cue_sheets s JOIN cue_packs p ON p.id = s.pack_id
         WHERE p.dat = ?1 AND p.blob_dropped_at IS NULL
         ORDER BY p.id, s.member",
    )?;
    let rows = stmt.query_map([dat], |r| {
        Ok(CueSheet {
            pack: r.get(0)?,
            file: r.get(1)?,
            member: r.get(2)?,
            sums: Checksums {
                size: r.get::<_, i64>(3)? as u64,
                crc: r.get(4)?,
                md5: r.get(5)?,
                sha1: r.get(6)?,
                sha256: r.get(7)?,
                header: None,
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// `names` joined as a list: "a", "a and b", "a, b and c".
fn list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}
