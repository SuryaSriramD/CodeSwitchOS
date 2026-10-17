# Exact project-selection negative-outcome recovery

This is a read-only implementation audit. No source change or runtime verification is included. The integration lead records its outcome in `Progress.md`.

## Observed gap

`native_activity_project_selection.rs::acknowledge` requires a real normal join and either success or `publishing == false`. It then removes the live task/resources/Stop control and retains only `(request_digest, publication_uuid)` in a process-local retired map. `status` cannot read retired rows and `list` includes only live rows.

The renderer persists `{request, publication, noEffect}` before ACK. If the native ACK retires the row and its reply is lost, discovery sees a complete list without that original. `ProjectSelectionOwner::recover` correctly refuses to trust the local negative marker; it only looks for the existing positive `ProjectOpenReceipt`. A missing positive receipt does not prove no selection happened. An app restart also loses the retired map. The existing regression intentionally leaves this case unresolved.

Positive selection already has an exact durable original: `commands.command_id` is the user command UUID, its primary is `desktop.project-catalog.v1`, and the fixed reader authenticates the original, P/Q/footprint, inventory and event. Negative Task outcomes have no equivalent durable original.

## Minimal terminal-outcome contract

Add a separate exact read, conceptually `get_project_selection_outcome({request: OpenProjectRequest})`. Recompute and compare the existing native request digest; do not trust the renderer digest or error string. Its result is one of:

- `committed`: the existing authenticated original receipt, with history-only semantics.
- `selectionNotPublished`: an authenticated bounded negative envelope with original command UUID, request digest, original publication UUID, a closed reason code and `executionAvailable: false`.
- Missing/unknown: no terminal proof; retain the original. Corrupt, conflicting or unsupported evidence is an error, never an unused identity.

Do not overload `ProjectOpenReceipt` to fabricate a project/revision for rejection. Preserve the existing positive endpoint as a compatibility adapter if needed. The new lookup does no worker creation, source initialization, selection, filesystem operation, metadata ACK or grant reconstruction.

A candidate negative primary is `desktop.project-selection-outcome.v1:<original-uuid>`, revision 1. Its **command ID is the same original UUID** used by positive selection. The bounded event and inventory bind the same immutable envelope. Store only the request digest and fixed reason/provenance required for recovery; raw renderer error text is not authoritative. Application-owned replay metadata must survive project content deletion.

A new UUID for the negative receipt is unsafe: it leaves the original UUID free to publish a later selection. The fixed positive publisher must classify any existing original inside its actual Immediate transaction before fresh apply. An existing negative original refuses selection; an existing positive returns only its exact receipt; any unknown/corrupt primary refuses. The fixed negative publisher must symmetrically refuse positive/ambiguous evidence. Changed request bytes, publication UUID or reason under an occupied original are conflicts.

## Publication placement and proof

Do not add database reads, source scans or commits to synchronous ACK/status/list while activity, control or reply mutexes are held. ACK remains a bounded check-and-retire operation after durable settlement.

Preferred original-worker design: on a normal error **before** the positive-publication boundary, irreversibly seal a no-selection branch in that actual worker. Freeze one negative envelope, then run its closed metadata publisher while the original task/resources remain retained. Set `returned` only after this branch returns. The persisted meaning is `selectionNotPublished`, not `threadJoined`; the view still requires the real OS join before exposing an acknowledgeable publication. Panic, observer failure, any positive-publication attempt, or ambiguous metadata persistence never produces an acknowledgeable negative.

The writer must receive an unforgeable native branch/owner, not a caller bool or arbitrary error string. It checks original Task/resource/Store identity and applicable Core custody. Stop may irreversibly select this negative branch; it cannot authorize a positive effect or release ownership. The original deadline is not reset. If no protected source proof can complete within the retained operation's bounds, leave recovery required rather than claiming durable closure.

There is a real prerequisite: the current `NativeDesktopSelectionInspection` proves selected/catalogue/archive sources; it does **not** prove an arbitrary new outcome namespace or the original UUID unused. `command_evidence_present` explicitly documents that a false exact probe is not unused authority. A closed negative publisher therefore needs either (a) a new actual retained bounded proof of the outcome namespace and global original occupancy on one protected source cut, or (b) an already durable original claim. Recheck that exact proof inside the metadata Immediate transaction. Do not use public expected-revision zero, an empty SQL result, the retired token or a generic writer as the proof. Source drift, incomplete proof and damaged evidence stay unresolved. This is why the fix is not merely an extra `commit` in ACK.

