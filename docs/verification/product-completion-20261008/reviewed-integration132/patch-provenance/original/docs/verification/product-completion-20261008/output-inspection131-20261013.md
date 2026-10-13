# Canonical transport historical-original read repair

Source-only patch against frozen root `36d4479d`. Native131 failed the healthy selected-child report in `ordinary_history_send_output_tests.rs:1058`, before that test's deliberate corruption. Publishing the child's provider evidence advances the same conversation head. The inspector then authenticates the earlier native transport original, including the activation-bound first receipt. `canonical_chat_evidence::fixed_projection` incorrectly used the fixed-current-head precharge for that historical receipt, so valid later evidence caused `IntegrityFailed`.

The production change is limited to historical byte precharging through `original_companion::charge_original`. Exact original inventory and protected P/Q/private authentication remain unchanged. The fixed activation control still requires its current revision/body equality. This introduces no latestness assertion for historical evidence, no new publication, no raw-batch acknowledgment, no resource retirement, and no native execution or qualification authority.

The existing actual native-output fixture keeps all selected/missing-original/no-release/zero-write assertions and adds an explicit proof that the shared head advanced beyond the transport receipt. A new storage regression publishes native, provider, and another native record on the same head; cold-opens the store; authenticates both native originals; and repeats the first exact command without another write or head change. Deleting the first original's private footprint still prevents historical authentication and store opening, with exact deletion and zero-repair assertions.

Validation: all three changed Rust files pass rustfmt, and the standard patch passes `git apply --check --whitespace=error` against its exact base. Storage peer source review is clear. No Cargo/native execution ran here; central verification remains required.

Focused selectors:
- storage: `canonical_chat_evidence::tests`
- orchestrator: `ordinary_history::append::send_origin::startup::tests::output_tests::output_inspection_authenticates_selected_children_and_reports_missing_receipts_without_release`

The native131 log contains only this output-inspection failure at the current source checkpoint; neighboring sealed-child publication/original recovery tests passed. Their raw owner/release boundary is unchanged.
