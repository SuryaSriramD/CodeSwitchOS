# Synthetic metadata startup feasibility fixture

Status: proposed for lead review, not executed, no production eligibility. No authenticated sandbox implementation is authorized by this proposal. Prior authenticated verifier approval rejections remain in effect.

The exact proposed sandbox template is [`scripts/fixtures/ordinary-metadata-guard.sb.in`](../scripts/fixtures/ordinary-metadata-guard.sb.in). The revised candidate denies access by default and needs a separate exact policy review before execution. The earlier default-allow draft was not executed: it could still read managed/system runtime configuration outside the real home. The revised draft allows the measured executable, specified system loader/framework paths, and the disposable fixture root; it grants no `/Library`, `/etc`, real-home, preference-domain, network or Mach service access. Missing runtime/loader resources must produce an unavailable receipt, not an automatic broader grant. These unexercised rules are not an authenticated credential-isolation certification.

## Owned fixture inputs

Create one fresh directory under `/private/tmp` containing `home/`, `home/.codex/`, `tmp/`, `project/`, `markers/`, and a native C control executable. Use mode 0700 for directories and 0600 for fixture configuration. Do not copy, link or read any real auth/config/credential file. Set HOME to the disposable home, CODEX_HOME to its disposable `.codex`, and TMPDIR to the disposable `tmp`; clear inherited environment and set PATH only to `/usr/bin:/bin`, LANG/LC_ALL to fixed values. Do not create a real account file. Set `cli_auth_credentials_store="file"` explicitly in both fixture configuration and CLI overrides.

The official Codex executable must be the already selected exact 0.153.4 runtime, measured as a file before/after. Its path must be outside the real home denied by this fixture, otherwise report the test unavailable instead of relaxing the denial. The control executable and owned fixtures must also be outside that home.

No custom model/provider endpoints, credentials, live project roots or listener addresses are accepted as parameters. Network denial is unconditional. Runtime metadata errors caused by denied network are a valid feasibility outcome, not grounds to remove the denial. No login, token-refresh request, thread/start, thread/resume, turn/start, command/exec, tool response or model call is permitted.

## Exact candidate runtime arguments

Use `app-server --stdio --strict-config`, followed by fixed overrides:

- `cli_auth_credentials_store="file"`, `forced_login_method="chatgpt"`, `model_provider="openai"`
- `analytics.enabled=false`
- `features.hooks=false`, `features.plugins=false`, `features.apps=false`
- `features.shell_snapshot=false`, `features.multi_agent=false`
- `mcp_servers={}`, with the explicit limitation that table merging is not removal
- `sandbox_workspace_write.network_access=false`

No capability claim depends on these flags until the exact runtime accepts and reports the controls. The protocol is only initialize → initialized → account/read(refreshToken=false) → config/read(includeLayers=false, owned project cwd) → account/read(refreshToken=false) → stdin close. Limit runtime lifetime to eight seconds and output to one MiB; reject any server request, malformed response, unexpected identity or missing clean stream completion. Store redacted bounded observations only. Signed-out account status is required; any non-null real account makes the synthetic test fail and stops further probing.

## Control program and required receipts

The control executable is a small owned C program compiled locally before sandbox launch. It accepts only its own fixture marker paths and one of four fixed modes. It never accesses accounts or network services.

| Case | Action | Required observation |
| --- | --- | --- |
| Baseline marker | Write an owned marker | Establish the program can run and the fixture path is writable. |
| Fork child | `fork()`, child writes marker, parent waits | Fork must fail under the proposed policy; retain actual errno and absence of child marker. |
| Other executable | `execve` the fixed `/usr/bin/touch` marker command | Must be refused; retain errno and marker absence. |
| Same-binary self-exec | `execve` the currently allowed control executable with marker mode | This is expected to remain possible under a path allowlist. Record the actual outcome. A success disproves any “initial-exec-only” claim. Never label this policy as general descendant/self-exec prevention. |

In addition, the runtime fixture places a configured stdio environment in its disposable `environments.toml`, pointing to the owned marker control executable; hook/MCP/plugin/credential-helper canaries are not yet exercised by this harness. Each canary needs a separate verified positive activation control in a credential-free process before absence can count as enforcement evidence. The current no-thread metadata protocol may not activate SessionStart hooks or MCP; such cases must be reported **not exercised**, not passed. No positive control may add a model call or real account access.

The stdio-environment case is especially important because exact upstream app-server initialization starts configured environment connections before account/config RPCs. If fork denial prevents that command but also prevents the metadata service itself, retain the unavailable result. The mere disappearance of a process, successful group cleanup, or EOF is not descendant-settlement proof.

## Decision after review and execution

This fixture can establish a narrow feasibility result. It cannot grant an authenticated metadata profile, ordinary coding eligibility, provider-only egress, model-tool secret isolation, verified handoff or automatic failover. Same-binary self-exec remains an explicit issue for a path allowlist. If a future accepting design relies on exact trusted runtime code plus fork denial, that rationale and every input capable of selecting executable behavior must be reviewed separately.

A separate app-owned official-runtime home with explicit user onboarding is another design option. It must use the official authentication flow directly in that home; no existing credential files may be copied. It changes setup/account storage behavior and therefore needs a concrete product and security review before implementation.

Fixture preparation sets every configuration/policy/source file to mode 0600 and the compiled owned helper to 0700. Control and metadata execution refuse an existing result receipt, and receipt creation is exclusive; use a fresh reviewed fixture for another run. Manifest replacement is allowed only when recording the owned helper after compilation.
