# Saved project conversations

Plan review includes a project-scoped conversation list. Each conversation has a
separate team and saved plan. Creating a conversation selects it; switching keeps
other conversations and their histories. Renaming changes the saved title, including
an unselected conversation's title. Duplicate titles remain distinguishable by
their saved conversation IDs.

The native service authenticates the current project, catalog and selection revisions.
The renderer does not infer plan approval or execution eligibility from a selection.
Creating or switching conversations does not call a model. Browser preview exposes
the missing capability explicitly.

## Recovery and current state

The renderer retains the full original command while navigating and remounting within
the same API session. Recovery sends that exact request. A historical receipt confirms
persistence; it never switches the active conversation. A fresh catalog read determines
the current selection. If the page or process is restarted without the original command,
the catalog still discovers saved conversations; it cannot invent the lost command ID.

A missing receipt does not cancel an unresolved original IPC call. Same-request retry
is offered only after that original reply has rejected and a receipt read reports
absence. Independent, bounded list and receipt read lanes permit explicit recovery
when an earlier response remains pending. Navigation and later commands fence late
responses. Explicit Finish removes resolved local recovery controls and restores focus.

Creation reserves a conversation and then registers its team. If registration is
interrupted, the original receipt records the reservation. The catalog reports the
team as unfinished and the existing explicit Finish team registration action completes
the selected team. Historical recovery never performs that second step automatically.

## Bounds and evidence

The complete list contains at most 64 conversations. Titles allow 256 UTF-8 bytes;
objectives retain the core 16,384-byte limit. The adapter uses exact `{ request }`
wrappers for catalog, change and original receipt lookup. Runtime decoders reject
unsafe counters, unknown fields, wrong scope, duplicate identities and inconsistent
receipt revision arithmetic. These are wire checks, not additional execution authority.

[Component verification](verification/project-conversations-component-20260918.json)
passed **115 distinct Rust/native tests and 64 frontend tests**, strict orchestrator
and desktop checks across all targets/features, workspace formatting and TypeScript.
The frontend compatibility cases consume the byte-identical output from the successful
real encrypted native test through mocked transport. All 996 Rust-phase and 997
frontend-phase inputs remained unchanged within each attempt.

The evidence retains two initial test compilation errors, the cross-project command
ID collision and its production fix, and the subsequent direct-storage test lookup
corrections. Internal database command IDs now include the project; public request and
receipt IDs remain unchanged. Sixty-one unchanged passing cases from the corrected
production source are retained alongside 54 later passes; earlier repeated cases are
not added to the count.

This component is integrated in source after the current debug bundle. It adds no
live provider, packaged GUI or full application qualification. Native qualification
remains 2/17, and the full conversation/terminal milestone remains unfinished.
