-- The boot images: one row for each `boot.wim` that the server built from a
-- WinPE base. `id` is the SHA-256 of the build's recipe, so a second build of
-- one recipe finds the row. `base` is the base's name when the image was
-- built, and `base_sha256` its blob, because an import can give the name to
-- another file later. `driver_packages` is the JSON array of the packages'
-- paths in the driver folder, and `f8` says whether F8 opens a command
-- prompt. `sha256` and `size` name the image in the content store. A build
-- writes the blob before the row, so each row has its blob.
CREATE TABLE boot_images (
    id TEXT NOT NULL PRIMARY KEY CHECK (length(id) = 64),
    base TEXT NOT NULL CHECK (base <> ''),
    base_sha256 TEXT NOT NULL CHECK (length(base_sha256) = 64),
    driver_packages TEXT NOT NULL CHECK (json_valid(driver_packages)),
    f8 INTEGER NOT NULL CHECK (f8 IN (0, 1)),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    built_at INTEGER NOT NULL
) STRICT;
