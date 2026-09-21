-- Immutable receipt discovery ordered by committed projection revision.
-- Index JSON is a locator only; callers still authenticate command evidence.
CREATE INDEX commands_projection_revision ON commands (
    projection_key, CAST(json_extract(result_json, '$.revision') AS INTEGER)
);
