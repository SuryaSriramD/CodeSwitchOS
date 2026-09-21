# Experiment workspace effect journal

This core-only slice extends the [experiment reservation ledger](qualification-experiment-reservations.md). It records allocation/preparation attempts for the separate synthetic experiment subject. It does not write production `WorkspaceKind`, capture, allocation, writer or admission records. The separate [Rust-only native backend](qualification-native-workspace-backend.md) connects dedicated key enrollment and retained physical preparation to this journal. There is no renderer start command, provider launch, cleanup, detach or capacity-release implementation.

## Original owner

`ExperimentWorkspaceService::begin(session, fresh_permit, backend)` consumes the nonclone fresh reservation permit and returns the original `ExperimentWorkspaceOwner`. Construction is infallible and performs no storage or native IO, so a transient storage error cannot destroy the only permit before the first intent. The owner retains the exact Store reference, originating core, original authenticated reservation and trusted backend. The permit is nonserializable and cannot cross Store instances, even when another Store opens the same database.

Each `advance()` is explicit and performs one journal transition or one backend call. The normal sequence is:

1. Commit `Intent`, binding experiment/volume/workspace IDs, originating core, reservation/candidate/fixture digests and the policy capacity.
2. Commit `AllocationStarted` before invoking allocation.
3. Invoke allocation once and retain its handle before committing `AllocationObserved`.
4. Commit `PreparationStarted` before invoking preparation.
5. Invoke preparation once and retain both handles before committing `PreparedEvidence`.

The observations are trusted-backend reports with bounded digests. `PreparedEvidence` does not mean qualified native execution or physical disk reservation. Preparation must report the exact sealed fixture manifest digest. Backend errors, panics or invalid observations become `ReconciliationRequired`; the attempted callback is never repeated.

## Fencing and cancellation

The current core and exact original reservation are revalidated under the database dispatch gate before every effect. The gate remains held through the bounded backend callback so a competing core cannot slip between validation and invocation. There is no SQLite transaction during backend IO. Backends must be nonreentrant and must not call Store/core services during a callback. After the response, publication reacquires the gate and rechecks authority and the exact receipt chain; a new core may fence publication, but cannot make the old callback repeat.

The owner and backend share the existing clonable `VolumeCancellation`. Explicit Stop reaches queued stages and an active callback without a Store lock, polling thread or later cancellation-token bridge. A future adapter can pass the same token into `VolumeOperationOptions`. Stop before any Started record produces `StoppedBeforeEffects`; after a Started record it retains `ReconciliationRequired`, including when a response contains useful observations. Neither state releases the reservation or proves descendant quiescence.

Dropping the owner requests Stop. Backend and held-resource Drop implementations must not detach, delete, release capacity or infer completed native cleanup. The journal cannot force cooperative cancellation or prove that external descendants stopped; that remains a separate native qualification and recovery dependency.

## Persistence and history

The public `record()` exposes only the last authenticated committed acknowledgment. An immutable pending record, exact command identity and owned resources remain in memory across operational storage/acknowledgment errors. Explicit retries first authenticate or commit that exact record. They do not repeat an invoked allocation/preparation callback or mint another owner. Once the pending acknowledgment resolves, the same original owner can proceed to the next stage. Explicit cancellation and authority/integrity failures remain stopped.

The journal has at most eight revisions. Reads authenticate the complete bounded original command/event receipt chain, its allowed monotonic transitions and the current projection. They also reject any preserved later receipt hidden by an older projection, and any orphan receipt when the projection is absent. No idle status read writes an event.

`snapshot(session, experiment_id)` returns authenticated historical evidence under the current core. A restart, saved `PreparedEvidence`, lost owner, stopped process or changed boot does not reconstruct a permit, backend, mount or prepared handle. An old core cannot publish retained late responses; those resources remain with its original owner until explicitly dropped. Capacity remains occupied.

## Remaining transitions and verification scope

The native backend retains the independent fixed-fixture result separately from production snapshots and binds it to the exact experiment/mount/physical identities. Its interfaces integrate dedicated experiment key enrollment, app-owned physical allocation/mount identity, bounded native helper options and original held-resource ownership. Actual native qualification and the application-owned invocation remain separate; a production capture or assignment ID is never a substitute.

Independent quiescence, cleanup/detach, capacity replenishment, native capability experiments and production enrollment remain unimplemented here. The 256 MiB value remains a policy reservation, not allocated disk bytes. Synthetic backend tests cannot qualify APFS, a provider, account, sandbox, descendant lifecycle or model execution.

Tests exercise ordered intents, exact lost-ACK recovery, operational retry before intent, explicit shared Stop, both backend panic paths, changed core/Store binding, blocked competing core mutation, immutable receipt/projection corruption and retained resources. Final focused verification passed 12 journal tests and 13 ledger/read-broker regressions, with one ignored crash-child entrypoint exercised by its parent test. Strict orchestrator Clippy across all features/targets and formatting passed. These are isolated component results; broader desktop/native evidence belongs to separate integration reports.
