-- Whether a ZIP archive is TorrentZip, read from its central directory by the Audit that read its payloads, so that a
-- Build plan made from that Audit opens no Source Set file to learn it (#525). 1 or 0 for a ZIP archive read since;
-- null for any other file, and for a ZIP read by an earlier release, which a plan reads once more while it is so.
-- payload_reads keeps it with the read an Incremental Audit reuses, which carries it to its own stamp.
ALTER TABLE payload_reads ADD COLUMN torrentzip INTEGER;
ALTER TABLE audit_stamps ADD COLUMN torrentzip INTEGER;
