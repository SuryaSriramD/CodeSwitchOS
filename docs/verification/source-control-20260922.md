# Activity Bar and Source Control — 22 September 2026

## Scope

Implemented the supplied everyday-Git plan in the React/Tauri application: Activity Bar and persistent sidebars, right-hand unified/split diff review, native repository status, whole-file staging/unstaging, staged commits, local branches, fetch, fast-forward-only pull, ordinary push, working-copy catalog and durable ownership/operation receipts. Existing agent snapshots remain library based.

## Verification

- Eleven workspace Git engine tests passed against real disposable repositories and a local bare remote. Cases cover unborn repositories, literal filenames, stage/unstage/commit, separate staged/working diffs, renames/deletions/binary data, packed references/objects, shallow clones, linked worktrees, branch switching, conflicts/resolution, identity/hooks/signing errors, stale state, process timeouts and output limits. The final two cases explicitly cover tracked deletion and a local SSH replacement reporting authentication failure for fetch/push; no real credentials or remote network were used. Final log: `/tmp/codeswitchos-scm-engine-final.log`.
- Orchestrator/native tests cover project and copy scoping, exact request identity, retained work across lost replies, restart before/after dispatch, ownership exclusion in both directions, linked worktree metadata aliases, independent managed copies, projection tampering and native job/application-lock retention. Existing worker/supervisor execution regressions also passed. Final counts are recorded below.
- The frontend contract test consumes actual Rust-serialized status, diff and operation output retained in `apps/desktop/src/__fixtures__/source-control-desktop-wire.json`. Other UI fixtures are explicitly synthetic and do not execute Git or providers.
- Frontend tests cover draft preservation across every Activity Bar panel, persisted selection/width, keyboard navigation/resizing, native-only Git availability, readonly copies, stale/foreign responses, lost acknowledgments without replay, durable pending-request restoration, current-revision lookup and operation state ordering. The small-window regression checks focus entering/leaving review and continued refresh while its sidebar is closed.
- Browser visual checks at 1440 × 900 and 900 × 640 used a clearly labeled synthetic visual fixture. Checks covered the light sidebar, file sections, branch/remote controls, split review, unified drawer and central conversation. The unified-row layout defect found at the smaller size was corrected. The temporary fixture files and tab were removed; the viewport override was reset.
- TypeScript and Vite production build passed. The existing large JavaScript chunk warning remains nonblocking. No provider calls or native qualification experiments were performed.

## Corrections retained in the verification history

The initial engine pass found that a repository's mirror-remote setting conflicted with the ordinary push refspec; the explicit non-mirror override was added and the nine-case suite passed. An unresolved-conflict staging case was added after review. Backend checks found and corrected routine admission errors without terminal receipts, pending-operation restoration, and foreign-copy reconciliation scope. Strict lint caught two needless borrows, which were corrected.

The first frontend integration run passed 45/47; two old tests still expected the embedded agent inspector and were updated to the new Agents sidebar. A combined run passed 78 tests, then the actual Rust wire case and small-window regression were added. The narrow fixture initially used the preview composer's label for a native composer; its label was corrected. One test-only unsupported query option was removed after TypeScript reported it. An accidental root-directory Vitest invocation used the wrong test configuration; the supported desktop-directory command is the recorded verification run.

## Limits

These are targeted component and affected-regression checks, not a full product suite or live-provider qualification. Real network credential prompts and remote-host services were not exercised; remote mutation tests used a local bare fixture. External Git/editor/terminal processes do not participate in app ownership. A started operation without provable completion remains Unknown and reserved; general manual release/reconciliation is a follow-up, and no blind retry is offered.

## Final component results

- **79/79 frontend tests across eight files** passed in the final desktop-directory run with bundled Node. Files: App, AppProjects, ConversationWorkspace, ActivityBar, AppWorkbench, ProjectNavigation, SourceControl and source-control-api. The 18 SCM tests include the actual Rust wire fixture. Focused reruns overlap and are not added.
- **16 orchestrator/managed-copy cases, one native owner case and 21 existing worker/supervisor execution regressions** passed. The final foreign-copy lookup regression ran separately after the combined native/core run. Desktop `cargo check` and orchestrator/desktop library Clippy with `-D warnings` passed.
- Final TypeScript passed. Logs for the consolidated frontend and desktop packaging are `/tmp/codeswitchos-source-control-frontend-final.log` and `/tmp/codeswitchos-source-control-desktop-build.log`. Rust tool results were observed directly; no separate raw Rust log was retained by the implementation agent.
- A separate agent accidentally invoked the full frontend suite under system Node with incompatible experimental Web Storage globals; that run failed test setup and is not a functional source result. The final bundled-Node run above is the supported validation.

## Native packaging and installation

`pnpm desktop build --debug` passed with bundled Node and the existing internal-disk Cargo cache. Tauri produced the ARM64 app and signed both executable and private runner using the existing Apple Development identity (Team `7D2Z6K22QN`). Strict deep signature verification passed for the generated and installed bundles. This is a locally signed debug build, without notarization.

Installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`. The previous app is preserved at `/Users/suryasriramduvvuri/Library/Application Support/CodeSwitchOS/AppBackups/20260922-161016-CodeSwitchOS.app`. The app was not running when installation began. No Keychain item or permission was changed.

Native GUI inspection could not proceed because macOS was locked; the user was asked to unlock it. This is a packaging/signature result plus native service tests, not a claim of completed native GUI or Keychain acceptance. See [feature behavior and boundaries](../source-control.md), including the current 4,096-reservation development limit and deferred history compaction.

## Navigation cleanup follow-up

The user's installed-app screenshot exposed the legacy menu still appearing beside the Activity Bar. Removed the old Projects-sidebar global menu/footer links, workbench Team/Changes header shortcuts and duplicate composer Usage link. Usage, Skills Hub and Workspace tools now have one home under Settings. Native conversations expose one refresh control, which refreshes both conversation data and the workspace snapshot.

Eight affected frontend test files passed **53/53** cases; after the final Usage removal, ConversationWorkspace and AppWorkbench passed **18/18** in a focused rerun. These counts overlap. Existing navigation assertions were routed through the Activity Bar/Settings; the added regression checks absence of duplicate navigation, tool access and draft retention. An unsupported test-query option caught by TypeScript and obsolete tool-title selectors were corrected before final validation.

Final TypeScript/Vite and signed ARM debug packaging passed (`/tmp/codeswitchos-navigation-cleanup-verified-build.log`). The idle app was quit normally, the prior version backed up to `~/Library/Application Support/CodeSwitchOS/AppBackups/20260922-162710-CodeSwitchOS.app`, and the update installed at the existing Applications path. Strict signature verification passed. The actual native window was reopened and visually inspected: Projects contains only project/conversation controls, the duplicate menu and header shortcuts are absent, and Settings exposes the moved tools. The app was left on Projects with its original selection. No provider execution or repository mutation was performed.
