# Frozen historical identity producer — source-only handoff

The new original native driver operates only on an already authenticated frozen archive. It retains the real cached source index, fixed root/checkpoint/source command UUIDs, exact recipes and service/Core/blob/paired leases in the existing NativeActivity ledger before indexing or SQL. Unknown replies use full original P/Q/schema/private-footprint receipt recovery before private source access; only known own writes advance the retained connection stamp. Lost owner, poison, rollback, unrelated writes and missing originals cannot remint a publication. The existing low-level step delegates to the same factored recipe without changing wire records.

Deleted/unregistered projects' historical UUIDs remain globally occupied. No active-project access, body put, fresh freeze, namespace/schema reservation, provider/Fresh/activation issuer or whole-census readiness is added. This is the actual retained desktop/native producer seam; startup scheduling/initial-freeze authority remains unavailable. CompleteIdentityCoverage remains Held.

Review: execution reviewed full storage/index/recipe and native wrapper; release reviewed desktop custody/collection and actual driver. Execution also rereviewed the final test-only real index-build counter; no production changes followed review. All 8 storage,7 ledger and2 actual driver test groups are authored and UNRUN. Rustfmt parse and copied-base patch dry-run only.

## Apply

Apply `registration.patch` for the seven existing shared files; copy the eight new files from `edited` according to `manifest.json`. Exact copied base and edited SHA256 hashes are recorded. Keep this feature separate from candidate87 repair attribution and the0619 same-invocation proof optimization. No root or Git mutation was made.

## Remaining blockers

- No production original-freeze/startup issuer; existing authenticated frozen source required.
- Body-copy expected-reference intent before puts remains absent; no body publication in this slice.
- Initial schema9 baseline bootstrap is still one transaction, not resumable.
- Full domain census still has its existing4096-record/32MiB/five-second limits; this cache does not turn that into paged full coverage.
- All-writer/native quiescence and qualified provider activation remain unavailable.

## Recommended native selectors, not executed

- `codeswitch-storage --lib ordinary_archive::migration::identities::step::tests:: (8 new groups)`
- `codeswitch-storage --lib ordinary_archive::migration::identities:: (existing cached and uncached source/identity regressions)`
- `codeswitch-desktop --lib native_activity::archive_identities::tests:: (7 new groups)`
- `codeswitch-desktop --lib direct_chat::archive_codec::identity_migration::tests:: (2 new groups)`

Patch SHA256: `63ffcb12b012e081ab36590de1a75df5dad88aa4eeca8b821ea2b048ab1edc40`.
