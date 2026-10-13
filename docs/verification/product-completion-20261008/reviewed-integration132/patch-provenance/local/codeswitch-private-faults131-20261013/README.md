# Storage private-write rollback fault fixtures

Native131 passed 979 storage tests and failed these three at the assertion that a public callback fault had fired. The intentionally compatible public observer no longer reports protected private footprint/source/Q writes. Production callback semantics and all transaction code remain unchanged.

This test-only patch uses connection-local TEMP BEFORE INSERT triggers selecting the exact private projection key, including the Q UPSERT. It requires the exact injected SQLite abort, preserves primary and BeforeCommit public faults, asserts all eight physical table counts roll back, and verifies the identical originals succeed after the trigger is removed or rolled back. The multi-original test proves the first full chain and second primary/footprint were staged before Q refusal. The footprint test proves original primary/companions staged before footprint refusal.

Both files were source-reviewed by Learning (`git_completion`) and formatted. No Cargo or native test was run. Apply to root only after its recorded source freeze is released.

Focused selectors (full module path):

- `commit_engine::execution_receipts::tests::faults_during_p_private_source_q_and_before_commit_rollback_everything`
- `commit_engine::execution_receipts::tests::multi_original_transaction_cannot_publish_partial_continuity`
- `commit_engine::execution_receipts::tests::footprint_tests::footprint_failure_rolls_back_primary_companions_and_q_together`

Also retain the existing public observer sequence compatibility regression; no private stages are reintroduced there.
