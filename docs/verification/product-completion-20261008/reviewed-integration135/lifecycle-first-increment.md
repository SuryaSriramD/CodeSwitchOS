# Proposed first lifecycle increment: protected reads under existing format1

This is a source-level design, not authorization/reservation of a schema, namespace, lifecycle transition, erasure operation, or rollout marker. Root native134 remains frozen. No production source is changed.

## Decision

Yes: the current binary can close the lifecycle public-locator fail-open under existing project_lifecycle format1 without writing any lifecycle row, activating a new format, or enabling deletion. The first increment is a native bounded read owner and cheap same-source consumer checks. Preserve Active generation0 only when a completed **protected absence proof** exists; an uninspected/missing public head is unavailable. Do not treat a format1 marker as proof of legacy absence. Older binaries remain outside this new guarantee, because no Store-opening fence changes in this increment.

For this first increment, prefer typed proof of existing absence over automatic Active1 initialization. It avoids changing project generations, creating a new lifecycle producer or rewriting legacy metadata just to repair the reader. A later explicit initializer/transition/deployment fence needs separate central review.

## Closed source and native owner

Proposed selector: `NativeNamespaceSelection::ProjectLifecycle { project: Uuid }`, mapping only to existing `project.lifecycle.v1.<canonical project UUID>`. Reject nil; the full selected key scopes cache entries. It is read-only/current-only for all existing public namespace initialization methods: `command`, generic `initialize`, bootstrap reader etc. must reject it. No ordinary caller can consume this owner as absence permission for an arbitrary publication.

Proposed public native Rust API shape (names illustrative, not reserved):

```rust
prepare_native_project_lifecycle_inspection_with_dispatch(
    &self, gate: &DispatchGuard<'_>, project: Uuid
) -> Result<NativeProjectLifecycleInspection>;
advance_native_project_lifecycle_inspection_with_dispatch(
    &self, gate: &DispatchGuard<'_>, owner: &mut NativeProjectLifecycleInspection
) -> Result<NativeNamespaceCurrentProgress>;
read_native_project_lifecycle_with_dispatch(
    &self, gate: &DispatchGuard<'_>, project: Uuid
) -> Result<NativeProjectLifecycleRead>;
```

The opaque, non-Clone/non-Serde owner retains actual Store instance, original project, SQLite stamp, authenticated terminal cut, fixed candidate `Option<Binding>`, one `namespace::Scan`, and sticky complete/interrupted status. Preparation always returns an owner, including candidate=None; unlike existing generic current prepare, None never exits as completed. Progress has only bounded counts, not a portable proof. Construction/advance reuse the existing per-step budget and dense protected chain + reverse-eight scan, with no retained Store/dispatch lock between pages.

Positive candidate: bound exact primary lifecycle key, exact project-owned original/current attribution, private footprint, original P/Q, and complete four-field body (schema_version=1, same canonical project_id, nonzero generation, closed state). Companion-only lifecycle writes remain unsupported/refused in this first increment, matching current public lifecycle reader semantics; do not implicitly accept a new CreateProject companion recipe. Preserve authentic historical bytes rather than enforcing new serialization spelling retrospectively beyond the existing actual parser.

At full completion:
- Positive: `scan.latest() == original candidate == re-read current binding`; exact body validates. Any later protected lifecycle write invalidates the old candidate even if its public P/index disappeared. Missing witness interrupts.
- Absent: original candidate remains None; `scan.latest()==None`, `namespace_writes()==0`, and every reverse surface is closed. Also account for the exact reserved bootstrap key if selected derivation uses it, even though this increment cannot produce one. A public head/receipt/mapping appearing mid-scan invalidates the stamp; any protected selected write means occupied, never Active0. The scan's FreshStore anchor requirement stays; LegacyUnproven fails unavailable.

A complete absent proof means only no lifecycle state was ever established in the covered native history. It does not prove project existence, ownership of project content, physical reachability, user approval or absent live work. Existing actual project/source validation remains independent.

## Bounded process-local cache

Keep existing positive `Cache.entries` intact. Add a private bounded set/map for **completed lifecycle absence only**, tied to the same `Cache.stamp` and `Cache.cut` (or use a private typed entry enum with identical semantics). It is never serialized and shares the existing total MAX_CACHED capacity with positive entries; eviction yields unavailable, not absence. `invalidate()` clears both.

Only successful completion of the held native full scan can seed absence. Readers cannot seed from SQL None, a generation0 DTO, a saved progress row, a fresh-looking UUID, or a renderer flag. A stale/foreign owner cannot publish. Existing generic current API's observational `Ok(None)` behavior is unchanged and cannot feed lifecycle consumers.

Actual `advance_namespace_cache_after_native_commit`/batch notification already authenticates the exact complete ordered Q suffix and private writes after the transaction. For cached lifecycle absence:
- If no appended write targets that exact lifecycle/bootstrap key, retain the absent proof at the new authenticated cut/stamp.
- If any appended write targets it, **remove that absent proof**. Do not infer the new body or create a positive proof; a native inspection must authenticate it. This conservative first increment avoids adding new transition authority or accepting arbitrary generic lifecycle writes.
- Existing positive lifecycle entries can use the existing exact before-revision continuity extension, but every cheap read still validates the closed body/project/original ownership. Invalid new lifecycle shape never becomes usable merely because its Q is valid.
- External/raw mutations, missing/extra/reordered successors, wrong Store/source and unrecognized transaction invalidate both positive and absent proofs. Exact duplicate/no-change handling preserves only an unchanged actual stamp/cut as today.

