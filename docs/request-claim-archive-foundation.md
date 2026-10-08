# Dormant ordinary-request claim archive

This schema-6 storage foundation implements the authenticated used-request map required by EVID-03. It does **not** replace the ordinary-chat journal, activate a history cutover, remove a lifetime limit, enable inference, or complete project deletion. Production stores migrate to empty, unavailable claim tables. There is no production initializer; only synthetic tests seed an empty authenticated archive. Legacy and pending request coverage must be proved by the later cutover implementation before one can be added.

## Atomic identity and current authority

The persistent sparse Merkle tree uses a domain-separated SHA-256 of the global request UUID as its 256-bit key. Project identity is a leaf value, so another project cannot reuse the UUID. Each occupied leaf retains original project/conversation/turn identity, request-descriptor digest, original projection/receipt reference and projection digest. Content-addressed branches include their exact depth. A canonical empty hash is the only nonmembership proof; a missing nonempty node, altered leaf or missing original receipt is a recovery error.

`inspect_request_claim` performs bounded authenticated reads and returns unavailable, an unused observation at an exact epoch/root revision, or a retained receipt. It never grants dispatch. Cross-project occupied identities produce a generic conflict without exposing their content.

`commit_with_request_claim_with_dispatch` retains the caller's native dispatch guard and rechecks the project lifecycle and current archive root inside the existing domain transaction. Primary records, locator companions, events, immutable original receipt, inventory, new tree nodes, immutable root and root locator commit together. The added root event binds the tree transition into the existing inventoried request fingerprint; preexisting generic commit APIs and fingerprints are unchanged. Only a successful first commit returns the non-cloneable, non-serializable `FreshRequestClaim`. It is consumed into identity and is not provider or writer permission. A duplicate or lost acknowledgment yields history only.

Claimed primary metadata is bounded to 1 MiB, matching the existing authenticated metadata reader; larger future turn bodies need authenticated encrypted blob references. Tree/root write bytes are charged to the existing 8 MiB aggregate commit budget. Neither the generic byte cap nor the 64-companion limit is increased.

The current root must match the latest retained root event in the existing immutable event journal, its authenticated original inventoried command, the root-table record and locator, the root-table sequence high-water and the preceding root digest. Root bodies carry a domain-separated HMAC derived from the encrypted Store key. An older self-consistent locator is insufficient. Latest-event discovery uses a dedicated partial index; a tree proof/update reads at most one 256-level path. Coherent rollback of an entire encrypted store remains a separate backup/recovery boundary and is not claimed to be prevented by a Merkle tree.

The dedicated tree/root tables contain protected application replay metadata, not user prompts, raw output, credentials, file content or blob references. Domain records and the root event retain their existing inventory claims. These new protected tables do not make ownership or physical-blob inventory complete and may not be independently cleaned up. Future deletion must retain the occupied claim and supply an authenticated content-redaction/tombstone contract. This increment treats missing or altered original content as recovery-required; it does not implement that redaction contract.

## Compatibility and remaining integration

Schema 6 rejects older binaries and participates in the existing authenticated pre-upgrade backup gate. Encrypted SQLite backup/restore includes nodes, root journal and locator; reads of restored claims produce historical receipts and cannot recreate a first-claim value. All original receipt bytes remain unchanged by migration. Synthetic old-version fixtures remove the dormant new tables before lowering their schema, preserving realistic migration tests.

When assembled with the file-operation increment, schema 6 also fences its new `native_file_operation` execution-owner field. Older readers do not understand that authority distinction and must reject this schema; a binary rollback must restore its authenticated compatible pre-upgrade backup rather than reopen the newer store. No second schema migration is required for that field. That native file-operation integration is qualified separately from these storage tests.

The next increment must supply an authenticated frozen-source migration, complete occupied-ID coverage including orphaned input/pending claims, per-conversation/turn records and indexes, bounded validation and atomic activation. Every native/desktop consumer must switch to exact/paged history before the 128-chat/100-turn caps can be removed. Execution/SCM/check/application/evaluation archives remain separate work. A production admission path must consume the fresh identity together with independently authenticated account/runtime/policy/spending authority and retain its lost-submission recovery fence.

Focused tests cover dormant refusal, atomic rollback and lost replies, retained exact recovery across newer roots/reopen/backup/restore, competing Store instances, UUID scope/conflicts, stale negative observations, lifecycle deletion, missing/forged nodes, altered receipts, omitted generic command IDs, removed latest authority and reverted locators. The source intentionally retains existing performance deadlines and generic receipt behavior.

### Captured native ownership inputs (source checkpoint)

The fixed writer observation now carries read-only authenticated original/latest writer proofs, original deterministic activity-registration receipts and exact events with independent ownership status. Missing or un-inventoried originals remain `Unproven`. Command attribution and primary/event attribution are distinct. The complete `application:direct-chat-reservations` stream is read directly with an explicit 4096+1 overflow check; it does not use the ordinary replay API's 1000-row clipping. Event-only candidates remain visible, including unproven rows. Exact event schema versions and retained raw command/inventory bindings participate in the observation seal.

