-- Restoring kept files of an Ingest Folder (#464), planned for review and carried out once approved, as
-- source_kept_restores records restoring a Source Set's: content is SourceKeptRestoreContent JSON, its source_set the
-- Ingest Folder's id, and digest its SHA-256; outcomes is a JSON array of KeptRestoreOutcome, and restored how many
-- items it put back into the folder, for its next scan to assess again.
CREATE TABLE ingest_kept_restores (
    id INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES ingest_folders (id),
    content TEXT NOT NULL,
    digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    approved_digest TEXT,
    approved_by TEXT,
    approved_at TEXT,
    finished_at TEXT,
    outcomes TEXT,
    restored INTEGER,
    recovery_error TEXT
);
CREATE INDEX ingest_kept_restores_by_folder ON ingest_kept_restores (folder_id, id);

-- A kept file an approved restore is putting back is still 'kept', with restore_id naming that restore; once it is
-- back in the folder, it is 'gone' from the kept files, with restored_at set. One the restore leaves kept keeps
-- error saying why.
ALTER TABLE ingest_kept ADD COLUMN restore_id INTEGER REFERENCES ingest_kept_restores (id);
ALTER TABLE ingest_kept ADD COLUMN restored_at TEXT;
