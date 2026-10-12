# Local publication preview validation — 2026-10-12

Scope: native committed-tree capture and authenticated original local review records, retained desktop capture/status/Stop, strict IPC, saved preview recovery and UI. This does not qualify GitHub publication, local beta, provider coding journeys, installed AppKit behavior or release distribution.

- Desktop TypeScript: `apps/desktop/node_modules/.bin/tsc --project apps/desktop/tsconfig.json --noEmit` passed (exit 0) after the completed UI integration.
- Frontend: `vitest run --root apps/desktop --maxWorkers=1 --no-file-parallelism src/github-publication.test.ts src/external-history-api.test.ts src/ExternalHistory.test.tsx` passed: 17 tests, 3 files, 22.54 seconds. Original capture fields, one-use calls, response loss, independent Stop, source/project replacement, metadata discovery, strict response shapes and cold read recovery are covered.
- Rust source formatted using `rustfmt --edition 2021 --config skip_children=true`. Native tests were not run in this specialist checkout; the integration lead owns native execution and its shared cache.
- New native regressions cover actual disposable Git commits and binary omissions; exact original issue/publication witnesses; one attempted local write; dirty source and Stop; cold Core recovery; actual retained handles, preparation discovery and runtime replacement. They remain **not run** until the central native batch executes these exact bytes.

No GitHub requests, token entry, push or pull request creation occurred during implementation or these frontend tests. The production broker activation issuer remains unavailable. Existing `github.read.v1` consent cannot authorize publication.

## Review correction verification

The review correction bounds both historical/current object closures before libgit2 diff expansion and rejects oversized deleted blobs, oversized/deep base trees, aggregate historical inputs and oversized commit headers. Native source fixtures assert that none reach the diff boundary. Joined publication/history retirement now also requires the exact original Resources Arc; a real joined-handle fixture keeps replaced custody fenced. Native fixtures remain not run in this checkout.

The product form now selects a returned native working-copy entry. Focused frontend rerun passed **19 tests / 4 files** in **78.18 seconds** with the same single-worker invocation plus `src/GithubPublication.test.tsx`. This includes returned native agent-copy binding selection and refusal to retain selection across project revision changes. No test deadline was weakened.
