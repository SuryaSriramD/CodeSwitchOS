# Mixed native project performance fixture

Status: debug fixture compiled and attempted on 30 September. The first external-volume run failed before any activity event because exFAT could not preserve the required private dispatch-lock mode. The failure is retained; the unchanged retry on a disposable ownership-enabled APFS image failed its 45-minute setup limit at 9,918 events, before any timed metric. No performance threshold or desktop acceptance gate is claimed. [Current evidence](core-beta-20260930.md).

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

Ordinary saved conversations currently use `save_direct_chat_journal`, which persists an opaque encrypted projection with **zero search events**. Desktop `project_evidence` searches the legacy `evidence` schema; native activity uses the distinct `projectActivity` schema and storage namespace. Consequently this fixture cannot honestly measure a 10,000-event ordinary saved-chat search through the current desktop search API. Native activity search here uses the public storage search API. Adding saved-chat indexing/retrieval is a separate implementation gap, not a reason to relabel fixture evidence or bypass application contracts. The 16 MiB journal cap and chat-level history bounds remain unchanged.

Native handoff/checkpoint assembly is deferred to the handoff implementation owner. This fixture makes no provider, source-settlement, authentication, containment, learning, signing or distribution claim.

## Reproduce after the build lease is available

Use a filesystem with actual Unix ownership and permissions for the fixture database. The external source volume is exFAT/noowners and cannot supply the required private lock mode; do not relax the database guard. Use a fresh APFS sparse image with owners enabled when this volume must hold the fixture data. Record the image-backed filesystem in measurement evidence.

Use the existing shared native target cache. First compile only the example; this does not execute its fixture:

```sh
CARGO_TARGET_DIR="$HOME/Library/Caches/CodeSwitchOS/cargo-target" \
  node scripts/native.mjs cargo build --locked -p codeswitch-orchestrator \
  --example mixed_project_performance
```

A debug run is useful for fixture correctness. Retain `debugAssertions: true` in its report; do not compare it to optimized release numbers. For optimized timing, use the same command with `--release` and retain its compiler/build log and `rustc -Vv`, macOS version and hardware details. Do not compile multiple native tasks concurrently.

The fixture must receive an explicit opt-in and a new absolute output directory. Example for an already built debug binary and a prepared disposable APFS mount:

```sh
CODESWITCH_VERIFY_MIXED_PERFORMANCE=1 \
  "$HOME/Library/Caches/CodeSwitchOS/cargo-target/debug/examples/mixed_project_performance" \
  --output /private/tmp/codeswitch-performance-apfs-NEW-MOUNT/run-NEW-RUN
```

Replace `NEW-MOUNT` with the prepared mount and `NEW-RUN` with a fresh name; the output directory must not exist. The harness refuses to reuse or erase directories. No shell, network, hook, credential helper or model is needed to seed the local Git commits; libgit2 creates them. Reads use the installed native Git engine. Record any `CODESWITCHOS_GIT` override and the observed `git --version` with run evidence.

The real activity API retains full original command response projections. Ten thousand durable mutations may produce several GiB of fixture data; retaining those receipts is intentional. The chosen output volume needs **at least 12 GiB available**. The harness checks remaining space every 100 publications and each run boundary, stops below 2 GiB free or at a 10 GiB database/WAL limit, and never deletes a cache, app database or partial result. This limit is not a storage footprint success target. It preserves a diagnosable failure if command receipt growth exceeds the budget. Setup has a 45-minute deadline and the full run a 60-minute deadline, checked between synchronous calls; a single blocking call cannot be preempted.

Retain `provenance.json`, `samples.jsonl`, `report.json` or `failure.json`, compile/run logs, and the fixture directory. Provenance records selected **compile-time source hashes**, executable SHA-256, architecture, OS family and debug/release status. It is deliberately not described as a complete reproducible-build attestation. A threshold miss writes a report and exits nonzero. A correctness, resource or setup failure writes available partial metrics and exits nonzero. Record failed runs as failures; do not delete or substitute their samples.

## 30 September unchanged APFS retry

The debug fixture ran on an ownership-enabled APFS sparse image backed by the external volume after validating private modes and free space. It failed the unchanged 45-minute setup deadline at 9,918 native activity events and 3,793,883,136 bytes across database files. No timed metric completed, so this establishes setup cost, not a project-open, search or Git latency result. No native build/test, other benchmark or provider inference ran concurrently; installed-app recovery and folder-open inspection occurred during setup. The owned image was normally detached and preserved. [Failure receipt](core-beta-20260930/mixed-performance-apfs-failure.json), [execution and cleanup](core-beta-20260930/mixed-performance-apfs-execution.json).
