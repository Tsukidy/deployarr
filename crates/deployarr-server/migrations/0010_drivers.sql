-- The driver packages that the latest scan of the driver folder found, and
-- the INF files that it rejected. Each scan replaces every row of the three
-- tables. A path is relative to the driver folder, split by `/`.

-- `path` is the package's folder, and `.` is the driver folder itself.
-- `classes` is the JSON array of the device classes of the package's INF
-- files.
CREATE TABLE driver_packages (
    path TEXT NOT NULL PRIMARY KEY CHECK (path <> ''),
    classes TEXT NOT NULL
) STRICT;

-- Each file of a package, with the blob in the content store that holds it.
-- `path` is relative to the package's folder.
CREATE TABLE driver_package_files (
    package TEXT NOT NULL REFERENCES driver_packages (path) ON DELETE CASCADE,
    path TEXT NOT NULL CHECK (path <> ''),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    PRIMARY KEY (package, path)
) STRICT;

CREATE TABLE driver_rejected_infs (
    path TEXT NOT NULL PRIMARY KEY CHECK (path <> ''),
    reason TEXT NOT NULL
) STRICT;
