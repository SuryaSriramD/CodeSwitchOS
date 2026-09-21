# Desktop recovery of original never-started workspace intents

The native Recovery view can inspect bounded saved preparation metadata for the currently selected project, production team and approved assignments. It can explicitly cancel an authenticated original lifecycle intent that never reached `Started`. This is a narrow desktop entry point to [original-intent cancellation](workspace-cancellation-detach.md), not general workspace recovery.

No provider or native helper is invoked. The view does not detach a volume, reopen an owner, replay preparation, prove quiescence, release an execution writer, or activate edited files. Existing [saved history recovery](startup-recovery-design.md) continues independently.

## Selected scope and bounded reads

`CoordinatorService::workspace_recovery` reads the selected project projection directly, the existing validated production selection and PlanRegistry snapshot. It does not scan the project event history. A scope contains project and selection revisions, team revision, supervisor generation, exact approved-plan revision/hash, and the current core instance/generation.

The broker is a child of `workspace_jobs` and reuses its authenticated job reader. It scans at most **16 saved job IDs per page** from the existing global **64-job index**, and at most **three supported lifecycle operations per job** (48 returned operations). Provision, mount and repository preparation are the supported original suboperations. Empty filtered pages can still have a next cursor; the view reports page-local scanned, omitted and missing-intent counts. A cursor is a bounded read position, not authority: the broker checks its exact selected-scope digest, current core and job-index revision.

Only jobs matching the current approved plan, assignment ID/generation, conversation and supervisor generation appear. Old, stopped or revised assignments are outside this slice. A recorded preparation job may have no lifecycle intent yet; this is reported as missing intent, not a completed or cancelled operation.

Each linked operation is checked against the exact saved job command, supported operation position, deterministic service mapping, wrapped operation/configuration digest, original core and trusted configured target. Paths and raw origin metadata are not returned to the renderer. Reads recheck selection and relevant projection revisions before returning, but are advisory observations; another owner can change state afterward.

## Explicit cancellation and exact history

The three typed native commands are:

- `get_workspace_recovery` — bounded read-only assessment page.
- `get_workspace_recovery_receipt` — immutable cancellation-receipt lookup for an exact logical request.
- `cancel_unstarted_workspace` — explicit original-intent cancellation, with the exact observed scope/job/assignment/operation/registry revisions.

The renderer supplies expected identities and revisions only. The broker derives the stable command ID `desktop-workspace-cancel:<jobId>:<operationId>` and calls the existing trusted Rust lifecycle API. It authenticates the current selected project/team/job relation before any duplicate fast path. Additional project, selection, plan, job and job-index guards join the cancellation transaction. The existing lifecycle checks independently require the current core, exclusive operation-owner lock, original revision-1 intent receipt, original target state, and no overlapping unreleased writer.

A single guarded commit writes the cancellation receipt, settles only that original intent and removes its lifecycle-registry entry. It does not modify execution state or release a writer. Active owners, started/uncertain work, recovered intents, observation-only operations and quarantined origins remain unavailable.

The separate receipt read reconstructs the original revisions from immutable command evidence, then authenticates the exact receipt and event. It never invokes the mutation to obtain history. A duplicate cancellation returns the original result only if the current broker scope still matches. Historical receipt presence does not bypass current selection/team/job fences.

## Desktop ownership and uncertain replies

Native endpoints reserve one bounded metadata/commit lane, run on a background task, and retain the service, core session and duplicated application-lock descriptor. They do not hold the desktop runtime mutex across Store reads or commits. Closing the renderer does not imply the background operation stopped.

The UI keeps one exact pending request per API owner across navigation. A lost or invalid acknowledgment requires a receipt read before an explicit exact retry; it never generates a different cancellation command. Returning to the view reads saved facts, not a replay. Replies from an old API, project, revision or navigation epoch cannot replace the current view. Confirmed receipts disable the matching cancellation control even if an older page arrives. Retained receipt memory has an independent hard ceiling of 192 entries and fails closed rather than evicting a known settlement.

After a successful fresh current-scope assessment, the user can explicitly **Retire this retry**. This discards only in-memory retry intent; the last exact request remains visible as unresolved history. It does not determine whether cancellation committed, stop native work or release any fence. Error, unavailable and stale reads do not unlock retirement. Later mutations must use the newly read current assessment. Authenticated receipt tombstones are retained.

A saved cancellation is presented as historical proof that this original intent was cancelled, not proof that a volume is detached, a helper tree is quiescent, or a workspace can execute. Browser preview exposes no recovery mutation.

## Verification scope and remaining work

Focused tests cover exact original-intent cancellation and immutable receipt reopening, active/started/recovered rejection, current scope/generation/revision and operation substitution, wrapped command/configuration mismatch, stale duplicate fast paths, fresh-core assessment, bounded empty pages, lost replies, navigation and malformed-response handling. These are encrypted-Store and UI fixtures; they do not establish a packaged native recovery journey or APFS helper qualification.

The broader [workspace recovery plan](workspace-recovery-plan.md) still requires independently qualified quiescence for started/unknown work, guarded writer release, controlled remount and edited activation, and desktop consuming-detach ownership integration. Existing real APFS detach fixture evidence remains limited to its documented scope in [cancellation and detach](workspace-cancellation-detach.md).

Implementation: [broker](../crates/orchestrator/src/workspace_recovery_desktop.rs), [lifecycle guards and receipts](../crates/orchestrator/src/workspace_lifecycle_recovery.rs), [native endpoints](../apps/desktop/src-tauri/src/workspace_recovery.rs), and [Recovery view](../apps/desktop/src/WorkspaceRecovery.tsx).
