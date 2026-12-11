//! The Ingest index of each DAT Revision (#487): what an Ingest scan matches files against, kept in the store so that
//! a scan never parses a DAT. A revision whose file is kept has one; one whose file was dropped or deleted has none.
//! It carries each ROM a file can match and each Disk, whatever the DAT Format, and each Game's family links
//! (ADR 0025).

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};
use stage_select_engine::dat::{Dat, DumpStatus, Rom, Text};

use super::extension;
use crate::{Result, Store};

/// Builds the Ingest index of revision `revision` from `dat`, its DAT, in place of any it had.
pub(crate) fn record(c: &Connection, revision: i64, dat: &Dat) -> Result<()> {
    drop_index(c, revision)?;
    c.execute(
        "INSERT INTO ingest_indexes (revision_id, has_disks) VALUES (?1, ?2)",
        params![revision, dat.has_disks()],
    )?;
    let mut game = c.prepare(
        "INSERT INTO ingest_index_games (revision_id, game, name, parent, romof) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (g, name) in dat.games.iter().enumerate() {
        let link = |name: Option<&str>| name.and_then(|n| dat.game_index(n)).map(|i| i as i64);
        game.execute(params![
            revision,
            g as i64,
            name,
            link(dat.cloneof[g].as_deref()),
            link(dat.machines[g].romof.as_deref())
        ])?;
    }
    let mut rom = c.prepare(
        "INSERT INTO ingest_index_roms
             (revision_id, rom, game, name, size, crc, md5, sha1, sha256, needed, disk)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
    )?;
    // No file matches a nodump ROM or Disk (ADR 0025).
    for (r, listed) in dat
        .roms
        .iter()
        .enumerate()
        .filter(|(_, r)| r.status != DumpStatus::NoDump)
    {
        rom.execute(params![
            revision,
            r as i64,
            listed.game as i64,
            listed.name.as_str(),
            listed.size as i64,
            listed.crc.as_deref(),
            listed.md5.as_deref(),
            listed.sha1.as_deref(),
            listed.sha256.as_deref(),
            listed.needed(),
            listed.disk
        ])?;
    }
    let extensions: BTreeSet<String> = dat.roms.iter().filter_map(|r| extension(&r.name)).collect();
    let mut ext =
        c.prepare("INSERT INTO ingest_index_extensions (revision_id, extension) VALUES (?1, ?2)")?;
    for e in extensions {
        ext.execute(params![revision, e])?;
    }
    Ok(())
}

/// Drops the Ingest index of revision `revision`, as its file is dropped.
pub(crate) fn drop_index(c: &Connection, revision: i64) -> Result<()> {
    for table in [
        "ingest_index_roms",
        "ingest_index_games",
        "ingest_index_extensions",
        "ingest_indexes",
    ] {
        c.execute(
            &format!("DELETE FROM {table} WHERE revision_id = ?1"),
            [revision],
        )?;
    }
    Ok(())
}

