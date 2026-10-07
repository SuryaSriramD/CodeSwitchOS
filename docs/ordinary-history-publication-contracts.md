# Ordinary history publication and bounded readers

This schema 7 source checkpoint is **unvalidated** until its focused tests, full storage suite, strict Clippy, and integration consumers pass in the coordinated native run. It extends the separately validated dormant schema 6 records/claims; it does not activate an archive, seed legacy sources, remove journal limits, or authorize provider dispatch.

## Atomic original authority

`publish_fresh_archive_request` publishes a protected request primary at the raw request UUID, one full typed binding event, deterministic subordinate primary commands, discovery rows, and the sparse used-request root in one immediate transaction under the dispatch and authenticated active lifecycle guards. Only the original successful commit returns the non-cloneable Fresh claim. Lost acknowledgement returns historical Existing on replay. A separate current-process native intent capability is still required before any new submission; restored stored roots cannot prove that later omitted UUIDs were unused.

The protected request contains identity/provenance and a publisher-derived canonical binding digest. The complete binding event and each content record are project-owned, including all BlobRefs; they are eligible for project cleanup. Parent protected metadata contains no prompt, title, paths, output, or resource references. Exact Redacted recovery authenticates the occupied request and minimal deletion tombstone before reading any removed binding/content.

`publish_archive_update` only returns a historical receipt. Its original occupied request, lifecycle, activation, current primary records and revision checks share one transaction. It cannot use an old request to mutate another conversation or clear a newer active pointer. Existing generic one-primary fingerprints and receipt shapes remain unchanged through the transaction-only commit-engine extraction.

Every subordinate primary binds the original publication UUID, ordinal, complete projection, expected revision, ownership and resources. Current heads authenticate their retained original primary receipt, protected parent digest and exact binding record. Mutable locators and indexes never substitute for original authority.

Bounds apply to the aggregate publication: at most eight primary records including internal catalog/active heads, 64 dependent guards/records, 1 MiB metadata per value/binding, and 8 MiB total commit material plus unique authenticated body bytes. Database and BlobStore key identity must match. Referenced bodies are authenticated before the transaction writes any record.

## Readers and discovery

Exact conversation headers include total and closed ordinals, immutable first-turn identity, catalog metadata and history redaction generation. Empty imported/continuation headers legitimately use no first turn and zero ordinals. Active controls are separate durable records: explicit None is known empty, missing expected records are recovery-required. Closing visible history never proves native writer release or external settlement; the original active pointer may remain after a turn closes.

Public methods are `read_archive_conversation`, `read_archive_active_turn`, `read_archive_domain`, `archive_turn_page`, `archive_catalog_page`, and `archive_active_page`. Exact request recovery remains `read_ordinary_archive_request`. They return history or typed recovery states, never admission authority. Domain bodies remain validated by their native domain DTO consumers; the closed storage kind fixes namespace and project ownership.

Turn pages are newest first, bounded to 100 records and 8 MiB aggregate bodies. Authenticated cursors freeze the closed through-ordinal and bind project, conversation, lifecycle, activation epoch, redaction generation and page size. Later appends and active body updates do not invalidate older pages. Ordinal gaps or mismatched original proofs fail closed.

Catalog and active queries accept at most 64 project IDs resolved by the native caller's access scope. Storage authenticates all requested project lifecycles before SQL filtering/ranking/limit. Returned rows are checked against exact authenticated typed original records. Catalog filtering is literal case-folded title matching plus typed provider/conversation filters. Listing metadata mutations invalidate catalog cursors; body-only updates do not. Active membership has a separate protected count/generation and bounded index, independent of closed history. Completed unfiltered catalog/active traversal checks retained counts, including missing-tail detection.

Discovery health means returned records were authenticated. Full adversarial filtered range completeness is not asserted; encountered corruption/missing rows produce `DiscoveryRepairRequired`. Empty discovery never establishes request non-use. Startup must finish its bounded active traversal and retain independent native execution-owner recovery; a closed phase or absent catalog row is not writer-release evidence.

## Remaining activation gates

No public initializer or real-store activation is added. Required next work is authenticated frozen source coverage for all journal/outbox versions, historical-only seeding including orphan retained inputs, resumable checkpoint proofs, explicit restore quarantine/current-process freshness, and conversion of every send/Stop/reply/status/helper/evaluation/handoff consumer. Live empty-conversation metadata publication needs its own authenticated project receipt or must be bundled with first-turn publication. Schema 7 is the compatibility fence: old schema 6 binaries must reject upgraded stores; rollback uses an authenticated pre-upgrade backup.
