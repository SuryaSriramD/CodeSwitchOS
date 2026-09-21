# Required dependency changes in shared context

This component routes authenticated dependency changes to the current approved
supervisor and affected consumer. It changes their durable inboxes, not their
repository inputs. Required-input execution fences remain in the dependency,
admission and original native-owner services. It does not refresh a worktree,
release a writer, prove descendant quiescence or grant a new model turn.

## Exact sources and meaning

The original `artifactDependencyChanged` event stays under its existing
`artifact-dependency:<edge UUID>` domain. No V1 event, command receipt, consumed
artifact pin or artifact publication is rewritten. Each routed update carries the
original command ID, event UUID/sequence, source revision, event digest and
projection digest. Its `sourceDetailScope` is `requiredDependency`, author `user`,
evidence kind `observed`, and `instruction` and `simulation` are false.

Bounded JSON detail distinguishes:

- `requiredInputSelected`: the first exact input selection.
- `selectedProducerSuperseded`: an explicit selection of a different artifact.
- `selectionReaffirmed`: a new exact selection command for the same artifact.
- `requiredInputWithdrawn`: explicit withdrawal of the selected input.
- `requiredInputInvalidated`: explicit invalidation, including its recorded reason.

Previous and current selection pins remain visible. A newer artifact publication
by itself creates none of these changes. A superseding selection is not a claim
that B consumed the replacement. A withdrawal or invalidation is not a claim that
B has stopped. Each detail states `consumptionPinsChanged`, `refreshCompleted`,
`executionAvailable` and `quiescenceVerified` as false.

## Continuous ingestion, restart and bounds

The existing core pump, explicit reconciliation and context-building calls all
use the same `TeamInboxService::reconcile` path. A call scans at most the requested
1–16 project events **and** 1–16 dependency events. The two cursors are separate.
The existing project revision/sourceCursor/inspected/routed/rejected counters keep
their original meanings; its transient `hasMore` now includes dependency backlog.
The existing fair pump visits at most four teams per poll, so it processes at most
128 original events per poll across the two domains. Progress creates no events
that would feed its own input stream.

`dependency_inbox_ingestion(session, team_id)` reads an optional independent view:
`revision` (last consecutive edge revision), team/project/edge IDs, global source
cursor, routed/historical counts, last disposition, `hasMore`, and
`executionAvailable:false`. This is a read-only Rust API; no extra mutation IPC is
introduced. `routed` and `historicalPlan` are the two dispositions.

Every original source is authenticated against its immutable command/event
receipt. Missing records, gaps, source or cursor rollback, orphan events and
changed receipts fail closed. A route atomically allocates both recipient queue
positions before committing its cursor. An interrupted cursor commit replays the
exact original route identity and retains the original positions. A saved cursor
ACK is recovered from its authenticated receipt, including after core restart.
The original core and current plan revision fence every new commit.

Only the exact dependent consumer and its supervisor receive an update. The
producer, sibling assignments, other teams and other projects receive no copy.
An older approved-plan event on the same edge gets an explicit historical
checkpoint without delivery to the new plan. A different consumer generation has
its own edge and cursor; old queues remain historical and are never adopted.

## Evidence retrieval and compatibility

The same immutable route authenticates inbox reads, context previews and
`evidence.read`. The source-domain check explicitly validates the edge domain.
Authorized supervisor/consumer retrieval reads the original event payload with
its unchanged source digests, existing redaction and 8 KiB detail bound. A caller
cannot substitute another recipient, queue position, event or source key.
No full peer transcript access is added.

The shared TypeScript enum and the two existing inbox/context validators accept
only the additive `requiredDependency` scope with User provenance and exact
`artifactDependencyChanged` event kind. Existing scopes retain their validation.
The label makes the pending physical reconciliation explicit. No status read or
preview performs an action, no automatic send/resume is introduced, and browser
mode retains existing no-native behavior.

## Verification status

Verified in the isolated component on 2026-09-17: 109 unique Rust tests passed,
including 14 new routing cases, and both focused frontend suites passed 76 tests,
including 8 new compatibility cases. Strict orchestrator all-target/all-feature
Clippy, whole-workspace formatting and TypeScript checks passed. All 528 frozen
inputs were unchanged throughout these checks; this paragraph is a separate
post-check documentation update.

The first driver stopped after successful Cargo tests because its expected
supervisor test namespace was incorrect. That accounting failure and all logs
are retained. The corrected driver ran the remaining groups without rerunning
successful groups. No product source correction was required.

Fixtures use local temporary repositories, encrypted stores, synthetic mount
backends and existing synthetic runner children only. No installed provider,
native APFS, account, Keychain or real user deletion operations ran. This is
component verification; physical mid-work refresh and a live multi-agent journey
remain separate work.
