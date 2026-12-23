-- Gives each stored event a place, `seq`, that grows with each event that
-- the server stores. The admin API's event stream sends it as the event's
-- ID, so a client that reconnects with the last ID it got reads each missed
-- event once.
--
-- `seq` is the table's `INTEGER PRIMARY KEY`, so SQLite gives each insert
-- the largest `seq` plus 1, and a `VACUUM` keeps it. A plain row ID can
-- change in a `VACUUM`. The server never deletes an event, so `seq` never
-- goes back. Each existing event keeps its row ID as its `seq`, so the
-- order that the server stored them in stays.
CREATE TABLE deployment_events_seq (
    seq INTEGER PRIMARY KEY,
    deployment_id TEXT NOT NULL REFERENCES deployments (id),
    number INTEGER NOT NULL CHECK (number >= 0),
    event TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    UNIQUE (deployment_id, number)
) STRICT;

INSERT INTO deployment_events_seq (seq, deployment_id, number, event, received_at)
SELECT rowid, deployment_id, number, event, received_at FROM deployment_events;

DROP TABLE deployment_events;

ALTER TABLE deployment_events_seq RENAME TO deployment_events;
