# Codex 0.153.4: explicitly external sandbox feasibility

Read-only investigation, 2026-09-16. No Codex/provider/helper launch, Cargo, credentials, native sandbox experiment, or main-source change was performed.

## Finding

**The pinned App Server protocol supports an explicit external sandbox policy. A separately versioned outer-sandbox recipe is feasible at the protocol/source level, with an important managed-network exception.** It must not replace V2's named permission profile or become a retry after V2 fails. This is not evidence that an outer policy runs correctly on this host.

The local pinned `crates/orchestrator/tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json` is byte-identical to `/tmp/codeswitchos-permissions-01534-experimental-schema/v2/CommandExecParams.json`; SHA-256 is `fd034b4c85d7b6f466e30a3cbb73db86be1263aca3f81b89b547f14817dfb62e`. The existing verification note records generation by the pinned runtime; this investigation did not regenerate it. The [official App Server documentation](https://learn.chatgpt.com/docs/app-server#command-execution) describes this policy for an already sandboxed server and says it avoids Codex's own enforcement. Current documentation corroborates the intended use; the release-specific source below establishes the versioned behavior.

## Exact wire contract

For `command/exec`, use this policy object:

```json
{"sandboxPolicy":{"type":"externalSandbox","networkAccess":"restricted"}}
```

`networkAccess` is the string enum `restricted | enabled`, defaulting to `restricted` if omitted. It is **not** the boolean accepted by a different policy variant. `sandboxPolicy` and `permissionProfile` are mutually exclusive; the server explicitly rejects supplying both. The fixed new recipe should include the explicit `restricted` value, omit `permissionProfile`, and retain exact argv/cwd, buffered output, and finite timeout/output limits. This is an argv API, not a shell conversion.

Other relevant pinned fields: `command` is a nonempty string array; `cwd` is optional; `timeoutMs` cannot be combined with `disableTimeout`; `outputBytesCap` is a per-stream cap and cannot be combined with `disableOutputCap`; `env` merges overrides into the server-computed environment, with null unsetting a value. `tty` implies streaming. A buffered non-TTY call needs no caller process ID. These are upstream contract facts, not our acceptance policy: a new recipe should continue allowing only its fixed fields and bounds. The schema does not universally reject additional properties.

The internal serialized Rust policy spelling is `external-sandbox`, while the App Server spelling is `externalSandbox`. The release's `SandboxMode` enum contains only `read-only`, `workspace-write`, and `danger-full-access`; this investigation does **not** establish a CLI `--sandbox external-sandbox` option. Use the confirmed App Server field, without starting a thread or model turn.

## Pinned official source trace

The official [`rust-v0.153.4` annotated tag](https://api.github.com/repos/openai/codex/git/ref/tags/rust-v0.153.4) resolves through tag object `042fb41b7c813ac7999105e886b2b7aa715b5081` to commit **`3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`**. Its `codex-rs/Cargo.toml` declares version 0.153.4. This identifies official release source; it does not prove that the installed measured executable is a reproducible build of this source.

1. [Command processor, lines 129–133 and 240–250](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server/src/request_processors/command_exec_processor.rs#L240): rejects policy/profile combination, converts the requested policy, and applies it through configuration constraints. It preserves the original configured network proxy. Constraint rejection remains an error, not a reason to fall back.
2. [Permission conversion](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/protocol/src/models.rs#L608): external enforcement maps to an external filesystem policy and the requested network enum.
3. [Exec construction, lines 317–348](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/exec.rs#L317): uses automatic sandbox selection and passes whether a managed network proxy is present.
4. [Selection rule, lines 715–734](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/sandboxing/src/policy_transforms.rs#L715): **managed network requirements return true first**. Otherwise external filesystem policy returns false even with restricted network. [Manager lines 297–334 and 372 onward](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/sandboxing/src/manager.rs#L297) select `None` for false and leave argv unwrapped for `None`.
5. [Configuration, lines 550–592 and 4448–4457](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/config/mod.rs#L550): enabled configured proxies and managed network requirements can produce a proxy. The command override retains the original proxy rather than deriving an absent proxy from its own restricted enum.

Therefore, the precise precondition for avoiding nested enforcement is **accepted external policy plus no effective managed network proxy passed into exec**. Merely writing `networkAccess: restricted`, disabling a user-config feature, or using an isolated CODEX_HOME is not by itself proof that managed configuration is absent. An eventual recipe must pin/audit the effective configuration inputs and fail closed on conflicting managed requirements; it must not disable an administrator's requirements or silently substitute another mode.

Source hashes fetched from the exact commit:

| File under `codex-rs/` | SHA-256 |
| --- | --- |
| `Cargo.toml` | `673bd2b14aad8194d5db7f86c99a6a06f214542c3a51d1551ee958cc228805db` |
| `app-server/src/request_processors/command_exec_processor.rs` | `48588860d8a3de8c5a05206c2725fab4065321fd56aa046ace820cfcdf756e4c` |
| `protocol/src/models.rs` | `22c4496e666cb3078abb8f82ce623c21695bd639cf38f7a33f93fb6d8d280190` |
| `protocol/src/config_types.rs` | `96b4050a2498275ba5a11da0021bc75d5fb2fd2c50802f0930629aa7716a282a` |
| `core/src/exec.rs` | `d95c658f1e4168c1e261e7549d77a32f7231d4e28d82548ce32965fdb0c0c2e2` |
| `core/src/config/mod.rs` | `b3eb0a9751522f7f6f7a7bd1b21253f2fcb4e669955819bfb6d0a7425e1fed9e` |
| `sandboxing/src/manager.rs` | `6440592b39fa2307ce9670f207d3886992fdf3b28e5e483ce272be15cff373f4` |
| `sandboxing/src/policy_transforms.rs` | `ca22dc7362f3ee1dd5382daa4fff7750dc1caa40b0bbc9d1763678579974b713` |

## Smallest eventual recipe change and limits

A new recipe/version would bind the exact outer wrapper executable and policy bytes before App Server starts; the measured Codex/helper executables; fixed environment/config inputs including absence of the conflicting proxy; the original fixture identities; distinct control/restricted request IDs; and the explicit external-policy command frame. V2 remains byte-for-byte unchanged. Existing `experiment_execution_recipe.rs:201` emits V2's `permissionProfile`, and its validation compares the exact staged frames; do not patch that record in place.

The outer mechanism would now carry filesystem and network enforcement, including `.git` protection formerly requested from V2's inner profile. The external enum grants no physical containment and cannot authenticate the caller's claim. Startup behavior, effective configuration, OS policy acceptance, protected-file denials, actual writes, network denial, subprocess escape, and cleanup still need separate actual observations. No provider launch is needed for the proposed first standalone fixed-canary outer-policy experiment.
