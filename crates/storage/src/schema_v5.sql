-- Older binaries do not enforce the ordinary-conversation admission and
-- lifecycle fences or understand compact activity receipts/canonical history.
-- Advance the compatibility boundary atomically; preserve original records.
-- Format markers describe storage, never grants or qualification authority.
INSERT INTO storage_format_versions(format, version) VALUES
    ('conversation_admission', 1),
    ('compact_activity_receipts', 1),
    ('canonical_chat_evidence', 1),
    ('project_lifecycle', 1);
