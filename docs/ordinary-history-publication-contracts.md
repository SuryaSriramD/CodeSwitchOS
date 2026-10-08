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

## Native exact-owner settlement (source checkpoint)

`prepare_archive_writer_settlement` captures an opaque native UUID, this Store
instance, the exact occupied original request, authenticated ActiveTurn value and
revision, current activation/lifecycle, and complete captured writer/activity
evidence. The retained native caller keeps its original writer/CoreSession and
reacquires a short dispatch guard for each publication; uncertain replies never
retain the global dispatch lock.

`publish_archive_writer_settlement` rechecks those captures in one write
transaction and invokes the native pure original-owner validator before publishing
only ActiveTurn=None plus its index and immutable metadata receipt. It does not
read transcript content, derive release from a turn phase, release leases or
return a Fresh capability. Ordinary activated update publication cannot clear a
Some pointer. The native caller must validate its actual current CoreSession
before every call, including a duplicate.

An exact original duplicate returns the first authenticated settlement receipt
without rechecking the newer active pointer or invoking the callback. It never
reapplies the transition. Reopening permits exact historical receipt lookup but
cannot revive an old instance-bound intent. Optional settlement metadata is absent
from ordinary receipts, preserving their serialized bytes; ordinary update receipt
lookup rejects settlement receipts.

Eight authored storage tests cover missing content/nonterminal body, native refusal,
ordinary-clear refusal, six transactional fault boundaries/lost acknowledgment,
newer-pointer replay, competing stale intent, native/lifecycle drift, and
reopen/missing-original behavior. Native original-owner proof tests are a separate
orchestrator cohort. This checkpoint has source review and formatting only; parent
qualification and actual consumer cutover remain required.

## Native new-conversation append baseline (source checkpoint)

`mint_native_archive_conversation_request` generates the conversation UUID
internally and seals a new-conversation origin into the process-local one-use
request intent. The existing `mint_native_archive_request` selects an existing
conversation; a missing selected header never acquires new-conversation meaning.
The origin has no public boolean/serialized constructor. No persistent receipt,
record or schema bytes change.

`read_archive_append_baseline` reads one bounded snapshot under the original
dispatch guard. New requires that sealed native-created origin, authenticated
current activation/lifecycle/scoped-blocker clearance, exact global request
non-inclusion and no retained request/turn namespace or discovery collision.
Existing requires authenticated matching header and active records, an empty
active pointer, closed-through equal to last ordinal, and an exact authenticated
closed latest turn (or a legitimate empty header). Header/latest bodies are
authenticated, with at most those two bounded bodies hydrated. Missing or corrupt
selected records return recovery-required, never New. First publication repeats
the metadata/origin checks inside its transaction; a prior read is no grant.

The protected request tree has no reverse conversation index. These exact checks
do not prove arbitrary historical conversation-wide absence after every locator
was removed while some different request survives. The native-generated new
conversation identity is therefore essential. Closed-through is authenticated
publication authority, not a claim that every older discovery row remains
present; older paging still detects encountered gaps. Catalog nonexistence and
range completeness never grant dispatch. Current core/access/selection, exact
native prepared input, baseline/body guards and independent admission remain
coordinator responsibilities. The claim-root revision is read again immediately
before the first actual claim; uncertain replies retain only original recovery.

Ten authored tests cover native-new/existing separation, first-publication
recheck, every discovery surface, inventory-only original survival, legitimate
empty history, missing heads and catalog tamper, held/unclosed tails, exact
closed-tail content, turn collision/foreign guard and lifecycle changes. No
native qualification or activation caller is introduced by this checkpoint.

### Authorized exact native history reads

`ordinary_history_mode` checks the current core beneath the Store dispatch guard and authenticates activation first, then the frozen source manifest. `Legacy` requires both exact readers to establish absence; format markers or missing mutable heads alone never select it. This observation must precede legacy startup recovery writes and does not initialize migration or issue a native archive session.

`ordinary_history_working_view` loads active identity, its exact original request, and header/latest content independently under the same authorized project scope. Content failure cannot erase authenticated active metadata. Its 16 MiB cumulative canonical record/body budget prioritizes active metadata and exact active content; this is not an exact heap allocation measurement. It reads no transcript page. `ordinary_history_domain` requires an exact saved project, closed domain kind and original domain UUID, preserves any authenticated legacy locator, and returns missing or damaged data as recovery-only.

`ordinary_history_fold` is a complete descending native reduction for sessionless replay/handoff builders. Its header initializer and owned accumulator callbacks must be pure, with no Store recursion or outward effects. Success requires every ordinal from the exact latest through one, matching first identity, unique request/turn identities, frozen closed watermark and unchanged full header/epoch/lifecycle/redaction. Any missing body, gap, changed scope, invalid cursor, callback failure or budget failure discards the accumulator. Maximum budgets are 4,096 turns and 16 MiB of cumulative canonical record/body bytes; callers select tighter replay/context limits. Five-second elapsed checks surround authorization, each bounded storage read and each callback. They stop further work and deny success after expiry, but cannot preempt a single blocked I/O or native callback. No result settles an execution owner, and no all-Journal reconstruction or activation caller is introduced.

