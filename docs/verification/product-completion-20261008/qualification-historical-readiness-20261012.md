# Qualification originals and unavailable current sources

Source checkpoint only; no native or frontend tests were run in this checkout.

Authenticated original qualification records remain readable when current provider connections or spending admission cannot be proved. The returned readiness has explicit `providerInspectionUnavailable` / `admissionInspectionUnavailable` issues and is ineligible for execution. No default registry or policy is substituted. Failed original record/event/private-receipt authentication and changed Core remain errors. Fresh measurement and enrollment retain direct positive-current checks.

A fresh measurement error performs one fixed read of the same original measurement identity to recover a racing commit. It never retries a write, changes an expiry, or revives a revoked record. The two-Store concurrency fixture warms each actual Store before the race. A separate stale-second-Store case checks exact original recovery, zero writes, refusal of a new measurement/enrollment, and propagation of a deleted original event.

Qualification, supervisor, desktop history, and reviewer fixtures now use the genuine `connections::current::tests::fixture_service` initialization producer, retain the real application lock, and use its required `projects.db`. Projects and signed-policy changes occur afterward. Existing production trust remains explicit; synthetic files do not become qualified. Cold positive reads warm actual bounded native namespace owners instead of fabricating snapshots.

Integration prerequisite: Storage's provider-consumers patch checkpoint `fa6f87f5`, including the public-crate fixture helper and `ProviderConnections` current selector. This follows qualification originals `66cfcd4` and qualification current-owner `018f962` (whose reviewed lower patch must also be applied).

Focused native selectors: `qualification::tests`, `qualification::supervisor_tests`, `qualification_desktop::tests`, `learning_review::tests`, `learning_review::native::tests`. UI selector: `src/WorkerQualification.test.tsx` plus desktop TypeScript. Formatting and whitespace checks passed. Production runtime qualification, positive reviewer dispatch, and settled-capacity accounting remain separate gates.
