# Mixed native project performance fixture

Status: the unchanged debug fixture completed on **6 October 2026** at source `ca86eb3` after the user freed space. All seven backend comparisons passed with 735 exact-result samples and independent p95/hash review. The earlier exFAT failure, September 30 setup timeout and October 6 disk-preflight block remain preserved. This does not qualify installed UI or optimized builds. [Final audit](product-completion-20261006/mixed-performance-ca86eb3/independent-audit.json).

`crates/orchestrator/examples/mixed_project_performance.rs` is an opt-in companion to the existing homogeneous simulation benchmark. It does not replace or reinterpret the earlier results in `docs/backend-performance.md`.

## Workload

The fixture exclusively creates a new output directory. It opens no application database or Keychain and launches no provider/model. Its encryption key is deliberately public: 32 bytes of `0x71`.

Twenty native coordinator bookkeeping runs, labeled alternately Codex and Claude, persist exactly **10,000 project activity events** through `reserve_direct_chat_writer`, `register_project_run`, `try_start_project_run`, `publish_project_activity` and `finish_project_run`. Provider labels are fixture metadata, not live qualification. No private application projection is injected. The generated text explicitly identifies synthetic observations and scenarios.

The history mixes queued/start/progress/intention/file-change/check/decision/blocker/result records, eight subject domains, short and longer text, relative paths, evidence references, completed/failed/stopped outcomes, and an archived unique search marker. File-change observations correspond to real bounded fixture-file writes. Check records correspond to actual byte-equality assertions against those files, not claims that a project test suite passed. Every stored event is checked against the original publication's kind, run, sequence, text, paths and references.

A second registered project contains 32 newer matching decoy events to exercise project isolation. The primary project's 512-event projection must retain the expected archive count. The public paginated evidence API must reconstruct all 10,000 original events with exact payloads. The encrypted database contains the real public lifecycle/projection/command history; it is not a bulk-insert imitation of application state.

A local Git repository contains **120 real commits with distinct trees**, fixed fixture timestamps, a branch decoration and a tag. The first page is checked against the original 100 commit IDs, parent IDs, authors and subjects; the next page must contain precisely the remaining 20 commits. This is a linear history. Merge-heavy topology and graph-lane layout are explicitly outside this fixture.

## Measured boundaries

Every metric has five warmups and **100 measured samples**, with no smaller workload substitution. All samples must return the exact serialized bytes of an independently validated baseline. Nearest-rank p95 is `sorted[ceil(0.95 * N) - 1]`.

| Metric | Native API boundary | Backend comparison p95 |
| --- | --- | --- |
| Reopened project read model | `Store::open`, coordinator construction, snapshot, catalog, native activity and first 100 durable evidence rows, JSON | < 2 seconds |
| Warm project read model | Same read model and JSON on an existing connection | < 2 seconds |
| Broad activity search | Public `Store::search_kind` plus JSON; 9,960 original matching records, limit 100 | < 300 ms |
| Tied search probe | Same API; exactly 100 matching original records | < 300 ms |
| Archived rare search | Same API; exact original marker beyond the latest 512 events | < 300 ms |
| Absent search | Same API; zero records | < 300 ms |
| First 100 Git rows | `GitEngine::discover`, `open`, `history_page(None, 100)` and JSON, matching the IDE's native engine call sequence | < 2 seconds |

Search checks original payload equality, distinct identity, project/kind, cardinality and matching text. When there are no more than 100 matches, the complete expected identity set must match. Every timed ordered result then equals the validated baseline. This does not independently reimplement BM25; equivalence of the ranking algorithm is covered by the existing storage ranking regression tests. The `rankprobe` cases have equal source text, but the fixture does not assume that all timestamp or metadata tokens produce an equal BM25 score.

Timing excludes fixture creation, validation, JSONL logging and connection destruction. Setup time is recorded separately. Reopening a database connection does not clear OS caches. The original measured event streams, public read models and execution snapshot are fingerprinted before and after; changed content fails the run. This fingerprint does not claim to enumerate every private database projection.

## Current product limits

