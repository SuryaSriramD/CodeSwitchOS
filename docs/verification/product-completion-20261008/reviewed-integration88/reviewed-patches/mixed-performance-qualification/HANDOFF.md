# Optimized native performance qualification

SOURCE ONLY. No test, build or benchmark run yet. Two new scripts plus packaging-test registration; no workload or threshold changes. Root integration is frozen for native86.

The harness builds the existing example using offline locked release mode. It retains the exact Cargo JSON artifact (optimization level 3, debug assertions off), full source/toolchain snapshots before, after build and after run, executable digest before/after and runtime embedded-source identity. Fresh disposable fixture uses the existing public key, actual coordinator APIs, 20 runs/10,000 events, 120 Git commits and 735 samples. No app store, provider, login, installation or network.

It independently recomputes original per-metric ordered samples and strict nearest-rank p95, validates fixed scope/recipe/limits/cardinality, checks all original exact-result flags and never claims installed gates. Setup/write cost, database size, process resource log and original partial failures remain retained. The synthetic database and Git fixture remain in their original temporary directory. No destructive cleanup. Build and workload must run alone, after source freeze and focused correctness qualification.

Six authored unit cases use prior immutable real debug observations only for the unchanged data auditor, plus explicitly synthetic negative validator controls. The runtime provenance test specifically rejects that debug evidence as an optimized run. No evidence bytes are rewritten. Their exact original three SHA256 values are pinned in the unit source because historical verification data are excluded from source snapshots. Tests are UNRUN.

Integration command: node --test scripts/mixed-performance.test.mjs

Actual qualification: node scripts/mixed-performance.mjs --output docs/verification/FRESH_DIRECTORY

Current limitations: the harness is not installed UI performance, ordinary chat search, provider continuation, cold-cache or merge-heavy Git acceptance. Exact-result flags are validated against the retained benchmark observations, not reconstructed from the encrypted database. A synchronous call can exceed the between-call budget; the harness does not kill unresolved descendants on a wall-clock timer.
