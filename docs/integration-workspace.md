# Original integration repository preparation

This Rust-only service prepares an independent repository from an authenticated clean integration candidate, using an original held encrypted `ManagedVolume`. It performs no volume allocation/unlock, provider/check execution, live source read, baseline selection, review, adoption or apply. Candidate publication does not imply consent to prepare: `begin_integration_workspace` is a separate trusted Rust user action. No renderer or supervisor endpoint is added.

## Exact input and original owner

`BeginIntegrationWorkspace` pins a candidate ID/revision1/merge digest, the exact original project/team/selection generation, and expected current project/team revisions. Private candidate helpers authenticate the saved clean record/index and original common capture, approved plan, ordered artifact pins, assignment generations, completed jobs and publication receipts. Fresh project/team revisions are expectations of this preparation, not replacements for frozen provenance. Changed plans/assignments/selections fail. For the supported A→B plan, current eligibility includes the authenticated first-use consumption receipt and B publication’s matching pin; the candidate must include exactly the A artifact/version that B consumed. Withdrawal, invalidation or a mismatched producer version blocks fresh preparation even when historical candidate data still reopens. The plan DAG is insufficient. The original common capture remains merge lineage, separately from B’s consumed initial-tree identity; no current source tree is reread.

`IntegrationWorkspaceOwner` borrows its original same-Store `ManagedVolume` and encrypted BlobStore, retains the actual caller app-lock Arc, one core session, one cancellation token/deadline, exact pending records, sealed `AuthenticatedIntegrationCandidate` and materializer. The Arc retains lifetime, not independently authenticated permission. There is no path-to-owner, Clone, Deserialize, history-to-owner or allocation conversion.

The owner reserves before encrypted archive reads. It reopens the candidate using the existing authenticated archive decoder/merge and byte-for-byte frozen record check, wrapping that historical read with **current** eligibility checks before and after. It then calls the existing `RetainedMergedSnapshotMaterializer` with that same retained `SnapshotMerge`. No captured Snapshot/source HEAD is invented. Exact regular bytes, executable modes and deletions are preserved; included source-untracked files become tracked in the new independent baseline. Independent Git objects/index/refs and merge manifest use no CLI, hooks, filters, source links or ambient Git configuration.

## Journal, uncertainty and retry

One deterministic destination UUID (project+candidate) and original command/nonce bind one preparation per candidate. The existing64-candidate/project initial cap also bounds these preparation bindings. Five immutable records are allowed:

1. Intent: exact new User/core command, candidate/source receipts and physical scopes, original destination enrollment/mount, policy and deterministic lifecycle ID.
2. SourceAuthenticated: exact original encrypted inputs rederived and retained.
3. PreparationEntering: original one-shot attempt reserved before lifecycle admission and destination mutation.
4. PreparedEvidence: exact verified merged-materialization observation, committed inside the original lifecycle callback.
5. Prepared: exact original lifecycle settlement receipt, ordered strictly between records4 and5.

Before every fresh transition and the physical effect, the owner also authenticates its own current journal and companion binding against the exact retained acknowledged record. A missing head, preserved later receipt or intact older head cannot defer rejection until after filesystem writes. Exact saved acknowledgments are checked separately before these fresh-effect guards.

Readers authenticate all five or fewer immutable command/event receipts, the companion binding, original candidate/source receipts, monotone phases, fixed observation and exact settlement provenance. Missing/older projections, preserved later/orphan receipts, changed payload and extra records fail closed. Historical reads require current core and the originating registered project; they do not require the old plan to remain eligible and never recreate resources.

Only the retained original owner may retry exact SQL transitions before effects or the final acknowledgment after authenticated lifecycle settlement. Saved acknowledgment is checked first; a genuinely absent commit still needs original current guards, remaining deadline and uncancelled token. Early lifecycle Intent/Started uncertainty consumes the effect attempt. Materializer failure, record4 acknowledgment uncertainty or settlement failure retains partial/full output and original handles for reconciliation; it never obtains another permit, reruns mutation or infers settlement from files. Record5 acknowledgment can be recovered after Stop, but Stop prevents exposing prepared input.

