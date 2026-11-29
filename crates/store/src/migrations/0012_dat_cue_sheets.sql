-- How many `.cue` sheets each DAT Revision lists (#388), so the workbench can show which disc DATs have no Cue Pack
-- whose file is kept. Counted when a revision is imported; null until then. The store counts a Logiqx revision
-- imported before this from its kept file when it opens. ListXML and software lists list no cue sheets.
ALTER TABLE dat_revisions ADD COLUMN cue_sheets INTEGER;
UPDATE dat_revisions SET cue_sheets = 0 WHERE format <> 'logiqx';
