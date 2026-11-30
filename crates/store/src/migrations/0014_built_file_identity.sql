-- A built file's device, inode and change time, as `lstat` or `fstat` saw it when it was recorded (#221): a check
-- trusts it unread only while they, its size and its modification time all match. A file recorded before this has
-- them null, unknown: its next check reads it once and records them, as it does a file whose stamp moved.
ALTER TABLE built_files ADD COLUMN dev INTEGER;
ALTER TABLE built_files ADD COLUMN ino INTEGER;
ALTER TABLE built_files ADD COLUMN ctime_ns INTEGER;
