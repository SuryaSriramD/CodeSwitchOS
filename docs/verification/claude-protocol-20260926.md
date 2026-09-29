# Claude CLI interactive transport probe — 2026-09-26

Read-only capability probe of installed official `/Users/suryasriramduvvuri/.local/bin/claude` **2.1.278**. No model prompt, task execution, file edit, token read, or settings change was requested.

## Verified

The CLI accepts the SDK's duplex stdio permission transport, including the hidden `--permission-prompt-tool stdio` flag. Arguments used:

```text
--print --input-format stream-json --output-format stream-json --verbose
--permission-prompts host --permission-prompt-tool stdio
--permission-mode manual --restricted
--tools Read,Glob,Grep,Edit,Write,Bash,AskUserQuestion
--safe-mode --disable-slash-commands --no-chrome --setting-sources ""
--strict-mcp-config --mcp-config {"mcpServers":{}}
--no-session-persistence
```

Sent one control request:

```json
{"type":"control_request","request_id":"codeswitch-probe-init","request":{"subtype":"initialize","hooks":{},"sdkMcpServers":[]}}
```

Observed `control_response` / `response.subtype = success`, with the exact request ID. The response included supported commands, models, account, permission-mode, hooks and session-state keys. Values were not logged. Probe process group was then terminated and reaped.

## Official wire and integration recommendation

Anthropic's [Python SDK control implementation](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/query.py) receives:

```json
{"type":"control_request","request_id":"opaque-id","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"npm test"},"tool_use_id":"opaque-tool-id"}}
```

It answers the exact pending request:

```json
{"type":"control_response","response":{"subtype":"success","request_id":"opaque-id","response":{"behavior":"allow","updatedInput":{"command":"npm test"}}}}
```

Denial uses `{"behavior":"deny","message":"User declined"}`. CLI cancellation arrives as `control_cancel_request`; pending host prompts must be invalidated and not answered/replayed. Host-initiated stop can use an `interrupt` control request before bounded process cleanup. `AskUserQuestion` uses the same tool-permission channel and an allowed updated input containing `answers`.

The existing CodeSwitchOS one-shot `run_cli_child` transport cannot provide these responses after input EOF. Reuse the duplex provider process loop with exact request IDs, persisted pending approval, bounded payloads and cancellation handling. Keep the existing subscription-auth/account/session validation; do not use `--bare`, which explicitly omits OAuth/Keychain auth.

For the initial full coding profile, `acceptEdits` can keep ordinary edits immediate while explicit `permissions.ask` rules for Bash route commands to the host UI. `--restricted` can explicitly re-enable Bash through `--tools`, as used in the handshake probe. Rules/options need a controlled real fixture before claiming shell approval support.

The [official permissions guide](https://code.claude.com/docs/en/agent-sdk/permissions) explains that allowed tools and acceptEdits can auto-approve before the callback. `dontAsk` or `--permission-prompts none` deny prompts instead of sending host requests. The [CLI reference](https://code.claude.com/docs/en/cli-reference) documents stream JSON, print mode and session resume.

## Still unverified by this probe

A real model-generated Bash allow/deny request and resumed session; AskUserQuestion answer; dynamic MCP context routing; account-specific availability. Those require the provider owner's disposable live fixture. This probe proves initialize transport support only.

## Implemented adapter and observed acceptance

The original one-shot adapter is now replaced by `direct_chat_claude.rs`'s duplex native transport. It initializes before delivering the exact UUID-tagged user input, waits for the replayed input receipt, streams message identity updates, answers native Bash approvals and AskUserQuestion requests, cancels stale requests, resumes the saved account/root/session, and interrupts before process cleanup. Ordinary file tools use `acceptEdits`; a settings rule sends every Bash invocation to host approval.

A bounded SDK MCP `codeswitchos` server exposes the same `read_project_activity`, `read_context` and `propose_parallel_tasks` interfaces as Codex. Native project/run scope remains in the host callback. Tool calls before an active turn or against a foreign server fail. Model-supplied request identities are rejected; exact repeated native MCP calls return their prior response and differing identity reuse fences the turn.

Observed on 2026-09-26:

- Six native adapter fixtures passed as part of the combined A/G suite: command allow/deny; question answers; successful file changes; exact delivery and resume; canceled requests; Stop without sending approval; changed echo rejection; SDK MCP initialization, context/delegation identity, duplicate suppression and scope rejection.
- The installed CLI accepted the real SDK MCP configuration and sent a JSON-RPC `initialize` over `mcp_message`. Our response was accepted and host initialization succeeded. No user prompt or model request was sent; the process group was terminated and reaped.
- The controlled ignored test `installed_claude_edits_checks_resumes_and_stops` reached the official account gate and stopped before running a turn. Official `claude auth status --json` reported `loggedIn:false`, `authMethod:none`, `apiProvider:firstParty`. Thus real Claude editing, shell approval, resume and Stop remain unqualified until the developer signs in through the official CLI. No API billing fallback or credential export occurred.

Run the bounded fixtures with:

```sh
pnpm rust test -p codeswitch-desktop --lib direct_chat::provider::claude -- --nocapture
```

The ignored live test creates only a disposable temporary project, requests `answer.txt` with 42 then 43, approves only the corresponding exact `/usr/bin/grep -x ... answer.txt` command, restores the serialized native session between turns, and stops a third turn at its shell approval request. It does not claim installed UI or encrypted app-history reopen coverage; those remain separate acceptance journeys.
