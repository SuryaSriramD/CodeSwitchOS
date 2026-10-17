# CodeSwitchOS harness platform and engineering team proposal

5 October 2026 · Proposed architecture and delivery plan

**Recommendation:** evolve CodeSwitchOS into a shared orchestration service with a desktop workbench, a callable MCP/CLI interface, qualified harness adapters, and versioned engineering-team workflow packs. Use Gstack’s methods, host-aware compilation and evidence patterns to build the first team pack. Keep one native coordinator responsible for execution, workspaces, evidence and permissions.

The product promise should be: **bring your preferred coding harness, select an engineering workflow, and receive reviewed changes with attributable evidence.** “Any harness can integrate” is an extensibility goal. Actual support must identify what each tested adapter can execute, observe, cancel and resume.

This document is a proposal, not an implementation or a completed scope migration. It extends the two-provider product direction in response to the requested harness platform. Existing delivery work remains governed by the [product tracker](../Progress.md) until this proposal is adopted into that plan.

[Open the interactive proposed architecture](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/.archify/architecture-harness-platform-20261005-202048/harness-platform.html). Its schema, showcase, artifact and automated browser checks passed; no perceptual screenshot review was performed. Finalization used a temporary APFS directory because this repository volume does not support the required hard links. The delivered HTML is a verified byte-identical copy; [handoff evidence](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/.archify/architecture-harness-platform-20261005-202048/handoff.json) records the original receipt paths and hashes.

## Two directions of integration

| Experience | Example | Required interface |
| --- | --- | --- |
| **CodeSwitchOS runs other harnesses** | A user starts a feature workflow in our app. Claude Code plans, Codex implements, another qualified harness reviews. | Native runtime adapters, with ACP adapters where compatible. |
| **Other harnesses use CodeSwitchOS** | A user stays in Claude Code, Codex, OpenClaw or another client and asks it to run our engineering team. | CodeSwitchOS MCP server or CLI, forwarding to the same coordinator. |

Both directions operate on the same `TeamRun`, tasks, working copies, artifacts and action records. Adding a new entry point must not create a second scheduler or database owner.

The future headless mode should host that same service under exclusive store/ownership locks. Initially, a thin local MCP/CLI bridge can use the running desktop owner and clearly report when it is unavailable. Always-on or remote operation can follow as a separately qualified operating mode.

## What Gstack contributes

