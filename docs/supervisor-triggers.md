# Supervisor evidence triggers and atomic admission

## Boundary

`SupervisorTriggerService` coalesces authenticated observations into durable review candidates. It starts no background inference, provider process, billing acknowledgment, worker instruction or writer. Trigger records and read models return `executionAvailable: false`; only the existing validated admission path can return a fresh in-memory dispatch permit.

Current eligible sources are original structured native runtime faults, denied permissions, approval blocks, reported turn completion and process termination, plus five authenticated required-dependency commands: selected input, superseded selected producer version, reaffirmed selection, withdrawal and invalidation. Dependency evidence remains `Observed`: it proves the exact original user command was recorded. It does not prove consumer materialization, refresh, validated output, check completion or quiescence. Provider text, titles, tool names and completion prose cannot establish these facts. Authenticated integration-check command outcomes also produce observed, candidate-unvalidated review evidence; exit zero does not prove the complete required check set. Typed worker questions and worker artifact-check result producers remain unavailable. Reported completion remains an observation, not validation of effects.

## Core APIs

- `coalesce(session, CoalesceSupervisorTriggers)` scans at most 64 positions in the current approved supervisor's authenticated inbox and registers at most 16 eligible, still-undecided entries in one immutable trigger. The existing bounded inbox pump calls it after ingestion; authenticated desktop trigger discovery and explicit selected-review preparation consume its output.
- `progress(recipient)`, `trigger(id)`, `view(id)` and `list(recipient, after, limit)` read authenticated history. Pages contain at most 16 triggers. Views expose exact unresolved sequences and the most recent admitted-attempt receipt separately.
- `select_review(session, trigger_id, run_id, action_id)` creates a private, non-Clone, non-deserializable token borrowing its originating `Store`. The named fresh supervisor review must already contain an explicit pending-evidence selection sealed by `compile_pending_review`.
- `AdmissionService::admit_triggered_review(session, request, frame, selection)` runs ordinary admission with the token's exact trigger association attached atomically. It does not bypass profile qualification, account identity, plan/context, policy, concurrency, lifetime, byte or spending checks.
- `attempt(trigger_id, number)` authenticates one immutable historical association against its original admission command/events and sealed package. It cannot reconstruct a token or permit.

Callers can select a nonempty subset of a trigger's unresolved evidence. Every explicitly selected entry must survive the compiler's exclusions and byte bounds and appear in the sealed snapshot. An omitted entry cannot silently become claimed evidence. Unselected members stay unresolved for a later explicitly prepared review after the earlier attempt is reconciled and closed.

## Coalescing transaction

Each recipient has a bounded scan checkpoint, separate from inbox ingestion, context selection, delivery and supervisor decisions. One transaction advances that checkpoint and, when eligible evidence exists, stores the immutable trigger, ordered recipient index and per-entry membership indexes. Trigger identity is derived from the exact recipient and authenticated evidence references. The original scan command/events authenticate all returned trigger content.

Repeated commands return their original receipt. Concurrent pollers cannot assign a source twice: the checkpoint and membership updates use expected revisions in the same transaction. Scanning ineligible observations still advances the checkpoint; an idle scan creates no records. The checkpoint never decides evidence, consumes a model-input cursor or launches work. Failed and partially decided triggers remain discoverable through history and their unresolved sequence lists, even after the new-arrival checkpoint has passed them.

## Dependency authentication and legacy scan upgrade

The dependency adapter reopens each original recipient entry through the inbox's immutable route proof. It derives the typed change from original and previous dependency receipts, exact source event and selected artifact pin; shaped detail JSON is insufficient. Only the supervisor's original route can form a supervisor trigger. Optional new output that has not been selected is not a dependency change. Trigger reads reauthenticate that original source chain, and trigger creation does not change consumption pins, decisions or execution eligibility.

New scan heads carry one authenticated optional `dependencyBackfill` marker with `through`, fixed `upper`, and `next` lane. An absent marker preserves the exact old native-only serialization, command/event digests and original receipt coverage. The first fresh command fixes the old prefix upper bound to the existing public `scannedThrough`; that public cursor never rewinds. Old trigger records and exact original coalescing retries retain their original coverage and identity.

Backfill inspects only previously skipped dependency entries. Backfill and fresh positions share the same per-call scan limit and 16-item evidence limit. When both lanes have work, each scanned position switches the persisted next lane; even a limit of one alternates across calls. A lane with no pending entries spends no slot. Evidence is sorted by original queue sequence before identity and membership commit. Existing decisions/membership prevent duplicates. `hasMore` includes either lane, so it may be true when `scannedThrough == observedQueueBound`. Marker shape, bounds and backlog consistency are authenticated on read. The real pump performs this upgrade even when no new dependency command arrives.

## One atomic trigger-to-admission transition

The selection pins the exact current supervisor identity, trigger, next attempt number, selected queue positions, decision revision, review run/action/generation, core and sealed package hash. The admitted attempt adds an optional `supervisorTrigger` field. Its absence preserves existing serialized records, admission digests and direct worker/manual behavior.

The same `Store::commit_with_updates` that reserves ordinary inference admission and marks the execution action dispatched also writes:

1. The immutable trigger-attempt companion, containing the exact original admitted record and admission command/revision.
2. The trigger's compare-and-swap attempt head.

