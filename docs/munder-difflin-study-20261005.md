# Munder Difflin: architecture, reusable features and CodeSwitchOS fit

5 October 2026 · Source study and adoption recommendation

**Recommendation:** use Munder Difflin as a close product comparator and a source of selected UI, policy and test patterns. Retain CodeSwitchOS’s React/Tauri application, native Rust coordinator, encrypted evidence and official provider transports. Its strongest contributions are agent/task visibility, connection setup and credential brokering, reusable role presets, and practical lifecycle regression scenarios.

## Evidence and scope

Reviewed upstream commit [`428223ac55b50367e158a77c48984816dfddcc52`](https://github.com/HarnessMD/munder-difflin/commit/428223ac55b50367e158a77c48984816dfddcc52), dated 5 October 2026. The README advertises v0.5.3 while `package.json` reports 0.4.6; this review identifies the source by commit, not by an assumed release equivalence. [README][md-readme], [package manifest][md-package].

CodeSwitchOS initial source pin: `43dd73814b12da96a2f16bc96ff5b02d26fd2988`, with the [product tracker](../Progress.md#current-completion-baseline) read on 5 October and [architecture](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/SYSTEM_ARCHITECTURE.md:7). The workspace was active with concurrent verification/documentation updates; the commit alone does not reproduce every tracker statement. This was a source/documentation review: no upstream install scripts, application, tests, models or integrations were run. Described implementation is not fresh runtime qualification.

This study extends the [OpenClaw/Hermes comparison](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/openclaw-hermes-comparison-20260927.md) and [connectivity proposal](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/connectivity-expansion-proposal-20260927.md). Those documents retain their September baseline. Today, CodeSwitchOS has richer canonical chat evidence and versioned handoff capture, but verified handoff activation, shared execution admission and broad Connections remain incomplete. [Current execution gaps](../Progress.md#phase-1-complete-execution-admission-and-everyday-providers), [handoff status](../Progress.md#phase-4-deliver-verified-continuity-and-automatic-failover).

## What this harness actually does

Munder Difflin is a local Electron/React desktop that coordinates existing coding CLIs. Its office visualization sits above a substantial runtime: terminals, editor/Git, tasks, messages, hooks, memory, telemetry and inbound work. The architecture has two planes feeding a typed renderer bridge. [Architecture][md-architecture].

| Layer | Implementation and role | CodeSwitchOS implication |
| --- | --- | --- |
| Desktop | React, Pixi.js office view, xterm terminals and Monaco editor. | Study the fleet/task UX; our existing workbench already supplies editor and terminal foundations. |
| Terminal plane | Electron main owns `node-pty` sessions, filesystem and Git operations. | Keep supported structured Claude/Codex transports for managed work; terminal readiness is a different contract. |
| Event plane | Provider hooks, Hive messages, task state and routing; a model-backed GOD/Michael agent coordinates work. | Route observations into our project activity registry. Optional planning can propose tasks to the native scheduler. |
| Coordination state | Files for identities, Markdown memories, mailboxes, task ledger and event logs, plus SQLite-backed application data. | Use our canonical encrypted records and receipts as the authoritative store. |
| Integrations | Slack, generic inbound webhooks, REST registry/broker, and MCP configuration catalog. | Useful implementation references for planned Connections, with additional operation-level policy and recovery. |

The provider roster is broad, but support depth differs. For example, Copilot’s preset is one-shot print mode, some providers have no verified compaction command, and terminal readiness can be an initial-frame plus elapsed-time heuristic. A supported launch preset does not establish equivalent resume, tools, approval, telemetry or cancellation. [Provider automation][md-provider-automation], [readiness heuristic][md-readiness].

CodeSwitchOS deliberately uses independent agents with native scheduling and no permanent supervisor. Importing Munder’s GOD/Hive orchestration wholesale would change that accepted design and introduce another execution/state owner. [CodeSwitchOS architecture](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/SYSTEM_ARCHITECTURE.md:7).

## Features that help this product

| Priority | Feature to adopt | User benefit | Adaptation required |
| --- | --- | --- | --- |
| Immediate | Lifecycle regression scenarios | Stop, crashes and quit/reopen preserve truthful status and work. | Port scenarios into our native and installed-app qualification; retain uncertainty when cleanup cannot be proved. |
| High | Session-generation guards and explainable queue holds | Late events cannot overwrite a replacement session; users can see why work is waiting. | Audit and extend existing generation guards only where coverage is missing; expose reasons such as paused, awaiting approval or resource admission. |
| High | Agent/task activity view | See who is working, dependencies, blockers, checks and results without opening every chat. | Build a projection of existing project activity and evidence. A model-written “done” status must remain distinct from observed checks and reviewed integration. |
| High, within Connections | Declarative capability catalog and readiness UI | Understand what is connected, available, missing or revoked. | Qualify each runtime/tool version and permission surface; binary presence alone is insufficient. |
| High, within Connections | Credential broker and connection templates | Both supported providers can use the same approved service without receiving its service token. | Native Keychain custody, project/tool/action grants, revocation and durable action receipts. |
| After broker qualification | GitHub/CI and Slack/webhook intake | Turn an issue, failed build or approved message into tracked work. | Authenticate ingress, persist acceptance, deduplicate delivery, obtain appropriate execution authority and reconcile uncertain external writes. |
| Medium | Shareable specialist presets | Reuse a test-writer, reviewer or migration-planner configuration. | Import as a reviewed preset/instruction Skill with pinned provenance; do not activate extra tools or command flags implicitly. |
| Medium | Loop/error/stall detection and fleet usage | Explain stuck work and offer intervention before wasting more time. | Use native observations; separate heuristic warnings from enforced admission, interruption and settled ownership. |
| Later | Scheduled missions and memory condensation | Recurring project maintenance and bounded context. | Explicit scope, spending and durable recovery; generated memory changes enter our proposal/evaluation workflow. |

Task UI and preservation helpers are concrete sources: [TasksKanban][md-tasks], [task ledger patching][md-task-ledger]. Preset validation restricts manifest fields, flags, providers and catalog references: [Hire manifest][md-hire]. These are useful patterns even where the underlying storage and runtime should differ.

Two smaller runtime patterns are especially valuable: reject late output/exit callbacks from an older session object, and calculate explicit hold reasons before attempting a wakeup. Port those into native run generations and scheduling diagnostics. [Session guards][md-session-guards], [wake decisions][md-wake].

## Connectivity: the useful part and its limits

There are three separate capabilities here:

1. **REST access.** The registry models GitHub/custom REST connections. Templates include Linear, Jira, Notion, Sentry and other APIs, but provide endpoint/auth metadata rather than complete service clients. Gmail, Calendar and Salesforce are explicitly deferred because this registry lacks OAuth refresh. The broker binds to loopback, grants a per-worker capability token, resolves configured destinations and injects service credentials at forwarding time. [Registry and templates][md-integrations], [broker][md-broker].
2. **Inbound work.** Slack has a dedicated adapter. Generic webhooks can create tracked tasks; strict-mode intake can remain pending for operator approval. An inbound Telegram-shaped webhook is different from a complete Telegram conversation/reply adapter. [Slack ingress][md-slack], [webhook dispatch][md-webhooks].
3. **MCP configuration.** A catalog wires server specifications into agent configuration. Several entries retain `TODO-verify` comments. The catalog labels a filesystem read/edit server `safe-readonly` and enables it by default, so its tier name must not be reused as a verified read-only guarantee. [MCP catalog][md-mcp].

The REST broker is a particularly useful reference, but its existing worker launch grants **all enabled integrations**, and the broker authorizes integration IDs rather than individual operation effects. Its capability token is still a bearer credential requiring protection. For CodeSwitchOS, bind grants to the exact project, account, tool, allowed action and authorization generation. Keep provider authentication separate from service credentials. [Worker grants][md-worker-grants], [broker request handling][md-broker-request].

Credential injection avoids handing service tokens directly to the worker, but the broker streams upstream response bodies; it does not establish universal secret redaction. MCP configuration also needs qualification: the reviewed built-in wiring generates Claude session settings, rather than supplying a provider-neutral MCP client with OAuth and connection lifecycle. [Forwarding][md-broker-request], [MCP wiring][md-mcp-wiring].

Slack receipt is also weaker than durable task acceptance: the handler marks a message seen, invokes its asynchronous callback without awaiting completion, then acknowledges the request. Adapt the service parsing and reply mechanics while introducing an encrypted inbox/outbox and explicit accepted/dispatched/completed/delivered states. [Slack acknowledgment path][md-slack].

**Recommended first connectivity workflow:** approved GitHub issue/check evidence → existing scheduler → isolated coding work → actual checks and review → explicitly approved push/draft PR → retained result URL. Add Slack as an intake/notification surface after that path is qualified. This follows the existing `CONNECT-01–06` scope rather than creating a second connector platform. [Approved roadmap](../Progress.md#phase-6-add-shared-connections-and-github).

## Which files can we reuse?

“Copy,” “port” and “use as a reference” have different costs. Pure TypeScript can fit the React side. Node/Electron modules cannot be dropped into a Rust/Tauri service unchanged. A Node sidecar is possible, but adds packaging, process ownership and another policy boundary; a focused native port is preferable for execution and credential authority.

| Upstream files | Recommended treatment | Concrete boundary |
| --- | --- | --- |
| `src/shared/weeklySchedule.ts` + `test/weekly-schedule.test.cjs` | Small, direct-copy candidate with attribution if scheduling is selected. | Pure calendar arithmetic; review local-time, DST and six-hour catch-up policy. Native scheduling still owns durable execution. |
| `src/shared/taskLedger.ts` + corresponding tests | Reuse merge/patch ideas or isolated helpers where needed. | Preserves unknown fields, but whole-array membership still controls deletion; it is not a concurrent transactional task store. |
| `src/shared/hire.ts`, `src/main/hire.ts`, validation tests | Adapt the declarative preset schema and validation cases. | Replace provider/MCP catalogs, URL/import policy and permissions with ours. |
| `src/shared/integrations.ts`, `src/main/integrationBroker.ts` | Port contracts and request-confinement tests into native Connections. | Replace Electron secret storage; add action grants, expiry/revocation semantics and uncertain-write reconciliation. |
| `src/main/slack.ts`, webhook handling and tests | Extract protocol-specific adapter behavior. | Keep native admission, durable delivery and task authority outside the adapter. |
| `src/main/skills.ts` | Reuse narrow catalog/download parsers if useful. | Its installer writes to the global Claude skills directory. Feed our inert staging/quarantine instead; retain exact source versions and approvals. |
| `src/main/breaker.ts` + `test/breaker.test.cjs` | Port the policy function and useful cases into Rust. | Signals and decisions are separable from enforcement; do not copy its advisory “constrain” behavior as a security boundary. |
| `src/main/usage.ts`, `src/main/costLifetime.ts` + tests | Adapt sample semantics and reset/replay cases. | Distinguish unknown, estimated and provider-reported usage. Prefer explicit accumulator epochs over assuming every decrease means a restart. |
| `src/main/reflect.ts` + summary tests | Reuse parsing/preservation tests and candidate construction patterns later. | Route condensation through review/evaluation; structural preservation does not prove factual correctness. |
| `test/agent-exit-signal-e2e.test.cjs`, `test/quit-sweep.electron.test.cjs`, `test/proc-kill.test.cjs` | Port selected scenarios now. | Electron/Windows fixtures are not Tauri/macOS evidence; some upstream expectations must be inverted. |
| `src/main/index.ts`, `hive.ts`, `pty.ts`, `procKill.ts`, office assets | Retain as references; avoid wholesale import. | Coupled lifecycle/state ownership, different safety policies and separately licensed art. |

Sources: [weekly schedule][md-weekly], [task merge][md-task-ledger], [Hire validation][md-hire], [broker][md-broker], [breaker][md-breaker], [usage contract][md-usage], [counter recovery][md-cost], [reflection checks][md-reflect], [signal fixture][md-signal-test], [quit fixture][md-quit-test]. These are candidates, not files imported by this study.

## Runtime policies to change before adopting code

**Isolation must remain mandatory when requested.** The spawn path catches worktree failures and continues in the shared project directory. That conflicts with CodeSwitchOS’s independent writable-copy contract. Preserve our refusal/ownership behavior instead. [Worktree fallback][md-worktree].

**Warnings, restrictions and stopped processes need different evidence.** Munder’s breaker defaults to no hard stop, skips GOD and escalates periodically. “Constrain” sends a message asking the agent to become read-only; it does not itself revoke write tools. Cost samples may be unknown or estimates. The useful import is anomaly detection and explanation, not a guaranteed spending ceiling. [Breaker defaults][md-breaker], [actual enforcement][md-breaker-enforcement], [usage semantics][md-usage].

**Process observation failure must preserve uncertainty.** `procKill.ts` allows a delayed group kill when either process snapshot failed; its liveness helper treats all probe errors as absence. Our policy must distinguish confirmed absence from failed observation. Its natural-exit policy also deliberately lets background daemons survive. [Process helper][md-proc].

The strongest immediate tests are: signal death retains diagnostic tail and original command identity; quit occurs while cleanup is pending; the parent exits before children; a process identifier is recycled; enumeration fails; and escaped descendants outlive the original group. Adapt only missing coverage. CodeSwitchOS already tests parts of group cleanup and preserves ambiguous settlement, including synthetic negative provider exit codes. [Native runner](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/providers/src/runner.rs:418), [Stop provenance](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_codex_stop.rs:38).

**Memory compaction is separate from validated learning.** Munder checks structure, size reduction, preservation of pinned lines and recent sections. Those are useful invariants, but they do not establish the truth of a condensed claim or improvement on held-out coding tasks. Preserve CodeSwitchOS’s staged proposals, paired evaluation and explicit promotion. Semantic indexing remains a later scoped decision. [Reflection checks][md-reflect], [current learning and future retrieval](../Progress.md#phase-7-complete-recall-and-restricted-automatic-learning).

Its memory adapter indexes Markdown through an optional external MemPalace CLI. That adds a runtime, embedding/index dependencies and another store. Its Skill installer similarly needs adaptation to our import lifecycle rather than copying its global installation destination. [Memory adapter][md-memory], [Skill installer][md-skills].

## Fit with the PRD/TRD and the earlier repositories

| Existing requirement area | Munder contribution | What remains ours to deliver |
| --- | --- | --- |
| Execution and continuity: PR-020–032 / TRD execution and handoff | Lifecycle UX and failure fixtures; provider capability distinctions. | Shared admission, exact bindings, source settlement, restricted verification and guarded activation. |
| Evidence/recall: PR-010–014, PR-033–035 | Task/fleet presentation, bounded-memory preservation cases. | Encrypted canonical evidence, scoped exact retrieval, provenance, deletion and retention. |
| Learning: PR-040–049 | Condensation triggers and structural checks. | Restricted reviewer, evidence-linked proposals, paired evaluation, item lifecycle and explicit promotion. |
| Skills/capabilities: PR-050–063 | Reviewed preset import and visible catalogs. | Exact compatibility, supported instruction delivery and scoped tool permissions; executable Skills remain deferred. |
| Connectivity: approved `CONNECT-01–06` | Credential broker, setup templates and event intake. | Shared asynchronous MCP broker, secure account binding, per-action authority and durable remote-write recovery. |

Requirement IDs follow the [earlier PRD/TRD comparison](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/openclaw-hermes-comparison-20260927.md); current completion claims follow the October tracker. This study does not promote deferred features into approved scope.

| Repository | Best source for CodeSwitchOS |
| --- | --- |
| OpenClaw, previously inspected snapshot | Broad channel/plugin architecture, capability contracts and result-delivery recovery. |
| Hermes, previously inspected snapshot | Tool ecosystem, bounded recall, skill protection and automatic learning proposals. |
| Munder Difflin, this snapshot | Desktop orchestration UX, task/fleet visibility, service broker patterns and operational regression scenarios. |
| CodeSwitchOS | The product’s execution authority, official-provider continuity, evidence, working-copy ownership and reviewed integration. |

The OpenClaw/Hermes rows rely on the dated prior study; those repositories were not freshly re-audited here.

## Reuse terms and proposed order

The source-code [MIT license][md-license] permits copying and modification subject to retaining its copyright and permission notice. For each copied component, record the upstream commit, original paths, license, local modifications and adapted tests. Review bundled dependencies separately. Pixel art is expressly excluded from the code’s MIT grant and has separate terms; use our own product visuals. [Asset exception][md-assets].

Recommended order:

1. Close current Stop/exit/quit qualification gaps using selected upstream scenarios.
2. Add task/fleet visibility as a projection of native activity and evidence.
3. Complete planned Connections: catalog/readiness → native credential/tool broker → GitHub workflow and recovery.
4. Add reviewed role presets, then optionally Slack/webhook intake after execution and delivery contracts are qualified.
5. Consider scheduling and memory condensation only within their approved scope and spending controls.

[md-readme]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/README.md#L321-L336
[md-package]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/package.json#L1-L81
[md-architecture]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/docs/ARCHITECTURE.md#L6-L68
[md-provider-automation]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/providerAutomation.ts#L119-L149
[md-readiness]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/providerAutomation.ts#L239-L256
[md-session-guards]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/pty.ts#L675-L729
[md-wake]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/workerWake.ts#L254-L303
[md-tasks]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/renderer/src/components/TasksKanban.tsx#L19-L101
[md-task-ledger]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/taskLedger.ts#L1-L86
[md-hire]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/hire.ts#L43-L110
[md-integrations]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/integrations.ts
[md-broker]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/integrationBroker.ts#L1-L141
[md-broker-request]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/integrationBroker.ts#L181-L282
[md-worker-grants]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/index.ts#L4757-L4766
[md-slack]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/slack.ts#L263-L280
[md-webhooks]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/index.ts#L1913-L1967
[md-mcp]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/mcpCatalog.ts#L50-L150
[md-mcp-wiring]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/hive.ts#L1245-L1340
[md-memory]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/memory.ts#L1-L20
[md-skills]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/skills.ts#L398-L488
[md-weekly]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/shared/weeklySchedule.ts#L1-L143
[md-breaker]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/breaker.ts#L1-L108
[md-breaker-enforcement]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/index.ts#L1194-L1275
[md-usage]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/usage.ts#L15-L60
[md-cost]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/costLifetime.ts#L1-L39
[md-reflect]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/reflect.ts#L390-L417
[md-signal-test]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/test/agent-exit-signal-e2e.test.cjs
[md-quit-test]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/test/quit-sweep.electron.test.cjs
[md-worktree]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/index.ts#L2721-L2758
[md-proc]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/src/main/procKill.ts#L15-L107
[md-license]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/LICENSE
[md-assets]: https://github.com/HarnessMD/munder-difflin/blob/428223ac55b50367e158a77c48984816dfddcc52/LICENSE-ASSETS
