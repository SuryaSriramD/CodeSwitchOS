# Supervisor decisions and pending instruction proposals

## Boundary

`SupervisorInstructionService` records a validated decision from one successful supervisor review and at most two scoped worker proposals. A record is `proposedPendingAdmission`, with `deliveryStatus: notQueued` and `executionAvailable: false`. It creates no provider request, worker run, writer, permit, spending reservation, plan expansion or delivery receipt.

Guidance and decision notes remain untrusted provider output. They cannot grant shell access, executable paths, user approval or spending. Assignment scope currently consists of approved descriptive strings, not canonical filesystem permissions. A proposal selects exact members of its assignment's approved scope declarations; a prefix, suffix or inferred subdirectory does not count. Actual effects remain subject to a new worker admission and physical workspace authority.

The supported targets are current approved top-level workers whose immediate parent is the exact source supervisor generation. This API cannot direct a peer, the user, another team or an unregistered native child.

## APIs

- `record_decision(session, command)` authenticates the completed source review, validates scope and records one immutable decision with its proposed instructions.
- `decision(decision_id)` and `instruction(instruction_id)` authenticate historical original receipts.
- `pending(target, after, limit)` reads at most 16 proposed instructions for one exact recipient identity. It does not queue or send them.
- `progress(supervisor)` reads the independent durable decision prefix.
- `reconcile_progress(session, supervisor, expected_revision)` advances at most 64 already-decided contiguous entries without another model decision. It is bookkeeping, including after restart, and creates no new decision facts.
- `compile_pending_review(session, queue_command, input, options, named_sequences)` compiles at most 16 explicitly named undecided entries into a separately prepared supervisor review. This handles evidence that an earlier failed review already Included/Accepted.

The state-changing command and proposal request types are trusted Rust inputs and intentionally lack deserialization. A future native broker must authenticate its caller; passing provider JSON directly as authority is not supported.

## Source authority and provenance

A new decision requires all of these exact original records:

1. An authenticated `SupervisorTeamContextSnapshot` for the current approved plan and supervisor generation, containing the named evidence entries and exact immutable package.
2. The original supervisor context receipt establishing both Included and ProviderAccepted for that package. Mere queueing, inclusion, acknowledgment or completion cannot substitute for acceptance.
3. The original inference admission command and its execution dispatch event for that run/action/generation, project/conversation, account/policy, package and input hash.
4. The original single-use transport claim for the same dispatch and immutable admitted attempt.
5. The original `RecordSupervisorResult` command/event proving Succeeded for that exact action, dispatch, runner and core. Admission, claim, accepted context and result must be ordered consistently.

The action must still be Succeeded under the active current-core supervisor run, with the same result evidence. The current plan, account binding and policy revision are checked again and guarded in the atomic commit. Failed, Unknown, NotExecuted, unclaimed, unaccepted or previous-core reviews cannot create decisions.

Succeeded is authenticated core provenance. It does not prove model comprehension, native containment, artifact correctness or successful external effects. The stored source attempt describes the supervisor's earlier spending scope; it does not authorize the worker's next turn.

## Durable transaction and independent watermark

One transaction stores:

- The immutable decision and original command/event receipt.
- Up to 16 named evidence decision facts, retaining routed update IDs and original source references.
- Up to two immutable proposed instruction records and their ordered target indexes.
- The independent decision prefix and a unique source-action decision index.
- `supervisorDecisionRecorded` and `supervisorInstructionProposed` events in the ordinary durable event outbox.

Outbox events are observable proposal intent, never a dispatch capability. Instructions do not enter evidence inboxes as commands, and no automatic consumer sends them. Each successful review action can record one decision batch, preventing repeated use of one admitted review to manufacture additional batches.

`NoChange` decides only its explicitly named, delivered evidence and proposes no instructions. `decidedThrough` advances only across contiguous authenticated decision facts. A decision for entry 5 cannot decide entries 1–4. Included, Accepted and Acknowledged prefixes remain unchanged. `observedQueueBound` is the bound seen at the last decision/prefix commit; gaps and any remaining bounded prefix work remain visible.

Decision progress means the source evidence has a recorded supervisor decision. It does not mean a proposed worker instruction was admitted, delivered, executed or resolved successfully. Pending instruction proposals remain separately visible.

## Reselecting evidence after failure

Ordinary shared context selection follows not-yet-Included evidence. The explicit pending-review API separately authenticates current-recipient queue entries and rejects already-decided entries. It requires a new prepared review run/action and uses the normal context compiler, roster, source authorization, redaction, exclusions and byte bounds.

The immutable snapshot adds optional `pendingDecisionSelection` metadata: exact recipient, decision revision and requested sequences. Its transaction guards that decision revision, so a concurrent decision prevents a newly stale seal. Explicit selection increments the snapshot selection revision but leaves the ordinary fair cursor in place. Omitted entries remain undecided. When this metadata is absent, existing snapshot serialization and request digests remain unchanged.

An exact same-core retry of a seal-only failure uses the stored named winning package, even if bookkeeping has since advanced the decision revision. It does not recompile, restore a process or return admission. A new compilation rejects already-decided entries. A later admitted review can therefore reconsider the same original source after a failed Included/Accepted turn and decide it exactly once.

## Retries, restart and reads

Exact command retries return the original decision and timestamp; changed payloads or identities fail. Concurrent duplicates converge on that original transaction. A restart allows authenticated historical reads and decision-prefix bookkeeping, but cannot reuse old review authority to create or replay a decision. New work requires a new current-core review and admission.

Reads reauthenticate original decision/source receipts and compare projected instruction/index records to those immutable facts. Replaced projections cannot manufacture decisions or guidance. Notes and guidance are bounded and redacted before persistence and request hashing. Reads do not mutate receipt cursors or execution state.

## Verification and remaining work

Isolated verification on 2026-09-16 passed: all 172 orchestrator unit tests, including 12 new instruction/pending-review tests; 71 admission integration tests; 8 context compiler tests; 15 worker context delivery tests; 10 supervisor context delivery tests; workspace formatting; and strict orchestrator all-target/all-feature Clippy. The new tests cover successful admitted/claimed reviews, failed and partially delivered turns, scope/parent/account/policy fences, duplicate and concurrent commands, encrypted reopen, tampered projections, redaction, independent gaps and bounded prefix continuation, explicit failed-review reselection, accurate remaining-delivery coverage, and immutable seal-only retries after decision revision changes. An independent read-only source audit found no additional confirmed issue. New admission fixtures use synthetic qualification observations and a fixed transport callback; they launch no real provider. Final assembled integration verification remains the parent task's responsibility.

Remaining F2.3 integration includes authenticated native supervisor broker output, coalesced durable triggers, atomic trigger-to-admission claims, fresh worker preparation from pending instructions, actual input/delivery receipts, recovery of uncertain instruction dispatch, and desktop status/control surfaces. Real provider and topology qualification remain separate. None of these records enable automatic inference.
