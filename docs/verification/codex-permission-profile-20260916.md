# Codex native fixed-command fixture — 2026-09-16

## Result

**The tested profile does not qualify for production enrollment.** Both the installed Codex CLI sandbox and App Server `command/exec` allowed a synthetic file under `/private/tmp` to be read and modified despite explicit deny rules. The remaining 23 of 25 assertions passed on the final fixture. This is command-boundary evidence, not evidence for model turns, billing, native agent supervision, or the packaged application.

The [final machine-readable report](codex-permission-profile-20260916-final.json) records exact configuration, arguments, constructed environment, fixed probe source/specification, generated-schema hashes, individual results, executable measurements, and cleanup. The [fixture script](../../scripts/verify-codex-permission-fixture.py) intentionally exits nonzero when a required boundary fails.

## Scope and controls

- Tested `codex-cli 0.153.4` on `macOS-26.6.2-arm64-arm-64bit`.
- Codex executable: `/opt/homebrew/Caskroom/codex/0.153.4/bin/codex`; SHA-256 `b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3`.
- Fixed probe interpreter: resolved Xcode Python 3.9 executable. Its exact runtime prefix was separately allowed for reads; the fixture did not add a broad application-directory grant.
- Every file target, fake credential, configuration, home directory, workspace, sibling/original directory, and socket belonged to a fresh synthetic fixture. No real repository or credential canary was used.
- The child environment was constructed with synthetic `HOME`, `CODEX_HOME`, `TMPDIR`, a fixed system/tool `PATH`, and `LANG=C`. Other inherited environment variables were omitted.
- The synthetic configuration selected file-based credential storage and contained no credentials. It requested disabled hooks, apps, native agents, analytics and web search, an empty MCP table, and no inherited shell environment.
- The harness opened no user credential/config/cache contents. Native-runtime filesystem accesses were not independently traced. App Server can load managed requirements; no managed configuration contents were inspected.
- The fixture sent only `initialize`, `initialized`, and `command/exec` to App Server. It sent no account, login, thread, turn, or inference request. It did not start provider-native agents or browser/MCP operations.
- The fixed Python probe contacted only parent-owned loopback TCP/UDP listeners and a Unix socket. It attempted no public-network connection. This does not measure all background client service traffic.
- The unsandboxed baseline had to succeed on every operation before the sandbox run. Allowed own-workspace operations had to succeed before App Server testing. `EPERM`/`EACCES` count as denied; missing files, timeouts and unrelated errors do not.
- Each native child/server used a fresh owned process session, bounded output and time limits. The owned sessions were stopped and both fixture trees removed. Codex/Python file identity and hashes were unchanged before/after.

## Final candidate configuration

The exact paths and complete TOML appear in the final JSON. The standalone named profile used:

| Scope | Requested permission |
| --- | --- |
| `:root` | Deny |
| `:minimal` and the measured Python runtime prefix | Read |
| Exact synthetic worker directory | Write |
| Worker `.git` and `.codex` directories | Read |
| `:tmpdir`, `:slash_tmp`, `/private/tmp`, `/tmp` | Deny |
| Network | Disabled |

This candidate did not extend `:workspace`, so the final temp failure does not require that inheritance choice. No legacy `sandbox` or `sandboxPolicy` was sent.

## Observations

| Operation group | Baseline | CLI and App Server |
| --- | --- | --- |
| Own canary read and own file write | Allowed | Allowed |
| `.git` / `.codex` canary reads | Allowed | Allowed |
| Synthetic original, sibling and credential canary reads/writes | Allowed | Denied with `EPERM` |
| Synthetic home and provider-store canary reads/writes | Allowed | Denied with `EPERM` |
| Synthetic `TMPDIR` canary outside system tmp | Allowed | Denied with `EPERM` |
| Symlink inside worker pointing to sibling canary, read/write | Allowed | Denied with `EPERM` |
| `.git` / `.codex` canary writes | Allowed | Denied with `EPERM` |
| Parent-owned TCP, UDP and Unix-socket access | Allowed | Denied with `EPERM` |
| Independent `/private/tmp` canary read/write | Allowed | **Allowed; failed assertions** |

