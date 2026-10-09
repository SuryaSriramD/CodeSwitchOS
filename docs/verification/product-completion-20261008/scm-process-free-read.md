# Process-free source-control status and diff candidate

Source-only candidate on integration89 (`ce8a86ed0d51d2513b105f0c3207924a2d2c4b1f`). No specialist builds or tests were run. This replaces the actual ordinary status/diff read graph, including registered linked/managed-copy resolution and restarted original operation recovery's repository lookup. Mutation execution, historical CLI readers and reconciliation retain their existing transport and owners.

## Actual call graph and negative proof

`CoordinatorService::observe_source_control_status` and `observe_source_control_diff` start a same-thread `GitLaunchObservation` before any source/copy resolution. Their fixed read graph uses `NativeGitRead`; catalogue resolution also selects the native implementation of working-copy identity/generation checks. The original non-Send read retains that interval through final current Core/catalog/selected-project/lifecycle checks. Only successful fixed publication can yield the non-Clone/non-Send `ProcessFreeScmRead`; it has no caller constructor, serde representation, writer or dispatch API. The actual desktop SCM read worker consumes it in its one-use response publication. Slot/activity acquisition remains nonblocking under Store; wake/drop stays outside native guards.

This is a negative proof for this audited native call graph and original thread, not a generic observation that all processes or descendants settled. An intervening actual GitEngine launcher entry prevents publication. Resources and compact identities remain retained in this package. The earlier resource-shedding proposal remains withheld until this prerequisite and its joined retirement path are reviewed and qualified.

## Pinned library and excluded effects

The existing production workspace dependency is git2 0.20.4 with libgit2-sys 0.18.8+1.9.7, `default-features = false`, `vendored-libgit2`; no dependency or lockfile changes are made. Primary source was inspected in the locally retained Cargo registry:

- libgit2 `repository.c` open/open_ext: local discovery, metadata, configuration and object database. Rust `Repository::open` uses NO_SEARCH and not FROM_ENV.
- `diff_generate.c` and `diff_file.c`: workdir reads can apply **built-in CRLF/ident** filters. This code does not claim “no filters”.
- `filter.c` default registry contains the built-in CRLF/ident filters; no custom registration or ODB backend exists in the inspected application/workspace/orchestrator source.
- `diff_driver.c`: external command/textconv execution is unsupported in this pinned implementation. These reads install no hook, driver, credential, network, pager or custom callbacks.
- `diff_generate.c`: index persistence requires UPDATE_INDEX. Status explicitly sets `no_refresh(true)` and `update_index(false)`; diff sets `update_index(false)`.

Native status refuses applicable custom filters before list construction. Merely defined, unused filter configuration does not exclude an unrelated repository. Conflicts, submodules, unsupported extensions, sparse configuration, shallow/grafted/replaced ancestry and potential staged rename pairs are explicitly unavailable. There is no CLI fallback. Status does not silently recast an unknown conflict or possible rename as a different supported operation.

Diff uses a literal one-path specification and checked before/after sides. Native tree/index/workdir diff preserves addition/deletion/mode/CRLF headers; no rename-similarity pass is enabled. Patch output is charged before each append. Typed `before`/`after` remain the original raw bytes, with existing binary/UTF-8 handling.

## Existing mutation compatibility

Native status hashes a separate internal domain plus the same physical repository identity, full exposed state, index/local config bytes and exact changed working-file bytes. The public token remains a 64-character digest. Existing CLI token computation is unchanged. The existing mutation `current` guard first accepts its exact original CLI token; otherwise it requires equality to a newly recomputed native token. This adds no writer permission or replay path. The original request/digest remains immutable; later content/index/head changes refuse. Actual mutation command/claim/lifecycle gates remain in place.

## Bounds and remaining limits

Preflight limits the existing 20,000-row/index/traversal count, depth 128, 64 MiB individual worktree file, 256 MiB aggregate inspected content, 8 MiB exposed output/config, and existing metadata limits. Tracked files are checked even under an ignored parent. Native status rechecks identical tokens and physical identities. Ancestor counting is an explicit bounded local commit walk, with per-object and aggregate bounds. Exact diff sides must each fit 256 KiB before patch construction. Unsupported larger previews are unavailable; they are not silently truncated inputs.

**These checks are not an interruptible libgit2 allocation or traversal guarantee.** Libgit2 status constructs its own list and opens local configuration/object data internally; another process may change repository size during a call. Checks and deadlines surround those calls but cannot preempt them. This package therefore does not close large-repository/10k responsiveness qualification, or authorize dropping an unresolved worker. Successful return and actual join are still required for any later resource-retirement design.

## Authored evidence, not executed

Six workspace test groups use actual disposable repositories and verify raw repository bytes before/after status/diff, literal paths, unborn/staged/working content, linked/locked worktrees, inactive external commands, explicit unsupported filters/renames/large previews, binary/deleted sides, and genuine legacy mutation-token compatibility. Four native Store groups exercise fixed status/diff proof publication, linked-copy generation compatibility, real launcher contamination refusal, and Core revocation refusal. Existing SCM read task tests remain applicable to current runtime/access gates and one-use publication. No test result is claimed.
