-- An Ingest Job (#543) finishes the moves of an approved ingest plan, ingest_plan_id, out of its Ingest Folder,
-- ingest_folder_id, that a stop cut off: a start no longer makes them before the Service serves, so that one that took
-- the Service down waits with the Jobs an unexpected stop holds. SQLite can't change a CHECK, so jobs is rebuilt with
-- 'ingest' among its kinds, as it was otherwise; foreign keys are off around migrations, and the references to it name
-- the table, so they hold.
CREATE TABLE jobs_new (
    id INTEGER PRIMARY KEY,
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'interrupted')),
    source_set_id INTEGER REFERENCES source_sets (id),
    dat_revision_id INTEGER REFERENCES dat_revisions (id),
    actor TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 1,
    requeued_from INTEGER REFERENCES jobs (id),
    audit_id INTEGER REFERENCES audits (id),
    error TEXT,
    readers INTEGER NOT NULL,
    hashers INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,
    -- Goes up with each change of state, so that a client can tell a stale state from a newer one.
    version INTEGER NOT NULL DEFAULT 1,
    kind TEXT NOT NULL DEFAULT 'audit'
        CHECK (kind IN ('audit', 'selection', 'build', 'check', 'ingest_scan', 'repair', 'additions', 'stat_walk',
                        'calibration', 'kept_files', 'ingest')),
    profile_version_id INTEGER REFERENCES profile_versions (id),
    selection_id INTEGER REFERENCES selections (id),
    library_folder_id INTEGER REFERENCES library_folders (id),
    plan_id INTEGER REFERENCES plans (id),
    evidence TEXT CHECK (evidence IN ('quick', 'incremental', 'full')),
    ingest_folder_id INTEGER REFERENCES ingest_folders (id),
    repair_plan_id INTEGER REFERENCES repair_plans (id),
    cancel_requested_at TEXT,
    additions_set_id INTEGER REFERENCES additions_sets (id),
    bytes_read INTEGER,
    bytes_written INTEGER,
    duration_ms INTEGER,
    settling_items INTEGER,
    settles_at TEXT,
    memory_source TEXT CHECK (memory_source IN ('cgroup', 'process')),
    memory_anon_peak INTEGER,
    memory_total_peak INTEGER,
    memory_limit_state TEXT CHECK (memory_limit_state IN ('bytes', 'max', 'unread')),
    memory_limit INTEGER,
    queue_again INTEGER NOT NULL DEFAULT 0 CHECK (queue_again IN (0, 1)),
    most_readers INTEGER,
    most_hashers INTEGER,
    ingest_plan_id INTEGER REFERENCES ingest_plans (id),
    CHECK ((kind IN ('ingest_scan', 'additions', 'calibration', 'kept_files', 'ingest'))
           = (source_set_id IS NULL AND dat_revision_id IS NULL)),
    CHECK ((kind IN ('ingest_scan', 'ingest')) = (ingest_folder_id IS NOT NULL)),
    CHECK ((kind = 'ingest') = (ingest_plan_id IS NOT NULL)),
    CHECK ((kind = 'repair') = (repair_plan_id IS NOT NULL)),
    CHECK ((kind = 'additions') = (additions_set_id IS NOT NULL)),
    CHECK (kind <> 'stat_walk' OR dat_revision_id IS NULL)
);
INSERT INTO jobs_new SELECT
    id, state, source_set_id, dat_revision_id, actor, attempt, requeued_from, audit_id, error, readers, hashers,
    created_at, started_at, finished_at, version, kind, profile_version_id, selection_id, library_folder_id, plan_id,
    evidence, ingest_folder_id, repair_plan_id, cancel_requested_at, additions_set_id, bytes_read, bytes_written,
    duration_ms, settling_items, settles_at, memory_source, memory_anon_peak, memory_total_peak, memory_limit_state,
    memory_limit, queue_again, most_readers, most_hashers, NULL
FROM jobs;
DROP TABLE jobs;
ALTER TABLE jobs_new RENAME TO jobs;
CREATE INDEX jobs_by_state ON jobs (state, id);
CREATE INDEX jobs_by_repair_plan ON jobs (repair_plan_id) WHERE repair_plan_id IS NOT NULL;
CREATE INDEX jobs_by_dat_revision ON jobs (dat_revision_id) WHERE dat_revision_id IS NOT NULL;
CREATE INDEX jobs_by_ingest_plan ON jobs (ingest_plan_id) WHERE ingest_plan_id IS NOT NULL;
-- One active Job of each kind per Source Set: an Audit and a Selection may be queued together.
CREATE UNIQUE INDEX jobs_one_active_per_source_set ON jobs (source_set_id, kind)
WHERE state IN ('queued', 'running') AND kind IN ('audit', 'selection', 'repair', 'stat_walk');
-- One active Build or Check per Library Folder: a Check never runs while a Build changes the folder.
CREATE UNIQUE INDEX jobs_one_active_per_folder ON jobs (library_folder_id)
WHERE state IN ('queued', 'running') AND kind IN ('build', 'check');
CREATE UNIQUE INDEX jobs_one_active_per_ingest_folder ON jobs (ingest_folder_id)
WHERE state IN ('queued', 'running') AND kind = 'ingest_scan';
-- One active Ingest Job per ingest plan.
CREATE UNIQUE INDEX jobs_one_active_per_ingest_plan ON jobs (ingest_plan_id)
WHERE state IN ('queued', 'running') AND kind = 'ingest';
-- One queued Additions Job per Additions Set takes new members; one the Operator cancelled takes none, and does not
-- count.
CREATE UNIQUE INDEX jobs_one_queued_per_additions_set ON jobs (additions_set_id)
WHERE state = 'queued' AND kind = 'additions' AND cancel_requested_at IS NULL;
CREATE UNIQUE INDEX jobs_one_active_calibration ON jobs (kind)
WHERE state IN ('queued', 'running') AND kind = 'calibration';
CREATE TRIGGER jobs_kind_profile BEFORE INSERT ON jobs
WHEN (NEW.kind = 'selection') <> (NEW.profile_version_id IS NOT NULL)
  OR (NEW.kind = 'build') <> (NEW.plan_id IS NOT NULL)
  OR (NEW.kind IN ('build', 'check')) <> (NEW.library_folder_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'a selection job runs a profile version, a build job an approved plan, a check job a library folder, an audit job none');
END;
