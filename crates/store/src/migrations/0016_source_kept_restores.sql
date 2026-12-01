-- Restoring kept files of a Source Set (#463), planned for review and carried out once approved, as
-- source_kept_deletions records deleting them: content is SourceKeptRestoreContent JSON and digest its SHA-256;
-- outcomes is a JSON array of KeptRestoreOutcome. audit_id is the Source Set's latest finished Audit when the restore
-- was approved, and restored how many files it put back: the Source Set is Stale while that Audit is still its latest
-- and restored is above zero.
CREATE TABLE source_kept_restores (
    id INTEGER PRIMARY KEY,
    source_set_id INTEGER NOT NULL REFERENCES source_sets (id),
    content TEXT NOT NULL,
    digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    approved_digest TEXT,
    approved_by TEXT,
    approved_at TEXT,
    audit_id INTEGER REFERENCES audits (id),
    finished_at TEXT,
    outcomes TEXT,
    restored INTEGER,
    recovery_error TEXT
);
CREATE INDEX source_kept_restores_by_set ON source_kept_restores (source_set_id, id);

-- A kept file an approved restore is putting back is still 'kept', with restore_id naming that restore; once it is
-- back where it was, it is 'gone' from the kept files, with restored_at set. One the restore leaves kept has
-- restore_id cleared and error saying why.
ALTER TABLE source_kept ADD COLUMN restore_id INTEGER REFERENCES source_kept_restores (id);
ALTER TABLE source_kept ADD COLUMN restored_at TEXT;
