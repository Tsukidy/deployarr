-- Each saved version of a task sequence. A save adds a row, and no row ever
-- changes. `version` counts from 1 for each sequence, and `document` is the
-- sequence's JSON as the server wrote it, with that version number in it.
CREATE TABLE task_sequence_versions (
    sequence_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    name TEXT NOT NULL,
    document TEXT NOT NULL,
    saved_at INTEGER NOT NULL,
    PRIMARY KEY (sequence_id, version)
) STRICT;

CREATE TRIGGER task_sequence_versions_never_change
BEFORE UPDATE ON task_sequence_versions
BEGIN
    SELECT RAISE(ABORT, 'a saved task sequence version never changes');
END;
