-- What the registration that created a deployment said about the PC. `facts`
-- is the JSON of its `Facts`, and `environment` is where the agent ran. Each
-- is NULL when the registration left it out, and for a deployment from
-- before this migration.
ALTER TABLE deployments ADD COLUMN facts TEXT;
ALTER TABLE deployments ADD COLUMN environment TEXT
CHECK (environment IN ('win_pe', 'full_os'));
