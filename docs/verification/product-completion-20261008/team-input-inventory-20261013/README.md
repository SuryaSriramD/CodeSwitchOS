# Team input ownership publication

Root-based patch against b10e6fdc. Apply `changes.patch` after the source freeze ends. Exact original before/after hashes are in `source-files.json`. This tranche changes six fresh production writes; it does not change the reverse census, current-reader requirements, migrations, provider dispatch, or legacy record ownership.

| Publisher | Primary, command and events | Actual companion ownership |
| --- | --- | --- |
| Worker context seal | Exact recipient project; one sealed event | That recipient's selection |
| Supervisor context seal | Exact team project; one sealed event | Review recipient selection only; none in planning |
| Context delivery reconciliation | Exact recipient project; one reconciliation event | Changed recipient delivery entries and head |
| Project inbox ingestion checkpoint | Exact team project; no event | None |
| Inbox route | Exact update/team project; one routed event | Recipient queue heads and entries |
| Dependency inbox checkpoint | Exact team project; no event | None |

Execution and plan registries remain read guards, not companion writes or project-owned application records. Context packages and inbox details are inline text. Source command/event IDs and artifact selection metadata remain provenance; these records contain no BlobRef or separately retained physical body to claim. No artificial blob resources are added.

Existing original snapshot/route checks still precede fresh fingerprint construction; checkpoint cursors avoid already observed originals. Existing exact winning-original recovery after lost replies or races remains unchanged. Legacy records remain unmapped; the new inventory is bound only to fresh commit fingerprints.

Regression coverage extends the existing real encrypted-Store worker/supervisor sealing, delivered-context reconciliation, route, project ingestion and dependency ingestion journeys. The helper authenticates each exact command/event and current primary, and each companion against its exact original primary plus P/Q/private footprint. A separate old-recipe route fixture recovers the same legacy update and queue positions with unchanged raw heads, original evidence and entire inventory. Its positive ownership read must still return IntegrityFailed, while the deletion metadata retains Unmapped.

Validation: rustfmt parse/check and read-only git apply --check passed. Storage independently source-reviewed production attribution, guards, resources and recovery. Native compilation and tests have not run; this artifact is not evidence of complete cold-store coverage or beta qualification.

Suggested native scopes: team_context::tests; team_context::supervisor::tests; team_inbox::tests; exact_selection_and_supersession_are_ordered_only_to_supervisor_and_consumer; legacy_route_retry_retains_unmapped_original_without_inventory_retrofit.

Patch SHA256: 632fa6707e63237e03e27e202419f416ba272ade4667395f98fda34db5a243a4.
