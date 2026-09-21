# Encrypted backend performance

Measured 18 September 2026 on one Apple M4, 24 GiB RAM, macOS 26.6.2; optimized ARM64 release build with Rust 1.98.1.

## Result and implementation

The first complete 10,000-event run missed the broad-search target: p95 **375.205 ms**, against 300 ms. The query carried full payloads through ranking and limiting. Search now materializes only event identities and BM25 scores before retrieving the selected payloads. The exact project/kind filters still precede the limit, and the final query preserves score and descending-sequence order. This requires no schema change. It still scans and ranks matching events.

A read-only diagnostic on the original saved database found identical full rows for the old and revised queries. Changing join order or using the rank column did not improve that query; those alternatives were discarded. Three new deterministic regression tests compare both public search APIs with the original SQL across relevance, ties, projects, kinds, Unicode, literal terms and bounded limits. **22 affected Rust tests**, formatting and strict storage checks passed.

## Before and after

| Backend operation | Original p95 | Revised p95 | Comparison target |
| --- | ---: | ---: | ---: |
| Reopen encrypted store, hydrate and serialize | 39.022 ms | 28.440 ms | 2000 ms |
| Warm snapshot and serialization | 46.165 ms | 29.483 ms | 2000 ms |
| Broad scoped FTS search | 375.205 ms | 15.567 ms | 300 ms |
| Single-result scoped FTS search | 0.322 ms | 0.497 ms | 300 ms |
| Absent-term scoped FTS search | 0.246 ms | 0.409 ms | 300 ms |
| Simulation context retrieval, compilation and serialization | 54.710 ms | 55.276 ms | 5000 ms |

Each metric has **five warmups followed by 100 measured samples**. The reported p95 is the nearest-rank 95th percentile. Thresholds, sample counts, queries and limits were unchanged. Both full workloads retained complete correct results and unchanged logical evidence/authority. The original failure is retained alongside the successful comparison in the [component evidence](verification/backend-performance-component-20260918.json), including all full-workload raw samples, environment, source hashes, query plans and check logs.

The comparison isolates a substantial search improvement. Differences in the other timings are observations from separate runs, not claimed improvements.

## Workload and timing boundaries

[The example](../crates/orchestrator/examples/performance_harness.rs) creates a fresh encrypted fixture through public service commands: one project, one proposed/confirmed demo plan and 9,997 supervisor restarts. All 10,000 project events are explicitly simulated; no private projection is constructed or injected. This is a homogeneous history, not representative provider traffic.

Seeding took 191.98 seconds in the original run and 148.57 seconds in the comparison. These costs are recorded separately and excluded from read timings. Setup uses normal durable commits and grows quadratically because simulation mutations hydrate prior history.

- Project loading includes `Store::open`, persisted snapshot hydration and JSON serialization. Repeated connections use warm OS caches and exclude application startup, lock ownership, Keychain, IPC and rendering.
- Search calls the same scoped backend as desktop project search, including result serialization. Broad, rare and absent queries return 100, 1 and 0 original events respectively.
- Context calls the persisted simulation preview backend with a 128 KiB provider-input budget. All 9,999 team events are accounted for: 292 included and 9707 explicitly omitted. Exact source content, bindings, bytes and hash are checked; delivery remains `notDelivered`. The full serialized manifest is larger than the separately bounded provider input.
- Correctness validation, logging and connection destruction are outside the timed boundary. Every sample result must match the validated original bytes. Final replay and execution/admission fingerprints must remain unchanged.

## Reproduce

From the repository root, choose a new output path:

```sh
CARGO_TARGET_DIR=/tmp/codeswitchos-target CARGO_INCREMENTAL=0 MACOSX_DEPLOYMENT_TARGET=14.0 \
  cargo run --locked --release --target aarch64-apple-darwin \
  -p codeswitch-orchestrator --example performance_harness -- \
  --output /tmp/codeswitchos-performance-new-run --events 10000 --iterations 100
```

The directory must not already exist. The harness creates only disposable simulation data with its documented public fixture key; it does not open application data or Keychain. Use 128 events and 20 iterations for a short smoke run. Full validation requires the 10,000-event workload. Raw JSONL samples and the summary remain in the output directory; failures retain available observations and exit nonzero. Setup/total deadlines are checked between synchronous calls, so one blocking call cannot be preempted.

The [rebuilt debug app](verification/backend-performance-main-build-20260918.json) includes this fix. TypeScript/Vite, native packaging and 28 package inspections passed with unchanged build inputs. The packaged runner matches previously tested bytes; no GUI or provider journey was run.

## Remaining product gates

These backend timings do **not** close packaged project-open, recovery-UI or production context-delivery performance gates. Native startup, representative histories, hierarchy memory, supervisor overhead, workspace provisioning and Xcode workloads remain unmeasured. There is no new live-provider, runtime-containment, signing or distribution qualification. The first real supervisor/worker journey and full beta remain incomplete.
