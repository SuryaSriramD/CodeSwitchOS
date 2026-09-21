CREATE TABLE projections (
    projection_key TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    value_json TEXT NOT NULL CHECK (json_valid(value_json))
) STRICT;

CREATE TABLE events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL CHECK (json_valid(payload_json)),
    recorded_at TEXT NOT NULL,
    schema_version INTEGER NOT NULL CHECK (schema_version = 1)
) STRICT;
CREATE INDEX events_project_sequence ON events(project_id, sequence);

CREATE VIRTUAL TABLE event_search USING fts5(project_id UNINDEXED, kind, body, tokenize='unicode61');

CREATE TABLE outbox (
    delivery_id TEXT PRIMARY KEY NOT NULL,
    event_sequence INTEGER NOT NULL UNIQUE REFERENCES events(sequence),
    acknowledged_at TEXT
) STRICT;
CREATE INDEX outbox_pending ON outbox(event_sequence) WHERE acknowledged_at IS NULL;

CREATE TABLE commands (
    command_id TEXT PRIMARY KEY NOT NULL,
    projection_key TEXT NOT NULL REFERENCES projections(projection_key),
    request_hash TEXT NOT NULL,
    result_json TEXT NOT NULL CHECK (json_valid(result_json)),
    projection_json TEXT NOT NULL CHECK (json_valid(projection_json)),
    recorded_at TEXT NOT NULL
) STRICT;
