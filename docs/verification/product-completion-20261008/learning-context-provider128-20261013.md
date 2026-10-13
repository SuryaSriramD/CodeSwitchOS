# Native128 learning-context provider fixture repair

Source-only patch against frozen root `1a6cda84`; no native tests were run here. Native128's original 5-pass/15-fail result remains preserved.

The context fixture reopened a bare `state.db` through a signed-policy fixture, never creating the now-required positive provider registry. An explicit `Fixture::with_provider_current` now uses the actual private application directory, creation/cohort/Core/provider initialization, and retained application lock before policy, project and evidence writes. It keeps that same Store and Core instead of swapping services. Default manual evaluation fixtures keep their original bare-store topology. Corruption and cold-reopen operations use the selected fixture's exact database path.

Before preparing provider bindings, the fixture invokes the existing bounded native current-inspection helper. This also handles conservative cache invalidation after a genuine compound memory-control activation; it never substitutes a saved flag for the proof.

Two corruption oracles are separated from independent provider gating. Missing learning selection remains a directly rechecked explicit omission, while external SQL damage blocks provider input; restoring the original selection invalidates that earlier omission. The missing-public-manifest case retains an independent native binding before corruption and directly verifies the fixed protected-original absence restriction. Both outbound closures still run zero times after corruption. The existing genuine ordinary empty-selection test continues to require one allowed test closure before any damage.

Storage independently source-reviewed setup and corruption-oracle changes. Formatting and scratch patch application checks passed. Patch SHA-256: `e038684b07b713e866c0fce8a4e407c3d6b9a9a9ed576ef9b6a47f6ea25c64ca`.

Central selectors: `learning_evaluation::tests::context_delivery`, with ordinary evaluation/memory controls/export groups retaining the unchanged default constructor coverage. No provider process, qualifier, live inference, or production proof predicate is added by this test patch.