The same snapshot also captures the raw `execution.authority.v1` projection as a consistency input. It does not authenticate that aggregate companion as globally latest. Native settlement must come from the per-run original/latest primary evidence and complete source/activity association. The nonserializable capsule seals all captured values, and its later recheck reads the entire fixed key/event scope and exact command/event/projection/inventory state again. Authentication errors become explicit unproven evidence; malformed or oversized inputs, resource exhaustion and database errors fail the whole observation. Existing 32 MiB aggregate read and five-second budgets remain. No classifier verdict, lease, grant, mutation, activation or historical replay capability is created.

Native candidate discovery also covers fixed original writer and activity-registration command ID namespaces in the command primary index, retained command inventory and retained inventory-commit indexes. Writer UUID range jumps cover all revisions without a lifetime scan. Each observed family's first/last retained anchors and deterministic original are sealed; malformed retained IDs remain unknown candidates. The complete original activity-association event namespace is separately captured with an explicit overflow bound. Loss of all writer/current registry/event bodies cannot produce complete absence while an original command anchor survives, and original association events remain candidates even after registration receipts disappear. These are conservative discovery inputs, never retroactive ownership attribution.

Positive native settlement additionally requires complete retained writer-family receipt accounting. For each potentially authenticated latest writer, storage reads the union of exact family IDs across all three retained receipt indexes, authenticates every original and checks canonical IDs, matching primary revisions/ownership, no original beyond the current head, and a contiguous range from revision one. A retained inventory-only numeric revision 10 therefore defeats a coherent rollback to revision 9 even when lexical extrema are 1 and 9. A missing or malformed intermediate also makes the latest evidence `Unproven`. Accounting is capped at 4096 distinct original receipts per family under the same aggregate 32 MiB/five-second budget; overflow remains a protected unknown owner. Discovery is bounded indexed seeking; positive settlement can perform historical family work. This additional cost and legacy-family limitation are explicit and still require workload qualification.

### Protected scoped quarantine accounting (source checkpoint)

Canonical format 1 uses two immutable ordered B+trees: an original-quarantine UUID ledger, and scope counts. Every page commits its format, archive epoch, frozen manifest digest, tree kind, ordered entries or child ranges, height and entry count. Child references bind SHA-256 content digests and exact first/last keys; missing pages, changed pages and inconsistent ranges are integrity failures. Fanout is 32, depth is bounded at 12, individual pages at 128 KiB, and one update stages at most 96 metadata pages under the unchanged aggregate 8 MiB commit limit. Pages are protected application metadata with no content blobs or private source text. Their original receipts and current root references survive content cleanup.

An optional `accounting` extension in the MACed migration body checkpoint preserves all prior serialized receipt bytes and MAC inputs when absent. The resumable builder freezes the exact original body-publication revision and command, visits every contiguous original receipt through that watermark, and reopens every quarantined exact source item to verify its existing item commitment. It records original UUID/revision, source/item digests, reason and scope, never rewrites the original request/claim/quarantine receipt, and reconciles the observed count against the frozen body total. Parent checkpoint, immutable pages, claim-root advance and identity anchor share one transaction. An explicit empty accounting record is required for empty sources; incomplete accounting never yields a clear-scope observation.

Scope keys distinguish application-wide blockers, project-wide blockers, conversation blockers, and a project cleanup rollup. `OwnerEvidenceRequired`, `ParentRunEvidenceRequired`, `OwnershipUnknown`, and every unresolved ActiveTurn start application-wide. They cannot be narrowed merely from observed legacy project labels or turn phase. Other content-only quarantine can use its exact observed conversation/project. Conversation reads/admission eventually need application+project+conversation counts; project cleanup needs application+project rollup. Authenticated point absence comes from the ordered tree root and ranges, never an empty SQL catalog. Exact quarantine lookup also authenticates its retained original metadata receipt. `ArchiveScopedBlockers` is an opaque recheckable read observation, not a freshness or execution capability.

This checkpoint implements accounting and read contracts only. It provides no quarantine resolution publisher, activation initializer, native admission integration, source cleanup or changed execution fences. Independent native ownership proof must later atomically resolve/narrow each original UUID with the same captured evidence rechecked inside its publication transaction. All reader/writer/admission/cleanup consumers must consult the corresponding scope proof before activation can permit unrelated verified fresh work. Source-item reopening currently reparses one bounded original journal per quarantined item; metadata reads/writes grow with tree depth. That migration amplification is explicit and unqualified for 10,000-entry histories, and is not used by live transcript paging.

### Native ownership quarantine resolution (source checkpoint)

`prepare_archive_ownership_resolution` creates an opaque, process-local native
intent from complete frozen conversation coverage, the complete bounded retained
native-writer capture, and the activity registry anchored to its latest primary.
`resolve_archive_owner_quarantine` rechecks those exact capsules, complete source
accounting, original quarantine, and active project lifecycle in one immediate
transaction before invoking a native pure classifier. The classifier must not
call Store recursively or derive settlement from transcript phases. Storage
accepts no serialized decision input. Missing activity evidence permits only an
application-wide Unknown result; an active request must be an exact covered
FrozenJournal original, including when its closed body is absent.

