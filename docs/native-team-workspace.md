# Native selected-conversation workspace

The native Workspace displays the current saved conversation/team instead of the browser simulation hierarchy. Browser simulation remains explicitly labeled. Context opens the exact production recipient chosen from this roster, or requires an explicit recipient choice when opened directly. Imported history remains a separate Context section.

## Observation contract

- `getProductionPlan` supplies project, conversation, selection, current team revision, supervisor identity and declared assignments. A reservation without a registered team is shown as incomplete, with Plan review recovery.
- `getTeamInboxRecipients` must match the complete current approved roster, plan hash/revision and worker/parent generations. Context embeds the existing explicit `TeamContextPreview`; it neither automatically compiles nor advances ingestion. Existing preview paging, source timestamps, omission/coverage labels, immutable delivery receipts and scoped evidence retrieval remain unchanged.
- Worker turns match project/team/approved-plan hash and revision/assignment/generation. Worker questions additionally match dispatch/run/action identities. Empty live status means unknown activity. Questions are read-only summaries; original answer/Stop/recovery owners remain in Tool requests and Worker turns.
- Supervisor turns appear only with an original request matching the current selection/team revision and exact request ID, purpose and supervisor identity. Missing correlation is unavailable, not completion. Request and turn observations have separate read times.
- Dependency observations bind the same selected team, approved plan, producer/consumer generations and declared edge. The selected output snapshot and actual recorded consumption snapshot are displayed separately. Selection never implies installation or automatic refresh.

The page labels declared work and observed records separately. It never infers validated work from prose, a finished turn, or zero exit. It does not parse `providerInput` to derive claims. The unchanged context inspector validates its existing structured evidence envelope and displays the exact preview only for inspection.

## Read lifetime and limits

Each mounted owner has seven independent read lanes: selected plan, recipients, worker turns, worker questions, supervisor requests, supervisor turns, dependencies. One initial read and one explicit recovery slot can remain outstanding per lane; a successful recovery does not pretend the original native read ended. Each slot is released only when its actual promise settles. Healthy endpoints can refresh while another endpoint remains unresolved, including a hung or failed selected-plan refresh. Those reads remain bound to the visibly retained team; opening exact context still requires a fresh verified plan and recipient. There is no timer or automatic retry loop in the overview.

A new project/API/project revision owns a new view. Old promises cannot update it. A changed conversation/team/plan invalidates dependent observations; an old reply cannot replace a newer accepted sample. Repeated plan reads reject revision regression and changed content at an unchanged revision. Failed reads preserve prior observations with stale/unavailable labeling. Read times are renderer observation times, not native activity timestamps. Independent endpoint reads do not form an atomic snapshot or establish execution eligibility.

The plan display accepts up to 2 MiB (the native team record is capped at 1 MiB, plus duplicated selection metadata), at most two assignments, three recipients, 64 worker/supervisor records, 16 input turns with existing 8 MiB validation, and two dependency edges. Context retains the existing 16-entry page and explicit byte budget. No new shared DTO, native endpoint, writer, inference, approval, qualification, or mutation constructor is added.

Navigation buttons lead to the existing Plan review, Worker turns, Tool requests and Managed workspaces screens. They do not issue their commands. The explicit context-navigation action focuses the destination heading; background reads do not change focus.

## Evidence and verification

Tests consume unchanged existing Rust fixture bytes for the encrypted-service plan, blocked supervisor broker, worker-input ledger and dependency adapter. Their existing synthetic-runtime/private-fixture labels remain; none qualifies a live provider. Cross-endpoint combinations used for race and display tests are explicitly synthetic and are not represented as an actual native journey.

[Component verification](verification/native-team-workspace-component-20260918.json) passed 69 distinct frontend cases and TypeScript. All 69 initial behavior cases passed; two incomplete test fixtures then received their 19 required neutral fields to satisfy TypeScript. The 32 affected cases and TypeScript passed on the corrected fixtures, retaining 37 unchanged cases from the first run. Production code stayed unchanged. Both phases retained all 1,029 source inputs; root verified 1,022 original main hashes before integrating the 12 exact tested files.

No native code, shared IPC or provider qualification changed. The [current debug bundle](verification/worker-context-team-main-build-20260918.json) includes this component; its native GUI and live-provider journeys remain pending.
