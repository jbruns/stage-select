-- What each removal item of a Build does with its built file (#399): `keep` keeps it aside, `forget` drops the record
-- of a file gone already, which removes nothing; a plan's `leave` removals are never Build items. A Build's outcome
-- counts only the files it removed. Null for every other item, and for removals recorded before this.
ALTER TABLE build_items ADD COLUMN removal TEXT CHECK (removal IN ('keep', 'forget', 'leave'));
