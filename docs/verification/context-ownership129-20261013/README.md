# Native context publisher ownership

Base: `0201d16d8d97ff8adf34e2339007603e8f228b2d`.
Patch SHA-256: `0eb333a8f3a09c58a7dad55b8306830233a453d187c8cff14e3ba20e0cbf7f57`.

Worker and supervisor context delivery, and native context-history reconciliation, now write project-owned primary, command and single-event inventory using the exact canonical nonnil project bound by the compiler package. Event scopes and bodies, Core/admission/journal guards, original command digests and duplicate recovery remain unchanged. Inline metadata creates no external blob ownership. Historical legacy originals remain uninventoried and protected; no census exception or current proof is fabricated.

The actual cold Provider rev2 test passed centrally, while reconnect failed after 21 authenticated originals and 62 physical rows. The prior genuine context publication used commit_guarded without inventory, explaining the reverse-coverage refusal. This source repair is not itself a claim that every remaining producer is covered.

Learning source-reviewed the three publishers and shared helper. Rustfmt and patch application checks pass. Native compilation/tests are NOT RUN in the specialist checkout; the integration lead owns the native cache.

New selectors:
- integration `context_delivery`: `legacy_context_retry_preserves_original_guarded_receipt_without_inventory_retrofit`
- integration `admission`: `native_context_metadata_closes_cold_provider_and_admission_proofs` (worker and supervisor)

Retain complete context_delivery, supervisor_context_delivery, native context recovery, and original reconnect regression suites. The old context-only fixture uses a canonical project UUID so actual inventory can authenticate it; original behavior assertions remain intact.
