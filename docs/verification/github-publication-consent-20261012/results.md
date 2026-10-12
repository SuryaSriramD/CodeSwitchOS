# Independent publication consent and revocation — 12 October 2026

The implementation uses the separately reserved publication grant family, exact native publication credential custody and original approval/revocation workers. It has no remote publication executor, qualified transport issuer or final content approval.

- Full desktop TypeScript check including the added API/UI regressions: passed.
- Focused frontend batch: four files, 26 tests passed; the fifth file (`github-publication-consent-api.test.ts`) did not start because its Vitest fork worker timed out. Overall run failed with one unhandled startup error after 151.27 seconds. No test deadline or assertion was altered; only the unstarted API file was retried separately.
- Unchanged API-only retry: six tests in one file passed, 13.89 seconds. Across the completed file runs all 32 selected tests passed; the earlier five-file batch remains recorded as failed.
- Rust formatting: passed. New native tests have not run in this isolated checkout; central integration owns Rust compilation and execution.
- Test source covers exact original approval/revocation, concurrent previews, stopped/wrong-digest/replaced-policy/Core refusal, protected original witness deletion, active-generation/deletion fences, dropped revocation, retained original worker/Stop and read-profile rejection. Desktop positive Keychain-backed approval remains an installed gate; core consent fixtures authenticate metadata without creating a vault/remote owner.
- No native token entry, Keychain Add, GitHub request, push, PR or provider inference ran here.
