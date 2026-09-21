# Exact first-use artifact consumption

This Rust-only connection selects a settled A artifact for an exact approved A→B edge, reads its encrypted immutable archive, prepares B's independent repository on the original managed volume, and keeps that same owner available for ordinary worker setup and explicit turn confirmation. It does not authorize a model call or infer runtime qualification.

## Commands and original ownership

`CoordinatorService::artifact_dependencies().change_user` records a trusted explicit User `Select`, `Withdraw`, or bounded-reason `Invalidate`. The command pins the current selected project/team/approved plan and assignment generations. Selection pins one artifact ID/version and all archive/tree digests; optional newer artifacts do not change it. The original immutable publication and common project capture receipts remain separate. Exact command retries return their original receipt; changed payloads fail. Off-selected original-project receipt reads require a current core and registered project.

`assignment_workspaces().create_with_dependency` adds a private exact input to the durable original job. Its workspace pointer is committed atomically with the original job and authenticated back to that receipt. Missing or rolled-back records fail closed. Ordinary `create` never guesses a dependency version. Existing ordinary callback behavior remains unchanged.

The additive `with_dependency_owner[_backends]` callback receives `&mut DependencyWorkspaceOwner`. The owning call keeps its original volume, mounted root, app-lock keepalive and preparation budget alive throughout the callback, including failures, status inspection, pending ACK recovery and the eventual worker turn. The callback explicitly advances preparation, borrows `execution()` only after complete authenticated consumption/allocation/job acknowledgment, and then uses existing worker preparation/confirmation APIs on that same stack. Callback return ends those handles. Returned receipts and `artifact_consumption_history` are history only and cannot resume filesystem/control ownership.

Provision/mount reuse their existing trusted lifecycle services. Errors before the mounted owner exists retain those services' existing reconciliation requirements; this slice does not reconstruct failed volume owners or replay attach. The new callback starts before dependency repository intent and physical materialization, so failures there retain the original owner for inspection.

## Exact data and fences

The five consumption records are `Intent`, `SourceAuthenticated`, `PreparationEntering`, `PreparedEvidence`, `Prepared`. A deterministic original job lifecycle command is fixed before the first possible effect. Early lifecycle intent/start ACK uncertainty is interrupted and requires reconciliation. Later retained SQL retries authenticate the exact immutable pending record first, including acknowledgment of an already committed record after Stop. They cannot rerun materialization. Lost in-lifecycle evidence acknowledgment keeps the lifecycle fence unresolved.

`RetainedDependencySnapshotMaterializer` reuses the bounded, anchored, exclusive independent Git generator in a fixed `worker-input-UUID` namespace. It preserves all snapshot bytes/modes; source-untracked files become tracked in the new independent baseline and absent files remain absent. It returns its existing observation and can lend its original held directory descriptor only after full successful verification. It has no path-reopen, cleanup, failure-to-prepared or history-to-owner conversion. Disk accounting covers worktree and repository overhead with the existing cap/reserve. Source trees are never reread; overlap checks compare authenticated original identity/path provenance against the destination's retained ancestry. Disjoint siblings on one volume are permitted.

The original common `capture_id` and its snapshot/digest remain job lineage. Allocation snapshot/digest describe the distinct actual artifact-derived initial tree. The consumption receipt binds both. Observations and B output capture open that actual initial tree through authenticated input retrieval, never by fabricating a CaptureRecord. B artifact publication includes the exact consumption pin. Candidate merging still uses the recorded common project baseline and requires the candidate's A pin to equal what B actually consumed.

One original sticky Stop and absolute preparation deadline cover archive decode, materialization, verification and acknowledged handoff. Explicit retries do not reset that budget. Successful handoff ends the preparation watchdog; it does not create or extend a worker-turn deadline. Worker cancellation/qualification remain separate existing controls. Drop closes resources without cleanup, detach, writer release or quiescence claims.

Fresh effects reauthenticate the current core, approved plan, exact edge/receipt, original job, consumption journal and held root under the shared Store dispatch gate. The bounded filesystem stage keeps that gate, matching existing preparation fencing; other core dispatch may wait during it. Atomic Stop remains independent of that gate.