There is no separate preclaim. The transaction guards the current plan, immutable trigger, exact decision revision, execution and context plus all existing connection, policy, capacity and qualification guards. The two existing admission event shapes remain unchanged; original admission projection/events authenticate the trigger companion.

Only one unreconciled attempt can own a trigger. Triggered admission also rejects another currently admitted supervisor attempt for the same team. Existing explicit/manual admission APIs retain their behavior. New evidence can form another trigger while one is active, but cannot use triggered admission to start a competing team review.

## Submission, decisions and retry

The fresh permit retains its optional trigger association so stripping or changing a saved association cannot make it behave like a manual attempt. Under the existing dispatch gate, `submit_once` reauthenticates the atomic companion, exact decision revision and selected undecided entries before the single-use transport claim. A change to the authenticated decision revision, including bounded prefix reconciliation without inference, can therefore block an unsent review. It does not fabricate execution reconciliation or release the reserved attempt.

Admission is not delivery or a decision. Failed, unknown, reserved-but-unsent or merely Included/Accepted reviews leave trigger evidence unresolved. Successful reviews resolve only the named source entries through `SupervisorInstructionService`; its separate decision ledger remains authoritative.

An explicit retry requires the previous admission to be Reconciled and its exact supervisor run Closed. It uses a new run/action, fresh snapshot, existing fresh-admission checks and, when charge exposure requires it, a new directed acknowledgment tied to that exact request. Previous acknowledgments and permits are never reusable. Partial batch resolution follows the same rule.

Exact calls with the original in-memory selection can recover a lost commit reply as a duplicate receipt with no permit. The transaction is either fully absent or contains admission, execution dispatch and trigger association together. A restart preserves authenticated trigger/attempt history and unresolved evidence, fences old tokens/permits and never automatically resends. Prior uncertainty must be independently reconciled before explicit new work.

## Verification and remaining work

The fifteen deterministic trigger tests pass. They cover structured classification, bounded scans/coalescing, concurrent duplicate pollers, atomic companion-collision rollback and lost replies, competing triggers, partial resolution, accepted failure and fresh directed acknowledgment, omitted/foreign selection, plan/account/policy/profile/core/store changes, pre-submit decision-prefix revision changes, tampering, legacy manual compatibility and encrypted reopen. Regression verification passed: 202 orchestrator unit tests, 71 admission tests, 8 context compiler tests, 15 worker context-delivery tests and 10 supervisor context-delivery tests. The reused fixtures fabricate native qualification and source observations and use fixed protocol callbacks; they do not launch live providers. Strict all-target/all-feature orchestrator Clippy and workspace formatting checks passed. These results cover this isolated source slice; assembled application verification remains the integration owner’s responsibility.

The preceding paragraph records the original native-trigger component and is preserved as historical evidence.

### Dependency extension verification

The dependency extension passed 89 distinct Rust cases (15 new) and 77 frontend cases (14 new), plus strict orchestrator Clippy for all targets/features, whole-copy formatting and desktop TypeScript. Every required group passed its first execution with no skips. The Rust phase retained 885 identical input hashes; the frontend phase added only the successful Rust producer's 42,061-byte JSON fixture, yielding 886 frozen inputs. Its SHA-256 is `7b2bbc931c92346a0540f4467e664dae18ec4d75d399261027c0d8a412befe99`.

The new encrypted fixtures exercise all five actual dependency commands, exact source/previous receipts, legacy original-receipt recovery and unchanged native coverage, pump-driven backfill without a new dependency event, mixed old/fresh fairness at a one-position limit, shared evidence bounds, malformed markers, commit rollback/lost ACK/reopen, competing connections, and plan/core/consumer fencing. Frontend checks consume those unchanged producer bytes and preserve explicit selection/preparation. Temporary synthetic workspace owners and the reused private runtime fixtures do not qualify a production runtime or validate dependency output.

The [component report](verification/dependency-review-triggers-component-20260917.json) retains exact names, raw logs, both source phases, source-only review corrections and the final documentation-only delta. No broad application build, GUI, provider, model, Keychain or APFS qualification was run for this component.

Current integration includes the directed supervisor broker and explicit trigger selection. Automatic inference scheduling, typed worker questions, worker artifact-check execution/results, complete check sequencing and genuine production runtime/topology qualification remain separate work. The evidence collector itself performs no inference. A dependency trigger cannot relax any current run, source, billing, qualification or owner requirement.

## Integration command observations

The background pump also has an independent bounded immutable check-batch discovery lane. It authenticates an original Observed command and routes only its bounded summary to the exact supervisor. Four precise `checkCommand…Observed` reasons distinguish exit zero, failure, interruption and unknown outcome; all remain candidate-unvalidated observations. A new optional scan-head coverage version preserves both historical native-only and dependency-aware receipts and coverage bytes. See [Supervisor check-command observations](supervisor-check-observations.md) for original source/recipient proof, compatibility and remaining producer boundaries.

The check-command observation extension passed 133 distinct Rust/native cases and 157 frontend cases, strict affected-package Clippy, whole-copy formatting and TypeScript. Its [component report](verification/supervisor-check-observations-component-20260917.json) retains the 73+60 Rust/native and 156+1 frontend phases, original failures, exact real producer bytes and unchanged legacy evidence. These component checks do not add runtime qualification, complete-check validation or inference authority.
