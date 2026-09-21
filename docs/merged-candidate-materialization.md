# Retained merged-candidate repository

`RetainedMergedSnapshotMaterializer` takes the exact immutable clean result of
`merge_snapshots` and creates a separate Git repository under its original held
parent. This connects the merge's selected file bytes to physical integration
input. It does not authenticate artifact eligibility, allocate a volume, admit a
writer, run checks, approve a result or apply changes to the original project.
Those coordinator operations remain required before this primitive is exposed
as a product integration action.

## Input and provenance

The constructor retains a duplicate of the caller's original parent descriptor
and uses the fixed child `integration-{UUID}`. Construction performs identity
checks but creates no destination. The caller retains the original volume,
application lock and lifecycle authority. Existing destinations are never
adopted, overwritten or removed.

`materialize(merge, options)` accepts a non-deserializable `SnapshotMerge`, not
renderer bytes or a reconstructed captured snapshot. Any conflict rejects the
attempt before filesystem mutation. The complete candidate's exact sorted
paths, raw bytes and executable flags feed the same bounded Git object/index
writer used by retained captured-snapshot materialization. Git commands, hooks,
filters, ambient configuration and candidate scripts are never executed.

The resulting repository has its own object database, index, config and baseline
commit. It has no shared object store, alternates or worktree links. Deletions
remain absent. Both content and executable mode from an accepted merge are
preserved. No input source repository is reread.

Merged provenance stays distinct from captured-snapshot provenance:

- `MergedSnapshotMaterializationObservation` records the exact ordered merge
  digest and candidate content/tree digests, file count and raw byte count.
- The physical `ManagedRepository.snapshot_id` is the candidate's content
  digest; its `source_head` is null. This names the generated baseline's content,
  not a claimed source capture. No captured `Snapshot`, source root, source inode
  or capture digest is manufactured.
- `.git/codeswitch-merge.json` stores the exact tuple
  `("codeswitchMergedBaselineV1", mergeDigest, mergeRecord)`, binding the ordered
  baseline/left/right input identities. It is included in retained output
  verification and disk accounting.
- The existing `.git/codeswitch-baseline.json` records the physical repository's
  generated Git baseline. Older captured-snapshot APIs and their manifest shapes
  remain unchanged.

A serialized observation is data only. Neither it nor its manifests can recreate
a retained owner or supply execution authority. `executionAvailable` stays false.

## Retention and verification

One attempt is consumed before input validation or effects. Conflict, early Stop,
deadline, filesystem failure, panic or uncertain output cannot renew it. The
shared engine retains the original parent, opened root, partial file/directory,
disk accounting and original deadline/Stop. Drop closes owned descriptors but
does not delete a tree, detach a volume, release a fence or claim quiescence.

`verify` requires the original merge digest and candidate record and rechecks
every retained output identity, byte hash, mode and directory inventory. Even a
different ordered merge with identical resulting bytes is a different input and
is rejected. New verification options cannot extend the original deadline or
clear its Stop signal. A new owner cannot adopt an existing destination.

The existing materialization defaults remain in force: at most 50,000 files,
32 MiB per file and 256 MiB raw output, with separate path, directory, metadata,
conservative Git/worktree allocation and available-space bounds. The merged
provenance manifest is bounded independently by the metadata ceiling and charged
like other output. A larger pure merge can therefore be rejected before physical
materialization. Case/Unicode aliases that collide on the destination filesystem
are not silently combined: exclusive creation fails and retains partial effects.

Cancellation is cooperative between bounded work units. Filesystem calls and
allocator operations are not forcibly interruptible. Directory identity checks
are finite observations, not exclusion of every same-user race. Physical access
control, current dependency eligibility and global writer admission belong to the
coordinator and native qualification layers.

## Verification scope

Thirteen authored component tests cover actual temporary repositories: complete
binary bytes, composed executable changes and deletion, Git object/index/clean
status, independent destinations, exact provenance metadata, conflict rejection,
empty output, equal-tree/different-provenance rejection, output/manifest/root
drift, early and mid-write cancellation, injected effect failures, retained
uncertainty, preexisting destinations, original deadline/Stop and disk policy.
The 13 new cases and 21 existing captured-snapshot materialization cases passed.
The existing tests retain their assertions; one private Plan fixture now borrows
the captured tree through the shared internal view. The complete workspace
library passed 202 tests, with two existing opt-in cases ignored; four
compile-fail documentation checks, strict workspace/all-target/all-feature
Clippy and formatting also passed on unchanged source bytes. The initial
compilation failure from that private Plan fixture is retained separately.
These are isolated component checks; no provider, Keychain or native APFS
experiment or full application/frontend/bundle check is performed here.
