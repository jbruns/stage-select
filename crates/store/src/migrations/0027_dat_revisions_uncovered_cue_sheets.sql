-- How many of each DAT Revision's `.cue` sheets no cue pack for its DAT whose file is kept holds, kept with the
-- revision so that reading the catalogue reads no cue sheet (#549). Counted on every read, it matched every listed
-- cue sheet of every revision against every kept one, and during a full Audit the workbench read the catalogue many
-- times a second, holding the store's reader connections while `/metrics` waited. Null for a revision listing no cue
-- sheet or never counted. Recounted for a DAT when its revisions' cue sheets or its kept cue packs change, and for
-- every DAT when the store opens, which fills it here.
ALTER TABLE dat_revisions ADD COLUMN cue_sheets_uncovered INTEGER;