The transaction publishes the metadata ActiveTurn record when classification is
positive, the original quarantine's latest resolution, authenticated scope counts,
body cursor, and protected claim/identity root. Unknown preserves or widens the
blocker; proven multiple original owners can narrow it to their conversation.
The original quarantine and first request receipt are immutable. An identical
intent after a lost acknowledgement returns only its original historical receipt,
before stale-current-state checks, and never reapplies its ActiveTurn pointer.
A new complete audit and native intent can revise the latest bookkeeping after
native evidence changes; old receipts remain historical.

The complete source scan authenticated the interpreted original bytes. Resolution
rechecks its retained frozen range/root/source-chain commitments, rather than
rereading every legacy body. Each latest resolution retains a metadata-only digest
of the captured native writer/activity snapshot. Final activation must fence native
producers and require every narrowed/resolved owner entry to match a final current
snapshot (or re-audit it); prior resolution is not perpetual writer settlement.
This slice does not activate archive mode, mint a fresh request, release a lease,
relax a history cap, or prove freshness after restoration of an older backup.

Nine authored storage regressions cover atomic pointer/ledger publication,
missing closed content, conservative scope transitions, missing activity/unknown
request rejection, six transaction fault stages and lost acknowledgement, changed
native bytes and deletion, exact reopen/tamper handling, new-audit widening, and
stale parallel intents. They await central native validation.

### Native activation and fresh request sessions (source checkpoint)

The storage cutover producer is now callable, but no production caller is enabled.
A sealed sequential scan visits every original quarantine ledger entry in pages of
eight, verifies original receipts and latest resolution bindings, and reports stale
original quarantine UUIDs. Finish requires complete source/body/accounting coverage
and a current rechecked native writer/activity capture. Any narrowed or resolved
owner entry must match that capture; explicit protected unknowns remain blockers.
No serialized ready flag or caller-provided source slice substitutes for the scan.

`activate_ordinary_archive` rechecks readiness, native captures, frozen roots and
exact ActiveTurn/scoped-blocker membership in one immediate transaction. Its pure
native callback must independently validate the current CoreSession, account for
all native owners, and consume the real borrowed startup producer-quiescence fence.
The query list is selection metadata only. Missing activity is not an empty domain;
unknown native owners require actual application-wide blockers. A held ordinary
owner requires its exact original ActiveTurn or an applicable blocker, regardless
of terminal transcript phase. Exact activation retry returns the original session
without rerunning or reapplying the callback; native broker/core checks therefore
also precede the Store call. No callback may call Store recursively.

Activation atomically publishes the protected activation/body/identity/root receipt
and advances `direct_chat_journal` format 2 to 3, retaining schema 7. Older schema-7
binaries expect format 2 and refuse the activated store. Keyed open, backup inspection
and restore authenticate the original activation for format 3. Recognized format
constants do not claim that every application consumer is ready; the production
binary capability stamp must still report activation unsupported until qualification.
`read_archive_activation_with_dispatch` exposes only epoch, activation UUID and the
frozen outbox-stage prefix revision. It is not execution or restore authority.

`ArchiveNativeSession` is bound to the current Store instance and authenticated
activation. It can mint a nonserializable, one-use `ArchiveNewRequestIntent` with
a new native UUID; activated Fresh publishing requires that original intent.
Historical or renderer-chosen UUIDs cannot enter the raw Fresh path. Reopen and
restore reject old sessions/intents even when an older backup omits a later request.
Restored roots still cannot prove historical non-use or settle external effects;
new native sessions must pass the independent runtime/admission fences. Exact old
receipts remain historical. Native helpers/evaluation must retain their logical
attempt and original grant on lost replies rather than silently mint a new request.

FrozenJournal originals can receive guarded updates after real activation without
rewriting their first protected request receipt or pretending the migration
identity descriptor was a live-input fingerprint. Existing non-domain records
must already be present. Scoped blockers fence fresh/updated publication and
new metadata/tombstone cleanup; native read/admission/physical-cleanup consumers
still need their corresponding integration. The retained frozen root keeps these
scope proofs readable after live requests advance the global used-request tree.

The scanner has bounded metadata pages and unchanged commit budgets; final native
capture retains its existing 32 MiB/five-second limit, and requested scope/active
lookups separately cap 4096 selections, 32 MiB returned projections and five seconds.
Workload timing remains unqualified. Sixteen authored tests cover scan gaps,
current owner drift, explicit scope membership, native callback refusal, six fault
stages/lost acknowledgement, prepared Fresh, advancing live roots, deletion,
activation loss, format downgrade/forgery, evidence offsets, backup/reopen
freshness, and an activated migrated-header update that leaves the first request
receipt and closed turn bytes unchanged. No native tests ran in this worktree for this checkpoint. All ordinary,
helper, evaluation, handoff/domain and outbox consumers must be converted together
before enabling the caller or removing existing history caps.