If durable outcome publication must happen after the actual join instead, use a separate actual retained metadata worker tied to the original identity, resources and negative branch. Its original frozen write/status/recovery must survive lost replies; no unretained fire-and-forget write. Do not infer no effect from historical metadata alone.

After an ambiguous negative commit reply, read only that exact original. An authenticated matching negative settles the write; a matching positive is handled as positive history; absence/uncertainty cannot release or generate a new command. A stored negative cannot restore a native worker, source owner, Core grant or deadline.

## Renderer and retirement

When a full validated list lacks a marker's original, call the exact outcome reader. A matching durable negative can be displayed and incorporated, then the marker can be cleared without resubmitting selection. If the marker includes a publication UUID, compare it exactly. A local marker changed from success to negative must still recover the authenticated positive result. When a live row exists, historical lookup cannot bypass its unresolved owner, actual join or publication controls.

Do not evict uncertain or unacknowledged live owners to satisfy the 64-row bound. Durable negative originals permit negative retired entries to be replaced by an optional bounded cache with exact storage fallback. However, **the existing success-token retired map is also lifetime-growing**. Positive original catalog receipts do not include the native publication UUID. Bounding all retired tokens requires a separate fixed authenticated retirement record (deterministically derived from the original, with exact receipt/publication binding), or a reviewed protocol change. Negative outcome storage alone does not solve this success-token issue; do not claim that it does.

## Restart scope and schema assessment

Current Store schema is 9. Existing `projections`, globally unique `commands`, events, inventory and protected continuity/P-Q/footprint records can represent this immutable terminal outcome. No new SQL table or data backfill is inherently required. Do not reserve a schema number independently.

A new `storage_format_versions` row alone does not guarantee old binaries refuse opening: current verification reads known markers rather than rejecting all unknown marker names. For terminal negative originals, old generic commits should conflict on the same occupied UUID, but compatibility must be proven before calling the additive format backward compatible. If activation is incompatible, the integration lead must reserve the compatibility migration and extend existing backup/upgrade verification. Do not silently repurpose an unrelated format marker.

The narrow fix covers terminal negatives durably written before ACK/retirement, including lost ACK and later app restart. It does **not** recover an old already-retired negative that was never persisted, or an original interrupted before any durable terminal write. Those cases remain unknown; no backfill from localStorage, RAM tokens or missing positive receipts.

Complete pending-request restart recovery is a separate larger increment: durably bind the frozen request before releasing its original worker, issue a one-use native fresh-claim owner, and discover pending identities through a bounded/paged authenticated catalogue. Existing claim records after restart are status-only, never a reason to spawn a replacement. Fixed positive and negative transactions must both consume/check that original claim. The existing sparse-Merkle request schema is ordinary/reviewer-specific; do not invent conversation/turn IDs or activate it for project selection implicitly. A closed new-domain claim contract and compatibility review are required. Older binaries ignoring a derived claim could otherwise recreate an original worker, so this phase needs an enforced compatibility fence.

## Required tests for an implementation

1. Lost negative ACK followed by renderer reload and app restart recovers the exact negative, with zero resubmission and no selection write.
2. Concurrent positive/negative publications under the same UUID have exactly one durable winner; changed request/publication conflicts.
3. Crash/lost replies before write, after commit, before return, during thread teardown and after ACK preserve the original; no join/panic/uncertain storage state becomes acknowledgeable.
4. Missing/corrupt original, P/Q, footprint, inventory/event, stale protected cut and public-only absence cannot become negative or fresh.
5. Stop/Core changes and expired bounds preserve negative control without rearming deadlines; status/list/Stop/ACK remain responsive while metadata storage is blocked.
6. Existing positive recovery and forged local-negative-marker regressions remain unchanged.
7. More than the active limit over lifetime keeps active and cache sizes bounded without dropping unknown originals; success-token retention is tested separately if changed.
8. Backup/restore and older-binary compatibility never recreate request or execution authority.

No Cargo, runtime tests, schema mutation or production activation was performed for this audit.
