# Immutable worker artifact publication

This Rust-only service publishes authenticated encrypted working-file data from the original held workspace scope. It supplies no check result, native/model execution permission, baseline selection, integration approval, adoption, writer release or quiescence proof. No renderer endpoint is installed.

## Trusted request and access

`CoordinatorService::worker_artifacts()` exposes `owner(session, command, workspace, blobs, options)`, authenticated `status`/`receipt`/`record`/`list` reads and an authenticated archive `open`. Every Store-backed read requires the current `CoreSession` and rechecks it before returning. `open` rechecks the core after blob IO. Lists replace one descending page of at most 16 versions.

`WorkerArtifactCommand` contains the logical command ID, job ID, exact original `ObservationCommand`, expected artifact revision and expected lifecycle revision. It accepts no path, bytes, caller observation hash or actor. The service derives project, team, approved-plan and assignment generation from an authenticated completed workspace job, and verifies exact original capture/allocation/volume/root identity through the sealed `WorkspaceObservationAccess`. It only accepts worker workspaces. Historical job provenance does not restore the original execution owner.

For dependent output, authenticated [first-use consumption](artifact-consumption.md) separates the job’s original common capture lineage from the actual artifact-derived initial repository tree. Observation and output capture decode that exact immutable input archive, and B’s publication includes the original consumption pin. Publication and history authenticate that original proof without choosing a newer artifact. Current selected-version eligibility is a separate requirement at worker admission, check-request and integration-candidate boundaries; recording output data does not restore it.

The owner borrows that exact original held access and Store. It is neither cloneable nor deserializable. The command derives a deterministic artifact ID and lifecycle operation ID. A private nonce distinguishes competing live constructors; only the original committed reservation payload can continue. Reconstructing the same logical command acknowledges committed history or reports interrupted staging; it cannot begin another lifecycle claim or reobserve source.

## Durable and retained states

The constructor is inert. `progress()` reports `NotStarted` until the first journal acknowledgment, with separate pending-persistence, committed-record and possible-lifecycle-claim facts. A pre-intent validation failure does not claim a durable reservation or lifecycle fence.

The original owner advances through:

1. **Reserved:** authenticate the exact job, allocation and saved observation; atomically reserve the command and pending-index slot before lifecycle or source/archive IO. Metadata-only native preflight may run before this journal. It cannot mutate a volume or read working-file content.
2. **Reading:** acquire and start the existing read-only `ObserveWorkspace` permit, then journal exact original projection guards. All overlapping unreleased writers and mutation uncertainty remain excluded.
3. **Captured, in memory:** authenticate the original baseline archive and saved observation. A fresh opaque output-specific observation must equal the entire authenticated saved tree. Capture retains the exact first-pass working bytes and compares all observations under the same fence. Source-stage failure is terminal for this command.
4. **ManifestStaged:** persist immutable format, size, snapshot/capture/archive/tree digests and encrypted chunk references before publishing any chunk.
5. **Committed:** authenticate the published archive, then atomically record the artifact and advance its workspace head under unchanged original guards.
6. **Settled:** acknowledge the exact read-only lifecycle settlement and remove its pending slot. This settles only an observation fence; it does not release any writer or prove native descendant quiescence.

An uncertain lifecycle Intent or Started acknowledgment is deliberately conservative: the original owner becomes interrupted and keeps the known reservation/operation identity. No lifecycle permit is reconstructed or retried. A later constructor cannot retry that operation even when its journal still says Reserved.

After a successfully retained lifecycle start, persistence errors retain the exact pending journal payload, owner nonce, permit and any captured bytes. Explicit same-owner retries acknowledge the exact immutable receipt or commit that payload under the original guards. Source bytes are never recaptured. Blob publication retries use only those retained bytes and the staged chunk list. Known scope, integrity or cancellation failure interrupts the owner. A committed artifact remains historical evidence if later lifecycle/index acknowledgment fails; only the same retained claim can finish that read-only settlement.

If staging is lost, an Intent or incomplete manifest remains unresolved. Even complete encrypted chunks without the final artifact receipt do not become a committed artifact or a recoverable live owner. Restart offers authenticated history only. A fresh capture requires a new explicit command and separate resolution of the old read-only lifecycle fence.

Dropping an owner drops its buffers, borrows and advisory descriptor only. It does not mutate source, settle a durable claim, delete orphan chunks, refill capacity, release writers, mount, detach or recreate ownership.

## Bounds, byte policy and cancellation

There are at most 64 committed versions per workspace and 16 unresolved publication commands app-wide. Exhaustion fails explicitly. Interrupted commands remain counted; this slice provides no eviction or disposal command. Journal states have a fixed five-receipt sequence, inline metadata is capped at 64 KiB, and history reads verify only bounded original receipts/pages. Mutable heads and pending indexes are checked against their exact original atomic events and later event cursors; orphan or rolled-back projections cannot revive an old state.

The private chunk codec is shared with project-baseline capture: unchanged snapshot encoding, 8 MiB content-addressed encrypted chunks, full digest/length verification and whole-entry known-credential-pattern screening. Screening rejects; it does not redact, omit or rewrite bytes. It is not a guarantee that all secrets can be recognized. Existing project-baseline selection and capture behavior are unchanged.

The output producer's current 50,000-path, 32 MiB/file and 256 MiB working-tree caps remain. The preliminary output observation applies the same packed-object and noncanonical/redirected-metadata rejection before any Git ODB reads. Ordinary `observe_edited_tree` compatibility is unchanged. Archive and observation cancellation checks share `VolumeCancellation`; the new archive decoder checks between 64 KiB chunks. Cancellation cannot interrupt an in-progress syscall, libgit2 call or individual bounded screen.

Saved status is historical: it cannot report a live owner. A nonterminal saved record needs the original owner or explicit reconciliation, and is never an execution/relaunch capability. No disk capacity allocation, provider call, check process or native APFS experiment is performed by publication.

## Verification status

The isolated component verification passed 17 artifact tests, 104 workspace tests (two existing ignored fixtures), 40 archive/observation tests, 25 lifecycle tests, 19 workspace-job tests and one compile-fail documentation test. Strict affected-crate Clippy and workspace formatting passed. These are component results, not a new assembled or native qualification report.

Focused cases cover exact bytes, lost manifest/final acknowledgments, failed blob writes with exact retained-byte retry, early lifecycle acknowledgment failure, duplicate/competing owner refusal, retained pending capacity, stale/wrong scope, source drift, screening, current-core restart history, strict preliminary metadata rejection, cancellation, truthful progress and preserved-receipt rollback/orphans. They use real Store/blob/local-Git data with a synthetic held mount; no real APFS, Keychain or provider is invoked. The preserved initial focused run exposed struct-order versus saved-JSON-order request hashing; canonical request hashing corrected that failure before the passing run.

Related: [worker-output producer](worker-output-capture.md), [workspace recovery](workspace-recovery-plan.md), [project-approved checks](project-check-catalog.md).
