-- Each plan to recreate a Library Folder whose folder or marker is gone (#400), which the Operator approves by its
-- digest, confirming each Placed Game it abandons. content is the plan as JSON: what it creates, the built files and
-- kept files it forgets, the Builds whose recovery it gives up and the Placed Games it abandons. Approving it carries
-- it out before it answers; outcome is 'recreated' or 'failed: …'.
CREATE TABLE library_folder_recreations (
    id INTEGER PRIMARY KEY,
    folder_id INTEGER NOT NULL REFERENCES library_folders (id),
    content TEXT NOT NULL,
    digest TEXT NOT NULL,
    created_at TEXT NOT NULL,
    approved_by TEXT,
    approved_at TEXT,
    finished_at TEXT,
    outcome TEXT
);
CREATE INDEX library_folder_recreations_by_folder ON library_folder_recreations (folder_id, id);