/// Indexes each DAT Revision whose file is kept and that has no Ingest index, as one imported before indexes were,
/// from its kept file, one at a time. A revision whose file is gone, or no longer reads as a DAT, stays unindexed, and
/// no scan matches against it.
pub(crate) fn index_unindexed(store: &Store) -> Result<()> {
    let unindexed: Vec<(i64, String, String)> = store.read(|c| {
        // A store migrated only part of the way, as a test of an earlier migration opens one, has no index to fill.
        let indexes: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ingest_indexes')",
            [],
            |r| r.get(0),
        )?;
        if !indexes {
            return Ok(Vec::new());
        }
        let mut stmt = c.prepare(
            "SELECT r.id, r.sha256, r.file_name FROM dat_revisions r
             WHERE r.deleted_at IS NULL AND r.blob_dropped_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM ingest_indexes i WHERE i.revision_id = r.id)",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    })?;
    for (id, sha256, file) in unindexed {
        let Ok(kept) = std::fs::File::open(store.blob_path(&sha256)) else {
            continue;
        };
        let Ok(dat) = Dat::parse(kept, Path::new(&file)) else {
            continue;
        };
        store.write(|tx| {
            // Its file may have been dropped while it was read.
            let kept: bool = tx.query_row(
                "SELECT blob_dropped_at IS NULL FROM dat_revisions WHERE id = ?1",
                [id],
                |r| r.get(0),
            )?;
            match kept {
                true => record(tx, id, &dat),
                false => Ok(()),
            }
        })?;
    }
    Ok(())
}

/// One DAT Revision's Ingest index, read as a scan needs it.
pub(crate) struct Index {
    revision: i64,
    /// Whether its DAT lists Disks, so that a folder named for one of its Games may hold a family's CHDs.
    pub has_disks: bool,
    pub extensions: HashSet<String>,
}

// Each lookup names the index it reads: without statistics, SQLite's planner takes the primary key's `revision_id`
// prefix for as selective as a secondary index, and would read a whole revision's rows for every lookup. Each index
// keeps its rows in DAT order (`rom`, the primary key's last column), so none needs a sort.

/// The ROMs a payload's size and CRC32 find, in DAT order.
const CANDIDATES_WITH_CRC: &str = "SELECT game, name, size, crc, md5, sha1, sha256, needed, disk
     FROM ingest_index_roms INDEXED BY ingest_index_roms_by_size
     WHERE revision_id = ?1 AND disk = 0 AND size = ?2 AND crc = ?3 ORDER BY rom";
/// The ROMs of a payload's size listed without a CRC32, in DAT order.
const CANDIDATES_WITHOUT_CRC: &str = "SELECT game, name, size, crc, md5, sha1, sha256, needed, disk
     FROM ingest_index_roms INDEXED BY ingest_index_roms_by_size
     WHERE revision_id = ?1 AND disk = 0 AND size = ?2 AND crc IS NULL ORDER BY rom";
/// The Disks listed with a SHA-1, in DAT order.
const DISKS_WITH_SHA1: &str = "SELECT game, name, size, crc, md5, sha1, sha256, needed, disk
     FROM ingest_index_roms INDEXED BY ingest_index_roms_by_disk
     WHERE revision_id = ?1 AND disk = 1 AND sha1 = ?2 ORDER BY rom";
/// A Game's ROM or Disk of a name, the first in DAT order.
const ROM_NAMED: &str = "SELECT game, name, size, crc, md5, sha1, sha256, needed, disk
     FROM ingest_index_roms INDEXED BY ingest_index_roms_by_game
     WHERE revision_id = ?1 AND game = ?2 AND name = ?3 ORDER BY rom LIMIT 1";
/// The names of a Game's needed ROMs or Disks, in DAT order.
const NEEDED: &str = "SELECT name FROM ingest_index_roms INDEXED BY ingest_index_roms_by_game
     WHERE revision_id = ?1 AND game = ?2 AND needed = 1 AND disk = ?3 ORDER BY rom";
/// The last Game of a name.
const GAME_BY_NAME: &str =
    "SELECT max(game) FROM ingest_index_games WHERE revision_id = ?1 AND name = ?2";
/// A Game's name and the Games its family walk goes to.
const GAME: &str =
    "SELECT name, parent, romof FROM ingest_index_games WHERE revision_id = ?1 AND game = ?2";

/// A ROM or Disk of an Ingest index, as its DAT lists it, beside what the index leaves out: its `merge=` and status.
fn rom_from_row(r: &rusqlite::Row) -> rusqlite::Result<Rom> {
    let text = |i: usize| -> rusqlite::Result<Option<Text>> {
        Ok(r.get::<_, Option<String>>(i)?.map(Text::from))
    };
    Ok(Rom {
        game: r.get::<_, i64>(0)? as usize,
        name: r.get::<_, String>(1)?.into(),
        size: r.get::<_, i64>(2)? as u64,
        crc: text(3)?,
        md5: text(4)?,
        sha1: text(5)?,
        sha256: text(6)?,
        merge: None,
        // A nodump ROM is never indexed; a bad dump matches as a good one does.
        status: DumpStatus::Good,
        optional: !r.get::<_, bool>(7)?,
        disk: r.get(8)?,
    })
}

impl Index {
    /// The Ingest index of revision `revision`; none when it has none, as when its file was dropped.
    pub fn load(c: &Connection, revision: i64) -> Result<Option<Index>> {
        let has_disks: Option<bool> = c
            .query_row(
                "SELECT has_disks FROM ingest_indexes WHERE revision_id = ?1",
                [revision],
                |r| r.get(0),
            )
            .optional()?;
        let Some(has_disks) = has_disks else {
            return Ok(None);
        };
        let mut stmt =
            c.prepare("SELECT extension FROM ingest_index_extensions WHERE revision_id = ?1")?;
        let extensions = stmt
            .query_map([revision], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(Index {
            revision,
            has_disks,
            extensions,
        }))
    }

    /// The ROMs a payload of this size and CRC32 could match, those listed with that CRC first, then those listed
    /// without one, each in DAT order, never a Disk; each must still be compared in full.
    pub fn candidates(&self, c: &Connection, size: u64, crc: &str) -> Result<Vec<Rom>> {
        let mut found: Vec<Rom> = c
            .prepare_cached(CANDIDATES_WITH_CRC)?
            .query_map(params![self.revision, size as i64, crc], rom_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        let without = c
            .prepare_cached(CANDIDATES_WITHOUT_CRC)?
            .query_map(params![self.revision, size as i64], rom_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        found.extend(without);
        Ok(found)
    }

    /// The Disks a CHD whose header records `sha1`, as lowercase hex, matches, in DAT order.
    pub fn disks_with_sha1(&self, c: &Connection, sha1: &str) -> Result<Vec<Rom>> {
        let mut stmt = c.prepare_cached(DISKS_WITH_SHA1)?;
        let rows = stmt.query_map(params![self.revision, sha1], rom_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Game `game`'s ROM or Disk named `name`, the first of that name; none when it lists none, as the index leaves out
    /// a nodump one.
    pub fn rom_named(&self, c: &Connection, game: usize, name: &str) -> Result<Option<Rom>> {
        let mut stmt = c.prepare_cached(ROM_NAMED)?;
        Ok(stmt
            .query_row(params![self.revision, game as i64, name], rom_from_row)
            .optional()?)
    }

    /// The names of the ROMs, or with `disks` the Disks, Game `game` needs.
    pub fn needed(&self, c: &Connection, game: usize, disks: bool) -> Result<Vec<String>> {
        let mut stmt = c.prepare_cached(NEEDED)?;
        let rows = stmt.query_map(params![self.revision, game as i64, disks], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The index of the Game named `name`; the last of a name the DAT repeats.
    pub fn game_index(&self, c: &Connection, name: &str) -> Result<Option<usize>> {
        let mut stmt = c.prepare_cached(GAME_BY_NAME)?;
        let game: Option<i64> = stmt.query_row(params![self.revision, name], |r| r.get(0))?;
        Ok(game.map(|g| g as usize))
    }

    /// The name of Game `game`; none once the index is dropped, as when its revision's file is dropped mid-scan.
    pub fn game_name(&self, c: &Connection, game: usize) -> Result<Option<String>> {
        let mut stmt = c.prepare_cached(GAME)?;
        Ok(stmt
            .query_row(params![self.revision, game as i64], |r| r.get(0))
            .optional()?)
    }

    /// The Games whose ZIPs and folders count as Game `game`'s own (ADR 0025), as `Dat::ancestors` walks them:
    /// itself, its `cloneof` parent, and each Game up its `romof` chain, in the order the walk reaches them.
    pub fn ancestors(&self, c: &Connection, game: usize) -> Result<Vec<usize>> {
        let mut stmt = c.prepare_cached(GAME)?;
        let mut reached = vec![game];
        let mut seen = HashSet::from([game]);
        let mut i = 0;
        while let Some(&g) = reached.get(i) {
            let (parent, romof): (Option<i64>, Option<i64>) = stmt
                .query_row(params![self.revision, g as i64], |r| {
                    Ok((r.get(1)?, r.get(2)?))
                })
                .optional()?
                .unwrap_or_default();
            for next in [parent, romof].into_iter().flatten() {
                let next = next as usize;
                if seen.insert(next) {
                    reached.push(next);
                }
            }
            i += 1;
        }
        Ok(reached)
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// Every lookup a scan makes searches an index for its row or rows, never reads a whole revision's rows, and
    /// never sorts: with MAME's 366,360 ROMs in one revision, a scan of them took seconds for a few hundred files.
    #[test]
    fn each_lookup_a_scan_makes_searches_an_index_without_reading_the_whole_revision() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::migrations::migrate(&mut conn, Path::new("."), crate::migrations::MIGRATIONS)
            .unwrap();
        for sql in [
            CANDIDATES_WITH_CRC,
            CANDIDATES_WITHOUT_CRC,
            DISKS_WITH_SHA1,
            NEEDED,
            GAME_BY_NAME,
            GAME,
        ] {
            let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
            let params = 1..=stmt.parameter_count() as i64;
            let plan: Vec<String> = stmt
                .query_map(rusqlite::params_from_iter(params), |r| r.get(3))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert!(
                plan.iter().all(|step| step.starts_with("SEARCH")
                    && !step.ends_with("PRIMARY KEY (revision_id=?)")),
                "{sql}: {plan:?}"
            );
        }
    }
}
