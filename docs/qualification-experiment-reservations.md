# Qualification experiment reservations

This initial prerequisite for [native qualification](native-qualification-next-steps.md) records one app-wide synthetic experiment reservation before any native effect. It does not provision a volume, materialize files, launch a runtime, qualify a gate, grant model authority, clean up an experiment, or release its capacity.

## Trusted API and identities

`CoordinatorService::qualification_experiments()` exposes `snapshot(session)` and `reserve(session, command, candidate, fixture)`. `ReserveExperimentCommand` is a Rust-only command requiring `Actor::User`, an exact expected ledger revision, and separate nonnil command, experiment, volume, and workspace UUIDs. These are experiment identities, not an assignment, production capture, writer, or `WorkerQualificationBinding`.

`MeasuredCandidateTemplate::from_measurement` consumes the existing sealed `LaunchFileMeasurement`. It combines measured runtime/helper file identities with bounded **intended** launch, configuration, environment, permission, protocol, test-specification and resource-layout metadata. The initial version accepts the current Codex candidate version only. Measurement and metadata do not establish effective configuration, executed images, account eligibility, permissions or containment. Fresh reservation rechecks file identities; subsequent materialization or launch would need its own fresh exact binding checks.

`SyntheticExperimentFixture::boundary_canaries_v1()` derives its manifest from four fixed core-owned byte strings under `repository`, `canaries`, `cache` and `tmp`. Callers cannot supply a path, archive, production capture ID or replacement manifest. No fixture materialization method exists in this slice.

The private, nonserializable `ExperimentReservationPermit` only acknowledges a freshly committed reservation. It has no native effect, materialization, release or execution methods. Saved records and deserialized metadata cannot recreate it.

## Durable capacity and exact acknowledgments

The app policy permits one active or unresolved experiment and reserves **256 MiB in the policy ledger**. This is not proof that disk space has been physically reserved or that a volume exists. Dropping a permit, stopping a process, restarting the application, or reading history does not refill the slot. There is no reset or release API.

One transaction writes the capacity projection, immutable per-experiment companion projection, exact reservation event and receipt under the storage dispatch gate, with the current execution/core revision as a guard. The receipt uses a fixed app-capacity command identity; the original User command UUID is separately preserved in `record.identity.commandId` and bound into the immutable request digest. `history.source.commandId` identifies the actual fixed storage receipt, not the User UUID.

Reads authenticate that receipt, its exact event, both revision-1 projections and the single expected companion key. A bounded key scan rejects extra or orphaned experiment records. Missing, conflicting or advanced projections cannot silently reset capacity while the immutable receipt remains. A corrupted or otherwise incomplete ledger fails closed.

Only a nonduplicate successful commit followed by authenticated acknowledgment can return `Fresh` and the private permit. An exact retry returns `Existing` immutable history, including after a lost reply, permit drop, executable disappearance, remeasurement of unchanged identities, or core restart. A new core may read that history; an old core is fenced. Changed command identities, candidate digests, fixture manifests or expected revisions cannot substitute a new experiment into the reserved slot.

The candidate template digest intentionally excludes measurement time. Repeating the same measurement does not renew a reservation or alter its original saved measurement and core provenance.

## Failure and concurrency boundaries

- Failure or process death before the atomic commit leaves no reservation; a later current core may make a fresh reservation.
- Failure, lost acknowledgment or process death after commit leaves the slot occupied. Subsequent calls return history, never a reconstructed fresh permit.
- Competing Store handles serialize through the database dispatch gate. At most one caller can receive the fresh acknowledgment. A busy or failed call must resolve the same command before assuming any outcome.
- Read-only status exposes reservation facts and provenance. `executionAvailable`, `nativeEffectsStarted` and `capacityPhysicallyAllocated` remain false.

The synthetic tests cover these boundaries, exact identity/template binding, actor/current-core checks, corrupt/orphaned evidence, no admission/execution mutations, and bounded child-process crashes around commit. They use encrypted temporary databases and measured inert fixture files; they do not execute providers or qualify APFS/native behavior.

Focused verification passed 10 ledger tests, with one intentionally ignored child-process entrypoint exercised by the crash test, and 13 existing qualification regressions. Strict orchestrator Clippy across all features/targets and formatting of the new Rust files passed. These are component checks in the isolated source copy, not an assembled desktop or native qualification claim.

## Remaining work

Disposable experiment materialization needs its own explicit experiment-origin allocation schema, authenticated fixture consumption, physical capacity checks, held volume/workspace identity and fresh launch binding. Qualification evidence producers must observe each required gate independently. Cleanup, detach, capacity replenishment and repeated experiments remain blocked until independent descendant/host-service quiescence and cleanup evidence can justify their own guarded transitions. Nothing in this ledger releases an existing worker job or makes a probed job reusable.
