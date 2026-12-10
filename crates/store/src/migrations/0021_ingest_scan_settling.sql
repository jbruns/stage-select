-- What a Succeeded Ingest Scan Job left still settling: how many items, and when the earliest could have settled
-- (#505). None for every other Job, and for a scan that left nothing settling or ended before this was recorded.
ALTER TABLE jobs ADD COLUMN settling_items INTEGER;
ALTER TABLE jobs ADD COLUMN settles_at TEXT;
