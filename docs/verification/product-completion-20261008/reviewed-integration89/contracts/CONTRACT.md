# Proposed paged archive census contract

Status: source assessment only; no code, tests, schema change, namespace allocation, production caller change, or runtime qualification. Root is reviewing this contract before implementation. Source hashes are in `source-manifest.json`. The identity producer `63ffcb12…`, accounting repair `a28efd27…`, and single-call witness factoring `0619dcbf…` are separate source increments; none proves that a paged census is complete.

## Concrete gap

`ordinary_archive_domain_accounting::capture` currently collects the whole global command-name union, occupied identities, parents, children, per-key histories, source-domain facts, blocker-page key sets, and all domain version bodies. Its 4096-record / 32 MiB / five-second limits are full-operation limits. Merely moving the outer loop behind a cursor would retain those unbounded sets or repeatedly reconstruct the source journal.

`InventoryScan` already supplies the right per-call pattern: exact original Store/connection, deferred snapshot, stamp before and after the page, byte charges before copied data, and sticky invalidation. It is explicitly process-local, does not classify archive domains, and is not durable coverage. The request-claim tree and baseline membership pages are immutable authenticated inputs; baseline membership alone is not a P/Q execution proof.

The new consumer must be the existing `OriginBackfillDriver` → `OrdinaryHistoryDomainBackfillRun` → Store run, retaining the existing NativeActivity original and exact service/Core/blob/paired locks. A new metadata-only facade, serialized cursor, or parallel owner registry would not solve this gap.

## Central reservation requested

Use existing schema-9 projection/command/inventory/P-Q machinery. Proposed names, **not yet reserved**:

- `ordinary.archive.v1.census-run.<epoch UUID>.<run UUID>`: original manifest followed by an authenticated progress chain under this fixed primary. The original manifest remains independently exact-readable.
- `ordinary.archive.v1.census-page.<epoch UUID>.<run UUID>.<page SHA-256>`: immutable revision-1 leaf and branch records, with a closed typed role in the content (source facts, input facts, relation index, blockers). Pages are bound to this run and cannot be adopted by another run sharing their content.
- Fixed command family `archive-census:<run UUID>:<publication UUID>`; the publication UUID and exact page/progress recipe are retained before their SQL attempt. No user-origin request identifier is coerced or reused.

No new event family is needed initially: the original inventoried progress command binds exact page companions, and the mandatory protected Q/private footprint binds the whole write set. There is no BlobStore put. The root must approve any later event/discovery requirement separately.

Application-protected control pages contain digests/cursors, not user bodies. Pages with project-private locators or expected BlobRefs retain the exact project attribution and resource edges; a mixed-project branch may contain only opaque child commitments. Unknown ownership is retained as a blocker, not rewritten to an application-owned content row. User-content cleanup semantics need explicit tests before enabling cleanup of these pages.

Schema-9 compatibility is plausible without a table or index migration, but not by reusing all existing queries unchanged. `data_inventory_records.origin_command_id` has no index. The implementation must seek the physical `(record_kind, record_id)` primary key and emit authenticated relation facts, not run global DISTINCT/ORDER BY origin scans per page. Other input lanes similarly use existing primary/composite keys (`commands.command_id`, `commands_projection_revision`, `events_kind_sequence`, inventory-commit key). No OFFSET or limit-after-global-sort shortcut is part of the contract. If a required join cannot use bounded existing seeks or the authenticated page index, stop for a centrally reviewed index migration rather than silently creating one.

## Fixed original boundary

Before the first census write, retain one original run identity and authenticate:

1. Exact frozen migration manifest/epoch and journal/outbox source upper revisions plus the original complete identity source chain.
2. Exact migration identity/body checkpoint originals and occupied request-root original/digest.
3. Execution continuity anchor and exact terminal Q original/sequence, plus current execution commitment. This is a binding to the input universe, not a native quiescence claim.
4. Input-lane upper keys/watermarks and exact current source/head commitments needed for subsequent checks. These are seek bounds only; they do not authenticate an unvisited range.
5. Actual Store/connection stamp, service/Core/blob/paired leases, native writer/activity observations and selected project scope required by the current consumer.

