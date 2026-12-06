-- The Ingest index of each DAT Revision whose file is kept (#487): what an Ingest scan matches files against, so that
-- a scan never parses a DAT. Built from the DAT when its revision is imported or its file restored, and dropped with
-- its file; a revision imported before this is indexed from its kept file when the store opens. A DAT Revision is
-- immutable, so its index never goes stale.

-- One row per indexed revision: has_disks says whether its DAT lists any Disk, so that a folder named for one of its
-- Games may hold a family's CHDs.
CREATE TABLE ingest_indexes (
    revision_id INTEGER PRIMARY KEY REFERENCES dat_revisions (id) ON DELETE CASCADE,
    has_disks INTEGER NOT NULL
);

-- Each Game, by its index in DAT order, with the Games its family walk (ADR 0025) goes to: its cloneof parent and the
-- Game it is romof, each by index, null when it names none or one the DAT doesn't list.
CREATE TABLE ingest_index_games (
    revision_id INTEGER NOT NULL REFERENCES ingest_indexes (revision_id) ON DELETE CASCADE,
    game INTEGER NOT NULL,
    name TEXT NOT NULL,
    parent INTEGER,
    romof INTEGER,
    PRIMARY KEY (revision_id, game)
) WITHOUT ROWID;
CREATE INDEX ingest_index_games_by_name ON ingest_index_games (revision_id, name);

-- Each ROM and Disk a file can match, by its index in DAT order: never a nodump one (ADR 0025). A Disk is named for its
-- CHD and has size 0. needed says its Game needs it: it isn't optional.
CREATE TABLE ingest_index_roms (
    revision_id INTEGER NOT NULL REFERENCES ingest_indexes (revision_id) ON DELETE CASCADE,
    rom INTEGER NOT NULL,
    game INTEGER NOT NULL,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    crc TEXT,
    md5 TEXT,
    sha1 TEXT,
    sha256 TEXT,
    needed INTEGER NOT NULL,
    disk INTEGER NOT NULL,
    PRIMARY KEY (revision_id, rom)
) WITHOUT ROWID;
CREATE INDEX ingest_index_roms_by_game ON ingest_index_roms (revision_id, game);
CREATE INDEX ingest_index_roms_by_size ON ingest_index_roms (revision_id, size, crc) WHERE disk = 0;
CREATE INDEX ingest_index_roms_by_disk ON ingest_index_roms (revision_id, sha1) WHERE disk = 1;

-- Each file extension its ROMs' and Disks' names end in, lowercase, nodump ones included, so that an unmatched file
-- can be proposed for the one system whose DAT lists files of its kind.
CREATE TABLE ingest_index_extensions (
    revision_id INTEGER NOT NULL REFERENCES ingest_indexes (revision_id) ON DELETE CASCADE,
    extension TEXT NOT NULL,
    PRIMARY KEY (revision_id, extension)
) WITHOUT ROWID;
