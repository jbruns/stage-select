-- What the CHD maker says of a CD's cue sheet (#520): a plan lays out as CHD only a disc whose cue sheet its build
-- would make one of, and keeps any other TorrentZip, saying why. The verdict depends only on the cue sheet's bytes,
-- the names and sizes of the disc's files and the maker's revision, so it is recorded once by a key of those, `key`:
-- the SHA-256 of the bytes read, never the checksums a DAT happens to list. `refused` is why it is refused, or null
-- when the maker makes it.
CREATE TABLE cue_verdicts (
    key TEXT PRIMARY KEY,
    refused TEXT
);

-- The SHA-256 of the cue sheet a plan last read from a file holding it, `holder` (its Source Set, path and member, and
-- the DAT's entry it was checked against), while the file was as `stamp` says: so a later plan reads it again only
-- once the file, or the entry, changes.
CREATE TABLE cue_reads (
    holder TEXT PRIMARY KEY,
    stamp TEXT NOT NULL,
    sha256 TEXT NOT NULL
);

-- The discs a plan selected whose cue sheet the maker refuses, with why: what checks and cleanups of its folder lay out
-- TorrentZip once its Build is the folder's current one, as the plan did. Only the plan's own Selection has a say.
CREATE TABLE plan_cue_refusals (
    plan_id INTEGER NOT NULL REFERENCES plans (id),
    game TEXT NOT NULL,
    refused TEXT NOT NULL,
    PRIMARY KEY (plan_id, game)
);
