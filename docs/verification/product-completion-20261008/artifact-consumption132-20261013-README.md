# Artifact-consumption original receipts and inventory

Source baseline: `36d4479dc4e784d945a5f1ab88cc376e46a08703`.
Patch: `artifact-consumption132-20261013.patch`.
The adjacent source manifest records each exact before/after hash and patch hash.

The actual `DependencyWorkspaceOwner::flush` publishes project inventory for all five fixed consumption phases. Primary, original command, and event retain exact selected artifact/source workspace/destination workspace/volume logical references. The revision-five repository companion retains only its own destination workspace and volume. All references have `bytes: None`; the artifact publisher remains responsible for actual blob references. This patch does not establish transitive physical reachability or deletion readiness.

The existing journal gains optional `inventoryVersion: 1` for genuine new writes. Missing remains omitted when serializing legacy journals. No database schema or activation format changes. The version is part of the protected original body: removing it or every inventory row cannot turn a declared new original into an unchanged legacy original.

A closed storage module authenticates only `artifact-consumption:<workspace UUID>:<revision 1..5>`. Each reader checks bounded original fields, the exact event, protected P/Q/private fingerprint and fixed write footprint. Revision five also authenticates the exact immutable repository companion. The chain reader checks all five potential originals under one Deferred transaction and one 32 MiB / five-second aggregate. Missing public originals with retained known witnesses fail closed. None is only a fixed original probe, not global namespace absence or authority to reconstruct a materializer.

Historical guard limitation: original Q authenticates the saved request fingerprint and actual Core before/after, but the old variable job/dependency/volume guard list was not stored. This historical reader never reconstructs those guards from current projections. It validates the protected original fingerprint, exact fixed writes/events and declared ownership, then the existing upper typed lineage/source checks. Effects still require the genuine retained native owner and unchanged current guards. No saved-guards field, generic recipe reader, callback, release, lifetime-cap change, or issuer is added.

Exact original ACK lookup remains before new source/effect checks. Fresh publication still uses the actual held dispatch gate and pending guard list through the existing common inventoried commit; the existing native current-cache notification is preserved. No source scan or new background task is introduced.

Validation so far: rustfmt and exact-base `git apply --check --whitespace=error` pass. Native compilation/tests were not run; root owns the central Cargo process. Added six lower encrypted-store fixture groups and two actual materializer regressions. Existing all-five lost-ACK, Stop, source-withdrawal and retained-owner tests remain unchanged. Lower fixtures exercise historical evidence only and create no native filesystem owner.

Focused central selectors:
- Storage: `execution_receipts::artifact_consumption::tests`
- Orchestrator: `worker_artifact::tests::artifact_consumption`

The root may merge the module declaration additively with other `execution_receipts.rs` children. No source dependency on the separate artifact-check feature is introduced. Remaining dependency-edge, integration/validation journals and unrelated publishers are outside this patch; whole-store census or cleanup completion is not claimed.
