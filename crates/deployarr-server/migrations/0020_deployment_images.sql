-- The OS images that the server froze when it planned a deployment: each image
-- that an `apply_os_image` step of its program names, in the order that the
-- program first names it, with the values that `os_images` held then. An
-- import under the same name, or a deleted image, changes no row.
CREATE TABLE deployment_images (
    deployment_id TEXT NOT NULL REFERENCES deployments (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT NOT NULL CHECK (name <> ''),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    installation_type TEXT NOT NULL CHECK (installation_type IN ('client', 'server', 'server_core')),
    build INTEGER NOT NULL CHECK (build >= 0),
    edition_id TEXT CHECK (edition_id <> ''),
    recovery_partition_size INTEGER CHECK (recovery_partition_size > 0),
    PRIMARY KEY (deployment_id, position)
) STRICT;

CREATE INDEX deployment_images_by_hash ON deployment_images (deployment_id, sha256);
