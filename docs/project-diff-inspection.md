# Read-only local project diff

The native **Project diff** page inspects the currently registered original local Git project. Refresh lists bounded staged and working-tree changes. View patch explicitly reads one listed entry again. This is a developer inspection tool; it does not stage, commit, apply, mount, invoke a provider, adopt a managed workspace, authorize integration, or restore writer authority.

## Boundaries and APIs

- Workspace: `inspect_project_diff(path)` and `inspect_project_file_diff(path, inspection_digest, entry_id)`.
- Trusted broker: `CoordinatorService::project_diff(session, request)` and `project_file_diff(session, request)`.
- Native IPC: `get_project_diff { request: { expectedProjectId, expectedProjectRevision } }` and `get_project_file_diff { request: { expectedProjectId, expectedProjectRevision, inspectionDigest, entryId } }`.
- The renderer cannot supply a root or file path. The broker reads the selected project projection directly, verifies its revision and current core, derives the root, and checks both again after filesystem work. Reads do not append project events.
- A desktop permit permits one inspection at a time. Background reads retain the service, core session, and duplicated application lock without holding the runtime/UI mutex. A failed, superseded, or busy request requires a new explicit read; it creates no write intent.

A returned list binds HEAD, the raw index digest, safe literal paths, working content identities, local ignore rules, Git metadata, and held root/Git/object directory identities. Per-entry IDs hash exact path spelling, comparison layer, and any old rename path. File reads require the exact inspection digest and listed entry ID, re-observe the whole bounded scope, and discard results on mismatch. The UI independently fences API/project/revision/request changes and validates identities and fixed display limits.

Two matching observations detect ordinary drift. **They are not an atomic snapshot, an adversarial-filesystem snapshot, a quiescence proof, or an integration approval.** External edits can occur afterward. macOS cannot traverse directory children through `/dev/fd`, so libgit2 reads loose objects through a canonical path; held physical identities and a bounded no-symlink/no-alternates inventory are checked around those reads. Returned Git objects must match the requested OID and type. These reads must never be reused to grant execution or integration authority.

## Supported content and fixed bounds

The initial scope is a standard non-bare checkout with a physical `.git` directory, SHA-1 object format, loose objects, and index version 2 or 3. Unborn and detached HEADs and ordinary packed refs are supported. Conflicted index entries remain explicit and have no text patch. Byte-identical unambiguous renames are paired; edited or ambiguous renames remain add/delete entries.

| Bound | Limit |
| --- | --- |
| Working paths enumerated | 10,000, including ignored directory entries encountered |
| Git metadata entries enumerated | 20,000 |
| Displayed change entries | 200; larger lists explicitly report partial coverage |
| Candidate working/text blob | 256 KiB |
| Working bytes and local rules per pass | 64 MiB |
| Changed-entry bytes per assembly pass | 64 MiB |
| Tree metadata bytes per pass | 64 MiB; 4 MiB per tree object |
| Commit / index / packed refs | 1 MiB / 16 MiB / 1 MiB |
| Local ignore file / Git config | 64 KiB each |
| Physical Git metadata file / aggregate | 64 MiB / 256 MiB |
| Patch input lines / output | 4,000 lines per side / 64 KiB UTF-8 |
| Relative path / nesting | 4,096 bytes / 128 components |

Repeated phases have separate bounds; the 64 MiB content bound is not a claim that an entire two-pass inspection performs only 64 MiB of total IO. Files above the candidate bound are explicitly unavailable, even when a complete content comparison could have shown they were unchanged. Binary/non-UTF8 content is labeled without a text patch. Overlong patches are explicitly partial or unavailable.

Working reads open each path component with `openat` and `O_NOFOLLOW`. Symlinks, special files, submodule directories and nested repositories are not followed. A tracked descendant behind a substituted symlink parent is unavailable, not inferred deleted. Non-UTF8 path bytes and unsafe spelling aliases are rejected rather than converted into colliding display names. Spaces are preserved.

Only safely read local `.gitignore` and `.git/info/exclude` text is fed to [`GitignoreBuilder`](https://docs.rs/ignore/latest/ignore/gitignore/struct.GitignoreBuilder.html). No library filesystem walker, global ignore configuration, or include expansion is used. Pattern matching is case-sensitive; Git configuration does not change the matcher. Tracked paths remain visible despite ignore rules. Traversal into an excluded directory solely to reach tracked files does not reveal its untracked siblings, and nested whitelist rules cannot override that excluded parent.

## Explicit unsupported cases

**Packed object databases are unsupported in this slice. Packed refs are a separate supported format.** A final object header does not bound libgit2's temporary allocation for compressed delta instructions, bases, and intermediate objects. The inspector therefore rejects pack storage before opening the ODB, including case aliases on case-insensitive APFS. It does not claim a safe packed-object decoder.

Linked worktrees, bare/shallow repositories, alternates, grafts, redirected/common Git directories, submodule metadata, reftable, configuration includes/extensions/escaped syntax, sparse/split indexes, index version 4, skip-worktree/intent-to-add flags, and unknown index extensions are unsupported. Only `TREE` and `REUC` optional index extensions are accepted. Unsupported, oversized, corrupt, locked, or drifting repository data produces a fixed safe broker error; no raw object path or content is returned in error messages.

No shell Git, hook, external diff, textconv, clean/smudge filter, repository status engine, or model call is used. Patches compare already bounded byte buffers with libgit2's buffer diff API. No repository files are written by inspection.

## Verification scope

Temporary Git repositories exercise staged/unstaged/untracked/deleted files, literal spaces, exact and edited renames, local ignore inheritance, conflicts, binary/oversized/symlink paths, non-UTF8 index evidence, changed HEAD/index/worktree/root, packed refs, rejected packed objects/case aliases, fixed byte/path limits, and inert hook/filter/driver settings. Broker fixtures cover selected-project/current-core fences, exact digest/entry lookup, unsupported redirects, safe errors and absence of persisted read events. Desktop/UI fixtures cover exclusive background reads, explicit native-only reads, stale API/navigation/selection responses, mismatched replies, fixed UTF-8 rendering bounds, partial lists and patches.

These fixtures do not qualify live provider execution, native containment, managed workspace recovery, or an approved integration diff. Pack decoding, editor/terminal actions, staging, commits and integration approval require separate work.
