-- The most memory the Service held while each Job ran (#528): where it was read ('cgroup' or 'process'), the highest
-- anonymous memory and the highest total sampled, and the limit in force at the last sample: 'bytes' with its bytes in
-- memory_limit, 'max' for none, or 'unread' where memory.max couldn't be read; NULL for a process, which has none.
-- Recorded as the peaks rise while the Job runs, so that a Job cut off by a stop keeps them, and again as it ends. NULL
-- for a Job that never ran, ran before this, or ran where the Service couldn't read its memory.
ALTER TABLE jobs ADD COLUMN memory_source TEXT CHECK (memory_source IN ('cgroup', 'process'));
ALTER TABLE jobs ADD COLUMN memory_anon_peak INTEGER;
ALTER TABLE jobs ADD COLUMN memory_total_peak INTEGER;
ALTER TABLE jobs ADD COLUMN memory_limit_state TEXT CHECK (memory_limit_state IN ('bytes', 'max', 'unread'));
ALTER TABLE jobs ADD COLUMN memory_limit INTEGER;
