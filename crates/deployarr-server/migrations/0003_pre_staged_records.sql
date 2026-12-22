-- Each pre-staged record: one MAC address, the task sequence it deploys, and
-- its variables. `mac` is written as `MacAddress` writes it, such as
-- `00:15:5D:01:02:03`, so a MAC address has at most one record. `variables` is the
-- JSON array of `{"name", "value"}` entries that the admin API took.
CREATE TABLE pre_staged_records (
    mac TEXT NOT NULL PRIMARY KEY,
    sequence_id TEXT NOT NULL,
    variables TEXT NOT NULL
) STRICT;
