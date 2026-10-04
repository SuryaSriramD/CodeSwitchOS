# Activity Bar and Source Control

CodeSwitchOS now has a narrow Activity Bar for Projects/conversations, Source Control, Agents, Context, Connections and Settings. Tool sidebars leave the conversation and unsent message mounted. Sidebar selection and panel widths persist on this device. The sidebar and file review become drawers below 1,100 pixels; the native minimum window remains 900 × 640.

## Everyday Git

Open a registered local project, select **Source Control**, and choose its working copy. The sidebar shows the branch, upstream, ahead/behind counts and separate Changes, Staged changes and Conflicts groups. File selection opens a right-hand diff with unified and side-by-side modes. Narrow windows start in unified mode.

- Stage or unstage a whole file with its plus/minus button. Renames include the original path.
- Enter a message and select **Commit staged changes**. Git uses the configured identity, hooks and signing. Unstaged changes stay outside the commit.
- Create a branch at the current commit or select an existing local branch. Switching requires a clean working copy.
- **Fetch** uses the selected remote. **Pull** uses the current upstream, requires a clean working copy, and permits fast-forward updates only. **Push/Publish** sends the current branch with an ordinary explicit refspec; Publish also sets its upstream.
- Existing Git credential helpers and SSH configuration handle authentication. CodeSwitchOS does not copy credentials into its settings. Noninteractive authentication failures retain Git's screened error output for diagnosis.

Refresh runs after operations, on application focus, and every five seconds while Source Control or its diff is visible. This detects external edits without a filesystem watcher. A changed repository observation invalidates the old diff and write request. Keyboard users can navigate the Activity Bar with arrows/Home/End, resize a focused panel edge with arrows, and close a drawer with Escape.

## Native service and ownership

`codeswitch-workspace::source_control` invokes the installed Git executable with fixed arguments and literal paths. Existing library-based agent snapshot operations remain separate. Status and file comparison support ordinary repositories, packed objects, shallow clones and linked worktrees.

The orchestrator binds every request to the current project revision and a native-issued working-copy identity. Git state tokens include observed Git metadata and changed-file content. Writes revalidate state before dispatch and share durable ownership with agent, integration/check and workspace-lifecycle operations. Related linked worktrees share Git metadata ownership; independent managed copies retain separate ownership. Active agent copies remain inspectable. The current application has no independent editor-save or interactive-terminal writer service; future implementations must use the same reservation interface. External tools cannot be locked by the app, so Git's own locks and fresh state checks remain necessary.

Operations persist an exact request ID and reservation before launch, record dispatch, and retain terminal output. The native owner survives renderer navigation or a lost IPC reply. Polling an existing ID never executes Git again. Status restores a pending request after renderer restart.

An intent proved never to have started is released as failed. A started operation without verified completion remains **Unknown**, and keeps its working copy reserved. The interface offers status inspection, not a blind retry. Checking an unknown request records bounded, read-only reconciliation findings on that original request. These compare captured index, parent/tree/message, branch refs, or managed worktree identities with current metadata without executing Git, hooks, filters, signing helpers or network requests. Matching state cannot prove that the original process and hooks ended; the outcome stays **Unknown** and ownership stays reserved. Repeated checks with unchanged evidence do not add duplicate records. Restarting the app preserves both findings and the fence.

Preimages are captured only for new native requests; historical missing preimages remain unavailable. This first metadata inspector explicitly reports unavailable evidence for packed objects, linked/extended metadata, configuration includes, oversized observations and remote outcomes. Stage findings report selected-index changes without inferring bytes transformed by clean filters. Worktree registration findings do not certify file contents. A qualified process-settlement boundary is still required before general reconciliation can release an unknown operation. The existing unstarted-intent path and atomically persisted terminal receipts remain the only applicable completion paths.

## First-version boundaries

No partial-line staging, destructive reset, force push, history graph, three-way merge editor or VS Code extension host is included. Conflicts appear separately and a resolved file can be staged; unresolved two-sided diff and conflicted unstaging require external conflict tools. Submodule/directory staging is unsupported. Unsupported path encodings/control characters and oversized observations fail explicitly.

Processes are bounded to 120 seconds and 8 MiB of captured output; previews are limited to 256 KiB. Status supports up to 20,000 changed entries, 64 MiB per changed file and 256 MiB of total changed content. A process group supports descendant cleanup; it is not a sandbox for repository hooks. Global/included Git configuration and external Git clients are outside cooperative locking.

The current durable execution projection retains up to 4,096 SCM reservations, including completed ones, per app store. History compaction is not implemented; reaching that limit rejects further writes. This development-version limit must be addressed before unrestricted long-term use.

Browser preview explains that real Git requires the native desktop app. No synthetic status, credentials or operations are presented as native results. Provider execution readiness is unchanged by this feature.

See [verification](verification/source-control-20260922.md) for tested behavior and packaging status.
