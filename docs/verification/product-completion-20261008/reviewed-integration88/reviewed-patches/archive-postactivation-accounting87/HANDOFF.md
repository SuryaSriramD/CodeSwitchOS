# Postactivation archive control accounting

Candidate87 refused historical quarantine reconstruction at items::open_in's producer activation guard after only323367 charged bytes/75ms. The accounting caller now uses an internal read-only reconstruction that verifies the same frozen manifest, observed original source and selected item. The producer path keeps its activation refusal, and validating the historical item for production re-enters that refusal. All page/PQ/schema/footprint/orphan checks and original limits/deadlines remain unchanged.

Three new actual fixture groups cover postactivation controls/full census, changed/missing original source, wrong frozen binding/digest/ordinal, no writes and no producer reopening. The original frozen mutation readiness assertion is untouched. This is independent of the pending same-invocation P/Q optimization. Source-reviewed by execution; not built or run.

Recommended selectors: codeswitch-storage --lib postactivation_accounting_tests::; codeswitch-storage --lib frozen_content_intent_preserves_manifest_original_without_live_digest; codeswitch-storage --lib blocker_controls_tests::.

Shared existing-file edits are in registration.patch. Copy new files from edited according to manifest.json. No root edits, Git changes, builds or tests were performed.
