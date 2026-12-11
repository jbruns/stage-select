-- How the Service last stopped, and whether it holds its Jobs since (#503). last_stop is 'clean' once the Service
-- records a stop it was asked for, and 'unexpected' from each start until it does, so that a kill leaves it
-- 'unexpected'; 'unrecorded' until the first start, as no earlier release recorded its stops. No Job is claimed while
-- jobs_held_at is set: from a start that found Jobs cut off by an unexpected stop until the Operator lets Jobs run.
CREATE TABLE service (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    last_stop TEXT NOT NULL CHECK (last_stop IN ('unrecorded', 'clean', 'unexpected')),
    jobs_held_at TEXT
);
INSERT INTO service (id, last_stop) VALUES (1, 'unrecorded');
-- 1 for a Job an unexpected stop cut off, until the Operator queues it again.
ALTER TABLE jobs ADD COLUMN queue_again INTEGER NOT NULL DEFAULT 0 CHECK (queue_again IN (0, 1));