These are native backend comparison timings, **not installed-app or Wry performance**. There is no renderer, app startup, application lock acquisition, Keychain lookup, IPC, interactive project selection or visible Git graph. Project hydration reads a registered project's real native read models; it does not repeatedly time the mutating `open_project` command. The report leaves all desktop performance gates false.

At the September 30 baseline, ordinary saved conversations used `save_direct_chat_journal`, which persisted an opaque encrypted projection with **zero search events**. Desktop `project_evidence` searches the legacy `evidence` schema; native activity uses the distinct `projectActivity` schema and storage namespace. The product subsequently gained canonical chat and native process search. The unchanged fixture still cannot measure a 10,000-event ordinary saved-chat or native process search through those desktop APIs. Its retained report `savedChatReason` prose reflects the older baseline; `savedChatSearchMeasured: false` remains the relevant scope claim. Native activity search here uses the public storage search API. Qualification of the newer search paths is separate from this activity benchmark. Existing journal/lifetime-scale limits remain outside this fixture; no storage-contract bypass is used.

Native handoff/checkpoint assembly is deferred to the handoff implementation owner. This fixture makes no provider, source-settlement, authentication, containment, learning, signing or distribution claim.

## Reproduce after the build lease is available

Use a filesystem with actual Unix ownership and permissions for the fixture database. The external source volume is exFAT/noowners and cannot supply the required private lock mode; do not relax the database guard. Use a fresh APFS sparse image with owners enabled when this volume must hold the fixture data. Record the image-backed filesystem in measurement evidence.

Use the checkout-specific native target cache resolved by `scripts/native-environment.mjs`; the exact executable path is retained in each `run-start.json`. First compile only the example; this does not execute its fixture:

```sh
env -u CARGO_INCREMENTAL MACOSX_DEPLOYMENT_TARGET=14.0 CARGO_BUILD_JOBS=1 \
  node scripts/native.mjs cargo build --locked -p codeswitch-orchestrator \
  --example mixed_project_performance
```

A debug run is useful for fixture correctness. Retain `debugAssertions: true` in its report; do not compare it to optimized release numbers. For optimized timing, use the same command with `--release` and retain its compiler/build log and `rustc -Vv`, macOS version and hardware details. Do not compile multiple native tasks concurrently.

The fixture must receive an explicit opt-in and a new absolute output directory. Example for an already built debug binary and a prepared disposable APFS mount:

```sh
CODESWITCH_VERIFY_MIXED_PERFORMANCE=1 \
  "/ABSOLUTE/RESOLVED/CHECKOUT-TARGET/debug/examples/mixed_project_performance" \
  --output /private/tmp/codeswitch-performance-apfs-NEW-MOUNT/run-NEW-RUN
```

Replace `NEW-MOUNT` with the prepared mount and `NEW-RUN` with a fresh name; the output directory must not exist. The harness refuses to reuse or erase directories. No shell, network, hook, credential helper or model is needed to seed the local Git commits; libgit2 creates them. Reads use the installed native Git engine. Record any `CODESWITCHOS_GIT` override and the observed `git --version` with run evidence.

The earlier activity API retained full original command response projections and produced several GiB during fixture setup. Approved compact new activity receipts now retain native identities, revisions and digests while preserving original events and legacy/generic receipts. The fixture workload and its storage guard remain unchanged. The chosen output volume needs **at least 12 GiB available**. The harness checks remaining space every 100 publications and each run boundary, stops below 2 GiB free or at a 10 GiB database/WAL limit, and never deletes a cache, app database or partial result. This limit is not a storage footprint success target. It preserves a diagnosable failure if command receipt growth exceeds the budget. Setup has a 45-minute deadline and the full run a 60-minute deadline, checked between synchronous calls; a single blocking call cannot be preempted.

Retain `provenance.json`, `samples.jsonl`, `report.json` or `failure.json`, compile/run logs, and the fixture directory. Provenance records selected **compile-time source hashes**, executable SHA-256, architecture, OS family and debug/release status. It is deliberately not described as a complete reproducible-build attestation. A threshold miss writes a report and exits nonzero. A correctness, resource or setup failure writes available partial metrics and exits nonzero. Record failed runs as failures; do not delete or substitute their samples.

