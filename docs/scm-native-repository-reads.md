# Native repository history and immutable commit reads

The four `git_workspaces` routes now use a closed `ScmRepositoryRequest` through
`NativeActivity`'s original SCM read worker. The original thread handle is retained
before release. The reply is published once under the current runtime and Store
guards. Renderer abandonment, failed access checks, or unknown thread outcomes
retain recovery ownership. Only successful response consumption plus the actual
joined original thread permits this read's resources to retire; it cannot settle
an older mutation owner or establish global quiescence.

The flattened project/repository response contract and history's caller-selected
1–100 limit remain. Repository selection goes through the application catalogue,
including the exact selected registered or managed copy. Before publication the
current project, Core, catalogue, lifecycle, selected row, root and repository ID
must still match. Repository ID includes canonical root/Git/common-directory
paths and their device/inode identities. History also rechecks its refs/HEAD/
shallow token. Commit and journal reads repeat their fixed native observation and
require full typed equality.

Commit inspection accepts exact lowercase 40-character SHA-1 IDs. Parent selection
comes from the hash-verified commit headers; an explicit parent must actually
belong to that commit. The local ODB reader verifies object type, length and hash
before copying raw tree or blob data. Tree entries require canonical modes,
Git's directory-aware name ordering, unique literal UTF-8 paths and bounded depth.
Exact unique OID/mode pairs are renamed; edited or ambiguous pairs remain separate
additions/deletions. Blob patches use the pinned library's buffer-only xdiff API,
with no repository, filters, hooks, workdir traversal or external callbacks. Patch
headers use Git C-quoted bytes. Binary sides and omitted oversized hunks are
reported explicitly. Gitlink content, graft/replace semantics, malformed objects,
and shallow-boundary diffs are refused rather than reconstructed.

Each commit read charges at most 32 MiB for explicit reads/copies and 40,000 tree
entries, with 128 tree levels/parents, 256 KiB commits and an eight-MiB blob limit.
Checks run between native calls against a ten-second deadline. These bounds do
not claim preemption inside libgit2 or a bound on its internal allocation. Installed
performance and runtime resource qualification remain separate acceptance gates.

Private worktree journals are inspected at most 128 × 16 KiB, within at most 4,096
common-directory entries and ten seconds between calls. Files use no-follow reads
and before/after descriptor metadata checks. Unknown JSON fields, forged
filename/path hashes and unsupported records fail. Physical device/inode mismatch
produces `needsInspection`; missing paths produce `missing`. Repeated exact source
bytes and derived phases must agree. Journal history never grants deletion access.

Focused regression sources cover immutable content and absence of writes/launches,
exact/ambiguous rename handling, malformed raw objects, parent/ancestry refusal,
binary/large/gitlink content, forged/symlinked journals, all four scoped publication
paths, queued revocation, abandonment, one-use replies and actual joined-worker
retirement. These are authored tests; qualification requires a recorded run of the
exact integrated candidate.
