# CodeSwitchOS connectivity and agent feature expansion

27 September 2026 · Proposed product and technical design

**Build one CodeSwitchOS connection and tool platform that both official coding runtimes can use.** Support existing MCP servers for breadth, curated API adapters for a polished experience, and an optional OpenClaw messaging bridge. Extend the same platform with scheduled jobs, connected Skills and restricted learning review. Keep the Rust coordinator responsible for project identity, authorization, execution records and recovery.

This proposal follows the [repository comparison](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/openclaw-hermes-comparison-20260927.md). It proposes expanded scope; it does not change the accepted PRD/TRD, install connectors, connect accounts or implement production behavior. Developer services are the suggested first delivery group; the common platform also supports work and personal integrations.

## 1. What extensive connectivity should mean

| Connection class | Proposed examples | User experience | Technical route |
| --- | --- | --- | --- |
| Development services | GitHub, GitLab, Linear/Jira, CI and error tracking | Read an issue, inspect failing checks, implement a fix, prepare a PR and update the issue. | Tested MCP servers or service API adapters. |
| Work and knowledge | Slack, Drive, Notion, email and calendar | Bring selected specifications, conversations and documents into a project; prepare or perform authorized updates. | MCP/API adapters with account and resource selection. |
| Data and infrastructure | PostgreSQL, cloud accounts, hosting and observability | Inspect schemas/logs, investigate a failure and run explicitly permitted operational actions. | Scoped database/API adapters; separate read and mutation capabilities. |
| Messaging channels | Slack, Telegram, Discord and other requested channels | Receive a project request away from the IDE; inspect progress and receive a result. | Optional OpenClaw bridge first; native channel adapters where needed. |
| Browser and web tools | Search, page retrieval and an authorized browser session | Gather sources and operate supported websites from either coding provider. | Dedicated MCP/API/process adapters with explicit session ownership. |
| Execution environments | Local working copies, containers, SSH and later hosted runners | Choose where a task runs and inspect its files, output and resulting changes. | A separate execution-backend contract, not merely a tool connection. |
| Custom integrations | Company tools and private services | Add a server URL/local command or install a reviewed connector package. | MCP first; documented adapter protocol for unsupported services. |

