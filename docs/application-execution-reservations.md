# Application writer reservation prerequisite

`execution::application` is a crate-private resource domain for a future authenticated application journal. Its real Store transaction reserves the same durable physical writer used by worker runs and local checks. It does not create an Apply owner, filesystem permit, check result, consent, or native qualification.

## Calling boundary

An original authenticated journal producer constructs a bounded `Journal::step` and `Reservation`, calls `reserve`, and retains the returned opaque `Companion`. It may add its already authenticated companion projections, events and revision guards with `with_journal_data` **before** committing. `Companion::commit` accepts the original Store dispatch guard and atomically commits the compact primary journal, execution update and immutable events. No other journal producer is wired in this increment.

The exact staged transaction is retained for retries. A seal binds its complete updates, events and guards. `acknowledged` authenticates the original primary payload/revision and every expected immutable event, including this seal. That historical lookup precedes current core, Stop, physical-root and source-guard checks; its result cannot grant a fresh claim. Changed journal bytes or companion data cannot acknowledge the old command. An uncommitted retry reauthenticates the current execution snapshot and original physical scope under the held dispatch gate, then Store checks all companion revisions and source/lifecycle guards atomically. An intervening writer, lifecycle operation or core restart rejects stale preparation.

`claim` stages one new exact sequence/digest only when there is no outstanding claim, no Stop/uncertainty, and the original admitted core remains current. `observe` records precisely that pending sequence/digest and an observation digest. It can record a same-core original observation after Stop. It never interprets that digest as proof of success or descendant quiescence. Unknown observations fence the writer. Matching claim/observation counters leave the writer reserved.

The future journal must authenticate saved-review provenance, exact current candidate/dependencies, required checks and explicit User consent before resource admission, and must bind each actual step and recovery observation to its immutable journal evidence. These APIs deliberately do not supply those producers or perform any filesystem operation.

## Shared exclusion and provenance

The existing global unreleased-writer iterator includes application runs. Existing worker reserve, local-check reserve and workspace lifecycle APIs therefore reject overlapping scopes in either ordering direction. Independent disjoint sibling roots are allowed; no distinct-volume rule is added. Run IDs collide across worker, supervisor, check and application domains. One dispatch ID per application run shares the same global collision checks; per-step sequences do not generate millions of dispatch IDs.

One immutable reservation-index event per run binds the originating primary command, full original physical scope and lease generation. Every progress event binds the compact current counters, pending claim, last observation and source locator. Reads authenticate the original command/event and exact latest journal command/head. Missing, replaced, transplanted, rolled-back or mismatched resource evidence fails closed. Restoring an advisory map alone cannot erase later real journal receipts or Stop events. No mapping or original owner is inferred from a key or shaped JSON.

Core restart marks every application writer `ReconciliationRequired`, unknown and stopped. The private `fence_all` companion does the same atomically and writes one original fence event per affected run. Repeated fencing does not grow per-run history. Neither path releases resources. There is no release/eviction API here and no release based on equal counters, timeout, callback exit or process-group termination.

**Stop delivery is still a separate product requirement.** This component persists bookkeeping only. A future retained Apply owner must connect its original atomic cancellation token and registry to desktop Stop-all/shutdown. The current component neither signals a child nor proves that a stopping child or filesystem operation is quiescent.

## Explicit initial bounds

- 64 retained application runs; this is a current prerequisite capacity, not unlimited project lifetime support. No automatic eviction occurs, and fencing remains possible at capacity.
- 13,000,000 claimed steps per run: a compact upper bound for 100,000 changed paths multiplied by at most 128 parent steps plus stage/install steps. Only counters and the pending/last digests occupy the execution head.
- 64 KiB compact primary journal payload, screened before storage. Large review/content data stays in its separately bounded authenticated representation; this does not shrink or expand candidate path/content limits.
- 4 MiB maximum serialized companion-seal input, with Store's existing 8 MiB total commit, guard and event bounds still enforced. No storage bounds or schema change.
- Reservation/fence authentication reads at most 65 index records to detect overflow; each progress uses an indexed latest-command lookup and exact original receipt. Work is bounded by retained run capacity, not total effect history.

## Verification scope

The authored component fixtures use temporary SQLCipher stores and real atomic primary/companion commits. They exercise worker/check/lifecycle exclusion in both orders, concurrent connections, source/companion conflicts, discarded acknowledgment recovery, restart/Stop retention and immutable-proof rejection. They do not launch runners or call native providers. The maximum-step fixture is **metadata only**; it does not execute or persist thirteen million claims. The retained-capacity fixture does write 64 actual reservations before fencing them.

The check-domain fixture uses the existing check reservation/claim companion APIs and their exact immutable resource receipt shape. It makes no check execution or Passed claim. Corruption fixtures use actual later immutable receipts with older in-memory heads, advisory projection replacements, or a second encrypted store missing the original receipt; they do not claim low-level SQLCipher row deletion. Full journaled Apply, complete approved-check sequencing, native qualification, explicit consent, original owner recovery boundaries and truthful effect classification remain required follow-on work.