## 30 September unchanged APFS retry

The debug fixture ran on an ownership-enabled APFS sparse image backed by the external volume after validating private modes and free space. It failed the unchanged 45-minute setup deadline at 9,918 native activity events and 3,793,883,136 bytes across database files. No timed metric completed, so this establishes setup cost, not a project-open, search or Git latency result. No native build/test, other benchmark or provider inference ran concurrently; installed-app recovery and folder-open inspection occurred during setup. The owned image was normally detached and preserved. [Failure receipt](core-beta-20260930/mixed-performance-apfs-failure.json), [execution and cleanup](core-beta-20260930/mixed-performance-apfs-execution.json).


## 6 October unchanged internal-APFS run

The user freed disk space after the first October 6 preflight found only 7.86 GiB available. The fresh attempt had about 126.6 GB available on internal APFS, exceeding the unchanged 12 GiB minimum. The fixture directory had mode 0700 and its database mode 0600, owned by the current user. No normal app database, Keychain or provider was used. No parallel build, benchmark, provider inference or installed UI action was initiated by this task during the measured run; other user workload was not controlled.

Source commit `ca86eb3cc6aad9948503071f8ffd37935519bef4`; unchanged harness SHA-256 `b63da1dd1ed1f3f63593c3d7ffb66fdb5e7686bfb501072058fc3dc189410412`; executable SHA-256 `bb6d92f761b26f55b2e7e3e5946d5eccdae53315d8c050e785d9177de0a79535`. Debug build used Rust 1.98.1 on Apple M4 with 24 GiB RAM and took 227.99 seconds. Selected compile-time and outer source hashes remained unchanged; this is selected-input provenance, not a complete reproducible-build attestation.

The fixture passed all original correctness checks and seven strict thresholds. All 735 raw samples—five warmups and 100 measured samples per metric—matched their validated original result bytes. A separate audit recomputed each p95, checked sample counts/ordering, unchanged state and recorded hashes; a second specialist independently confirmed the result.

| Native comparison | p95 | Unchanged threshold |
| --- | ---: | ---: |
| Reopened store/project read model and serialization | 149.414 ms | <2,000 ms |
| Warm project read model and serialization | 219.105 ms | <2,000 ms |
| Broad activity search | 67.530 ms | <300 ms |
| Tied activity search | 4.140 ms | <300 ms |
| Archived rare activity search | 0.922 ms | <300 ms |
| Absent activity search | 0.476 ms | <300 ms |
| Native Git discovery/open/first 100 rows and serialization | 280.084 ms | <2,000 ms |

Setup including validation took **2,352.643 seconds (39 min 13 s)**, within the unchanged 45-minute limit. The native fixture finished in 2,418.477 seconds; the enclosing process measured 2,420.591 seconds, excluding compilation. Setup cost remains significant and registry partitioning/scaling work remains open.

During measurement, database/WAL/SHM files totaled **34,240,256 bytes (32.654 MiB)**. After clean close, the database alone was **28,983,296 bytes (27.641 MiB)** with no WAL/SHM files. Neither number is total fixture-directory usage. The full synthetic fixture remains outside Git; its public encryption key is recorded in the original harness/report. Immutable logs, samples, provenance and review evidence are retained in the repository.

This resolves the exact unchanged fixture's inability to reach measurement. It does not close optimized-build, cold-cache, installed project-open/search/graph, ordinary-chat or native-process search, checkpoint assembly, merge-heavy Git or lifetime-cap gates. The September 30 run used external-backed APFS and several source/dependency inputs changed, so these observations cannot isolate a causal speedup from compact receipts alone. All previous failures remain available.

[Original report](product-completion-20261006/mixed-performance-ca86eb3/fixture/report.json), [raw samples](product-completion-20261006/mixed-performance-ca86eb3/fixture/samples.jsonl), [independent audit](product-completion-20261006/mixed-performance-ca86eb3/independent-audit.json), [run receipt](product-completion-20261006/mixed-performance-ca86eb3/completion.json), [retained-file hashes](product-completion-20261006/mixed-performance-ca86eb3/retained-files.json).
