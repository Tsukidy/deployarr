-- What a deployment's agent reports while the deployment runs and after it
-- ends.
--
-- `last_heartbeat_at` is the time, in seconds since the Unix epoch, of the
-- last heartbeat that the agent sent. It is NULL until the first one.
ALTER TABLE deployments ADD COLUMN last_heartbeat_at INTEGER;

-- Each event that a deployment's agent sent: a step start, a step end, or a
-- log line. `number` is the number that the agent gave the event, so a batch
-- that the agent sends twice stores each event once. `event` is the JSON of
-- the event, as `deployarr_core::agent_api::Event` writes it.
CREATE TABLE deployment_events (
    deployment_id TEXT NOT NULL REFERENCES deployments (id),
    number INTEGER NOT NULL CHECK (number >= 0),
    event TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    PRIMARY KEY (deployment_id, number)
) STRICT;

-- The final CMTrace log of each deployment whose agent sent one, as the
-- bytes that the agent sent. A later upload replaces it.
CREATE TABLE deployment_logs (
    deployment_id TEXT NOT NULL PRIMARY KEY REFERENCES deployments (id),
    log BLOB NOT NULL,
    received_at INTEGER NOT NULL
) STRICT;
