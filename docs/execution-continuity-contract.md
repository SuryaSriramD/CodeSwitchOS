# Storage execution continuity, schema 9

This is storage history evidence. It does not create a native Core session, runner proof, admission grant, writer release, archive activation or a complete all-writer census. No normal profile is upgraded or activated by the source checkpoint. Native migration remains behind the existing authenticated pre-open upgrade-backup path.

## Atomic originals and independent receipts

Every original `PreparedCommit` P receives one storage-generated receipt Q in the same SQLite transaction. This includes unchanged execution writes and unrelated original commits: classification cannot be inferred from an unauthenticated generic original after a receipt is lost. Original request/fingerprint, result, primary projection and event rows retain their existing bytes and global event ranges. Q creates no event or outbox delivery. A Changed original also receives one separate private snapshot record before Q. The original caller's commit boundary is the only durability boundary.

Q uses primary `execution.continuity.head.v1` and deterministic command `execution-continuity:receipt:v1:<sha256(original command ID)>`. Its independent sequence is dense. HMAC-authenticated Q binds the anchor, previous Q digest, before/after execution revision+digest, exact original primary/command/fingerprint, and a digest of the complete immutable original SQL row and schema-1 events (IDs, sequence, project, kind, payload and timestamp). It does not rewrite an uninventoried P into inventoried authority. Optional original inventory remains a separate fact.

Changed snapshots reside at `execution.continuity.snapshot.v1.<original ID digest>`, with a separate fixed command and application inventory. They contain actual private execution paths/associations and are explicitly `applicationSharedUnresolved` content, not protected metadata. Q retains only their key/digest/size. Unknown cross-project attribution remains a deletion blocker until an authenticated native attribution/redaction contract exists. Missing source content never falls back to the current execution map; capture refuses or is Unproven. No cleanup permission is added.

All normal commit paths reject continuity primary/companion keys and command namespaces. Only storage's nonrecursive private apply can publish them. EXEC mutations require one of the closed canonical native primary families: Core, admission, direct-chat writer, source-control operation, integration check, application journal or application stop. Malformed reserved families and unknown execution companions refuse before mutations. The hook also covers archive batches; their original derived record keys and receipts do not change.

## Bootstrap and compatibility

The centrally registered schema-9 migration creates protected paged legacy membership and one keyed anchor in the original migration transaction. Only actual locked schema 0, with no originals or execution state, obtains `FreshStore`. Every pre-existing store, including empty schema 8, obtains `LegacyUnproven` with its actual baseline and exact original/bodyless membership commitments. The absence of a current projection never supplies genesis. Missing/corrupt retained anchors or format rows refuse; no reset or unfreeze API exists.

The mandatory `storage_format_versions` entry is `execution_continuity=1`, exported as `EXECUTION_CONTINUITY_FORMAT`. No new SQL table or index is required. Keyed schema verification authenticates this contract on open, backup inspection and restore. Older schema-8 binaries refuse user_version 9 through their existing maximum-schema fence. The passive release compatibility stamp already embeds `supported_schema_version()`; its maximum becomes 9. Format1 is mandatory for schema9, so the stamp does not need an independently negotiable optional format bit. Default direct-chat journal2, recognized activated3 and separately reserved4 are unchanged; archive activation support is not implied.

An older encrypted snapshot can still have internally complete retained storage history. It cannot prove events that happened after the snapshot or resurrect a live observation. Captures are original Store-instance bound and are not Clone/Serde; a reopened/restored Store cannot validate an old capture. Native current-Core generation/instance, original request/session freshness and restore quarantine remain mandatory. `FreshComplete` names retained P/Q coverage only and must never be used alone as live execution authority. Coherent whole-store rollback is outside this local history proof.

## Bounded positive coverage

`observe_execution_continuity` captures the global union of original command rows, command inventory and inventory-commit rows, complete ordered Q chain, exact private sources, every original event, retained event inventory and outbox identity/sequence. P and Q must match both ways. Bodyless/orphaned commands, event-only survivors, gaps, unknown rows and missing sources never produce `FreshComplete`. Event inventory is keyed by sequence, while outbox deliveries use event UUIDs. Event acknowledgment times may change independently and are not ownership evidence.

A keyed observation seals exact captured data and the originating Store instance under the original dispatch guard. `validate_execution_continuity` repeats the same bounded snapshot before comparing the seal. Native consumers must also account for fixed current primary/projection-inventory-only survivors and validate their own original Core/worker/supervisor relations. Those heads are consistency observations, never substitute authority for Q.

