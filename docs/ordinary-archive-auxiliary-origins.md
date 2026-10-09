# Historical auxiliary command witnesses

This source-only slice accounts existing frozen Handoff and FailoverPolicy commands. It removes the unconditional `AuxiliaryCommandAccountingRequired` blocker only after the actual desktop DTO validator and the sealed storage census agree on every original version. It does not enable format4, activate the archive, issue a fresh command alias, infer an unused UUID, verify a handoff, or admit provider work. Schema9, legacy default format2, and the existing activation writer are unchanged.

## Durable wire and ownership

The two fixed, version1 originals are `ordinary.archive.v1.aux-origin.<kind>.<project>.<domain>` and `ordinary.archive.v1.aux-source.<kind>.<project>.<domain>`; kind is `handoff` or `policy`. Each key is also its one immutable command ID. The protected origin contains the frozen epoch and manifest digest, exact first-publication and current historical parent/child commitments, complete-history and private-source digests, and sorted command UUID/action/digest facts. It is application-and-project-owned protected occupancy. The private project-owned source preserves every original domain record and exact frozen locator/body reference. It is not safe export metadata and grants no cleanup authority.

Both originals commit atomically using the existing engine, including generated schema9 continuity/footprint evidence and exact byte/dependency budgets. No old source, domain child, request claim, parent receipt, or command result is rewritten. An original receipt authenticates first and current historical parents before returning, independently of the private witness or blob. Missing protected proof, an orphaned fixed original, or a conflicting parent stays recovery-only. Private witness/body loss can preserve the original historical receipt while still preventing a complete current census.

## Complete historical command sets

The census already authenticates every frozen source, occupied request leaf, publication parent, contiguous domain child version, and retained archive namespace row. This extension compares every auxiliary command UUID globally across projects/kinds/domains, all occupied ordinary request IDs, and reserved parallel child command IDs. Cross-family collisions refuse. No existing request UUID is repurposed as a fake auxiliary conversation or turn.

Policy versions retain every exact receipt, use contiguous revisions from the beginning, and add at most one command per source version. Handoff history starts at the exact empty-command preview; each later version retains previous command facts and adds at most one. Verify/cancel/create actions, recorded verifier IDs, and the unique create/target pair must agree. A first observed partial command set, removed/changed earlier receipt, missing intermediate child/source, unknown ownership, or malformed record cannot become an empty command history.

The desktop validates each version using the existing HandoffRecord and PolicyRecord DTOs. Immutable checkpoint content, source/copy/snapshot binding, full digest, and prior command maps cannot change. Saved verification, accepted, enabled, or settled values are historical observations only. Existing format3 native records without a provable frozen source remain blocked rather than being assigned retroactive origins.

## Native owner and retries

`prepare_ordinary_history_auxiliary_backfill` selects an exact existing domain from the full sealed census and retains the original service/Core/blob Arcs. The desktop owner also retains the paired application lock lease. Publication refuses replacement resources, validates current Core/project/lifecycle under the same dispatch gate, reads the original receipt first, and otherwise rechecks the exact census and pure DTO callback before its two writes. A definite precommit failure may retry the same intent; an acknowledged or lost-ACK commit returns the same original receipt without validating private content again or publishing another origin.

This is an exact historical operation, not a live command allocator. Future format4 auxiliary writes still require a separately reviewed global typed occupiedness contract. The retained historical migration driver now selects auxiliary records through a separate pure DTO callback and returns an `auxiliary_receipt` alongside the existing optional request receipt. Its actual desktop owner supplies both validators and retains the original paired locks. The old request-only native entry point still blocks auxiliary records. Reopening can inspect protected receipts and open a new complete frozen census, but cannot recreate execution custody.

## Bounds and qualification

The source census remains the explicit bounded full-snapshot prerequisite (4096 retained rows, 32 MiB, five-second census deadline), separate from scalable paged history. Auxiliary command sets retain the existing 128-command producer bound. Each witness is at most 1 MiB and the generated transaction uses the original 8 MiB/dependent-projection limits. The standalone exact prepare API recaptures the census. The retained driver captures once at open, then reads only each selected record’s immutable versions and exact parent/native/lifecycle observations. It never rebuilds or reparses the full source journal per step. Opening/resuming still performs the bounded full capture, so this makes no large-store migration or 10k-history performance claim.

Authored source-only selectors:

- Storage: `ordinary_archive::publication::domain_origins::auxiliary::tests` (12 cases).
- Desktop: `direct_chat::archive_codec::auxiliary_origins::tests` (12 cases, including three driver joins).
- Storage driver: `ordinary_archive::publication::domain_origins::auxiliary::tests::driver_tests` (seven additional cases).

Fixtures cover genuine frozen source/body publication, actual desktop DTO/native/storage joins, global ordinary-request and cross-project collisions, partial Handoff/policy history, callback refusal, transaction faults and lost reply, private body loss, parent/origin loss, foreign Store/blob owner, and revoked Core. No native test, provider, real store, backup, migration activation, or format4 emission was run in the specialist checkout. Central registration and qualification remain parent-owned; 31551a3 received a source-only peer review with no scoped blocker. The subsequent driver delta requires its own review and central qualification.

## Retained driver stamp

The same `ArchiveDomainBackfillRun` holds one sealed frozen census and source watermark, the original connection’s `data_version`/`total_changes` pair, selected indices, and original pending recipes. An auxiliary step neither mints a request nor creates another progress ledger. The stamp advances only to the value captured inside its known two-original transaction or after an explicitly confirmed rollback on that same connection. Any unrelated local or external write interrupts the pass; the driver does not rebind a newer snapshot.

After a committed lost reply, the pending protected receipt is authenticated before the stamp or private bodies. It can return that historical receipt while marking the remaining pass Interrupted if anything drifted. Missing protected receipt/parent proof never causes the ID to be reused. Before new publication, selected blobs are reauthenticated and the original writer/activity and current lifecycle observations are checked under the gate; the existing five-second per-step deadline remains. The native driver still requires its original authenticated activity capsule even for an auxiliary-only selection; absence is an explicit prerequisite failure, never an empty-owner proof.

Partial, Blocked, Interrupted and CompleteHistoricalCoverage retain their distinct meanings. Historical completion does not say the saved content still exists everywhere, release held native owners, establish quiescence, or enable format4. Fixtures keep a real native writer held while proving only historical auxiliary completion.
