# Ordinary runtime startup qualification

Status: draft producer unavailable; no provider process, model call or real account probe was run for this review. Ordinary coding authority is separate from source settlement and restricted handoff verification.

## Exact source reviewed

Reviewed official OpenAI source at `rust-v0.153.4`, cached read-only under `/private/tmp/codeswitch-codex-01534-source` on 2026-10-04. The installed executable was inspected only as a file; strings confirm the supported version's `ignore-user-config` text, but strings alone do not establish a control.

- [CLI app-server construction](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/cli/src/main.rs): app-server receives default loader overrides; its command has no `ignore-user-config` argument. The `--strict-config` option prevents falling back to defaults after a configuration error. The `exec` command's ignore-user-config option is not an app-server option.
- [App-server initialization](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/app-server/src/lib.rs): the ordinary CLI path loads native configuration/authentication, then builds its environment manager from the runtime home. Plugin startup tasks are enabled by default.
- [Plugin startup gate](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/core-plugins/src/manager.rs): `maybe_start_plugin_startup_tasks_for_config` only starts its curated repository and marketplace upgrade paths when `plugins_enabled` is true. A qualified candidate must force `features.plugins=false` and validate managed-feature precedence, rather than assuming an empty plugin table disables plugins.
- [Environment initialization](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/exec-server/src/environment.rs) and [environment configuration](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/exec-server/src/environment_toml.rs): `from_codex_home` reads `environments.toml`; configured remote environments start connecting while the manager is built. Stdio configurations can specify a program and arguments. The default environment variable fallback applies only when that file is missing. Checking file absence before spawn does not eliminate concurrent replacement.
- [Configuration merging](https://github.com/openai/codex/blob/rust-v0.153.4/codex-rs/config/src/merge.rs): table overlays merge recursively. Therefore `mcp_servers={}` alone does not prove inherited MCP entries were removed. Same-process effective configuration must reject remaining entries before thread creation.
- [Official hook documentation](https://learn.chatgpt.com/docs/hooks) documents `features.hooks=false`. This is one control, not evidence that unrelated startup mechanisms are disabled.

## Implemented evidence boundary

The new pure credential-route validator requires effective forced ChatGPT login, the built-in OpenAI provider, no custom provider definitions or custom account endpoint, and an official authenticated subscription account report requiring OpenAI authentication. It returns only hashed account/route evidence. Raw native configuration and account reports are not persisted by this validator.

The Codex transport now has an admission-owned credential step. Its actual coding subprocess must return `account/read`, `config/read`, and a second matching `account/read` before `thread/start` or `thread/resume`. The native admission compares that account and route against the exact qualified profile. Inference input refuses an unverified route. Account-update notifications after an observed identity abort the turn. Low-level fixture transports remain explicitly test-only and may exercise the earlier protocol without this admission-owned step.

The draft `qualify_codex_ordinary` returns `StartupUnavailable` before any `NativeRunner` launch. A pure config/account validator does not create a launch grant. Unknown charge exposure remains unknown and requires a separate exact-turn acknowledgment; helpers remain disabled.

## Candidate boundary requiring review and qualification

The ordinary metadata-only process needs an enforced prohibition on configured executable startup actions, including the independent environment loader. A narrow proposed option is to deny descendant executable startup and reading the exact runtime-home `environments.toml` while allowing only the measured official runtime to perform its existing authenticated metadata operation. This is a review proposal, not an implemented or approved sandbox policy. It would not certify no network access, provider-only egress, credential isolation from model tools, coding containment, or descendant settlement.

Before enabling the producer, qualify the exact startup template against synthetic user/project hooks, plugin marketplace upgrade commands, configured stdio environments, MCP commands and credential helpers; prove negative markers stay absent, require strict effective settings, and verify same-process account/config correlation. Do not use real credentials for hostile configuration controls. A denied/unknown startup must remain unavailable, and no approval for a different verifier boundary is implied.
