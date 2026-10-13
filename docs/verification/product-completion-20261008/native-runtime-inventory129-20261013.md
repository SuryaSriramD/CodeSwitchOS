# Native setup and runtime evidence inventory — source repair

Patch: `native-runtime-inventory129-20261013.patch`.
SHA-256: `961ac4bce8a831b568f2aa7f50e5b1d398e663a031e47c4a906a8e204afd447a`.
Source snapshot: root `64b25d6c` plus the integration lead's equivalent worker fixture original-field correction. The exact eight source pairs are retained in the scratch source manifest; the integration lead owns native execution.

Eight actual native publication sites now record authenticated inventory in the existing common transaction. Worker setup intent/ready, supervisor setup/observations, and supervisor review/confirmation use their retained native project's identity for primary, original command and event. Shared runtime installation intent/result are application-owned, including the exact HEAD and sequence-slot companions written with intent. All content is inline metadata; runtime paths do not claim filesystem ownership, blob reachability, process settlement or deletion authority.

Original keys, request IDs, events, expected revisions, guards and error/recovery order are preserved. Supervisor fixed metadata publishers are private functions so their actual storage writes can be checked without fabricating a qualified supervisor. The surrounding original native owner, source checks, observation ordinal/pending note, confirmation acknowledgment and effects remain unchanged. Existing legacy setup and runtime history still recover exact original bytes; new recipe retries cannot retrofit inventory onto a legacy observation. Ownership reads explicitly remain unavailable for those unowned historical originals.

Focused checks added to the actual native worker confirmation journey authenticate both setup originals. Real Store tests cover runtime originals and HEAD/slot attribution, fixed supervisor metadata publisher duplicate identity and event ownership, and old runtime/worker/observation receipts without adoption. New metadata fixtures confer no runtime qualification or process authority. Connections completed source review; both test assertions that initially referred to a nonexistent original command field were corrected to compare the independently authenticated exact original projection, result and ownership.

Rustfmt and exact-base `git apply --check` passed. No Cargo, native runner, provider inference or network jobs were run for this patch. This change does not claim complete cold namespace coverage; other unowned publishers and all qualification gates remain independent.

Focused native selectors after integration:

- `worker_request::tests::complete_job_producer_native_confirmation_path_writes_exactly_one_synthetic_turn`
- `worker_request::tests::legacy_native_worker_setup_receipts_remain_history_without_inventory_adoption`
- `native_supervisor::tests::fixed_supervisor_metadata_originals_keep_project_and_do_not_restore_an_owner`
- `native_supervisor::tests::legacy_supervisor_observation_original_is_not_reinventoried_on_retry`
- `supervisor_turn_desktop::tests::fixed_review_and_confirmation_originals_keep_exact_project_ownership`
- `runtime_evidence::tests::actual_inspection_originals_and_catalogue_companions_are_application_owned`
- `runtime_evidence::tests::legacy_inspection_originals_remain_unowned_during_exact_result_recovery`
- Existing runtime evidence restart/corruption/duplicate and native worker/owner recovery scopes.
