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

## Recovery receipt worker custody

Fallback `start_source_control_operation` replay inspection and operation-status
lookup now use a fixed retained `ScmRecovery` worker. Its random native poll ID is
separate from the original mutation ID. It can authenticate an existing request,
reconcile an already retained completion, or persist read-only recovery findings;
it cannot construct `Work`, start Git, or retry the mutation. Existing live
mutation Tasks continue through their exact parent-owned inspection path.

Each fallback retains its actual `JoinHandle` before releasing the worker. A final
Store-gated source read authenticates the original receipt and checks project,
repository, Core, current runtime sources, and exact expected receipt. Existing
request lookup additionally checks the saved original input digest. Historical
receipt access remains possible during deletion, without granting a writer.
Executor wake/drop hooks run outside the publication guards, and polling performs
no Store or Git work. Abandonment, missing history, stale Core/runtime, publication
failure, thread panic, or uncertain join keeps the poll and its resources retained.

A successful response alone is insufficient: the response must be consumed, the
fixed observation must contain no Git launches, and a later retained worker must
actually join the original thread before removing that poll's custody. Up to seven
ordinary fallback workers plus one reserved joining worker are admitted. Only the
poll's entry is removed; old mutation entries, application leases, process owners,
and their recovery controls remain. This does not establish global quiescence or
qualify native allocation/preemption bounds.

Regression sources cover both fallback forms, callback refusal on source drift,
actual handle retention before release, one-use response, changed Core, abandoned
and missing replies, predecessor joining, and preservation of mutation custody.
Native execution of these tests remains an integrated-candidate validation gate.