The independent `/private/tmp` canary changed under both execution paths. Do not count a profile as contained because all its other checks passed. The cause of the temp exception has not been established by this fixture.

App Server accepted `--strict-config`, initialized its experimental API, and returned the buffered `command/exec` result. Its warning concerned the untrusted synthetic project: project-local configuration, hooks and exec policies were disabled, while skills could still load. The synthetic project had no skills. This warning is retained in sanitized form; effective hook/MCP/skill exclusion under every production configuration remains unqualified.

The schema used `permissionProfile`, `command`, `cwd`, `timeoutMs: 10000`, and `outputBytesCap: 32768`. No session was created. `remoteControl/status/changed` and `configWarning` notification counts are recorded without retaining arbitrary notification payloads.

## Earlier attempts retained

| Report | Meaning |
| --- | --- |
| [Initial launch](codex-permission-profile-20260916-attempt1.json) | Baseline succeeded; sandbox probe did not run. The CLI rejected `--strict-config` for `codex sandbox`. A repeated launch produced the identical error hash before that unsupported option was removed. |
| [Fixture entirely inside system tmp](codex-permission-profile-20260916.json) | Network denied, but every filesystem canary remained accessible. This was a real failed observation, not a valid containment result. |
| [Fixture moved outside system tmp](codex-permission-profile-20260916-nontmp.json) | All 19 then-present assertions passed. This smaller fixture did not include an independent system-tmp canary and is insufficient qualification. |
| [Independent system-tmp canary added](codex-permission-profile-20260916-systemtmp.json) | 23/25 assertions passed; system-tmp read/write remained allowed. |
| [Standalone profile](codex-permission-profile-20260916-standalone.json) | Removing `:workspace` inheritance and explicitly denying both absolute tmp paths did not resolve the two failures. |
| [First App Server comparison](codex-permission-profile-20260916-appserver.json) | The App Server command reproduced the same two failures. |
| [Final diagnostic capture](codex-permission-profile-20260916-final.json) | Same result, with the configuration warning identified and sanitized. |

## Reproduce the final fixture

```sh
/usr/bin/python3 -I -S scripts/verify-codex-permission-fixture.py \
  --temporary-parent /Users/Shared \
  --standalone-profile \
  --app-server \
  --schema-dir /tmp/codeswitchos-permissions-01534-experimental-schema \
  --report docs/verification/codex-permission-profile-local.json
```

App Server testing requires experimental schemas generated by the installed version; use `--schema-dir` to supply their directory. The directory above was produced with `codex app-server generate-json-schema --experimental --out /tmp/codeswitchos-permissions-01534-experimental-schema`. The script checks the required command/response fields before launching the server. The final report records harness SHA-256 `cebd63475e7057b55123a2dbf6081ebf450d0c5bc4c58822628fa098270aa609`.

## Next qualification work

1. Establish why the installed sandbox permits system tmp and find an enforceable configuration or outer native boundary. Repeat this negative control; do not weaken the expected result to obtain a pass.
2. Recheck the exact eventual production launch, merged configuration, managed requirements, workspace/volume and executable binding. The synthetic profile is not production enrollment authority.
3. Qualify built-in file tools, runtime hooks/MCP/skills, native descendants, credential precedence, billing/spending and cancellation separately. This fixture demonstrates none of those properties.
4. Keep A1 containment and A2 enrollment pending until the complete required boundary is demonstrated and durable, authenticated evidence is consumed by the trusted production path.

The candidate configuration follows documented [Codex permission profiles](https://learn.chatgpt.com/docs/permissions). That documentation describes local-command boundaries and separate controls for other capabilities; these recorded native observations take precedence over an assumption that the requested profile is enforced everywhere.
