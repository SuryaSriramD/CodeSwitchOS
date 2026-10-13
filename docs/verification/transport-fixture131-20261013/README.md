# Native131 shared transport fixture repair

The frozen Native131 full test run reaches the newly required provider-current safety gate in a hidden test-only Store. `ConnectionFence::synthetic_fixture` opened `policy.db` directly and never ran the genuine native provider metadata initializer; all lower synthetic Claude/Codex runners and the draft-denial test share this helper. The failure occurs before their original protocol/denial assertions.

The fixture now uses the existing actual `provider_current_backend` on a private 0700 temporary root, retains that exact native Store/Core/BlobStore/application lease until the last cloned fence ends, and performs the existing bounded native setup inspection after project publication. The actual measured-runtime and submission checks remain unchanged. This initializes an empty current registry; it does not connect an account, create a provider runtime qualification, enable a production issuer, or change any production predicate. The original deadlines and test assertions are unchanged.

Connections specialist reviewed the one-file source change and found no blocker. Rustfmt parsing and root-based `git apply --check` passed. No Cargo/native tests were run by this specialist; the parent retains the Native131 failures and will qualify the repaired candidate separately.

Exact focused selectors:

- `direct_chat::continuation::tests::draft_denial_profile_cannot_launch_with_only_catalogue_filtering`
- `direct_chat::provider::claude::tests::`
- `direct_chat::tests::codex_drain_tests::`
- `direct_chat::tests::stop_write_tests::`

The separate `saved_disconnect_blocks_both_native_evaluation_arms_before_claiming_their_grants` and `paired_native_grants_deliver_frozen_context_capture_model_and_never_replay` learning-current setup failures are not changed by this patch and are owned by the integration lead.

Patch SHA-256: `9511636945e879111b242561ddf450ddc9b6c3f6e01bd2550c005785b5a58198`
