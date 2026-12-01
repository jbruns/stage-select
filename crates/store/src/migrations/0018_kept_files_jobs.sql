-- A Kept Files Job (#465) approves and carries out plans deleting or restoring kept files of several places, one place
-- at a time. It names no Source Set, DAT Revision or folder: kept_files_job_places lists its places. SQLite can't
-- change a CHECK, so jobs is rebuilt with 'kept_files' among its kinds, as it was otherwise; foreign keys are off
-- around migrations, and the references to it name the table, so they hold.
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
                        'calibration', 'kept_files')),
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
    CHECK ((kind IN ('ingest_scan', 'additions', 'calibration', 'kept_files'))
           = (source_set_id IS NULL AND dat_revision_id IS NULL)),
    CHECK ((kind = 'ingest_scan') = (ingest_folder_id IS NOT NULL)),
    CHECK ((kind = 'repair') = (repair_plan_id IS NOT NULL)),
    CHECK ((kind = 'additions') = (additions_set_id IS NOT NULL)),
    CHECK (kind <> 'stat_walk' OR dat_revision_id IS NULL)
);
INSERT INTO jobs_new SELECT
    id, state, source_set_id, dat_revision_id, actor, attempt, requeued_from, audit_id, error, readers, hashers,
    created_at, started_at, finished_at, version, kind, profile_version_id, selection_id, library_folder_id, plan_id,
    evidence, ingest_folder_id, repair_plan_id, cancel_requested_at, additions_set_id, bytes_read, bytes_written,
    duration_ms
FROM jobs;
DROP TABLE jobs;
ALTER TABLE jobs_new RENAME TO jobs;
CREATE INDEX jobs_by_state ON jobs (state, id);
CREATE INDEX jobs_by_repair_plan ON jobs (repair_plan_id) WHERE repair_plan_id IS NOT NULL;
CREATE INDEX jobs_by_dat_revision ON jobs (dat_revision_id) WHERE dat_revision_id IS NOT NULL;
-- One active Job of each kind per Source Set: an Audit and a Selection may be queued together.
CREATE UNIQUE INDEX jobs_one_active_per_source_set ON jobs (source_set_id, kind)
WHERE state IN ('queued', 'running') AND kind IN ('audit', 'selection', 'repair', 'stat_walk');
-- One active Build or Check per Library Folder: a Check never runs while a Build changes the folder.
CREATE UNIQUE INDEX jobs_one_active_per_folder ON jobs (library_folder_id)
WHERE state IN ('queued', 'running') AND kind IN ('build', 'check');
CREATE UNIQUE INDEX jobs_one_active_per_ingest_folder ON jobs (ingest_folder_id)
WHERE state IN ('queued', 'running') AND kind = 'ingest_scan';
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

-- Each place's plan a Kept Files Job approves, in the order it approves them: the operation ('delete' or 'restore'),
-- the kind of place and its id, and the plan by its id under that place's own plans and the digest the Operator
-- reviewed. state is 'waiting' until the Job reaches it, 'approving' while it is approved, then 'approved' or
-- 'refused', with refusal saying why it was not approved; an approved plan's own row says how it was carried out.
-- error says why one approved was left unfinished, for the next start to finish.
CREATE TABLE kept_files_job_places (
    job_id INTEGER NOT NULL REFERENCES jobs (id),
    position INTEGER NOT NULL,
    operation TEXT NOT NULL CHECK (operation IN ('delete', 'restore')),
    place TEXT NOT NULL CHECK (place IN ('library_folder', 'source_set', 'ingest_folder', 'additions_set')),
    place_id INTEGER NOT NULL,
    plan_id INTEGER NOT NULL,
    digest TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'approving', 'approved', 'refused')),
    refusal TEXT,
    error TEXT,
    PRIMARY KEY (job_id, position),
    CHECK (operation = 'delete' OR place IN ('source_set', 'ingest_folder'))
);