Every later census-owned manifest/page/progress write is identified by its full authenticated original recipe and P/Q/page membership. The original input boundary precedes those writes. Own-write stamp advancement accepts only the known successful transaction or a confirmed rollback. A prefix match never excludes a page, Q, footprint, or other write from coverage. Any foreign write, lost source, or changed bound interrupts the original native pass.

## Page contract and bounded joins

A page step has one dispatch/deferred read snapshot and one existing five-second / 32 MiB inspected-byte budget. Each row, repeated SQL original/P/Q/footprint read, source decode, and ciphertext open is charged before copy/parse/open. Initial proposed output limits: at most 64 complete input facts and 256 KiB canonical page bytes. Single original source/commit bounds remain unchanged; an oversized indivisible item is explicitly blocked/refused, never truncated. A native source owner retains at most one authenticated decoded legacy revision/index and walks its ordinals across steps; it does not reparse that journal once per output page.

Page contents include run binding, phase, exact input range, ordinal/count, previous commitment, typed facts and child commitments. The progress original commits the new page/index roots atomically. Facts carry exact original command/revision, schema and ownership/footprint commitments, full opaque locator where required, body hash/size, and source receipt references. They carry no execution, native-owner, or cleanup capability.

Global relations become bounded external joins over immutable pages rather than lifetime Vec/BTreeMap values:

- Frozen source revisions/ordinals ↔ actual exact historical domain versions.
- Occupied request leaves ↔ protected request originals; deleted or unregistered projects remain globally occupied.
- Publication originals/bindings ↔ ordered child originals and exact contiguous per-key version streams.
- Append/mutation expected-blob intents ↔ exact successful publication, with pending/orphan/damaged intents retained as blockers.
- Deterministic blocker-control replay ↔ every retained intermediate page and P/Q/private-only survivor, not just the final root.
- Command/inventory/commit/head/event/private-footprint union ↔ authenticated classification. Every input surface is enumerated; missing counterparts refuse.

Each equality needs both directions. Matching counts or digests alone do not permit dropping an unvisited member. Immutable page trees provide bounded seek/merge operations and exact range/count commitments; no whole relation is reconstructed in memory at finalization. A complete checkpoint contains relation roots and checked counts, not all bodies. Original corruption is rechecked when a fact is used; a page receipt does not replace the original proof.

## Restart and uncertain writes

`data_version` and `total_changes` are never serialized as portable proof. Restart opens a new native retained owner for the same exact run receipt and enters **Revalidating**, not Ready. It authenticates the original manifest and progress/page chain, rechecks the original source/root boundaries and exact own-write suffix, and revalidates every completed input range against the retained SQL union in bounded pages before trusting its saved position. This can reread metadata/P-Q proofs; it must not reconstruct every historical journal for each page. Raw orphan insertion behind a cursor, removal/substitution of a prior member, and Q/private-only survivors must be caught by this revalidation.

An in-flight publication is exact receipt-first recovery. Missing/corrupt original/progress/page evidence is Interrupted, not proof that a page command was unused; no replacement publication UUID or reconstructed native operation is permitted. After a known acknowledged prefix, resuming additional work still requires the newly authenticated current boundary and the current native owner. Old page receipts do not recreate the old activity ticket or release its unfinished resources.

A broader automatic restart guarantee for a last attempted write with no authentic outcome is explicitly out of scope. Such an original remains recoverable/readable but cannot silently retry. This is preferable to treating saved progress as vacancy.

## Consumable implementation stages