### Native updates to existing internal domains

`prepare_ordinary_history_domain_update` retains the original `Arc<ProjectRunHandle>`, coordinator and BlobStore owners together with one native publication UUID, current Core identity, exact occupied request/turn and PRESENT domain baseline. It supports only SourceSettlement and ParallelProposal. The source callback must validate the actual desktop DTO and return bounded exact bytes without external effects or Store recursion. A missing domain, unknown original, historical `legacy_source`, foreign owner, changed source or non-Live request is a refusal; none becomes a first-create operation. The original opaque proposal suffix remains part of the complete parent-turn key before deterministic project-scoped hashing. It is not normalized, split again or accepted as IPC ownership proof.

The publisher checks the current Core and original native run association against both the authenticated current activity primary/companion pair and the exact immutable original registration command/events, then reads the exact original update receipt before requiring current content. A retained recipe may retry after a definite staging failure or lost acknowledgment, but cannot change its UUID, bytes, target or baselines. First publication rechecks the complete source under the same dispatch gate, stages at most a 1 MiB domain body and atomically invokes the existing Store update API. Retained source/body bytes are capped at 16 MiB. The Store supplies its own authenticated lifecycle guard; the coordinator separately compares its retained lifecycle revision under that same gate. Historical receipt recovery does not rewrite records. A settled observation or terminal project-run phase neither clears ActiveTurn nor releases a native writer.

This is an existing-record internal bookkeeping slice, with eleven authored regressions using actual retained native runs where applicable. First-create domain origin anchors, renderer-command global occupancy, policy/handoff mutation, preserved historical-locator updates and the full consumer cutover remain separate gates. Direct-chat journal format 4 is centrally reserved for the future domain-origin contract; this slice changes no format, schema, activation initializer or production activation caller. Legacy activated format 3 must remain read-only when that incompatible contract is introduced. Recognizing a future format never certifies producer readiness.

### Fixed SCM retained-family census and schema 8

Schema 8 adds only `events_kind_sequence(kind, sequence)`, required for bounded discovery of the three original SCM event kinds independently of unrelated chat history. Migration preserves original records and receipts; an already-present valid index is accepted for older fixture/source compatibility, but missing, reordered, partial, unique or differently collated index definitions in schema 8 refuse open/read. Existing pre-open upgrade backup remains the production startup path. Older binaries limited to schema 7 reject the new user_version. This schema change neither emits reserved direct-chat journal format 4 nor activates ordinary history.

`observe_scm_operation_keys` captures the fixed native SCM namespace beneath the caller's original Store dispatch guard. Candidate keys are the bounded union of primary command/projection/inventory keys, canonical `scm:<UUID>:<revision>` command/inventory/commit families, malformed retained anchors and fixed-kind event-only survivors. A candidate is never an owner. Positive family evidence requires every retained command to authenticate, complete contiguous numeric revisions, canonical original IDs, matching current head and original attribution, and authenticated schema-1 events. Inventory-only revision 10 prevents a coherently restored revision-9 body/head from being considered latest. Missing originals, malformed interior IDs, missing revisions and overflow are unproven; a later aggregate cannot backfill original authority.

The nonserializable observation retains authenticated numeric-order records/events, the original/latest evidence, and raw execution projection consistency bytes. Its keyed seal includes the exact Store instance. `validate_scm_operation_keys` rechecks the captured sources without issuing admission, settlement, restore or all-writer authority. Native code must validate SCM request/owner/stage semantics and compare the exact complete event union and execution owner set. Other producer domains remain explicit blockers.

Bounds remain 4,096 candidate operations, 4,096 retained receipts per operation, 4,096 SCM events, and the existing cumulative 32 MiB/five-second read budget. Candidate overflow refuses; event overflow explicitly returns incomplete coverage and cannot count as an empty domain. These lifetime-family bounds remain a qualification limit. Eleven authored storage regressions cover actual 11,000 unrelated events, original-only retained proofs after reopen, missing/rolled-back heads, malformed/gapped families, event-only evidence, exact observation tamper and both overflow paths. Two additional migration tests cover older schemas and damaged index refusal. No native checks or actual backup/package effects were run in this source checkpoint.

## Private domain-origin contract for reserved journal format 4

The additive `ordinary_archive_domain_origins` module retains private authority
constructors. The new public Store methods require an opaque process-local
`ArchiveDomainOriginScope` with no production issuer. They do not change default
journal format 2, current activated format 3, normal activation output,
used-request claim rules, or any native producer. Format 4 remains reserved;
existing format-3 reads and writes retain their current behavior during this
implementation phase. Merely registering the APIs does not qualify activation.

