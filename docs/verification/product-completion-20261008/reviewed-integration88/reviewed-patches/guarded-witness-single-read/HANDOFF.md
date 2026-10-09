# Guarded original proof read refactor

Patch SHA256: `0619dcbf6dcb885b729aed1adef3207df02ecbf3d8b6547316902675121d07f7`

Two existing storage files and two new files (seven test groups and documentation). Bases match root at packaging. Apply the patch centrally; the specialist did not modify root or Git.

The private exact-Q reader validates application ownership, empty events, command/revision, receipt shape and MAC. The common validator borrows the P/Q loaded by this invocation; it still checks anchor identity, exact request/recipe and original schema/content digest, full private footprint and execution snapshot or contradictory private-source absence. Charged reads retain every preflight and final charge, including repeated calls. Missing-Q legacy duplicate recovery remains separate and cannot issue a guarded witness. No shared cache or public API was added.

Authored tests cover historical head/guard changes, repeated complete charges and final budget refusal, nine separate damage variants, four recipe mismatches, private execution-source loss/change, and actual pre-v9 membership without Q. No new namespace/schema, migration, activation, limits or deadlines. Existing protected-survivor/page replay/end checks are unchanged.

Recommended exact Rust selectors (parent execution only):

- `commit_engine::execution_receipts::guarded_budget::tests::`
- `commit_engine::execution_receipts::tests::`
- `ordinary_archive::migration::bodies::blockers::tests::activation_tests::blocker_control_tests::`
- `ordinary_archive::migration::bodies::blockers::tests::activation_tests::mutation_blob_intent_tests::frozen_content_intent_preserves_manifest_original_without_live_digest`

Rustfmt source parsing passed. Native tests and compilation were not run. Root and both peers completed scoped source review without a remaining finding. All production callers are transaction-bound; see caller-audit.txt. This refactor is intentionally excluded from candidate85, preserving its original diagnostics. This removes identified duplicate proof work; it does not claim to fix census83 or qualify large histories. Root84 stopped before runtime, so actual census diagnostics remain pending.
