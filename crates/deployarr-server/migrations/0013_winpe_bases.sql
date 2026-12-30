-- The WinPE bases: one row for each WIM file that an admin imported as one,
-- under the name that the admin gave it. `sha256` and `size` name the file in
-- the content store, which is the imported file byte for byte. `build` is the
-- build of the file's first image. The other columns say what that image
-- holds, and `optional_components` is a JSON array of names. An import writes
-- the blob before the row, so each row has its blob. An import under a name
-- that a row holds replaces the row, and the old blob stays in the store.
CREATE TABLE winpe_bases (
    name TEXT NOT NULL PRIMARY KEY CHECK (name <> ''),
    build INTEGER NOT NULL CHECK (build >= 0),
    bootmgfw_ex INTEGER NOT NULL CHECK (bootmgfw_ex IN (0, 1)),
    fonts_ex INTEGER NOT NULL CHECK (fonts_ex IN (0, 1)),
    optional_components TEXT NOT NULL CHECK (json_valid(optional_components)),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    imported_at INTEGER NOT NULL
) STRICT;
