# Required integration-check selection in the desktop

The candidate panel lets the User choose the full ordered required-check list for one exact saved clean candidate. This saves check requirements. It does not run checks, certify their results, grant runtime qualification, approve Apply, or restore an execution owner.

## Explicit user flow

1. Choose an exact candidate; the panel does not choose one automatically.
2. Load its current approved check choices. The returned view binds the original candidate request, current project/team scope, approved catalog, and latest saved required-list head. Choices may change afterward; saving rechecks them.
3. Add between one and 32 approved Integration definitions. Reorder or remove choices explicitly. The complete ordered definitions, approval provenance, catalog/definition hashes and authorization generations remain inspectable.
4. Save the required order. Keep the original command, exact request and selected definitions until its outcome is known. The required-list revision is distinct from the original team-selection revision.
5. Inspect current logical eligibility explicitly. A historical receipt remains historical after supersession, catalog disablement or plan Stop. A successful inspection describes the exact inputs at that read; execution is still unavailable in this panel.

No data is fetched on mount. Project navigation clears the new-choice draft while retaining the original pending operation and read, labelled with their originating project. Remounting with the same API object retains these local identities. After app restart, a fresh explicit context read discovers the latest authenticated saved head; this slice has no historical command-list API. Exact older receipt recovery requires its original known request.

## Native operation ownership and recovery

The five endpoints are `read_integration_check_selection_context`, `select_required_integration_checks`, `get_integration_check_selection_lookup`, `inspect_integration_check_selection`, and `get_integration_check_selection_read_status`. Each receives one exact `request`. Read status receives a tagged `{kind, request}` with the full original read payload. No renderer destination path, check-result constructor, provider action, execution call or cancellation endpoint is accepted.

The synchronous core save is atomic and cannot be cancelled by this caller. The blocking worker retains its actual read permit, session, service, blob store and cloned application lock even if the waiting IPC future is dropped. Shutdown and entry use the same short status lock: shutdown prevents entry when it precedes it; an already entered atomic operation may finish. No Store call runs while the status lock is held. Completion and panic release the worker guards only when the actual worker ends.

One mutation and one complete read are cached. One ordinary read/selection worker and one independent historical lookup lane are bounded separately. Lookup compares the exact sampled local operation, including the absence of one, before updating it. A lookup begun before a retry cannot mark that newer attempt absent or complete. A missing receipt cannot erase an already saved receipt.

Read identities are never reused for fresh sampling. Up to 64 completed read identities remain as exact tombstones after the result cache is replaced. Their status is `retired`, revision 3, terminal, and has no result. This recovers the fact that the original read finished, without inventing lost history or eligibility. An unknown ID remains absent; a changed payload under a known ID is rejected. Exhausting this bounded history refuses another read instead of forgetting identities.

The renderer has separate bounded primary/retry recovery lanes. Valid current terminal evidence retires both local waits; late original or recovery handlers cannot regress another request or clear its busy state. Absent status never proves a still-pending call ended. Save retirement also requires a native status revision covering the current retry. The first receipt must contain the full ordered definitions captured at Save; later receipts must retain the same immutable record and binding. A new read ID always requires explicit user action.

## Data bounds and evidence

Requests are capped at 32 KiB and replies at 2 MiB using counted serialization. All JSON numeric fields must be nonnegative safe integers; opaque strings are not interpreted as numbers. The domain retains the core limits: 1–32 unique checks from one catalog revision, full ordered definitions, one immutable candidate, and bounded catalog metadata. DTO validation requires explicit nullable fields and rejects unknown fields, malformed bindings, mismatched request identities and invented execution availability.

The original core supersession and revocation fixtures are copied without rewriting:

- Supersession SHA-256 `96e567460b821561016fa9841a982d93d400e13394a1f82d63da13cca3581d12`.
- Revocation SHA-256 `09c8b703e3d49e9374815211720448cb01ba208d4ce484a40eee3ab3a4461af3`.

Both actual producer tests passed in CORE's original 19-pass/1-failure suite. CORE later recorded 119 distinct passing cases and strict/fmt success; the original live-check interruption remains unexplained and preserved in its report. These wire outputs are evidence only for their two original producers. The desktop exporter separately labels native DTO mapping of those originals and a new actual encrypted-service/broker journey using synthetic volume mounts. Controller timing and corrupted-response cases are synthetic and do not supply producer evidence.

The desktop native phase has 38 distinct passing cases: 15 new cases on the final source and 23 unchanged candidate regressions carried from the first attempt. The first attempt passed all 38 tests and then stopped on one enum-size Clippy diagnostic. Boxing the context request preserves serialization; the repeated 15-case group, strict Clippy and whole-copy formatting passed. Both actual Rust output files are retained, with identical original-core mapping and provenance and different IDs for each fresh encrypted journey. The frontend fixture is copied unchanged from the final producer (SHA-256 `0bd62b1f527768159cb21c4a9ce8bcd8d3621769aa8e24331e6a667dd1f8c49e`). All 68 frontend cases in six suites passed against those actual bytes. TypeScript initially rejected two test-fixture annotations (JSON array versus the exact artifact tuple, and a widened candidate-revision number). Exactly two erased type assertions corrected those fixture boundaries; a TypeScript-only retry passed. Runtime source, assertions and fixture bytes were unchanged, so the 68 passing tests were carried without repetition. The final handoff retains both original failed stages and every source-phase distinction. No live native qualification or model execution is claimed.
