-- The most payload readers and the most hash workers each Job had at work at once (#507), where readers and hashers are
-- the Ceilings it was queued with. Recorded as they rise while the Job runs, so that a Job cut off by a stop keeps them,
-- and again as it ends. NULL for a Job that had none at work, never ran, or ran before this.
ALTER TABLE jobs ADD COLUMN most_readers INTEGER;
ALTER TABLE jobs ADD COLUMN most_hashers INTEGER;