For SourceSettlement and ParallelProposal only, the gated first publication
atomically writes its ordinary update parent and domain child together with
fixed original `ordinary.archive.v1.domain-origin.<kind>.<project>.<domain>`
and `ordinary.archive.v1.domain-source.<kind>.<project>.<domain>` primary records.
Each original command ID equals its fixed primary key. The protected origin
contains exact original request identity, epoch, first parent/child identities
and domain-separated source/record/publication digests. It contains no raw
source key, suffix, body or BlobRef. The project-owned source retains the exact
full proposal map key, including the entire opaque suffix, and any provable
legacy source locator without normalization. SourceSettlement derives its
identity from the original turn. No fictitious request/turn or new global
request claim is created for auxiliary records.

The private preparation validates the occupied original receipt and exact first
bound domain child; apply rechecks the original request, lifecycle, epoch,
first parent and first child in the caller's transaction. The source and origin
writes contribute to the existing aggregate publication budget. Fixed original
lookup precedes mutable-head interpretation, so command-inventory-only and
commit-only survivors cannot become unused. The typed read distinguishes vacant
accounting, present records and recovery. Vacant accounting alone is explicitly
not a format-4 first-create permission. After private source deletion, protected
origin occupancy and exact original receipt recovery remain; an exact retry
neither republishes content nor creates a claim.

Legacy preparation additionally rechecks a sealed frozen source item, exact
canonical body and complete retained locator. This is frozen-source association,
not retroactive native ownership: proposal parent association still requires the
native immutable registration/owner validator at the future publication seam.
Unknown or conflicting origins stay quarantined. No legacy seed is Fresh.

Before production registration, the complete origin accounting/upgrade must
cover every frozen legacy item and retained native publication/child, including
orphan evidence, with origins or explicit scoped blockers and no unexplained
holes. The format-4 initializer must bind that accounting to activation; all new
intent/first-effect writers must require the compatible contract while format-3
content and exact historical receipts remain readable. SourceSettlement and
Proposal first-create DTO callbacks receive `domain: None` only after the
private origin/fence proves new creation is allowed, never from a missing or
corrupt read. Updates retain the original source locator. Renderer-facing
policy/handoff command alias occupiedness is a separate unsolved contract.

Ten source-only fixtures exercise fixed-origin privacy/ownership, transaction
rollback points, lost acknowledgement without replay, source deletion,
retained-only original anchors, exact identity/kind/body/parent refusal,
unanchored existing-domain recovery, sealed legacy source/body/provenance and
lifecycle revocation. These fixtures are authored, not locally executed; the
integration parent owns native qualification. No real activation, provider,
backup or installer effect is performed by this checkpoint.

### Gated atomic first-domain publisher

`prepare_archive_request_domain` derives the domain key from the exact occupied
original and closed `ArchiveRequestDomain` parameter, freezes at most 1 MiB of
body bytes, and mints one publication UUID. Preparation does not write blobs or
Store records. Its nonserializable scope binds the Store instance, original
request, epoch, exact activation/accounting witnesses and lifecycle capture.
There is deliberately no production scope issuer: complete frozen/native origin
accounting, real original native association, and pure desktop DTO validation
remain required before that issuer can exist. The body-object check here is a
storage bound, not native DTO or ownership validation.

`publish_archive_request_domain` authenticates that same retained recipe and
recovers both the protected fixed origin and original update parent before
reading private sources or staging blobs. A missing protected original never
becomes a retryable new domain. New work rechecks scope, occupied request,
lifecycle, applicable blockers, exact domain vacancy and bodies, then commits
parent, child, private source and protected origin in one transaction. Origin
metadata joins the existing aggregate byte/dependency budget. There is no Fresh
claim, provider call, writer reservation or native release. A precommit failure
may leave an ordinary orphan blob; the same exact recipe can retry. Lost commit
acknowledgment returns the original receipt without reapplying changes, including
after intentional private source/content removal.

The generic update integration checks format4 only after exact receipt recovery.
It rejects raw first-domain changes and requires authenticated existing origin
and source, exact original request/derived ID, epoch, and unchanged legacy
locator. Fresh-request publication likewise cannot attach a raw format4 domain.
Format2/3 behavior is retained. Handoff/policy creation and renderer command
alias occupancy are not supplied by these request-bound APIs. Production
format4 emission and read-only compatibility treatment of prior activated3
stores remain disabled until the complete migration/consumer contract lands.

Eleven additional authored Store tests cover preparation without writes, four
atomic receipts, rollback at each boundary, same-intent lost-ACK recovery after
private cleanup, protected proof loss, Store/guard/body binding, accounting or
lifecycle changes, competing original intents and generic format4 bypass
refusal. Tests use an explicit private synthetic accounting witness on an
already-open Store; this fixture is not complete accounting or supported
format4 activation. No native checks or real store effects were run locally.
