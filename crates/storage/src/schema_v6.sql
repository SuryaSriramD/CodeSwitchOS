-- Dormant ordinary-request replay protection. Migration does not activate a
-- history format, import legacy identities, or enable a new dispatch path.
CREATE TABLE request_claim_nodes (
    hash TEXT PRIMARY KEY NOT NULL CHECK(length(hash) = 64),
    node_json TEXT NOT NULL CHECK(json_valid(node_json))
) STRICT;
CREATE TABLE request_claim_roots (
    revision INTEGER PRIMARY KEY AUTOINCREMENT,
    command_id TEXT NOT NULL UNIQUE REFERENCES commands(command_id),
    event_sequence INTEGER NOT NULL UNIQUE REFERENCES events(sequence),
    commit_json TEXT NOT NULL CHECK(json_valid(commit_json))
) STRICT;
CREATE TABLE request_claim_head (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK(singleton = 1),
    revision INTEGER NOT NULL CHECK(revision >= 0),
    commit_digest TEXT CHECK(commit_digest IS NULL OR length(commit_digest) = 64)
) STRICT;
INSERT INTO request_claim_head(singleton, revision, commit_digest) VALUES(1, 0, NULL);
CREATE INDEX request_claim_root_events ON events(sequence)
    WHERE kind = 'native.request_claim.root.v1';
INSERT INTO storage_format_versions(format, version) VALUES ('request_claim_archive', 1);
