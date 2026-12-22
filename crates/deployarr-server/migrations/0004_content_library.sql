-- The content library: each name that an admin uploaded a file under, with
-- the SHA-256 and size of the blob in the content store that it names now.
-- A later upload under the same name points the name at the new blob. The
-- old blob stays in the store, so a deployment whose manifest holds its hash
-- can still read it.
CREATE TABLE content_library (
    name TEXT NOT NULL PRIMARY KEY CHECK (name <> ''),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    uploaded_at INTEGER NOT NULL
) STRICT;