Capture bounds are 4096 Q transitions, at most 12289 distinct command names, 12289 event/inventory/outbox rows per surface, aggregate 32MiB inspected bytes and a five-second elapsed check between reads. Overflow refuses without clipping. Original event rows are charged before parsing/retention, with an independent aggregate/deadline check. One blocked SQLite operation is not preempted. This global lifetime bound is a temporary explicit gate; it is not a claimed 10k-conversation/event scale qualification. Q chain partitioning/compaction requires a later authenticated design.

## Cost and supported capacity

Schema bootstrap adds one protected command/projection and its inventory. Each unchanged P adds one Q command and overwrites one common Q head. Each Changed P adds Q plus one private snapshot command/projection. Events/outbox counts are unchanged. Commit observers see the extra no-event/primary stages inside the same transaction. Identical original retries return the old result with duplicate=true and add nothing.

Prepared quotes include all Q and snapshot overhead before transaction effects. The original aggregate limit remains 8MiB, including claim/batch bytes and blob accounting. Q/anchor metadata stays within1MiB; private snapshots use a bounded internal inventory reader up to the existing aggregate8MiB, while public metadata readers retain their1MiB bound. The copy of Changed state consumes real additional space under8MiB, so some near-limit old execution states cannot be rewritten without partitioning; a compatible parse/schema maximum does not promise that capacity qualification. Generated Q head/private snapshot dependencies also count toward the existing64-projection limit. No limit is raised or silently bypassed for a new write. Legacy exact duplicate recovery precedes the newly added aggregate/dependency admission checks.

## Qualification and expected fixture impact

The source checkpoints add39 focused fixtures, not yet run locally. Selector: `commit_engine::execution_receipts::tests`. They cover genuine3/8 migration, native0 genesis, private content, exact fingerprints/event ranges, closed families, namespaces, duplicate/lost ACK, P/source/Q crash stages, multi-original atomic rollback, concurrent revisions, tail/orphan/event loss, HMAC refusal, missing content, bounded reads, budgets and restored instance rejection.

Central qualification must review real failures before updating old fixtures:

- Exact global command/projection counts acquire the anchor, protected baseline pages for existing stores, and per-P Q/source records. Namespace-filtered original counts do not change. Examples include migration fence counts, direct-chat key capture read-only counts, inventory summaries and baseline storage count helpers.
- Exact observer traces in `tests.rs`, ordinary archive tests and request-claim tests acquire additional EventsStaged/ProjectionStaged points. Event ranges and exactly-once event/outbox assertions must remain unchanged.
- Synthetic old-schema fixtures which lower PRAGMA or drop format tables on a current Store still retain new protected continuity authority. They are not genuine legacy sources. Replace their setup with actual historical layouts or explicitly remove only synthetic test authority as part of creating that old fixture; never change production to accept a missing format/anchor.
- Broad corruption fixtures deleting *all* commands/projections now also destroy mandatory schema9 authority and must expect earlier refusal, or target only their intended native family while preserving independent continuity records. This applies to direct-chat retained-family and SCM orphan reopen fixtures. Do not weaken their bodyless-original safety predicates.
- Added storage cost can affect boundary-size and inventory-lifetime tests. Keep the8MiB/64-projection/32MiB predicates and use valid bounded records; no automatic increase is authorized.

No native build/test, normal user-store migration, real package creation, installer operation or production activation was run in the specialist worktree.

## Exact duplicate recovery and legacy membership

Before returning an exact original P duplicate, the engine authenticates its immutable Q, keyed anchor binding, original full SQL row and event digest, and every Changed private source. Missing or corrupt Q/content refuses even if P's input fingerprint still matches. This is historical recovery: a later execution head does not invalidate a valid earlier original receipt, and no Q or effect is replayed.

For pre-v9 originals there was no Q. Native migration builds a protected 64-way content-addressed membership tree from the locked pre-upgrade snapshot. Each leaf has at most 64 command-hash/content-digest pairs; a null digest explicitly preserves an already-bodyless occupied identity. The HMAC anchor binds the tree root/count/height, locked original rowid watermark, and complete entry digest. Branches and leaves are fixed inventoried metadata records and remain protected. Exact lookup authenticates each bounded page and compares the exact original row/events digest; it never treats a missing page as absence. No raw private namespace is ignored by the independent global census.

The bootstrap uses 64-row keyset batches and temporary SQL sort state, not an in-memory lifetime vector or 4096 migration cap. It is atomic and not resumable. Larger migration/open latency, temporary disk use and 10k qualification remain unverified. An individual original retains existing bounded original/event-read limits. The full positive continuity census still has its separate 4096-transition/32MiB/5s limits; paged baseline membership never upgrades `LegacyUnproven` into execution continuity or restores native authority.
