-- Each deployment that a registration created. `id` is the UUID that the
-- server gave it. `mac` is the MAC address of the pre-staged record that
-- matched, written as `MacAddress` writes it, and `authority` is the JSON of
-- the wipe authority that the match gave. The deployment pins one version of
-- its task sequence. `program` and `variables` are the JSON that the agent
-- gets, and `program` is NULL when the deployment failed before the server
-- planned it. `error` holds why a failed deployment failed.
-- `credential_sha256` is the SHA-256 of the deployment's credential, in
-- lowercase hex. The server never stores the credential itself.
-- `credential_used` turns 1 at the first call that the deployment's agent
-- makes with its credential. From then on a repeated registration gets no
-- new credential.
CREATE TABLE deployments (
    id TEXT NOT NULL PRIMARY KEY,
    mac TEXT NOT NULL,
    authority TEXT NOT NULL,
    sequence_id TEXT NOT NULL,
    sequence_version INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'succeeded', 'failed')),
    error TEXT CHECK ((state = 'failed') = (error IS NOT NULL)),
    program TEXT CHECK (state = 'failed' OR program IS NOT NULL),
    variables TEXT NOT NULL,
    credential_sha256 TEXT NOT NULL CHECK (length(credential_sha256) = 64),
    credential_used INTEGER NOT NULL DEFAULT 0 CHECK (credential_used IN (0, 1)),
    created_at INTEGER NOT NULL,
    FOREIGN KEY (sequence_id, sequence_version)
        REFERENCES task_sequence_versions (sequence_id, version)
) STRICT;

-- A PC has at most one running deployment, so a registration that a crash
-- made the agent send again cannot create a second one.
CREATE UNIQUE INDEX deployments_one_running_per_mac ON deployments (mac)
WHERE state = 'running';

-- The content manifest that the server froze when it planned a deployment:
-- each `ContentRef` of its program, in the order that the program first
-- names it, with the SHA-256 and size of the blob that the content library
-- mapped it to then. A later upload under the same name changes no row.
CREATE TABLE deployment_content (
    deployment_id TEXT NOT NULL REFERENCES deployments (id),
    position INTEGER NOT NULL CHECK (position >= 0),
    content TEXT NOT NULL,
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    size INTEGER NOT NULL CHECK (size >= 0),
    PRIMARY KEY (deployment_id, position)
) STRICT;

CREATE INDEX deployment_content_by_hash ON deployment_content (deployment_id, sha256);
