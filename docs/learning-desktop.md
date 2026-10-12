# Desktop staged learning proposals

Current status · 4 October 2026: manual proposals now have immutable paired evaluation, explicit promotion, future-turn selection and rollback. See [reviewed learning evaluation](learning-evaluation.md) and [current completion register](../PRODUCT_TRACKER.md#phase-7-complete-recall-and-restricted-automatic-learning). Restricted automatic reviewers and complete item lifecycle/search remain unfinished.

The following is the preserved **18 September component record**. Its statements about unavailable evaluation/promotion describe that original slice, not the present product.

The Learning section in Skills Hub authors User-submitted memory additions and complete skill create/patch proposals. Every source load, bundle preview, preparation, stage, history page and inspection is explicit. No navigation or mount starts a data read. The browser adapter reports unavailability.

This slice keeps proposed data out of active Skills and memory. It has no provider, evaluation, approval, activation or promotion control. Confidence/risk are User declarations. Imported history retains its original import provenance; it is not presented as authenticated model or check execution. A later evaluator/approval flow must bind the same immutable candidate/version and full source references.

## User flow

1. Choose a proposal type and write the title, rationale, declared confidence/risk and proposed memory or complete procedure.
2. Explicitly load original history sections or saved Skills and select 1–16 exact evidence references. Skill patches select the exact imported baseline version. Nothing is preselected for a new proposal.
3. For skills, choose a complete portable bundle (up to 24 MiB, 1,024 files, 8 MiB per file and 16 MiB of decoded payload), preview it, and review the file inventory. This never imports the proposed bundle.
4. Prepare validates the actual current project and immutable sources. Review the exact proposed candidate; explicitly Stage preserves it as Staged · Unevaluated.
5. Recover the original save status/receipt after a missing reply. An entered atomic commit has no cancellation promise. A retry uses the exact original command and only becomes available after the worker ends and actual absence is verified.
6. Explicitly load staged proposals, page versions, inspect original candidate/evidence availability, or draft a new version linked to the exact prior reference. Missing candidate bytes and missing source evidence remain distinct observations. Historical receipt lookup cannot recreate a preparation.

## Ownership and recovery

A child broker of SkillsBroker has separate permits and caches. Each actual blocking worker owns its permit, original service/session/BlobStore and cloned application lock, including after its awaiting IPC future is abandoned. Broker/status locks are not held across core calls. Public core readers manage their own Store gate; the adapter does not wrap a recursive gate.

Shutdown prevents work that has not claimed entry. An already entered synchronous save can finish. Navigation leaves its original preparation and command intact. Lookup samples the complete optional save state plus monotone internal epoch before reading storage, then requires that same sample before reconciling. Old absence and ABA replacement cannot settle later work. Replacing a preparation after resolved absence updates the old command's retained-preview/retry facts and native revision.

Explicit new reads first reserve a native ticket. Tokens bind broker instance, core instance/generation, monotone safe-integer ticket and read UUID. Their exact bounded query/draft identity is SHA-256 over recursively key-sorted JSON; bundle identity includes its exact input hash, checked against original bytes before parsing. Status never reserves or replays a read. One cached result and 16 recent exact tombstones are retained; older tickets are unavailable and cannot begin again. Re-reserving an expired UUID is a new explicit read identity, never recovery. Unknown reservation ACK remains unavailable; only an explicit new action may replace an unstarted reservation. There is no finite mutation/read-count cap apart from safe-integer exhaustion, which rejects without wrap.

Renderer state is API-scoped across remount and labels original projects. Independent reservation/read/status/receipt lanes can recover while initial promises remain unresolved. Accepted terminal native evidence retires original local waits; late success/error/finally cannot change newer work. Absence does not imply that a pending worker finished. Fresh preparation/staging is disabled across project revision changes; explicit historical inspection/paging remains labeled with the original project.

## Bounds and compatibility

Raw bundle requests preserve the existing 24 MiB exact UTF-8 bound. Draft metadata remains within the core 256 KiB domain; source pages are at most 16 rows. Native outputs use a counted 2 MiB serializer that rejects non-safe JSON integers without allocating a second output buffer. Skill file paths are at most 512 UTF-8 bytes and exclude controls/backslash: even 1,024 maximally quote-escaped paths plus fixed metadata and a 16 KiB sidecar fit below 1.3 MiB. History section pages have at most 16 × 16 KiB raw text; worst six-byte JSON escaping remains below 1.6 MiB plus bounded conversation metadata. Candidate metadata is at most 256 KiB; inspection repeats only 17 bounded evidence summaries. The 8 KiB envelope reserve exceeds the small read identity. Skill source list pages include at most 16 versions and four approvals per version.

Core enum evidence field spellings are preserved (including import_source and section_event_id); no generic value rewriting invents provenance. Renderer validators check exact keys, false authority flags, ordered full candidate data, original command/version correspondence, and the canonical candidate metadata/domain digest.

## Verification

Desktop verification passed all 121 distinct cases on the first attempt: 35 native cases (21 new learning cases and 14 existing Skills cases), plus 86 frontend cases (61 new learning cases and 25 Skills/API/placement regressions). Strict desktop Clippy with all targets/features, whole-copy formatting, and full desktop TypeScript also passed. All 487 native inputs and all 953 frontend inputs remained unchanged during their respective runs.

The actual encrypted-service/native producer emitted original Rust serde bytes. Frontend tests consumed the byte-identical fixture and checked its SHA-256, including complete skill create/patch proposals, immutable source references, original save recovery, and distinct missing candidate/evidence/bundle observations. The [component report](verification/learning-desktop-component-20260918.json) records the exact names, source checkpoints, raw logs, fixture provenance and terminal process handles. No live provider, GUI, credential or native qualification evidence is claimed; evaluation, approval and promotion remain unavailable.


## Versioned memory controls — 12 October 2026 source increment

The inspected MemoryAdd proposal now exposes explicit enable, disable, pin, unpin, reject, expire, delete-from-future-context, supersede and control-version rollback actions. Editing still starts a new proposal version that must be evaluated and explicitly promoted. Enabling or restoring an enabled state requires the exact already-promoted candidate and current source evidence; a control record does not promote it. Delete retains an explicit restriction tombstone and original evaluation/rollback evidence, with physical cleanup delegated to the project lifecycle workflow.

Each UI operation retains its exact native request before await. Normal results use bounded status observation and acknowledge only an actually joined publication. Lost replies do not submit a new write. Stop remains independent of inspection and acknowledgment; old-project or replacement-native-source results are not displayed as current. Control history is paged at 20 exact versions. A metadata acknowledgment releases only that completed metadata owner and conveys no inference authority.

Before preparing a comparison, the UI runs the actual retained native inspection. Cold ordinary turn preparation likewise advances native current-source proof under its original turn owner, preserving Stop, connection and writer checks before provider launch. The first genuine control atomically activates memory-aware admission format 2; old schema-9 readers refuse it and keyed upgrade backups record the actual format. An active context manifest freezes per-item restrictions, activation format, source identities and omissions, and rechecks them at outbound submission.

The focused UI result is recorded in `verification/product-completion-20261008/memory-controls-ui-20261012/results.json`: 68 tests across three files and full desktop typecheck passed. A subsequent source-switch correction passed 69 tests and typecheck; its separate `source-correction.json` retains the exact changed-file hashes. Native and installed qualification are separate. Per-item control export through the preview-bound native export pipeline remains unfinished; existing staged-proposal export continues to state that it does not establish current memory controls or active selection.


Memory evidence export now uses the retained native preview/save owner. The
Memory controls panel offers explicit historical versions and the inspected
active-selection revision. Format 5 freezes at most one active selection and
sixteen controls, with a combined 1 MiB normalized limit. Active text carries
its exact included/omitted source manifest; historical controls retain their
original stage/control/version provenance while omitting candidate bodies.
Historical controls do not assert current inclusion. The native worker warms
bounded current proofs before retaining the output registry. Save and selected
chunk reads reauthenticate original pages and exact current source/control/
lifecycle bindings; changed or unavailable evidence refuses rather than
substituting newer data. Lost replies retain original handles and partial files.
The UI freezes native methods before submit, keeps original status and Stop,
and invalidates Save on native-source replacement. Formats 1–4 omit new fields
and retain their original serialized commitments. No execution or promotion
authority is exported.

The focused frontend suite passed 54 tests across five files and TypeScript
passed. Active export requires protected current evaluation and proposal heads even
before memory-control activation; historical staged versions use their exact
protected original companion proof. Native source regressions cover actual promoted context/control export,
source loss, control drift, protected-current invalidation, lifecycle fencing,
original page corruption, duplicate recovery and bounded tar output. Those
native tests and installed acceptance remain pending centralized qualification.
