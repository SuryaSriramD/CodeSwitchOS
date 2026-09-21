# Exact snapshot merge v1

`merge_snapshots(baseline, left, right, limits, cancellation)` is a pure three-way file-tree primitive. It takes the existing immutable `Snapshot` type, checks archive integrity without reopening any source, and returns either a complete `MergedSnapshotTree` or explicit conflicts. It does not create a Git repository, invoke Git or providers, run hooks or filters, write a physical file, or apply changes.

## Exact input and output

Each input is a complete file set. An absent path means deletion; callers must not pass a partial selection as though it were a complete artifact. Existing snapshots encode regular-file bytes and the executable flag, with implicit directories. They do not encode empty directories, symlinks, special files or full POSIX permissions.

Callers remain responsible for authenticating the exact baseline and both artifacts and proving their relationship. Integrity is not authenticity, common ancestry, source quiescence or approval. The primitive does not infer that relationship from source roots or Git HEAD values. Source roots and captured physical identities are never accessed or rewritten.

`SnapshotMerge` exposes its immutable record, result digest and optional candidate. A candidate exposes sorted `(relative path, raw bytes, executable)` entries and tree metadata. It is deliberately a distinct data type with no deserializer or conversion into a captured `Snapshot`, managed repository or native owner. The [authenticated integration candidate service](integration-candidates.md) binds the original input proofs, and the [integration workspace owner](integration-workspace.md) supplies its own journal and resource ownership when materializing these exact entries and hashes. This component does not invent those facts.

## Merge rules

| Baseline / changes | Result |
| --- | --- |
| Both sides equal, including shared deletion | Keep that exact outcome once |
| Only one side adds, edits, deletes or changes executable mode | Keep that change |
| One side edits bytes and the other changes the executable flag of an existing file | Combine the independently selected bytes and flag |
| Both sides change bytes differently | Content conflict |
| Both add a file with different bytes or executable flags | Content and/or executable-mode conflict |
| One deletes while the other changes bytes or executable mode | Delete/modify conflict |
| Independently resolved files collide with implicit directories | Directory/file conflicts for every participating ancestor and descendant |

Conflict paths and reason lists have stable ordering. They include the exact baseline/left/right file fingerprints when those files exist. Directory/file conflicts include the topmost colliding file path. A preexisting conflict at a path already prevents a candidate; structural checking examines the otherwise resolved file set. The function never chooses a conflicting side, creates conflict-marker bytes or silently drops a resolved collision participant. If any conflict exists, there is no full or partial candidate output.

V1 does not perform text-hunk merging, rename detection or user/model-reviewed conflict resolution. Even nonoverlapping text edits within the same file produce a conflict when both complete byte strings differ from the baseline. Those conflict-resolution capabilities, actual combined checks and reviewed application remain integration work. The separate [candidate service](integration-candidates.md) now authenticates common capture lineage and, for supported A→B plans, the exact first-use dependency consumption receipt and selected producer version. It cannot infer those facts from this primitive. Neither a clean merge nor a candidate receipt establishes native execution authority or complete integration.

Paths follow existing snapshot validation: relative UTF-8, no traversal/spelling aliases or `.git` components. Paths are compared literally, without case folding or Unicode normalization. A pure tree can therefore contain case-distinct names that a later case-insensitive destination cannot materialize. Destination compatibility and retained physical identity must be checked separately; a clean merge does not establish them.

## Hashes and provenance

Every input record includes its existing snapshot ID and full `capture_digest`, plus its working-tree digest and counts. The capture digest binds exact historical source metadata as well as bytes; those source details do not become claimed output provenance.

The candidate uses existing hash conventions:

- File fingerprints use the unchanged edited-tree constructor: Git blob object ID, raw-byte SHA-256, length and executable flag.
- `working_tree_digest` is SHA-256 of the canonical JSON of the sorted path-to-`FileFingerprint` map, exactly as in the edited-tree observer.
- `content_digest` is the existing Snapshot content-ID encoding with `source_head=None`. It identifies content only, not a captured snapshot.
- The merge digest is SHA-256 of `("snapshotMergeV1", record)`, excluding the derived digest itself. It binds ordered baseline/left/right input identities, limits, candidate metadata or conflicts. Swapping the sides preserves clean tree content but can change this ordered provenance digest.

Candidate bytes, paths and conflict metadata remain sensitive application data. The caller must use the existing screening/encrypted-storage boundaries before publication. `execution_available` is always false and is not an admission or approval signal.

## Bounds and cancellation

`SnapshotMergeLimits` applies existing `SnapshotLimits` to each input's actual bytes/count and to the combined candidate. Their existing hard ceilings remain 1 GiB per file, 4 GiB per input/candidate and 100,000 files; smaller application defaults remain 32 MiB, 256 MiB and 50,000. Inputs are already resident and borrowed. At most one additional candidate's raw bytes are copied, only after conflicts and final candidate size have been checked.

The independent union limit is at most 100,000 distinct file paths. Path text is bounded by 16 MiB: per-input metadata paths count all entry, selected and observed occurrences; the union separately counts unique paths. Existing archive metadata checks cap immutable source metadata before archive validation. Each fingerprint-map and final merge-record JSON encoding is limited to at most 16 MiB. These are separate count/encoding limits, not a claim that total heap use equals 16 MiB. Exceeding a limit returns an error; neither conflicts nor bytes are truncated.

The shared `VolumeCancellation` is checked before validation, between inputs, during path/collision/report traversal, each 64 KiB byte comparison/copy, and at final sealing. Existing snapshot/capture hash writers and the new bounded metadata hash writer check cancellation while streaming. The unchanged per-file fingerprint constructor is checked before and after its bounded libgit2 blob/SHA-256 hashing; an individual call and allocator operation are not interruptible. No timer, background worker or resettable budget is introduced. Cancellation returns no merge result and leaves all inputs intact.

## Verification scope

The new tests use immutable synthetic snapshots and memory-only archive round trips. They cover equal/one-sided changes, binary data, independent mode/content composition, divergent additions, deletions, literal path collisions, existing fingerprint/tree/content hash conventions, exact input provenance binding, malformed input rejection, resource limits and deterministic cancellation checkpoints. One interoperability test creates a local temporary repository with the existing materializer, writes candidate iterator bytes/modes, and checks the real held-root workspace observer's tree digest. This test includes nested binary bytes, a composed executable change and a deleted path; production merging performs no filesystem I/O. No provider, APFS helper, Keychain, native runtime or automatic application is exercised.

Component verification passed on the first run: 23 focused merge tests, the full workspace suite (189 passed, two existing opt-in/helper cases ignored), and three compile-fail documentation tests, including the merged-tree deserialization boundary. Strict workspace Clippy across all targets/features and whole-copy formatting passed. Tests ran serially with incremental compilation disabled. The 23 focused cases are included in the 189 workspace total; this is component verification, not an assembled application or integration-approval result.
