-- What the CHD maker says of a CD's cue sheet (#520): a plan lays out as CHD only a disc whose cue sheet its build
-- would make one of, and keeps any other TorrentZip, saying why. The verdict depends only on the cue sheet's bytes,
-- which the DAT's checksums fix, the sizes of the disc's files and the maker's revision, so it is recorded once by a
-- key of those, `key`, as a plan first reads the cue sheet, and read by every later plan and folder check. `refused` is
-- why it is refused, or null when the maker makes it.
CREATE TABLE cue_verdicts (
    key TEXT PRIMARY KEY,
    refused TEXT
);
