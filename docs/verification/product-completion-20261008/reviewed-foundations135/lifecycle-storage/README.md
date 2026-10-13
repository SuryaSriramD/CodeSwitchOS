# Project lifecycle protected inspection — storage-only increment

Based on the exact future composition `/private/tmp/codeswitch-feature133-review-20261013/source` (manifest rootSource `cfbb0bdc`). All three modified base files were copied from that future source, not the moving integration checkout. Their SHA256 values are in `source-manifest.json`.

`changes.patch` adds closed `ProjectLifecycle { project }` selection, an opaque actual Store-bound positive/absence inspection owner, and a typed metadata reader under existing format1. Generic initializer/first-write census/bootstrap APIs reject this selector. Full dense protected originals plus reverse-eight coverage are necessary for absent state; SQL None, old saved metadata and legacy anchors cannot provide it. Positive candidates require the exact four-field existing snake_case body and original/current project ownership. The candidate body has a bounded 1 KiB wire read before allocation.

The private absence map shares the existing 64-entry capacity, stamp and authenticated cut with positive current entries. All invalidation paths clear it. Exact known unrelated native commits/batches and same-cut fixed initializers may preserve it; any selected lifecycle/bootstrap write drops it. Existing positive-cache native successor continuity is preserved, and every typed read revalidates the closed body/ownership. Exact retained owners never rebind to changed lifecycle originals. Pre/post stamps and actual DispatchGuard identity fence public reads; `require_native_project_lifecycle_in` supports later fixed same-connection consumers without recursive locking or scans.

Native Rust API:
- `NativeProjectLifecycleInspection::progress() -> NativeNamespaceCurrentProgress`
- `NativeProjectLifecycleRead::{project, revision, generation, state, proven_absent}` (private fields; no clone/serialization/constructor)
- `NativeProjectLifecycleState::{Active, Deleting, Deleted}`
- `Store::prepare_native_project_lifecycle_inspection_with_dispatch(gate, project)`
- `Store::advance_native_project_lifecycle_inspection_with_dispatch(gate, &mut owner)`
- `Store::read_native_project_lifecycle_with_dispatch(gate, project)`
- `Store::read_native_project_lifecycle_owner_with_dispatch(gate, &owner)`

Twelve actual-storage fixture groups cover full absence vs generic None, valid positive states/cold history, coherent old Active rollback, all-public-locator deletion, protected witness/terminal damage, exact native duplicate/batch continuation, selected-write removal, in-transaction selected writes, raw/foreign mutation and sticky interruption, malformed body/wrong ownership/unowned reverse survivors, combined cache eviction/initializer continuity, and genuine schema8 legacy refusal. They create no lifecycle producer, execution qualification, deletion or cleanup authority.

Validation: rustfmt check and patch apply-check pass. Learning (`/root/git_completion`) reviewed production and all twelve fixture groups; no source blocker found. Connections independently reviewed the design and warned to preserve actual warm-before-factory ordering and held-gate consumers. **No Cargo, native tests, timing, installed-binary or deletion qualification was run for this artifact.** Parent owns native135 against a different frozen candidate; this artifact is for a later candidate.

This patch does not convert any orchestrator or desktop consumer. The application-level public-locator fail-open is not claimed fixed. See `consumer-plan.md` for the separately reviewed dependent work. No schema/version/activation/backup wire or lifecycle transition changes. Older format1 binaries are not fenced out; a deletion/rollback compatibility contract remains separate. The original lifecycle state machine/terminal transition validation remains a future fixed producer contract.