A new owner with the exact prior command can return history only. A changed command/payload/destination cannot create another preparation for the same candidate. Drop closes descriptors/references and ends its watchdog wait; it never deletes output, detaches, settles uncertainty, replenishes capacity, retries or acquires cleanup authority. Retain a failed owner if later reconciliation needs its original handles.

## Physical isolation and responsiveness

The existing Prepare lifecycle admission conservatively excludes all unreleased writers for a new unallocated destination. The destination is the anchored exclusive `integration-{UUID}` child of the original held parent. The new repository must be disjoint from both authenticated source roots by containment and physical identity. A shared volume/common mount ancestor is allowed; no distinct-volume requirement is introduced. Source paths are never reread to establish new authority. Existing original parent/mount/enrollment checks and anchored no-follow writes remain authoritative.

The Store dispatch gate is retained from exact current authority checks through the bounded filesystem-only materializer call and verification, preventing a new core or plan mutation between checks and effects. No Store/native helper callback occurs inside that call. The gate is released before journal staging and native mount verification; current guards are checked again before evidence publication. Other Store dispatch waits during that physical stage. Stop uses the independent atomic token and remains responsive between bounded filesystem/chunk checkpoints; a blocked syscall itself cannot be forcibly interrupted.

One absolute constructor deadline (existing maximum300seconds) and sticky token cover journal stages, archive/blob reads, merge, physical creation, hashing, verification and publication. Remaining-time options never renew it. `prepared()` rechecks the original token/deadline, same exact merge, original mount/root, generated HEAD/index/baseline/worktree/metadata, current plan/source guards and original settlement. Some bounded synchronous Store/Blob/syscalls are not interruptible mid-call.

Space policy is min(2GiB, enrolled volume bytes minus64MiB reserve), with the existing materializer's checked worktree+Git object/index/ref/manifest and block/metadata charges and observed available space. These are policy/availability observations, not a physical quota reservation. Existing snapshot/merge bounds remain unchanged.

## Reuse and remaining product work

Only the validation owner's private unchanged deadline, enrollment and settlement-receipt authentication helpers are shared. Artifact-validation journal/public API semantics remain separate and unchanged. Integration provenance uses its own bounded records and existing Store primitives, without a parallel event store.

`prepared()` exposes a borrowed evidence view only. It grants no `ManagedWorkspaceExecution`, writer, runner, inferred native qualification or successful check. Still required: genuine merged-input native allocation/writer admission and combined-check request/runner/result flow; exact review/diff and User adoption consent; destination-drift-guarded application/reconciliation. This preparation is the concrete input prerequisite, not those later approvals or gates.

## Verification status

Verified in the isolated implementation on 2026-09-17, with serial tests and unchanged Rust source throughout:

| Test group | Result |
| --- | --- |
| New integration owner | 31 passed |
| Existing validation owner | 21 passed |
| Existing integration candidate, excluding the new nested owner tests | 25 passed |
| Existing managed workspace integration tests | 10 passed; 1 opt-in native APFS test ignored |

The total is 87 unique passed tests, zero failures and one deliberate native-test omission. Strict orchestrator Clippy passed for all targets/features with warnings denied; whole-copy formatting checks passed. No compile or test fixes were needed. Root's later assembled verification remains separate from this component result.

These tests use actual SQLCipher receipts, encrypted archive publication and filesystem/Git materialization through injected synthetic volume/key/mount backends. Coverage includes complete source-to-candidate-to-repository flow, source removal, exact byte/mode/deletion output, shared-volume disjoint roots, source alias rejection, current/core/plan/root drift, Stop/deadline, receipt loss/rollback, retained resource lifetime, writer exclusion and history after reopen. No real APFS, Keychain, provider or check process was invoked. This does not qualify a production native backend or execute combined checks.
