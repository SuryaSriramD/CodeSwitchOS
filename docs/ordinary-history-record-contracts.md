# Dormant ordinary-history record contracts

This additive schema-6 slice reserves `ordinary.archive.v1.*`. It supplies closed record shapes, exact historical reads, metadata-only redaction tombstones and migration checkpoint contracts. It does not publish production conversation records, seed the request tree, activate migration, change existing chat limits, erase content or admit work. Synthetic tests alone create occupied archive fixtures.

## Records and ownership

| Key | Record | Ownership |
| --- | --- | --- |
| `ordinary.archive.v1.request.<request UUID>` | Original request/project/conversation/turn UUIDs, descriptor digest, live/frozen-journal/retained-input provenance | Application **and** owning project; no blob resources |
| `ordinary.archive.v1.conversation.<project UUID>.<conversation UUID>` | Conversation identity and encrypted metadata-body reference | Owning project and referenced blob |
| `ordinary.archive.v1.turn.<project UUID>.<turn UUID>` | Original request identity and encrypted turn-body reference | Owning project and referenced blob |
| `ordinary.archive.v1.redaction.<request UUID>` | Original identity, deleting lifecycle generation/revision/command ID, `ProjectDeletion` reason | Application **and** owning project; no blob resources |
| `ordinary.archive.v1.migration.<copy epoch UUID>` | Source manifest/checkpoint contract | Future publisher must assign protected metadata ownership |

Protected records contain no prompt, title, output, paths, private deletion preview or blob references. Mixed application/project ownership is intentional: existing claim storage requires project attribution, and these rows must never become project-exclusive cleanup candidates. Content bodies remain separate. The bounded body contract accepts at most the existing 8 MiB commit ceiling; future native body readers must preserve current prompt/event/request/context limits and validate their complete domain DTO. A conversation body must not become another growing array of turns.

`read_ordinary_archive_request` holds the native dispatch gate, authenticates the occupied global claim and its original protected receipt, and independently authenticates current turn metadata and encrypted blob bytes. It returns `Present`, `Redacted` or `RecoveryRequired`. A retained input that never had confirmed journal acceptance stays recovery-only even when some turn content exists. Missing bodies, missing mutable/immutable content locators, damaged authority and malformed records never become fresh identities. Cross-project identity conflicts and operational I/O failures remain errors. This read result has no execution capability.

Current exact content heads require their own retained immutable primary receipt. This slice introduces no production publisher because the eventual atomic claim transaction needs a per-record immutable change authority for all conversation/turn/index companions. A mutable companion pointer alone cannot prove the latest record. Final cutover must supply that bounded authenticated index rather than independently committing user-visible records around a claim.

## Tombstones and retained lifecycle authority

`tombstone_ordinary_archive_request` authenticates the actual latest lifecycle command, its current projection and inventory before writing. It accepts only a deleting lifecycle, and binds the observed revision into the tombstone transaction. A caller-supplied revision or an unowned legacy lifecycle projection is insufficient.

The lifecycle receipt is deserialized with `deny_unknown_fields`; its complete permitted body is `schema_version`, `project_id`, `generation`, `state`. Its original command and current projection inventory must also have no resource references, so retaining the proof cannot retain a private preview blob indirectly. The tombstone retains only metadata references to that original authority. Future deletion must preserve this minimal authority receipt and its inventory, while keeping private preview/confirmation manifest bodies separately owned and erasable. Consent/operation digests may need a separately versioned minimal authority contract; they are not inferred by this slice.

Tombstone publication occurs before any future content cleanup. This API performs no cleanup and returns no permission to erase data. After a tombstone, exact reads suppress the body, even while the original ciphertext still exists. Exact tombstone retries return the same historical receipt. Neither redaction, reopening nor restoring a backup removes the global occupied identity or creates another fresh claim.

## First complete ordinary-history cutover

