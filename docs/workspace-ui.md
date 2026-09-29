# Workspace UI

The application uses one conversation-first shell across Projects, Changes, shared context, Connections, Skills and operational tools. The product remains a coding tool with optional delegation; the number of agents should describe saved or observed work rather than an empty, fixed team template.

## Navigation and surfaces

- The Activity Bar switches the adjacent sidebar between Projects/conversations, Source Control, Agents, Context, Connections and Settings. The central conversation remains mounted with its draft. Selection and widths persist locally; narrow windows use drawers.
- The Projects sidebar contains New chat, project folders and their conversations. The old global navigation menu and duplicated footer links have been removed. Usage, Skills Hub and Workspace tools are available from Settings. Team and Changes use the Activity Bar; native conversation refresh also refreshes the workspace snapshot through one control.
- Workspace tools opens a searchable directory grouped into code/review, project knowledge and setup/recovery. Tool pages link back to this directory.
- Open folder launches the native macOS directory picker and derives the project name from the selected folder. The sidebar + and ⌘O open it directly; canceling preserves the current conversation and draft. Previously registered folders reopen their saved project. The composer opens a compact, searchable saved-project switcher without leaving the conversation. Projects management retains history/imports and unresolved request recovery, with no manual name/path form.
- Source Control provides everyday Git actions and a right-hand file review with unified and split modes. The older read-only Changes tool remains available through workspace tools. See [native Source Control](source-control.md) for working-copy ownership, operation recovery and current limits.
- Connections leads with the two provider accounts. Signing, experiment and readiness diagnostics form a separate, always-mounted section.
- Context and Workspace prioritize the selected objective, observed status and available actions. Long saved identities are available in labeled details. Stale, unknown and recovery states stay visible.
- Plan review links to saved plans and project checks without unmounting their controls.

## Shared styling

`workspace-ui.css` owns shell sizing, spacing, surfaces, typography, forms and common operational panels. Projects, Changes and the conversation retain their specific layouts. Global defaults must not override those components' specialized buttons, search fields or code view.

The screenshot-guided light shell and restrained borders keep the code and conversation prominent. Green/red distinguish additions and removals. Warning colors describe an actual state. `reference-ui.css` and `workbench.css` layer the current shell over the shared operational styles. Layouts support the desktop's 900 × 640 minimum window and narrower browser previews.

## Behavioral boundaries

This UI pass does not qualify execution, change provider authentication, implement direct coding sessions, or generalize the saved two-worker backend schema. Native drafts and the browser simulation remain labeled according to their actual behavior. Navigating through tools preserves an unsent conversation draft. Existing request identities, late-response checks, approvals, Stop controls and unknown-outcome recovery remain operational constraints.

Populated Projects and Changes can be inspected with a disposable, visibly labeled synthetic fixture during development. The fixture must not ship or be described as evidence of real native activity.

## September 22 reference update

The supplied Codex/Claude screenshots now guide the light project-first shell. Project names and nested selected-project conversations lead the sidebar; the selected name also appears in the welcome and above the composer. Usage shows recorded activity and explicitly unavailable token/session/model totals until the backend provides usage data. Normal startup opens the encrypted app store automatically once. Recovery and signing diagnostics are available through advanced tools. See [verification and packaging status](verification/project-chat-interface-20260922.md).