## Same-connection reads and consumer contract

Add a private `_in(&Connection, project, budget)` check usable only while the caller owns the actual Store connection/transaction. It returns a closed typed observation, e.g. `Present(Projection)` or `ProvenLegacyAbsent`, not `Option<Projection>` with ambiguous None. Positive requires exact cached binding and body/ownership; absent requires the explicit private absence entry, equal cache/captured stamp/cut, and fresh same-connection checks for no public candidate. Current code must never recreate an absence entry on read.

Public `_with_dispatch` validates the actual DispatchGuard, acquires connection, captures pre-stamp, opens a Deferred read transaction, invokes this helper, commits, checks the actual post-stamp, and validates the original guard again. No nested dispatch acquisition. Same-transaction publishers use `_in` within their already-held Immediate transaction; public read followed only by an unfenced second read is insufficient.

`project_lifecycle_snapshot` converts only the closed typed result: Present→existing exact state/generation/revision, ProvenLegacyAbsent→Active generation0 and guard revision0. Errors remain recovery/unavailable. Add/use `project_lifecycle_snapshot_with_dispatch` and `active_project_fence_with_dispatch` for actual held-gate consumers. A convenience read wrapper may acquire a gate once, but existing callers already holding a gate must be converted to the explicit variant to avoid deadlock. No warm/census occurs in these helpers.

Warm in retained metadata owners before original preparation/admission, retaining same service/Core/lease/project and Stop between one-page steps. Existing retained project learning context/current inspection and provider metadata task patterns establish the appropriate custody, but do not infer that every caller already has a warm seam. Outbound writes, materializer mutation gates, approval effects and synchronous status reads only check the completed proof; if it is cold/invalidated they refuse. A separate native task may re-inspect, never a hidden retry of the effect.

Primary callers to adapt together:
- provider_submission (prepare and every write) and conversation_admission/runtime_profile;
- direct_chat writer creation; ordinary_history append/mutation boundaries already carry lifecycle guards;
- ProjectMaterializationGate::enter_dispatch before each bounded filesystem mutation;
- project_history/Skills/capture publication and learning evaluation output publication;
- chat_evidence_outbox, preserving its explicit Deleting/Deleted omission semantics and exact original ACK recovery.

A held gate/source check remains necessary through effect; a cached positive snapshot outside that interval is not authorization. Historical exact receipt reads must stay available even when positive lifecycle inspection is cold or unavailable, and cannot mint execution/cleanup from returned state.

## No new lifecycle producer in increment1

Do not add InitializeActive/BeginDeleting/CompleteDeletion methods or a public generic setter now. Existing production paths do not currently implement the deletion state machine. Existing test-only generic writes are useful adversarial sources: any write invalidates an absent proof; a native full scan may prove a valid positive state; raw/foreign malformed writes refuse.

A later producer must use a fixed native owner, actual Immediate transaction and exact current/absence proof plus original Core/project/confirmation guards. Original acknowledgment lookup precedes fresh checks; all new primary/command/events/companions must carry exact project/app ownership as appropriate. It will need a protected bootstrap/deletion original retained independently of erased content and terminal no-revival semantics. Those fields/commands are intentionally not invented in this read increment.

## Compatibility boundary

No record bytes, schema, storage_format_versions, backup codec, passive capability or new writer changes are needed for this restrictive format1 read fix. It can safely refuse histories it cannot prove. It cannot assert that an older format1 binary enforces the same semantics. Before a deletion executor or global closure relies on the repaired fence across upgrade/rollback, reserve authenticated project_lifecycle format2 (or another centrally approved cutoff), recovery-backup/source binding, passive supported-reader metadata and installed rollback tests. Unknown marker alone is not an authenticated activation. This is a subsequent central compatibility decision, not permission to auto-upgrade existing stores.

## First validation slice

1. Actual format1 Store: write exact Active1 then Deleting2. Preserve older valid original/body/inventory, remove later public deleting P/locators while retaining protected Q/private. Old positive read must not become current. Do live-Store and cold-open results separately.
2. Remove all public lifecycle head/receipts/attributions with protected originals retained. Inspection must interrupt or report occupied; never complete absent. No fresh writes/effects.
3. Genuine complete empty selected history produces bounded native proven-absent; no data writes/format changes. Raw public None before inspection stays unavailable. Foreign Store/Core/project owner refuses.
4. Same native unrelated transaction preserves proven absence only via exact authenticated successor; a lifecycle write drops absence; external/raw drift invalidates; missing/reordered private suffix refuses.
5. Valid current Deleting/Deleted positive states continue to reject all active consumers; historical originals remain readable. Original generation/state does not regress.
6. Existing LegacyUnproven stores remain explicit unavailable rather than inferred Active0. Missing/corrupt selected originals cannot fall back to legacy.
7. Retained warm task Stop/deadline/source replacement and no-effect status; output/FS/approval consumer refuses cold proof without scanning/retrying inside the effect boundary.

No timing, native pass, compatibility activation, or erasure claim follows from this design.
