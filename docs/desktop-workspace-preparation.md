# Desktop workspace preparation

This increment connects approved assignments and authenticated captures to fresh managed-workspace preparation. It includes a durable job journal, a scoped background owner, general Stop controls and a native desktop view. Provider launch and edited-workspace recovery remain separate gates.

## Durable job and baseline

The [core service](../crates/orchestrator/src/workspace_jobs.rs) accepts a typed request containing the command ID, production selection, exact approved plan revision/hash, assignment/generation, capture-selection revision and initial job revision. The application supplies its private storage root. Renderer input cannot supply paths, keys, actors, generated resource identities or qualified profiles.

Creation commits the request digest, stable job/resource identities, originating core, assignment and captured baseline before native effects. Each approved team/plan hash pins one common capture lineage for both workers. A later capture selection cannot silently change that lineage. The Rust-only [first-use dependency path](artifact-consumption.md) adds `create_with_dependency` and `with_dependency_owner`: B’s initial repository uses one explicitly selected A artifact/version while its job retains the original common capture. Ordinary creation rejects a dependent assignment without that exact consumption path; a desktop adapter must keep the original callback alive through the existing worker queue and confirmation. One job is allowed per team/assignment generation; a different command ID cannot fork another workspace for that generation. The current bounded index retains at most 64 jobs; retirement/history pagination remains future work.

Stages are archive authentication → encrypted storage → mount → independent repository → verified allocation → prepared scope. The job records each child command and its expected revision before invoking it. It also fixes the original outer lifecycle ID and requires that operation to settle before advancing. Child success with an uncertain outer fence remains blocked. Creation and stage receipts are checked when loading records; changed targets, capacity, IDs or command data cannot become a helper request.

The native storage profile currently uses a **4 GiB encrypted sparse image per worker**. That is capacity, not immediate disk allocation. The UI discloses it before preparation. Repository/toolchain capacity and production performance remain unqualified; configurable sizing belongs to the remaining product work.

Archive authentication uses recorded encrypted bytes without rereading the source checkout. Current plan/core/capture guards run at stage transitions and before/after key/backend observations. A changed plan or core during a blocked key read prevents the subsequent create/unlock call. These checks do not establish OS process containment or prove that an already dispatched native effect stopped.

## Scoped ownership

The [desktop executor](../apps/desktop/src-tauri/src/workspace_executor.rs) briefly clones the same service/session/blob owners and duplicates the already-held application-lock file descriptor. Native work runs on a persistent background thread without the desktop runtime or status mutex held through IO.

Inside that thread, the core owns nested values:

```text
application lock + coordinator/session/blob owners
  → authenticated captured snapshot
  → live mounted volume
  → prepared independent repository
  → borrowed managed execution binding
  → one trusted, freshly admitted task
```

The registry stores bounded metadata, atomics and a one-task channel. It does not store borrowed workspace handles or deserialize execution authority. A trusted Rust callback can construct an admitted turn inside the live scope. Its cancellation flag can be passed to `ApprovalRegistry::drive_with_cancellation`; the renderer cannot supply that callback, native command or profile. The desktop dispatch adapter now queues the approved request producer and retained-frame confirmation driver in this scope. Its trusted per-job configuration registry starts empty and accepts no renderer enrollment. Independently qualified enrollment is still required before this route can run a real provider.

Prepared metadata always has `executionEligible=false`. Only the live owner can supply the borrow for fresh admission. General cancellation is independent of pending tool requests. It latches both helper and turn controls, rejects new tasks, and checks again after waits and before task execution. The approval owner drains bounded observations and preserves exact late receipts; cancellation does not release an uncertain writer or certify effects.

Stop accepts an older observed control revision for the same immutable live job, so a phase transition cannot prevent stopping; future revisions are rejected. Command IDs remain exact and conflicting reuse fails. Failed task sends cancel the corresponding queued transition without overwriting newer states or claiming that an unwinding owner ended. Rejected callbacks are destroyed outside the status mutex.

## Desktop behavior

[Managed workspaces](../apps/desktop/src/ManagedWorkspaces.tsx) reads the approved plan, capture and job status. An explicit Prepare action starts a job; opening or polling the view starts no helper or inference. The view shows recorded identities, preparation stage, owner status and recovery limitations.

Preparation replies and per-job Stop replies are independent: one blocked request cannot disable stopping another owner. Exact pending intents survive navigation and lost IPC replies. A poll started before a mutation reply cannot erase the newly acknowledged owner. Failed status reads display uncertainty while retaining Stop for previously known job IDs. Historical metadata cannot restore positive execution authority.

Native commands are `get_workspace_preparations`, `prepare_assignment_workspace` and `cancel_workspace_preparation`; shared TypeScript DTOs contain intent/status only. Browser preview exposes no native preparation fallback.

## Restart and unfinished recovery

After restart, opening the view restores bounded metadata only. It does not create or attach an image, authenticate an archive, restart a provider, repeat uncertain input or recreate a prepared handle. Explicit retries of the original creation request return the same durable job. A lost owner after preparation requires reconciliation; a saved `Prepared` value cannot resume execution. An untouched current-core Pending job can be explicitly started even if status polling discovered its metadata first.

Panics and errors retain original identities and mark reconciliation where the current core can commit that fact. A replacement core displays old jobs as requiring reconciliation without changing their historical authority. Ordinary drop closes handles and never detaches the mounted volume. `OwnerEnded` describes ownership only; guarded detach, remount proof and edited-workspace activation remain pending.

The separate [durable observation service](../crates/orchestrator/src/workspace_observation.rs) records immutable encrypted edited-tree facts under a read-only lifecycle fence. It cannot release prior mutating uncertainty or restore a writer. Original boot/mutation provenance is also implemented, but a changed boot ID supplies evidence only. Independent quiescence and guarded release still require native qualification.

An explicit `ManagedVolume::inspection_handle` now opens the held identity of a previously prepared repository after its original execution handle has ended. The sealed `WorkspaceObservationAccess` interface lets the observation service use either that read-only handle or a live execution handle. It authenticates the actual initial baseline while preserving legitimate staged, unstaged and untracked changes. For a dependent repository, that baseline is the immutable consumed artifact, with the original common capture retained separately as lineage. It never calls pristine reopen, resets files or creates execution authority. Current core, exact registered physical scope, writer/lifecycle exclusion and storage/mount/repository revision guards still apply. A changed remount scope remains unavailable pending separate reconciliation.

The [native worker bridge](native-worker-setup.md) can shorten an existing execution borrow for two-phase native setup and exact-frame confirmation. The production request producer, desktop queue and confirmation UI now use that bridge. [Saved worker history](worker-history-recovery.md) is available through a separate read-only reader and startup audit. Independently qualified enrollment and the complete packaged queue-to-provider/restart journey remain pending.

## Verification boundary

Core fixtures use real SQLCipher, encrypted blobs and Git repositories with synthetic key/mount backends. They cover pinned captures, exact identities, tampered projections, no source recapture, owner exclusion, uncertain create without replay, changed authority during key access, cancellation and panic cleanup. Desktop fixtures cover app-lock retention, blocked operations with responsive status, duplicate/restore races, exact Stop, queue failure and metadata-only restart. Frontend fixtures cover native-only gating, exact requests, navigation, mismatched receipts, delayed replies, stale polls and status uncertainty.

These fixtures do not prove packaged Keychain/APFS interaction, qualified native containment, a real provider turn, writable edited recovery, safe detach, coordinated backup or the full application crash gate. See the [assembled report](verification/workspace-owner-integration-20260916.json) and [implementation status](../Progress.md#current-completion-baseline) for final commands, source hashes and evidence limits.
