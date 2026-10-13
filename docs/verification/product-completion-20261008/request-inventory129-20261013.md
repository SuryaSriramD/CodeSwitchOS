# Native request publication ownership — source repair

Patch: `request-inventory129-20261013.patch`.
SHA-256: `0fc647c1bccbfa08b2d2f6777cd4f086f41fa3c2f965b64c815adcff204155db`.
Source snapshot: root `b10e6fdc`; parent owns all native execution.

Six actual publication sites previously omitted ownership inventory and consequently prevented bounded cold Provider/Admission source proofs from accepting their otherwise native records. New worker request intent/ready, supervisor request intent/prepared, supervisor trigger scans, and directed worker review/confirmation records now attribute their primary, original command and events to the exact native project. Every worker intent command companion and every trigger/position/membership companion receives the same validated project ownership. The cross-project startup recovery saga uses conservative application ownership. Records are inline; no blob, external repository, process settlement or deletion authority is invented.

Existing IDs, revision guards, serialized bodies/events and original recovery paths remain unchanged. Legacy history remains the old recipe and is not retroactively inventoried. The feature=fault-injection-only storage wrapper forwards inventoried writes into the existing actual common transaction and original fault callback, preserving trigger atomicity/crash tests and native cache updates.

Added assertions cover actual worker intent/ready/command companion, supervisor request stages, all trigger companions/events, actual native worker review/confirmation, shared startup saga ownership, later-view replay of the original command and the unchanged unowned legacy startup recipe. The latter remains explicitly IntegrityFailed for ownership inspection before and after read-only duplicate recovery, with exact original bytes unchanged.

Storage completed scoped source review; its identified legacy fixture expectation was corrected to the actual explicit IntegrityFailed contract. Rustfmt and git apply --check against the captured base tree passed. No Cargo, native provider, inference or network jobs were run for this repair. This does not establish complete cold namespace coverage; any remaining unowned producer remains a real blocker.

Focused selectors after integration:

- `worker_request::tests::producer_pins_plan_workspace_context_and_exact_retry_without_inference`
- `worker_request::tests::complete_job_producer_native_confirmation_path_writes_exactly_one_synthetic_turn`
- `supervisor_request::tests::actual_planning_producer_seals_context_without_writer_or_model_dispatch`
- `supervisor_triggers::tests::` (existing fault boundaries preserved)
- `startup_recovery::inventory_tests::`
- Existing startup recovery, worker request replay/restart and supervisor request replay scopes.

No tests/admission files were changed, preserving the integration lead's parallel fixture work.