**First source increment:** exact run/page producer and frozen-source fact lane, wired into the actual existing retained backfill driver. `open` retains custody and original identity before fallible setup; each `step` advances one bounded page or recovers the same original receipt. The native/desktop DTO validators consume the selected actual source facts under the same resource/Core/lifecycle boundary. Expose `CollectingSources`, `Revalidating`, `Blocked`, and `Interrupted` progress. This stage does not return `CompleteHistoricalCoverage` or run body/origin backfill based only on source pages. Keep the existing full-census path for already-supported bounded callers until the later gates are ready; do not silently fall back to it after a new page error.

**Second increment:** occupied-tree and retained global inventory/Q/footprint streams, authenticated relation index, and restart range revalidation. Each lane must run through the same actual driver rather than remain an unused API. At this boundary retained input coverage can be complete while relation joins remain explicitly pending.

**Third increment:** publication/child/domain-version and blocker-control replay joins; stream native DTO validation with fixed first/current source commitments and bounded previous-version state. Replace eager `selected: Vec<usize>` and whole-census bodies with a page-backed selected-domain cursor. Native validation must cover every version and preserve the full auxiliary command collision set through the authenticated relation index. Until that consumer conversion is complete, a single-domain history exceeding its existing validator limit remains explicitly unavailable.

**Final consumer cutover:** only a complete authenticated relation closure plus unchanged current native/resource/source binding permits the existing historical origin/auxiliary backfill transaction. Pending backfill UUID/recipe recovery stays first; those known own writes advance the same retained boundary. Tests compare resulting original receipts and blockers with the old implementation on supported fixtures. The old global cap is removed only from the converted, reviewed, qualified path, not by changing constants globally. No activation, migration freeze issuer, producer launch, or format-4 permission follows.

## Proposed source boundaries

New storage children: `ordinary_archive_census_run.rs`, `ordinary_archive_census_pages.rs`, `ordinary_archive_census_sources.rs`, `ordinary_archive_census_restart.rs`, plus corresponding joined test children. Later relation/closure children remain separate commits.

Narrow shared patches: archive module registration; factoring reusable exact source/page validators from `ordinary_archive_domain_accounting_sources.rs`; existing `ordinary_archive_domain_backfill_driver.rs`; orchestrator `ordinary_history_domain_backfill_driver.rs`; desktop `direct_chat_archive_domain_backfill_driver.rs`; existing `native_activity_archive_backfill.rs` observation/custody extension if needed. Reuse the existing activity family/resource slot; no second owner registry. No changes to release, provider launch, live Send, legacy source writers, schema bootstrap, activation issuer, or the saved-format parser are proposed.

## Required authored regressions, no jobs yet

- Multiple actual source pages use one cached source-index construction; exact original command/P-Q/schema/body checks remain on each required access.
- Cold reopen validates original pages and completed ranges; valid continuation uses the same run identity, while a removed/changed original, source drift, or orphan inserted behind the cursor refuses.
- Before-commit, committed/lost-ACK, missing P/Q/footprint/page and duplicate/concurrent step controls preserve one exact publication and no replacement owner.
- An own page write advances the known stamp; unrelated same-connection or other-connection writes interrupt and never become a new baseline.
- Wrong Store/Core/blob/base/selected lease, collection closure, poison/drop/lost owner remain unknown/held; receipt inspection performs no census creation.
- Beyond4096 source facts/requests/commands traverse bounded pages without a global in-memory set; temporary intermediate limits remain explicit until their lane is converted. No large fixture is claimed qualified before central runtime execution.
- All existing orphan/event-only/head-only/Q-only/footprint-only and intermediate blocker-page controls recur across page boundaries and restart.
- Small read budgets refuse before reading an over-budget body or repeating a P/Q proof, with no cursor/receipt advancement; existing five-second deadline stays unchanged.

## Still open after this work

Initial schema-9 bootstrap itself remains a single locked operation; this contract does not make that migration resumable. Whole original legacy source documents keep their existing per-document bounds. Historical body expected-reference publication, full native all-writer closure, qualified provider startup and activation remain distinct prerequisites. A completed census is storage/source coverage only.
