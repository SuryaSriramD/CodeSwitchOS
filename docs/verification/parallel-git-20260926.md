# Parallel Git and integration verification — 26 September 2026

## Implemented

- Native Git structured paged history, refs-aware cursors, parent selection, historical file comparisons, graph lanes and linked-worktree inspection.
- Create a named linked worktree outside existing working copies. Remove only an app-created, identity-matching, clean worktree with no ignored files. Branches remain. Before-effect intent receipts survive interruption; unknown effects are not automatically replayed.
- Immutable saved-file baselines overlay dirty tracked files, renames/deletions and nonignored untracked files. Independent peer copies share no Git metadata or object directories. Original HEAD, index and files remain intact.
- Source Control maps stable run working-copy bindings to native repository IDs and can route a conversation's review to its actual agent copy.
- Integrate one to four latest completed independent-copy runs from the same checkpoint. Native writer admission excludes active users of each copy during exact, held-directory output capture. Encrypted blobs retain immutable outputs.
- Combine peer outputs with the current original project in a separate repository. Unrelated current user edits are retained. Divergent edits, delete/modify and directory/file collisions stay explicit conflicts.
- Application requires the exact reviewed digest and an unchanged reviewed target. The existing retained filesystem engine persists encrypted before-images, claims and observations. Applying preserves the Git branch/index and does not commit or push. Unknown applications remain fenced; they are never replayed on refresh.

## Automated evidence

- Workspace source-control suite: **14 passed**. Includes disposable local remotes, packed objects, linked worktrees, history/parent diffs, renamed/binary files, worktree ignored/dirty file protection and interrupted intent handling.
- Independent agent snapshot tests: **2 passed**. Includes dirty/staged source preservation, rename/deletion/binary/untracked files, ignored-file exclusion, distinct copy Git metadata, packed source, linked-worktree source and source drift.
- Peer integration core: **5 passed** (`pnpm rust test -p codeswitch-orchestrator peer_integration::tests`). Checks two-result integration while preserving newly staged user edits, binary additions, exact preview, branch/index preservation, idempotent final receipt, peer/current-original conflicts, foreign run, active owner, wrong digest, target drift and interrupted-state rejection. Approved-check tests also reject missing checks, malformed/duplicate receipts, a changed approval generation and tracked mutations made by checks. Restored records cannot inspect, apply or check candidates belonging to another application store. Metadata-only interruption recovery remains available for a planned candidate path that was never created.
- Git panel/Source Control/API UI: **24 passed**.
- Configured-check native macOS sandbox: **1 passed**. The admitted process writes in its disposable copy, observes successful exit, preserves original-project content, and receives an explicit denial when opening a network socket.
- Integration UI: **3 passed**. Explicit review gates exact-digest application, crossed-project responses are rejected, lost replies refresh without replay.
- Latest native desktop test build and frontend `tsc --noEmit` passed with the assembled modules. The final core ownership suite passed all 14 tests, including human editor/terminal coexistence on a bound independent copy and exclusion of provider writers.

Logs are temporary developer evidence at `/tmp/codeswitch-peer-final-core.log`, `/tmp/codeswitch-direct-chat-ownership-final.log`, `/tmp/codeswitch-peer-integration-ui.log`, `/tmp/codeswitch-git-ui-final.log`, `/tmp/codeswitch-agent-copy-tests.log` and `/tmp/codeswitch-git-workspaces-tests.log`.

## Boundaries

Candidate integrity and trailing-whitespace checks run. Approved Integration-target project checks can run in a fresh registered independent copy of the reviewed candidate. They use the shared bounded subprocess/process-group owner, a private HOME/TMPDIR, a fixed tool PATH and a macOS sandbox that denies network and original-project writes. Actual exit/output evidence binds the candidate digest, check definition hash and approval generation. Apply requires passing evidence for every currently approved integration check. Required custom environment variables are not supported in this initial profile; the UI receives an actionable refusal. Interrupted owners retain reservations and become recoveryRequired on refresh. The older fixed-team qualification path is not reused as an execution shortcut.

Merging is conservative at file/content level; there is no interactive three-way merge editor. Review inputs currently cap each file at 8 MiB and each complete tree at 48 MiB; unsupported worker Git metadata layouts fail capture with an error. Uncertain apply operations retain their journal and reservation for inspection; automatic rollback/retry is deliberately unavailable.

Installed-app acceptance for the assembled application is pending the root agent's build and UI verification. These automated results do not claim live provider or installed-app execution proof.
