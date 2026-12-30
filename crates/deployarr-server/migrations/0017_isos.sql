-- The Windows ISOs that an admin imported, one row for each, under the name
-- that the admin gave the ISO. `path` is the ISO's path on the server host at
-- the import. `boot_files` is a JSON object. It maps the path of each boot
-- file in the ISO, in lowercase and with `/`, to the `sha256` and `size` of
-- its blob in the content store. An import writes the blobs before the row,
-- so each file has its blob. An import under a name that a row holds replaces
-- the row, and the old blobs stay in the store. The editions and the WinPE
-- base of an ISO are in `os_images` and `winpe_bases`.
CREATE TABLE isos (
    name TEXT NOT NULL PRIMARY KEY CHECK (name <> ''),
    path TEXT NOT NULL,
    boot_files TEXT NOT NULL CHECK (json_valid(boot_files)),
    imported_at INTEGER NOT NULL
) STRICT;
