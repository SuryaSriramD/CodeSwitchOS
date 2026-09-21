# Workspace UI

The application uses one conversation-first shell across Projects, Changes, shared context, Connections, Skills and operational tools. The product remains a coding tool with optional delegation; the number of agents should describe saved or observed work rather than an empty, fixed team template.

## Navigation and surfaces

- The primary sidebar contains Conversation, Projects, Context and Changes. Connections and Skills stay at the bottom.
- Workspace tools opens a searchable directory grouped into code/review, project knowledge and setup/recovery. Tool pages link back to this directory.
- Projects presents saved folders as rows with the current selection, path and date. Add project opens an inline form and retains an unfinished draft if closed. History/import tools stay mounted behind their disclosure; unresolved project-opening controls remain visible.
- Changes presents a file list beside the selected patch. Search and staged/working filters operate on the inspected list. Binary, oversized and unsupported files have explicit explanations. Refresh and file reads remain explicit and bound to the original project, revision and inspection.
- Connections leads with the two provider accounts. Signing, experiment and readiness diagnostics form a separate, always-mounted section.
- Context and Workspace prioritize the selected objective, observed status and available actions. Long saved identities are available in labeled details. Stale, unknown and recovery states stay visible.
- Plan review links to saved plans and project checks without unmounting their controls.

## Shared styling

`workspace-ui.css` owns shell sizing, spacing, surfaces, typography, forms and common operational panels. Projects, Changes and the conversation retain their specific layouts. Global defaults must not override those components' specialized buttons, search fields or code view.

Neutral dark surfaces and restrained borders keep the code and conversation prominent. Green/red distinguish additions and removals. Warning colors describe an actual state. Layouts support the desktop's 900 × 640 minimum window and narrower browser previews.

## Behavioral boundaries

This UI pass does not qualify execution, change provider authentication, implement direct coding sessions, or generalize the saved two-worker backend schema. Native drafts and the browser simulation remain labeled according to their actual behavior. Navigating through tools preserves an unsent conversation draft. Existing request identities, late-response checks, approvals, Stop controls and unknown-outcome recovery remain operational constraints.

Populated Projects and Changes can be inspected with a disposable, visibly labeled synthetic fixture during development. The fixture must not ship or be described as evidence of real native activity.