## Stale enforcement and context

Worker setup binds the exact consumption receipt and artifact version into the compiled context's `artifactPins`. Admission reauthenticates those same pins and collects current dependency guards in the same transaction/dispatch lock as existing writer/model authority. A change after setup but before claim denies claim. During an active turn, the existing unconditional tick check and every input/tool write guard detect the stale edge, request Stop, and drain the original transport even when it is silent. An already-running child may still write while stopping. Unknown effects and the writer remain retained until independent quiescence/reconciliation; terminal status supplies neither.

Approved check requests and integration candidate preparation accept dependencies only with this exact physical consumption evidence. Historical reads retain original proof but do not grant current eligibility. They create no validation result, User consent, native profile, writer or model admission.

## Bounds and remaining product work

Initial scope is the existing approved two-assignment plan with one root producer and one dependent consumer, one job per assignment generation, existing 64-job application history, and existing snapshot/archive/materializer bounds. Edge changes have no product-level lifetime mutation cap; receipts use the bounded indexed latest-command read and exact original command lookup.

The existing unallocated Prepare lifecycle still excludes every unreleased writer. Real A→B first-use preparation therefore needs genuine A quiescence/release or a separately reviewed lifecycle refinement. Synthetic tests do not establish native quiescence or qualification.

The desktop must explicitly route dependent jobs through the new retained callback, retain the same Ready owner, and reach existing worker confirmation; there is no consume-only background task that drops handles before launch. The full parallel login scenario additionally requires mid-work contract change → stale enforcement → actual recipient context delivery → safe updated materialization/conflict handling → new dependent execution/check/integration eligibility. This first-use producer does not overwrite an already-used B repository or complete that later refresh path. Combined checks, their actual results, User review and apply remain required follow-ons.

## Verification

Final scoped verification passed 150 unique component/regression tests: 33 consumption cases, four dependency materializer cases, ten existing job cases, eleven worker-request cases, 55 artifact/check/candidate cases, ten managed-admission cases, five native-dispatch cases, seven native-worker bridge cases and fifteen transport cases. The unchanged three-second initialization case and six interruption cases also passed separately before the complete consumption run; these seven repeated checks are not added to the unique count. No real provider, Keychain or APFS qualification was performed.

An audit-only exporter passed once and preserved exact Rust serde bytes for an explicitly chosen older artifact, real LF/TAB/Unicode approved-plan titles, live Prepared job/progress, ended-owner history and withdrawal history. Its temporary test module and title fixture overlays were restored byte-for-byte and are excluded from the product patch. This wire fixture is data for desktop contract tests, not evidence of native execution.

Strict workspace/orchestrator all-target/all-feature Clippy and whole-copy formatting passed on the final Rust files. Functional tests ran against checkpoint v5. Subsequent changes were mechanical: four redundant reference coercions, two test-hook module relocations, two documented argument-count lint allowances, module declaration ordering and tuple formatting. Exact tested-to-final deltas and final strict compilation are retained in the component report; no timeout, authority check or behavior assertion was weakened. Only this verification prose changed after those checks.

Earlier compile failures, the zero-match filter attempt (not counted as a test pass), fixture/negative-expectation failures, the original three-second initialization failures, and first Clippy/fmt failures remain recorded separately. The initialization correction below passed the original deadline with fresh authority on every successful observation iteration. Main assembled integration and the desktop first-use journey are separate verification steps.

### Initialization polling refinement

Initialization polls bounded observations outside the dispatch gate, then takes one fresh exact launch/authority guard on every successful iteration, including silence and completion. That same guard covers at most one exact chunk write and is released before sleeping or polling again. Stop and the original absolute deadline are checked before and after the expensive guard and immediately before the write. This removes redundant within-iteration authentication without caching authority or extending any timeout. Separate new tests cover Stop/invalidation after observations, Stop/deadline during a held guard, expiry before a new guard, no gate around polling, exact control-frame writes and completed-stage deadline rejection.
