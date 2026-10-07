-- Compatibility fence for native intent admission and ordinary record authority.
-- These tables are rebuildable discovery; creating them activates no archive.
CREATE TABLE ordinary_archive_catalog (
    project_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    record_command_id TEXT NOT NULL REFERENCES commands(command_id),
    record_revision INTEGER NOT NULL CHECK(record_revision > 0),
    title TEXT NOT NULL CHECK(length(CAST(title AS BLOB)) <= 1024),
    title_folded TEXT NOT NULL,
    provider TEXT NOT NULL CHECK(provider IN ('codex', 'claude')),
    updated_at INTEGER NOT NULL CHECK(updated_at >= 0),
    phase TEXT,
    needs_attention INTEGER NOT NULL CHECK(needs_attention IN (0, 1)),
    PRIMARY KEY(project_id, conversation_id)
) STRICT;
CREATE INDEX ordinary_archive_catalog_order ON ordinary_archive_catalog(project_id, updated_at DESC, conversation_id);
CREATE TABLE ordinary_archive_turns (
    project_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal > 0),
    turn_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    record_command_id TEXT NOT NULL REFERENCES commands(command_id),
    record_revision INTEGER NOT NULL CHECK(record_revision > 0),
    closed INTEGER NOT NULL CHECK(closed IN (0, 1)),
    PRIMARY KEY(project_id, conversation_id, ordinal),
    UNIQUE(project_id, turn_id)
) STRICT;
CREATE INDEX ordinary_archive_closed_turn_order ON ordinary_archive_turns(project_id, conversation_id, ordinal DESC) WHERE closed=1;
INSERT INTO storage_format_versions(format, version) VALUES ('ordinary_archive_records', 2);
CREATE TABLE ordinary_archive_active (
    project_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    record_command_id TEXT NOT NULL REFERENCES commands(command_id),
    record_revision INTEGER NOT NULL CHECK(record_revision > 0),
    PRIMARY KEY(project_id, conversation_id)
) STRICT;