These names are target integrations, not a claim that all already have a qualified connector or require the same authentication. Each entry must name supported operations, account requirements, setup and verified versions. GitHub is a concrete initial candidate because its official MCP server supports remote and local deployment and selectable tool sets. [GitHub MCP server](https://github.com/github/github-mcp-server#remote-github-mcp-server).

## 2. Proposed architecture

```mermaid
flowchart TB
    UI[Connections UI and project grants] --> Broker[Rust connection and tool broker]
    Claude[Official Claude Code] --> CMCP[App-owned MCP bridge]
    Codex[Official Codex] --> Dynamic[App-owned dynamic tools]
    CMCP --> Broker
    Dynamic --> Broker
    Broker --> MCP[Managed MCP clients]
    Broker --> API[Isolated service adapters]
    Broker --> OC[Optional OpenClaw bridge]
    MCP --> Services[Connected services and databases]
    API --> Services
    OC --> Gateway[Existing OpenClaw Gateway and channels]
    Broker --> Records[Encrypted metadata and action receipts]
    Broker --> Credentials[Connector credential store]
    Incoming[Authenticated messages and scheduled triggers] --> Jobs[Durable proposed jobs]
    Jobs --> Admission[Existing native run admission]
    Admission --> Claude
    Admission --> Codex
```

The connection belongs to CodeSwitchOS and a named external account. Eligible Claude and Codex sessions receive tools backed by that connection. Switching models preserves the connection and project grants; it does not transfer model-provider tokens or bypass the target runtime’s restrictions.

The important foundation already exists: both provider adapters call the same native [project tool dispatcher](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat.rs:1396). Claude also reuses the [shared tool catalog](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_claude.rs:168). Generalize these paths into a provider-neutral catalog and broker.

### Connection and capability records

Store external connections separately from the existing Claude/Codex provider-connection records. A connection needs stable identity, adapter/version, external account, requested/granted scopes, credential reference, project grants, health and an authorization generation. Display names are labels, not identity.

A tool descriptor needs a stable namespaced ID, input/output schema, effect class, required scopes, supported runtime transports and verification state. Keep read, create/update, send, delete and remote-execution effects distinguishable. Discovering a server or importing a package does not activate its tools. MCP annotations are declarations, not sufficient authorization.

The effective permission is the intersection of the external account scope, connection grant, project/run grant, tool constraints and applicable runtime policy. Native code supplies project/run/account identity; model arguments supply operation inputs. Revalidate at invocation and after approval waits so revocation affects queued work.

### Credentials and external actions

Claude/Codex sign-in stays with their official runtimes. External-service OAuth tokens and API credentials use a separate app-owned Keychain namespace; encrypted database records contain references. Connector workers receive only credentials required by their adapter. The model sees bounded results rather than token values. An optional OpenClaw bridge leaves its channel credentials with OpenClaw and stores only the bridge’s own credential in CodeSwitchOS.

Record a remote action before dispatch, binding its exact arguments, destination, connection generation, tool version and authorization. Retain prepared, awaiting-approval, dispatched, succeeded, failed and unknown states. Use upstream idempotency only where actually supported; reconcile uncertain writes instead of automatically resending. Authorized recurring workflows can use explicit scoped grants so ordinary operation does not require repetitive prompts.

## 3. How to reuse the two repositories

| Reuse route | Recommendation | Actual compatibility boundary |
| --- | --- | --- |
| Connect to the same external MCP servers | Primary route for broad service access. | Implement and test CodeSwitchOS’s own client/lifecycle. Tools, resources, prompts, authentication and protocol versions have separate support states. |
| Optional OpenClaw channel bridge | Useful early path to an existing messaging setup. | Public `openclaw mcp serve` exposes routed conversations, history, live events and text replies through an existing Gateway. |
| Selected OpenClaw plugin-tool sidecar | Later experiment for a specific missing integration. | Its standalone MCP tool server still depends on OpenClaw configuration, registry and policy. Pin and qualify selected tools. |
| Hermes-inspired MCP and adapter design | Reuse architecture and selected code behind a narrow interface where practical. | Hermes’s MCP module is a client. It is not an existing general-purpose server exporting every Hermes tool. |
| Native CodeSwitchOS service adapter | Best for a high-value service with incomplete MCP coverage or special UX. | Small versioned API/process boundary; Rust retains identity, grant and receipt ownership. |

OpenClaw’s public bridge has useful limits to design around: conversations must already have routes, replies are text-only, and live event queues do not survive disconnect. CodeSwitchOS must journal observed events and reconcile history with stable source identities where available. It must report an unrecoverable gap honestly. Bridge approval-response tools should remain outside the initial exposed catalog. A message arriving from a channel does not grant authority to edit a repository. Before enabling automatic inbound jobs, qualify exclusive request routing so OpenClaw and CodeSwitchOS do not both execute the same request; the bridge alone is not evidence of that ownership guarantee. [Bridge contract](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/cli/mcp/serve.md#L17-L190).

OpenClaw channel packages depend on its runtime and SDK; copying a package into CodeSwitchOS is not sufficient. Its plugin-tool MCP server offers a possible curated bridge, but not blanket compatibility. Hermes similarly has interconnected Python runtime modules rather than a standalone universal connector SDK. [OpenClaw channel contract](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/docs/plugins/sdk-channel-plugins.md#L19-L162), [plugin-tool server](https://github.com/openclaw/openclaw/blob/87248d78d6e8077218f79c4c2023552138a5c79a/src/mcp/plugin-tools-serve.ts#L1-L129), [Hermes MCP client](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/mcp_tool.py#L1-L31).

For MCP, prioritize local stdio and remote Streamable HTTP; add legacy compatibility only for named servers that need it. Pin a protocol support matrix instead of assuming every server or SDK uses identical semantics. The current specification separates transport binding from protocol semantics and documents compatibility with earlier initialization-based revisions. OAuth support and client registration also need explicit qualification. [MCP transports](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports), [MCP authorization](https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization).

Hermes provides useful references for account-scoped connection identity, tool collision handling, OAuth lifecycle and heterogeneous plugin types. Port those concepts into the existing ownership model. [Connection scope](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/mcp_tool_scope.py#L1-L31), [registration](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/mcp_tool_registration.py#L1-L80), [OAuth](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/tools/mcp_oauth.py#L1-L68), [plugin categories](https://github.com/NousResearch/hermes-agent/blob/5a0225dfff8c2a3daad2360618a5fe20adb118eb/website/docs/developer-guide/plugins/index.md#L13-L95).

## 4. Product experience

Add a **Connections** destination with a curated catalog, custom MCP setup and connection health. Keep a simple flow:

1. Choose a service and connect the account through its supported authorization flow.
2. Select the projects and service resources that may use it.
3. See enabled operations and any setup or permission requirement.
4. Use those operations from Claude or Codex through the same connection.
5. Inspect recent actions, reconnect, disable or revoke access from the connection page.

For example, a project could have GitHub repository access, selected Slack channels and one documentation folder. The user asks: “Read the bug report, compare it with the spec, implement the fix and prepare a PR.” CodeSwitchOS retrieves the selected sources with provenance, runs the coding task in the bound copy, performs checks and prepares the external changes under the applicable grants. A later provider switch uses the same authorized services.

Present tools in relevant groups instead of inserting every connected tool schema into every prompt. Keep stable namespaces and a tested discovery/loading path for each provider; unavailable or stale tools fail explicitly. Connections can be extensive while each task sees a focused set.

## 5. Other upstream features to incorporate

| Feature | Proposed CodeSwitchOS implementation |
| --- | --- |
| Connected Skills | Versioned workflows declare required connection/tool capabilities. Skills Hub shows missing accounts, scopes and compatibility; activation does not silently install dependencies or grant writes. |
| Learning | After meaningful completed work, a restricted reviewer proposes lessons or skill changes. Existing evaluation, explicit promotion and rollback remain authoritative. |
| Scheduled and event-triggered work | Durable jobs name project, trigger, provider, budget, permissions, copy, checks and output destination. Triggers enter existing native run admission. |
| Remote messaging | Pair sender and channel identities to an allowed project/workflow. Separate reading channel content from accepting authenticated commands and from sending replies. |
| Remote execution | Introduce explicit remote workspace identity, file synchronization/snapshots, cancellation and result integration before advertising remote IDE parity. |
| Broader models | A separate future runtime-provider decision. Connectivity can expand while Claude/Codex remain the initial model runtimes. |

Initially, jobs run while the application is running. App closure or sleep must show delayed/offline behavior. Always-on execution requires either an optional native background service sharing the single coordinator/store ownership protocol or a separately designed remote runner. A hosted webhook relay can receive events while the Mac is unavailable; it cannot make local work execute on a sleeping Mac. This should be an explicit operating mode rather than an implicit promise.

## 6. Implementation packages and delivery order

All module names below are proposed. Use the existing `CoordinatorService` and encrypted store; do not create another metadata owner.

| Order | Package | Proposed implementation | Exit criteria |
| --- | --- | --- | --- |
| 1 | Shared catalog and external connections | `tool_catalog.rs`, `external_connections.rs`, connector credential namespace, Connections UI. | One account-scoped registry feeds both providers; revoked/stale grants reject calls; secrets remain outside model context and renderer state. |
| 2 | MCP and a complete reference integration | Managed client/worker host, async calls, local/remote transport, GitHub reference connector and custom-server setup. | Actual read operations work through both providers; reconnect, cancellation, schema changes and account separation pass. |
| 3 | Authorized external writes and a second integration | `external_tools.rs`, `remote_actions.rs`, approval UI, external result IDs. | Prepare and perform a selected write; uncertain responses do not create duplicates. Add one knowledge or team service to validate a different auth/data shape. |
| 4 | Channel connectivity | Optional OpenClaw bridge plus inbox/source identity and project routing. | A paired request becomes a scoped task; a reviewed result can be delivered; disconnect/gaps/duplicate events are visible and recoverable where supported. |
| 5 | Workflows and automation | Connected Skills, `jobs.rs`, `triggers.rs`, reflection producer. | A bounded workflow composes connections and coding checks, survives restart and honors disabled/background-spend policy. |
| 6 | Remote execution and broader ecosystem | Execution backend interfaces, optional sidecar adapters and published connector SDK. | Named remote environments and third-party packages pass their specific capability/lifecycle contracts. |

Two current code details must be addressed during packages 1–2:

- The tool callback currently runs synchronously inside provider I/O processing. Add asynchronous pending operations so network latency and approval waits do not block streaming or Stop. [Existing dispatch path](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_provider.rs:605).
- Codex supplies its dynamic catalog at new-thread creation. Resume must handle catalog changes explicitly; changing a connection in the UI does not prove the native session learned a new tool schema. Revalidate invocation authority independently of advertised tools. [Start/resume branch](/Volumes/HD-B1/HD-Projects/CodeSwitchOS/apps/desktop/src-tauri/src/direct_chat_provider.rs:537).

The first useful release should prove an end-to-end connected workflow through both providers, with a generic MCP path available for expansion. A large catalog of unverified logos would not establish extensive usable connectivity.

## 7. Proposed PRD and TRD additions

Add product requirements for account-scoped Connections, project/resource grants, custom MCP setup, capability/readiness display, external action history, channel identity and routing, durable automation, offline behavior and remote execution modes. Keep model-provider authentication separate from external-service authentication.

Add technical contracts for connection generations, capability snapshots, asynchronous invocation/cancellation, credential refresh ownership, remote-action receipts, event deduplication/reconciliation, protocol-version support, package identity and worker lifecycle. Extend acceptance with both-runtime service access, revocation during queued work, native resume after catalog change, remote write ambiguity, channel disconnect and automation restart.

These additions turn the current coding workbench into an extensible connected workspace while retaining one understandable owner for each project, account, task and external action.