1. At startup, finish or explicitly account for legacy imports from `desktop.conversations.v1.<project>` and `desktop.conversation.v1.<project>.<conversation>`, and recover interrupted v1 journal work. Freeze `desktop.direct-chat-journal.v1` at an exact immutable receipt, revision and digest before enabling new work. Page all journal command versions through that boundary to cover historical request identities as well as the current snapshot.
2. Independently freeze `ordinary-chat.outbox-stage.v1` at its exact stage revision and source receipt. Include every original request UUID from staged input, including orphaned or pending input not visible in the journal. Keep `ordinary-chat.journal-backfill.v1` and its existing evidence watermark unchanged: historical evidence recovery and current-state copying are different processes.
3. Copy bounded pages of protected request metadata, conversation/turn bodies, catalog indexes, handoffs, source settlements, policies and proposal receipts. New source seed receipts bind the frozen legacy source digest; they do not rewrite original receipt bytes or relabel shared legacy ownership. Conflicting IDs, unknown shapes, missing source versions or incomplete ownership block progress. Historical seeds and migration checkpoints cannot yield `FreshRequestClaim`.
4. Validate every source cursor, copied-record count/digest, occupied-ID coverage and catalog/body mapping against the frozen manifest. Only after consumer conversion may a separately implemented authenticated activation transaction switch the archive epoch. Seeding must never expose usable nonmembership, and active reads may not fall back to v1.
5. Move fresh claim acquisition after pure validation and before side-effectful peer-copy creation, evaluation-grant claim, writer reservation, project-run registration or provider submission. Native admission must consume the fresh claim together with current policy/account/runtime/spending authority. Later failures remain occupied failed/unknown records. Lost responses and historical retries can only recover the original result.

| Consumer | Required conversion before activation |
| --- | --- |
| Send/duplicate recovery | Global exact request lookup and atomic protected claim + record/index publication |
| Stop/reply/provider effects | Exact active-turn ownership, original reply identity and independently retained outcome fence |
| Status/UI acceptance | Active controls plus an explicit exact request receipt independent of loaded history pages |
| Catalog/history/UI state | Indexed keyset pages, query/epoch/revision-bound cursors, deduplication, preserved drafts/settings/scroll |
| Settings/Skill/native session | Exact conversation/turn reads and updates, preserving original requested/launch settings and Skill receipt |
| Helpers/parallel proposals | Original parent/run relationships and separately keyed proposal receipts |
| Evaluations | Exact immutable evaluation conversation/first-turn identity and original claimed-arm state |
| Handoff/continuation | Exact preview/verify/create/cancel receipts, source settlement, destination binding and failover policy |
| Legacy import and startup | Bounded migration/recovery with no whole-history reconstruction after activation |

Schema 6 suffices for these dormant projections and contracts. Final activation requires a centrally allocated newer schema fence because a legacy-only schema-6 binary cannot recognize future archive authority, plus the authenticated record/catalog indexes needed for bounded reads and atomic publishing. No new schema number is allocated here.

The migration manifest's UUID is a **copy epoch**, not an admission epoch. Its only restore policy is `HistoricalOnlyUntilNativeFreshness`: an old backup cannot prove non-use of request UUIDs created after the backup. Final admission must establish a new native admission epoch and current-process freshness capability, or equivalent restore quarantine. An authenticated old root or renderer-supplied UUID is insufficient.

Release gates include interruption at every migration/activation boundary; omitted/duplicate/conflicting pending IDs; missing/reverted heads and source receipts; tombstone-before-cleanup and restore; lost accept/reply acknowledgments; cross-project UUID reuse; concurrent native admission; active Stop/reply across history paging and navigation; helper/evaluation/handoff parity; and 129th-conversation/101st-turn acceptance without whole-journal loads or rewrites. Remove the 128/100 caps only after these consumers and gates pass. Independent 4096 writer/activity/SCM, 64 check/application and 32 evaluation/rollback limits remain separate work.

The current implementation is still dormant. Its unit tests validate record/authentication/tombstone behavior; they are not installed desktop, provider, full deletion or end-to-end cutover qualification.

The retained [verification evidence](verification/product-completion-20261007/ordinary-archive-records/result.json) records 14 focused archive tests, seven latest-primary authentication tests, the full 291-test storage suite (two existing ignored tests), two compile-fail documentation tests and strict storage Clippy. The initial standalone compile failure and its explicit UUID serialization dependency fix are preserved with the successful runs.
