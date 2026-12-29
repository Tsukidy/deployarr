-- The OS images: one row for each edition that an admin imported, under the
-- name that an `apply_os_image` step gives. `sha256` and `size` name the WIM
-- in the content store that holds that edition alone. `edition_id` is NULL
-- when the image has none. An import writes the blob before the row, so each
-- row has its blob. An import under a name that a row holds replaces the row,
-- and the old blob stays in the store.
CREATE TABLE os_images (
    name TEXT NOT NULL PRIMARY KEY CHECK (name <> ''),
    edition_id TEXT CHECK (edition_id <> ''),
    installation_type TEXT NOT NULL CHECK (installation_type IN ('client', 'server', 'server_core')),
    build INTEGER NOT NULL CHECK (build >= 0),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    imported_at INTEGER NOT NULL
) STRICT;
