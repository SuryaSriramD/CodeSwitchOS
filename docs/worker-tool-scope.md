# Explicit User scope for worker tools

This component saves real User choices for one original workspace preparation job
and enforces them at the existing live approval boundary. A saved scope is
conditional policy. It does not qualify a provider, enroll a runtime profile,
prepare or resume a worker, approve a pending effect, or release a writer.

## User workflow and history

The context reader authenticates the job's original creation command and event,
its immutable workspace/capture/assignment identity, and the current scope head.
Saving or replacing scope requires the exact displayed job revision, current
project and conversation selection, authenticated approved team plan, current
account/policy binding, and the expected scope revision. The Store commits the
new head, immutable version, original command, event and their project inventory
ownership together. No blob or workspace resource ownership is invented here.

Commands and file changes both start disabled. Command scope is a UTF-8 byte
limit. File scope is an explicit set of add/update/delete kinds, a file count and
a total diff-byte limit. These limits classify the effect shown for a later
Approve once decision; they do not parse shell commands into safety proofs or
claim filesystem containment. Raw duplicate/noncanonical file-kind arrays are
rejected by this module's parser without changing legacy capability parsing.

If there is no current account or project policy, explicit choices can still be
saved with null bindings. That scope cannot authorize a positive response until
the User explicitly replaces it with fresh actual bindings. No qualification or
execution flag becomes true. Current native measurement coverage remains 2/17;
independent native qualification and trusted profile/capability enrollment remain
required before a production worker can use the permission.

Revoke authenticates the exact original head and job, but remains available after
ordinary selection, plan, account or policy eligibility changes. Replacing a
scope with identical rules still advances its revision. The final safe-integer
revision is reserved for revoke; there is no 64-mutation lifetime cap. Immutable
history pages contain at most 16 versions and pin the original upper revision.

Exact duplicate commands return their original immutable receipt before current
eligibility checks, including after restart or supersession. A changed request
using the same command has a distinct authenticated conflict result. Missing or
corrupt original proof is an error, never verified absence or verified conflict.
Receipt absence itself authenticates the original job and current scope head.
Historical receipts restore neither a callback nor an execution owner.

## Enforcement on the actual retained worker

Every new positive decision requires both the existing independently qualified
ceiling and the authenticated current User scope, including ceilings enrolled
for exact effects. Neither ceiling widens the other. The approval journal pins
the exact scope revision, digest and immutable source with the exact effect and
response intent. Preparing, claiming, queueing and writing each remaining reply
chunk all recheck that same pin under the original managed dispatch guard.
The positive reply path also authenticates the exact immutable original User
decision command and its original event, admitted attempt, observed request and
effect, and saved scope pin. Copying a newer genuine scope into an older mutable
approval projection cannot renew that intent. Replacing or revoking scope fences
remaining old positive bytes. Deny and Stop
keep their existing semantics. An authentic late full-written receipt remains a
historical written fact after revocation; it cannot replay a reply.

Desktop project navigation and conversation renaming are save-time UI context,
not ongoing worker authority. Live checks use the original authenticated job,
managed workspace/volume/capture/run, original team's current approved plan and
assignment, account and project policy. Navigation does not cancel that worker.
Actual changes to those authority inputs or the scope head still fence it.
Transient preparation revision changes alone do not change original job identity.
Returning to the original conversation permits a fresh save or replacement with
the current authenticated selection revision. The immutable job, capture, plan
and assignment stay fixed; older mutation bindings still fail fresh admission.

Legacy approval records omit `userScope` and `userScopeCommand` when absent,
preserving old bytes and original command acknowledgments. An old positive record without
an authenticated scope cannot obtain new positive delivery authority.

## Verification and limits

[Component verification](verification/worker-tool-scope-component-20260918.json) passed 105 distinct Rust cases (88 core and 17 native), strict orchestrator/desktop checks across all targets/features, and workspace formatting. Tests use real encrypted project, plan,
conversation, capture, workspace-job and User-scope services. Managed fixtures
continue to use explicitly synthetic mounts and native runtime qualification;
the new scope service has no fixture-only positive permission constructor.
Original process owners and real helper-pipe receipts exercise delivery fences.

Coverage includes atomic project ownership, current-head CAS, exact lost ACK and
conflict recovery, immutable proof failure, restart and revoke, pinned history,
strict raw rules, missing-scope and intersecting-ceiling refusal, original
navigation independence, and scope changes at decision/prepare/claim/queue/write.
No descendant quiescence, native qualification, tool-effect completion, deletion
completeness, final Apply consent or protected OS experiment is claimed.
