# Application volume inventory fixture

Exact source baseline: `cfbb0bdcb620c56dbf5819e82ed45a13e32fe126`. Fixture-only correction; no production source changes.

Native134 `integration-storage-volumes` ran fifteen tests: fourteen passed, one failed at workspace_storage.rs:760. All four genuine volume originals and their event ownership assertions passed. The remaining test searched an unrelated project's `project_deletion_inventory` resource summary for an application-only volume. That API intentionally filters resource summaries to resources referenced by the selected project, so the lookup returned None.

The corrected fixture explicitly asserts that unrelated-project exclusion. It then completes the existing same-Store `InventoryScan`, bounded to at most 1000 pages of 128 rows, which reports authenticated application resource groups. It requires exactly one matching group and preserves application-only ownership, no project references, bytes None, unverified physical state, unavailable confirmation, exact original duplicate equality and unchanged one-create/one-key-generation assertions. No fabricated project reference, raw SQL, effect, broad scan exception, deadline change or cleanup authority is introduced.

Storage source review is clear; rustfmt and exact-base patch application checks pass. No native tests/Cargo were run by this agent. Central selector: `cargo test -p codeswitch-orchestrator --test workspace_storage all_volume_originals_are_application_owned_without_claiming_physical_cleanup` through the existing native harness. The original failed native134 log remains intact.
