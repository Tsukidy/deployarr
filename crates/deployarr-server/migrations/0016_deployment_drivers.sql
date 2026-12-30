-- The driver packages that the server froze when it stored a deployment whose
-- program has an `apply_drivers` step: each file of each package that the
-- driver folder's latest scan had stored. `package` and `path` are those of
-- `driver_package_files`, and `sha256` and `size` name the blob in the content
-- store. A package holds an INF, so each package has a row. A later scan
-- changes no row.
CREATE TABLE deployment_driver_files (
    deployment_id TEXT NOT NULL REFERENCES deployments (id),
    package TEXT NOT NULL CHECK (package <> ''),
    path TEXT NOT NULL CHECK (path <> ''),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    PRIMARY KEY (deployment_id, package, path)
) STRICT;

CREATE INDEX deployment_driver_files_by_hash
ON deployment_driver_files (deployment_id, sha256);