Reviewed Gstack commit [`857466ff8b93c0575bc9e46cf2838d1962077d8f`](https://github.com/garrytan/gstack/commit/857466ff8b93c0575bc9e46cf2838d1962077d8f), dated 5 October 2026. The source contains a workflow/template compiler, substantial browser and evidence helpers, and host-specific integrations. No upstream setup, scripts, tests or models were executed during this review.

Its `HostConfig` describes tool execution, questions, plan mode, delegation, browser access and enforced/advisory safety. The compiler renders frontmatter, paths, tool references and supporting sections for different hosts. This is an excellent reference for portable workflow packaging. [Host contract][gs-host], [compiler][gs-compiler].

Compatibility is already tiered upstream: Claude is declared full; Codex and several other hosts are experimental; OpenClaw and Hermes have instruction-only paths. Gstack’s Codex configuration specifically disables delegation in its declared integration and suppresses Review Army. These are Gstack integration declarations, not a claim that those products intrinsically lack delegation. [Host matrix][gs-matrix], [Codex configuration][gs-codex].

`autoplan` supplies a structured planning sequence: product review, conditional design/developer-experience review, then engineering review. Review Army supplies specialist selection and dispatch instructions. Some enforcement hooks are emitted only for Claude. CodeSwitchOS should translate these procedures into durable native transitions, rather than treating identical generated prose as equivalent execution guarantees. [Autoplan][gs-autoplan], [review dispatch][gs-review-army], [Claude-specific hooks][gs-composition].

## Keep four concepts separate

| Concept | Example | Owned responsibility |
| --- | --- | --- |
| Workflow pack | Engineering Team v1, bug fix, release readiness | Roles, dependencies, methodology, required tools and expected artifacts. |
| Role | Architect, builder, reviewer, QA engineer | Task objective, relevant instructions and allowed work. |
| Harness binding | Claude Code, Codex, an ACP-compatible agent | Session protocol, runtime capabilities and execution lifecycle. |
| Model/account binding | A user-selected supported model and connected account | Authentication, model settings, billing provenance and eligibility. |

A reviewer role can run on either supported harness. A team with eight roles does not need eight permanent processes. Instantiate roles when their tasks become ready, with the existing concurrency budget. A planning agent can propose assignments; the native scheduler decides when and where they run.

## Proposed components

| Component | Responsibility | Reuse or new work |
| --- | --- | --- |
| Native orchestration service | Task graph, admission, budgets, cancellation, workspace ownership, integration and recovery. | Extend existing coordinator and project activity services. |
| Application command API | Versioned commands and typed results shared by desktop, MCP and CLI. | Extract from desktop-specific dispatch into a reusable native service. |
| Harness adapter registry | Probe runtime identity, negotiate capabilities, launch, exchange events, cancel and reconcile. | Preserve current Claude/Codex adapters; add a versioned extensibility layer. |
| Workflow pack registry/compiler | Pinned source, role templates, tool dependencies, host rendering, output schemas and compatibility. | Extend Skill staging; adapt Gstack’s compilation approach. |
| Shared Connections broker | MCP/API clients, account references, operation grants, revocation and remote-action recovery. | Build on planned `CONNECT-01–06`. |
| Evidence and artifact service | Immutable snapshots, observed checks, model findings, review decisions and delivery status. | Extend canonical encrypted records and existing checked integration. |
| Desktop and external clients | View progress, answer questions, inspect evidence and authorize scoped actions. | Existing UI plus proposed MCP/CLI bridges. |

Source seams are concrete: [`CoordinatorService`](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/orchestrator/src/service.rs:19), [`DesktopRuntime`](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/lib.rs:213), [project scheduling](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/orchestrator/src/project_activity.rs:258), and [app-owned tool dispatch](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat.rs:1615). `ProviderKind` currently contains Claude and Codex. Introduce adapter records alongside those stored identities and migrate deliberately; do not erase historical provider provenance by replacing enums indiscriminately. [Provider identity](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/crates/providers/src/lib.rs:26).

Proposed module responsibilities include `harness_runtime`, `harness_registry`, `workflow_packs`, `team_runs` and `application_commands` in native crates, plus transport-only MCP/CLI adapters. These names describe new modules, not files already implemented.

## Protocols at the right boundaries

| Boundary | Recommended protocol | Limit to preserve |
| --- | --- | --- |
| External agent calls our team | MCP server, plus CLI fallback | Tool access does not grant arbitrary project, credential or deployment authority. |
| Our coordinator drives a local harness | Existing native adapters; ACP where supported | Protocol support does not establish full tool mediation, containment, cancellation settlement or resume parity. |
| Our agents use external services | MCP client and focused API adapters behind Connections | This is separate from serving our orchestration API. |
| Independent remote agent/team joins | Optional A2A adapter later | Remote execution is an external authority domain; evaluate returned artifacts and evidence. |
| CI or scripts invoke workflows | CLI; authenticated HTTP API if later required | Share the same command schemas, identities and recovery behavior. |

Official specifications checked on 5 October: [MCP tools][mcp-tools], [ACP v1][acp-overview], [A2A 1.0][a2a]. Native integrations should remain when they supply richer tested behavior than a generic adapter.

MCP’s current specification supports an optional Tasks extension. Use it when both peers negotiate it; otherwise return our own durable `run_id` immediately and expose status/result tools. The application run must outlive a single open tool call. Compatibility with existing clients matters more than requiring the latest extension. [MCP Tasks][mcp-tasks], [transport/version compatibility][mcp-transports].

ACP session load with replay and session resume without replay are separate optional capabilities. Record both explicitly. Its permission and tool-reporting messages do not by themselves enforce a sandbox. Cancellation notification is a request, with protocol completion and native process/effect settlement recorded separately. [Session capabilities][acp-sessions], [tool permissions][acp-tools], [cancellation][acp-turns].

## The first ready-to-run engineering team

Ship one curated **Engineering Team v1** with reusable roles and several entry modes: feature, bug fix, review-only and release readiness. The user selects a project, a goal, permitted tools and harness assignments. Project defaults handle routine choices; the UI surfaces missing prerequisites before starting.

| Role | Gstack material worth adapting | Required output |
| --- | --- | --- |
| Product lead | `office-hours`, `plan-ceo-review` | Problem, scope, constraints and acceptance criteria. |
| Tech lead | `plan-eng-review`, engineering review sections | Architecture, task graph, interfaces, risks and test plan. |
| Designer, when applicable | `plan-design-review`, design consultation methods | Reviewed UI/system design and measurable criteria. |
| Implementers | Selected role instructions plus normal coding harness capabilities | Patch, implementation notes and observed check references. Gstack does not supply a universal builder runtime. |
| Code/security reviewer | `review/checklist.md`, `review/specialists/*` | Findings bound to the exact candidate and explicit coverage gaps. |
| QA engineer | `qa-only` and selected evidence helpers | Executed scenarios, actual results, screenshots/logs and untested areas. |
| Release engineer | Selected `ship`/release checklist content | Release-readiness report and exact proposed publish/deploy actions. |
| Retrospective role | `retro` methods | Evidence-linked improvement proposals for our learning pipeline. |

The default flow is:

```text
Goal and acceptance criteria
          ↓
Product/design/engineering plan → scoped plan decision
          ↓
Independent implementation tasks in isolated copies
          ↓
Native integration → isolated immutable candidate + actual checks
          ↓
Code review ║ QA ║ security review, when required
          ↓
Bounded remediation → new candidate → affected checks/reviews again
          ↓
Reviewed promotion → release preparation → authorized publication/deployment
```

Integration assembles a separate combined candidate. Promotion into the user's canonical working copy follows required checks and review, with fresh destination/drift validation. Reviewers assess the integrated candidate, not unrelated worker branches. A code change invalidates affected review/check freshness. Required unavailable coverage remains a blocker or explicit user-resolved exception; it never becomes a clean pass. Test execution, model conclusions and operator approval remain different evidence types.

Reuse the existing default concurrency of three; allow project settings within supported limits. Nested delegation counts toward the same run/app budget and records parentage. A harness that cannot mediate required child execution must use a restricted profile or remain unavailable for that role. Add bounded repair rounds and a blocked state instead of an unlimited review loop.

## What a workflow pack contains

Use a versioned manifest, not just a folder of prompts. It should contain:

- Source commit, license/notice inventory, immutable files and separately versioned local adaptations.
- Role templates, stage dependencies, applicability conditions and expected output schemas.
- Required runtime/tool capabilities, supported runtime versions and explicit unavailable behavior.
- Workspace/effect scopes, selected connection references, budget requirements and retry limits.
- Check definitions, review freshness rules, approval points and restart/reconciliation policy.

At run creation, freeze the selected manifest, inputs, harness/model/account bindings and policy. Compile exact role instructions and supporting resources per runtime, retaining the compiled bytes and digest. A manifest may request capabilities; only native grants authorize them.

Our current instruction Skills provide inert import and controlled instruction delivery. Full Gstack workflows can require scripts, browser processes, native hooks, cross-model execution and publication. Those dependencies need an executable workflow lifecycle; importing Markdown alone does not activate them. Start with a clearly labeled adapted planning/review subset and qualify additional executable steps. [Current Skill boundary](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_skills.rs:1).

## The external developer experience

An external user should be able to say:

> Use CodeSwitchOS Engineering Team to implement this feature. Use my selected harnesses, run the configured checks, and return the reviewed patch and evidence.

Proposed MCP tools:

| Tool | Result and authority |
| --- | --- |
| `codeswitch_project_inspect` | Scoped project context and available capabilities. |
| `codeswitch_workflow_prepare` | Plan, required grants, tool/runtime readiness, proposed role assignments and expiring preparation ID/digest; no work launched. |
| `codeswitch_run_start` | Revalidates the exact prepared plan, readiness and native grants; starts eligible work and returns a durable run handle. |
| `codeswitch_run_status` | Task states, blockers, requested input, evidence links and a replay cursor. |
| `codeswitch_run_respond` | Answers a pending typed input request by exact request ID and authorized caller scope; human approvals use a separately verified native approval flow. |
| `codeswitch_run_cancel` | Requests cancellation; reports pending or confirmed settlement separately. |
| `codeswitch_artifact_get` | Bounded, scoped reads of immutable outputs and reports. |
| `codeswitch_integration_prepare` | Reviewable combined patch or exact publishing proposal. |

These names are proposed API contracts, not available commands today. Start consumes the preparation ID/digest before expiry and rechecks changed project, runtime, tool and authorization generations. Long operations return handles. Retries use an idempotency key bound to the caller/project/request digest; the same key with different content fails. Lost replies are reconciled before repeating effects. Clients with interactive elicitation can use it, while the durable response path also supports clients that reconnect later.

The MCP/CLI process forwards to the native owner. It never opens a second mutable store. External callers cannot manufacture a successful test, source-settlement receipt or human approval by passing `approved: true`. Preauthorized routine work can proceed within its granted scope; publication and deployment require the exact applicable action grant.

Give users two clearly supported modes: run a team in our workbench, or call that same team from an existing harness. Native session resume stays provider-specific. Cross-harness continuity uses our reviewed evidence/checkpoint package rather than attempting to copy hidden model state.

## Exact Gstack reuse choices

| Upstream surface | Treatment |
| --- | --- |
| `plan-eng-review/SKILL.md.tmpl`, its `sections/`, `review/checklist.md`, `review/specialists/*`, `qa-only/SKILL.md.tmpl` | Import pinned methodology/resources and adapt role contracts. Retain complete dependencies, not only the generated entry file. |
| `scripts/host-config.ts`, `hosts/define-host.ts`, `hosts/*.ts` | Reuse the capability/schema approach and selected transformations. Combine static declarations with live runtime probes and tested compatibility. |
| `scripts/gen-skill-docs.ts`, `scripts/resolvers/*` | Isolate reusable compilation machinery; replace installation paths, nested spawning, permissions and tool bindings. Avoid carrying every upstream resolver into the product. |
| `lib/review-evidence.ts`, `lib/outside-review-result.ts`, `lib/qa-evidence.ts`, `lib/qa-deadline.ts` | Port useful classification/freshness rules and tests into native evidence. Content binding proves the reviewed bytes, not the correctness of a model’s conclusion. |
| `autoplan/SKILL.md.tmpl`, `bin/gstack-autoplan-snapshot.ts` | Translate phases, blind review inputs and outputs into our durable workflow graph. Replace host-only phase hooks with native transitions. |
| `browse/src/cli.ts` and browser daemon | Optional pinned tool adapter with explicit lifecycle and allowed operations. Prefer one qualified browser interface over bundling overlapping runtimes. |
| `ship/SKILL.md.tmpl`, `land-and-deploy/*` | Reuse checklist methods; split planning from native authorized mutations. Upstream ship can edit, commit, push and create PRs; it is not merely a readiness report. |
| `setup`, global installation/update hooks, cookie import, automatic promotion policies | Do not carry over as implicit workflow effects. Use our own controlled installation, credentials, updates and learning lifecycle. |

Sources: [engineering methodology][gs-eng], [QA scope][gs-qa], [review evidence][gs-evidence], [outside-result classification][gs-outside], [browser implementation][gs-browser], [ship workflow][gs-ship]. Source code is MIT; preserve its copyright/permission notice and applicable Apache-derived notices in `NOTICE.md` when reusing those portions. [License][gs-license], [third-party notices][gs-notice].

## Support tiers and acceptance

Track two independent compatibility axes: **can this harness call our API?** and **can we manage this harness as a worker?** A successful MCP connection must not imply managed-worker qualification.

| Proposed worker tier | Permitted claim |
| --- | --- |
| Qualified managed | Declared workflows pass the version/account/capability-specific lifecycle suite. |
| Limited worker | Specific bounded jobs/artifacts work; unsupported resume, controls or tool effects are visibly unavailable. |
| External collaborator | Exchanges scoped tasks/artifacts through an API; execution remains externally owned. |
| Instruction-only | Can read the methodology/preset without a qualified executable workflow. |

Before adding a harness to the managed tier, exercise actual start, streamed output, questions, tool permissions, cancellation, child behavior, crash/reopen, duplicate request, lost result, capability drift and artifact integration. Preserve partial and unknown outcomes. Browser sessions, connection grants and spawned helpers belong to that same accounting.

## Delivery sequence

1. **Reusable core and contracts.** Finish existing shared admission/Stop foundations; extract application commands and introduce capability-qualified harness bindings. Demonstrate the same operation through desktop and a local CLI without a second owner.
2. **Engineering Team v1.** Use Claude/Codex with a pinned adapted Gstack subset. Complete one feature through parallel implementation, checked integration, independent review and a retained result. Make missing tools visible before launch.
3. **External orchestration access.** Add MCP read/status tools, then scoped prepare/start/cancel and artifact retrieval. Demonstrate an external client launching a run, disconnecting and recovering the same run without duplicate work.
4. **A third harness.** Add one native/ACP adapter and pass the conformance suite. This proves the extension contract beyond hardcoded Claude/Codex branches.
5. **Optional headless and release execution.** Run the same owner without the desktop; qualify background lifecycle and approved GitHub/CI/deployment effects. Add remote A2A collaboration only when needed.

These phases expand current scope: ready-made team graphs, an orchestration MCP **server**, additional harnesses, executable packs and headless operation are distinct from the existing external MCP **client** roadmap. Delivering a reliable vertical workflow is the useful first milestone; enumerating many executable names is not evidence of portability.

CodeSwitchOS keeps the execution and evidence foundation; Gstack supplies engineering methods and compilation ideas; the earlier OpenClaw, Hermes and Munder studies supply connectivity, learning and operational UX references. Their findings remain pinned to the snapshots in those studies.

[gs-host]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/scripts/host-config.ts#L20-L60
[gs-compiler]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/scripts/gen-skill-docs.ts
[gs-matrix]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/README.md#L108-L146
[gs-codex]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/hosts/codex.ts#L3-L52
[gs-autoplan]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/autoplan/SKILL.md.tmpl#L99-L142
[gs-review-army]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/scripts/resolvers/review-army.ts#L88-L140
[gs-composition]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/scripts/resolvers/composition.ts#L6-L32
[gs-eng]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/plan-eng-review/sections/review-sections.md.tmpl#L384
[gs-qa]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/qa-only/SKILL.md.tmpl#L28
[gs-evidence]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/lib/review-evidence.ts#L164-L230
[gs-outside]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/lib/outside-review-result.ts#L97-L138
[gs-browser]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/browse/src/cli.ts
[gs-ship]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/ship/SKILL.md.tmpl#L33
[gs-license]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/LICENSE
[gs-notice]: https://github.com/garrytan/gstack/blob/857466ff8b93c0575bc9e46cf2838d1962077d8f/NOTICE.md
[mcp-tools]: https://modelcontextprotocol.io/specification/2026-07-28/server/tools
[mcp-tasks]: https://modelcontextprotocol.io/extensions/tasks/overview
[mcp-transports]: https://modelcontextprotocol.io/specification/2026-07-28/basic/transports
[acp-overview]: https://agentclientprotocol.com/protocol/v1/overview
[acp-sessions]: https://agentclientprotocol.com/protocol/v1/session-setup
[acp-tools]: https://agentclientprotocol.com/protocol/v1/tool-calls
[acp-turns]: https://agentclientprotocol.com/protocol/v1/prompt-turn
[a2a]: https://a2a-protocol.org/v1.0.0/specification/
