# Immutable worker-output data producer

This component seals the exact regular working-file bytes read from an app-owned repository. It is a prerequisite for a future authenticated artifact ledger and validation requests, not a validation result, publication service or execution capability. No native helper, provider, shell, checkout, filter, hook, index update or source write is performed.

## API and caller boundary

`capture_worker_output(baseline: &Snapshot, managed: &ManagedRepository, held_root: BorrowedFd, expected: &EditedTreeObservation, limits: EditedTreeLimits, cancellation: &VolumeCancellation) -> Result<CapturedWorkerOutput>` requires the existing opaque live observation. `EditedTreeObservation` has private fields and no deserializer; a caller-supplied digest cannot replace it. The producer verifies the original baseline manifest/objects, repository and `.git` identities and the supplied held root, then compares the complete fresh observation with the expected one.

`CapturedWorkerOutput` has private fields and no `Clone` or `Deserialize`. Its accessors expose immutable observation, working-tree digest and `Snapshot` data. `snapshot()` supplies the existing streaming archive codec; copying or decoding snapshot data does not reconstruct managed provenance, an original owner or execution authority.

The workspace crate does not own Store, current-core or lifecycle authority. The future orchestrator must call through sealed `WorkspaceObservationAccess`, authenticate the original job/allocation/capture and saved observation evidence, compare that evidence with a fresh producer result, and retain the existing writer-excluding lifecycle fence. It must not deserialize a saved digest into authority. All overlapping unreleased writers, including prepared or uncertain reservations, and unresolved native mutation must continue to block the operation. Helper/process exit, an unlocked file or stable reads cannot release those fences.

The shared `VolumeCancellation` token is checked before source access, between directory/file/object/index work, during content hashing and archive chunks, and before returning the sealed output. A Stop returns `HelperInterrupted(Cancelled)` and no output. It cannot interrupt an in-progress syscall or libgit2 operation. The existing observer and snapshot APIs continue to use their original uncancelled paths.

## Exact contents and source limitations

The existing observer now has an internal optional byte-retention path. Ordinary `observe_edited_tree` calls retain their existing behavior. The new path saves the exact first-pass regular-file bytes and executable flags while computing the same fingerprints, then repeats metadata/HEAD/index/path/content checks. Any changed full observation or retained identity causes an error and returns no output. The archive is built from the retained bytes only; it never rereads later bytes for encoding or falls back to HEAD for missing files.

The resulting tree includes unstaged content, untracked and ignored regular files, executable flags, and deletions by absence. It excludes `.git`. Source HEAD, index state and original baseline identity remain observation/provenance facts: this archive does not preserve source commit history, staged state or repository configuration. Conflicted indexes are rejected. The existing materializer can create a separate baseline repository from these bytes; that does not constitute approved artifact consumption, integration or adoption.

The immutable working-file tree is reproducible after capture. Matching reads are **not an atomic source snapshot, hostile-writer protection or proof of descendant quiescence**. External edits can occur afterward, and successful capture does not certify that these bytes coexisted at one instant in an unfenced source. A future check must run against separately authenticated and materialized archive bytes, with its actual input/configuration/command identity recorded.

## Bounds and unsupported states

Callers can lower existing `EditedTreeLimits`, not raise their defaults: 50,000 distinct paths, 32 MiB per working file and 256 MiB total working bytes. Baseline, current HEAD and index file sets keep their existing separate bounds. Git metadata remains capped at 100,000 files, 64 MiB per physical metadata file and 512 MiB total; index bytes at 16 MiB. Archive metadata is capped at 16 MiB by the existing encoder, checked before returning output. First-pass retention stores at most one working-file set; later comparison passes retain fingerprints and one bounded current file rather than a second working-byte tree. Caller-held baseline bytes remain additional memory.

Existing observer restrictions remain, including unsafe/non-UTF8 paths, symlinks, hardlinks, special files, submodules, replaced roots, corrupt baseline evidence, external Git metadata, unsupported indexes/extensions and in-progress metadata locks. The new producer additionally rejects packed Git objects before ODB decoding: final reconstructed-object sizes alone cannot bound libgit2's delta base/instruction allocations. Case variants of reserved Git metadata components and redirect metadata are rejected. These extra restrictions do not change ordinary observer compatibility. Git packed refs remain unsupported under the existing observer. No ignored content is silently omitted to fit limits; oversized repositories fail explicitly.

## Persistence and validation remain separate

This slice has no artifact ID, version counter, blob publication, durable intent, request receipt or recovery endpoint. Those belong in the next orchestrator service using the existing encrypted blob/archive and Store transaction machinery. That service must journal intent before reads, preserve immutable manifests/publications through uncertain acknowledgments, prevent old-command recapture after staging is lost, and bind archive digests to the exact original managed scope. Source paths and raw bytes must not become renderer authority.

Only after an authenticated immutable artifact exists should a validation request pin its ID/version/archive/tree digests and the exact current approved check revision/hash/authorization generation. Check execution needs separate native command admission, resource policy, physical materialization and result evidence; inference admission and metadata approval cannot substitute.

## Verification

Component verification passed 17 focused producer tests, then the workspace crate's 101 tests (including those 17; two native/internal entry points ignored), 21 capture-archive tests, four desktop-capture broker tests, 15 workspace-observation tests and one compile-fail API test. Strict all-target/all-feature Clippy for workspace and orchestrator, and repository formatting checks, passed. This is scoped component evidence, not a new assembled application report.

The synthetic cases cover exact bytes/modes/deletions/untracked/ignored files, archive roundtrip and materialization, no source writes, post-capture immutability, wrong/replaced roots, between-pass file/HEAD/index/metadata drift, conflicts, unsupported filesystem types, size bounds, packed/redirected metadata, canonical `HEAD` versus case variants, archive tampering, unchanged digest encoding, and pre-start/retained-pass/archive-chunk cancellation. Reviews caught and corrected the canonical `HEAD` spelling check and cancellation during baseline digest serialization before verification. Tests use temporary local repositories and libgit2/file APIs only; no native/APFS, credential or provider qualification is claimed.

Related: [workspace recovery](workspace-recovery-plan.md), [project-approved checks](project-check-catalog.md).
