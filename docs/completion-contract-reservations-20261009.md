# Central completion contract reservations — 9 October 2026

These are source-integration reservations, not activated-store, execution or release authority. Schema 9 remains the current integrated source schema; no additional schema number is allocated here. Older receipt/format bytes remain unchanged.

| Contract | Reserved identity | Integration boundary |
| --- | --- | --- |
| History import expected references | `project.history.blob-intent.v1.<project UUID>.<original request UUID>` | Integrated; original inventoried intent precedes blob writes. |
| Skill import expected reference | `project.skills.blob-intent.v1.<project UUID>.<original request UUID>` | Reviewed source pending integration and tests. |
| Durable Skill export | `project.skills.export.v1.<project UUID>.<original save request UUID>` | Original intent before chooser/create; exact original status, no saved-path replay; source work reserved. |
| Ordinary append expected references | `ordinary.archive.v1.blob-intent.<project UUID>.<original request UUID>` | Approved source work; exact successful append joins required for accounting, unmatched intents remain protected blockers. |
| Existing ordinary mutation expected references | `ordinary.archive.v1.mutation-blob-intent.<project UUID>.<publication UUID>` | Approved source work for actual content updates and existing SourceSettlement/ParallelProposal updates; exact completed update/input/binding/children join only, incomplete originals stay protected. First-domain format4 remains separately gated. |
| Selected checkpoint observation | `codeswitchos.continuation-checkpoint.evidence.v1` | Separate read-only envelope, no execution permission; native and UI qualification pending. |
| Selected non-event project export | `codeswitchos.project-evidence.v4` and matching `.tar.v4` | Preserve v1–3. Separate typed source identities and selected-source cursor/digest/count from event watermark. |

The v4 export increment supports at most 16 explicitly selected checkpoints and 1 MiB of aggregate normalized checkpoint bytes per preview. Immutable encrypted selection pages are project-owned companions in the original preview transaction, with exact original recovery before fresh source reads. It requires no new schema or blob publication. Save authenticates those same original pages under current lifecycle/access checks; the original native destination and existing save recovery remain required. Included and omitted selections must be explicit. It must not claim a complete project checkpoint census from a discovery page. Active learned memory remains omitted until its exact typed original provenance exists; already supported staged MemoryAdd export remains unchanged.

Unfinished legacy baseline captures without original lifecycle evidence remain protected recovery records. Their current authenticated Core/project/lifecycle may authorize a separate negative interruption history write, never attachment of a new lifecycle or a fresh publication. Completed exact acknowledgments remain recoverable without source or content access. This is an explicit compatibility restriction, not full legacy publication parity.

The 12 October LEARN-05 increment reserves `project.learning.memory-control.v1.<project>.<proposal>`, immutable `project.learning.memory-control-version.v1.<project>.<proposal>.<revision>`, and `learning-memory-control:v1:<request UUID>` at schema 9. The closed `LearningMemoryControl { project, proposal }` selector counts original head and immutable-version writes even after public deletion. Initialization requires the complete native namespace absence owner and publishes revision one with its exact immutable version and application-owned bootstrap companion. Controls store source identities and restrictions, never memory text, promotion or provider grants. Delete is a content-use tombstone; retained evaluation/rollback evidence remains explicitly retained until the separately authenticated lifecycle cleanup permits physical removal.

Current-only `LearningEvaluation { project }` and `LearningProposal { project, proposal }` selectors are reserved for the existing exact evaluation and proposal keys. Proposal inspection also authenticates the value-equal immutable `learning-version:<project>:<proposal>:<version>` companion from the same protected original. Neither selector can initialize an absent namespace or create an empty/default ledger. The actual retained native metadata worker warms bounded full-cut current proof; unowned legacy sources remain unavailable. Enabling, pinning or rolling back to enabled memory still requires the exact already-evaluated, explicitly promoted candidate and current source access. Editing remains a new proposal/version with separate evaluation and explicit promotion.

Memory-aware future-turn admission reserves `conversation_admission` format 2 at schema 9, guarded by application-owned `learning.memory.controls-activation.v1` / fixed command `learning-memory-controls:v1:activation`. The first real per-item control, protected activation original, and marker update share one transaction. Format 1 with retained fixed activation witnesses refuses downgrade; format 2 authenticates the exact original first control. `SUPPORTED_CONVERSATION_ADMISSION_FORMATS` uses bit N for format N; keyed upgrade backup exposes the actual optional format for centrally implemented rollback compatibility. Marker and restored records issue no live context or inference ownership. The first two-original transaction invalidates current caches until a retained native source inspection completes.


### Memory evidence export format 5 (2026-10-12)

Reserved by the integration lead: `codeswitchos.project-evidence.v5`,
`codeswitchos.project-evidence.tar.v5`, and project-owned immutable preview
companions `ordinary-chat.export-memory-selection.v1:<previewUUID>:<index>`.
Schema remains 9. At most one exact active-selection revision and sixteen exact
historical control versions, with a combined 1 MiB normalized bound. Missing
optional memory fields preserve formats 1–4 byte-for-byte. The original preview
transaction owns all pages. Save authenticates the original pages and rechecks
selected active/source/control/access/lifecycle bindings. Historical controls
are observations, not active context, promotion, or execution authority.


### Restricted reviewer native submission (2026-10-12)

The integration lead reserves runner protocol **10** for the distinct
`LearningReview { project_id, job_id, attempt_id }` scope, with nil ordinary
run/action/dispatch fields, duplex input and a hard maximum of 120 seconds.
Existing runner protocols retain their numbers and bytes. The measured helper
advertises bit 10 only together with this actual protocol handler.

At schema 9, `learning.review.submission.v1.<attempt UUID>` and fixed originals
`learning-review-submission:<attempt UUID>:<revision>` hold project-owned,
protected submission observations. The original typed global attempt remains
separate from the historical queue UUID. The native owner consumes the actual
fresh reservation once; it has no history, renderer or retry constructor.
Current settings, quota, job, scheduler, admission, account, qualification,
signed policy, Core, lifecycle and redacted evidence must agree at each input
boundary. First input intent is persisted before the native write. Original
submission reads authenticate P/Q/private footprints and cannot reconstruct an
owner or return a new dispatch permit.

The lower owner retains its original RunnerClient through uncertain launch,
attachment, output and Stop. It parses a bounded, typed proposal/omission and
continues parsing the full response tail during negative completion stop.
Terminal history stores native facts and output digests, never captured raw
stdout/stderr. A helper-joined observation alone cannot release quota, the
application-wide slot, descendant custody or project resources. Real desktop
runtime/activity ownership, settled accounting and a genuinely qualified
no-tool runtime remain separate required joins; file measurement or this
protocol profile cannot satisfy qualification.

### Native qualification original ownership and current selection (2026-10-12)

The existing `native.qualification.v1.<qualification UUID>` direct record remains byte-stable. Fresh measurement/revocation commits now attribute their primary, command and one unchanged `application:native-qualification` event to the exact `binding.projectId`, with no resources or companions. Original command IDs, measurement digest and event payloads remain unchanged. The fixed original reader authenticates protected P/Q/private content and the original event; it reports genuine pre-inventory history as ownership-unproven, never as current execution authority.

`NativeQualification { project, qualification }` is reserved as a closed **current-only** native namespace selection. There is no default, absence certificate or initializer for qualification. The current candidate must bind its exact record ID/revision/project and project inventory, and completed native inspection must detect a retained newer protected revocation even if its public head was rolled back. The historical-reader/writer increment does not itself close that currentness or runtime-qualification gate. Schema remains 9.
