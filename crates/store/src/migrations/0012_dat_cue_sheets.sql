-- How many `.cue` sheets each DAT Revision lists (#388), so the workbench can show which disc DATs have no Cue Pack
-- whose file is kept. Counted when a revision is imported; null until then. The store counts a Logiqx revision
-- imported before this from its kept file when it opens. ListXML and software lists list no cue sheets.
ALTER TABLE dat_revisions ADD COLUMN cue_sheets INTEGER;
UPDATE dat_revisions SET cue_sheets = 0 WHERE format <> 'logiqx';

-- Each `.cue` sheet a DAT Revision lists, with the checksums the DAT gives, so the catalogue can say how many of its
-- newest revision's cue sheets no kept Cue Pack holds, as a repair matches them, without reading the DAT. Recorded with
-- the count.
CREATE TABLE dat_cue_sheets (
    revision_id INTEGER NOT NULL REFERENCES dat_revisions (id) ON DELETE CASCADE,
    size INTEGER NOT NULL,
    crc TEXT,
    md5 TEXT,
    sha1 TEXT,
    sha256 TEXT
);
CREATE INDEX dat_cue_sheets_by_revision ON dat_cue_sheets (revision_id);
