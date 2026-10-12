# Native Git Data review material — 2026-10-12

Concrete production integration: existing retained native publication capture materializes bounded exact Git object bodies, checks canonical object SHAs, and saves a metadata manifest in the original local preview. The UI displays original commit messages/authors/times/parents. Bodies remain native and are not sent over IPC. A recovered manifest carries no execution authority.

- Desktop TypeScript check passed after the complete metadata/parser/UI change.
- Focused Vitest passed 4 files / 21 tests in 86.53 seconds: github-publication.test.ts, GithubPublication.test.tsx, external-history-api.test.ts and ExternalHistory.test.tsx.
- Added parser cases for explicit exact metadata, another parent/terminal tree, unknown commit fields, invalid timezone and oversized object material, and preserved omitted legacy manifest.
- Native source regressions replay a real two-commit nested/binary closure into a disposable bare Git ODB and assert all original object IDs; cover dirty-source refusal, unsupported/noncanonical headers, oversized intermediate blobs, exact saved metadata and legacy preview digest bytes. Native tests are not run in this checkout; central integration owns Cargo.
- Rustfmt and whitespace checks passed. No dependency or lockfile change.

Qualification remains open: final approval, actual required-check/isolated review evidence, repository write consent, original remote intents, Git Data response reconciliation and genuine local-beta/transport owner. The bounded codec currently supports linear ordinary-file histories; signed/extra-header commits, merges, special modes and empty tree objects refuse explicitly. No network publication or provider inference was performed.
