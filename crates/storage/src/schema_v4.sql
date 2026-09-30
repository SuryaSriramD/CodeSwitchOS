-- The handoff journal adds records rejected by older deny_unknown_fields
-- readers. Raise user_version atomically before allowing those writers; a
-- schema-3 binary must use its pre-upgrade backup instead of this store.
-- Existing encrypted projections, receipts and blobs remain byte-for-byte
-- unchanged. This marker describes a format, never execution authority.
CREATE TABLE storage_format_versions (
    format TEXT PRIMARY KEY NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0)
) STRICT;
INSERT INTO storage_format_versions(format, version)
VALUES ('direct_chat_journal', 2);
