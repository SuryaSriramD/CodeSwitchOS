# Explicit managed runtime probe controls

The Managed workspaces view shows a probe panel for each original job. The current approved Codex assignment, exact project/team/plan/assignment/job binding and fresh retained workspace owner are required before Start. An explicit saved-status read must precede Start or any exact retry. Remounting or leaving and returning to a selection requires another read. Status lookup never launches a process.

The fixed purpose is an account/configuration observation with zero model requests. Starting it can still cause native startup effects. It grants no qualification, enrollment, admission or billing assurance. Even complete typed observations retain the workspace lifecycle fence until separate reconciliation.

Start carries only command ID, probe ID, job ID and expected job revision. Stop carries only its original command ID, probe ID and job ID. A subscribed API-scoped cache retains these identities and in-flight ownership across navigation; the UI cannot mint a replacement while the original outcome remains known or unresolved. The cache has a hard 64-job bound, with one retained view and at most one Start and one Stop per job. No pagination is needed because the backend permits one durable probe intent per fresh job.

Stop is available during an unresolved Start and across project navigation using the original immutable identity. It may arrive before the backend has recorded an intent; that outcome remains unresolved and needs explicit lookup before retry. An in-memory Stop latch is distinct from the authenticated original Stop command in saved history. Restarted historical-only records cannot reconstruct a control lane, even for a retained unresolved Stop.

Historical views preserve original project, team, assignment, plan, job and core labels. They show bounded receipt counts and allowlisted typed facts, and distinguish those observations from unresolved persistence, descendant cleanup and workspace reconciliation. The UI keeps no raw provider output, native paths, launch configuration or untrusted error text. Observations cannot lower prior durable revisions, erase a saved intent, undo a recorded Stop or revive an ended owner. Late reads cannot authorize Start after a selection or operation changed.

The browser preview rejects every probe IPC. Development verification uses mocked APIs only; it does not invoke an installed provider, access credentials or launch a probe.

## Failure before intent persistence

A failed native preparation may leave an interrupted in-memory lane without a saved authorization or native owner. A fresh explicit status response can mark only that exact lane `retryableBeforeIntent` after authenticated storage proves the original authorization, unique job index and associated original command/runtime records absent. The frontend consumes that observation only for an explicit retry of the original Start IDs while its current selection and workspace remain fresh. Start repeats the native proof and all job/owner gates; the response flag is not an execution permit.

Previously observed Preparing state may become retryable after this proof. A retained explicit retry may then accept the original lane's higher-revision live response, including recovery of a lost retry reply. Ordinary history reads cannot revive nonlive owners. Any saved history, unknown storage result, pending persistence or local/native Stop prevents rearming. Navigation still requires a new explicit read.
