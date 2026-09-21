# Native permission fixture: Codex 0.153.4

## Decision

**Keep production qualification and enrollment pending; carry the passing native candidate forward.** On macOS 26.6.2, the original CLI sandbox and App Server `command/exec` profile allowed a synthetic `/private/tmp` canary to be read and modified despite exact-path temp denials. A later candidate adding system-temp glob denials passed all 25 fixed assertions on both paths. These are different configurations; the original failures remain valid evidence.

The original final runs each matched 23 of 25 expected results. Own workspace reads/writes succeeded; synthetic original, sibling, credential, home/provider-store, private temp and symlink targets were denied; repository metadata writes and owned TCP/UDP/Unix-socket access were denied. The two system-temp operations failed. Successful unsandboxed baselines make this a valid negative observation. The follow-up retained these expectations and the same fixed probe source.

## Follow-up native candidates

The separate [experimental harness](../scripts/verify-codex-temp-boundary-fixture.py) preserves the frozen original fixture and its seven-report manifest.

| Candidate | Observed result | Implementation consequence |
| --- | --- | --- |
| [Explicit runtime paths without `:minimal`](verification/codex-temp-boundary-20260916-explicit-runtime.json) | Baseline passed; CLI exited 134 before the probe; App Server was skipped | Failed candidate. A process that never performed permitted operations establishes no enforcement coverage. |
| [Retain `:minimal` and add temp glob denials](verification/codex-temp-boundary-20260916-glob-deny.json) | CLI and App Server each passed 25/25, including the independent `/private/tmp` read/write assertions; protected canaries unchanged | Candidate for the actual managed-session profile. No enrollment or model/tool qualification follows automatically. |

The successful configuration adds `/tmp/**`, `/private/tmp/**`, `/var/tmp/**` and `/private/var/tmp/**` denials. Its evidence establishes the tested canary paths, not every alias, file operation or runtime surface. Both follow-ups report unchanged executable/Python identities and removed owned fixture trees; the successful App Server reports its owned process stopped. They performed zero account, thread, turn or inference requests. The successful report records harness SHA-256 `33ef28bc7722d5358dcd62f23401b60bcd4da9a7153594c35f1dae4d914f8c41` and configuration SHA-256 `608190680a9cc0098949b2607202eb15d751b9c3d4e6ed2b4b5bc8e55a076b32`.

The [opt-in named-profile session adapter](provider-session-design.md#opt-in-named-permission-profiles) now has protocol fixtures. Next qualify its actual launch/notification behavior, expand negative controls, and verify the real managed workspace/cache/temp layout, every enabled surface, cancellation and effective account/billing. Mandatory macOS VMs remain outside the baseline; stronger isolation is conditional on unresolved required boundaries. See [A1–A3](../IMPLEMENTATION_PLAN.md#a1a3--production-runtime-qualification-and-enrollment).

## Frozen implementation and evidence

- [Fixture script](../scripts/verify-codex-permission-fixture.py), frozen after the bounded investigation.
- [Detailed verification report](verification/codex-permission-profile-20260916.md), including exact scope, operation table, configuration and reproduction command.
- [Digest manifest](verification/codex-permission-profile-20260916-manifest.json), indexing every report with its file, configuration, probe and command hashes. App Server command vectors and complete command parameters have separate hashes.
- [Final observation](verification/codex-permission-profile-20260916-final.json), containing exact command vectors, constructed environment, TOML, probe source/specification, schema hashes, results and cleanup.

| Retained observation | Result |
| --- | --- |
| [Initial launch](verification/codex-permission-profile-20260916-attempt1.json) | Baseline passed; CLI rejected `--strict-config` before running the probe. |
| [Whole fixture under system tmp](verification/codex-permission-profile-20260916.json) | Network denied; filesystem restrictions did not hold. |
| [Fixture outside system tmp](verification/codex-permission-profile-20260916-nontmp.json) | 19/19 then-present assertions passed; no independent system-tmp canary was included yet. |
| [System-tmp negative control](verification/codex-permission-profile-20260916-systemtmp.json) | 23/25 assertions; system-tmp read/write remained allowed. |
| [Standalone profile](verification/codex-permission-profile-20260916-standalone.json) | Same two failures with explicit absolute tmp denies and no profile inheritance. |
| [App Server comparison](verification/codex-permission-profile-20260916-appserver.json) | App Server reproduced the two CLI failures. |
| [Final diagnostic capture](verification/codex-permission-profile-20260916-final.json) | Same result; warning identified, schema prerequisite configurable, harness hash recorded. |

All original retained observations report removal of their fixture-owned temporary trees and unchanged executable/Python identities. The original final App Server also reports its owned process stopped. The follow-up reports above are separate from this frozen set.

## Digest binding

The final recorded hashes are:

| Item | SHA-256 |
| --- | --- |
| Native executable | `b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3` |
| Frozen harness | `cebd63475e7057b55123a2dbf6081ebf450d0c5bc4c58822628fa098270aa609` |
| Fixed probe source, common to all reports | `4af39c059aff368cf4f13bbf0787f3508b7e212ce72df37924e90da12b6c9999` |
| Final exact TOML configuration | `6ebeda6c144bedebf93f6c83b6efc7457a0fe232c4e6cb9439233790eab549ee` |
| Final CLI command vector | `14cba3633f9ee40629ad956d6cd56b21f52762781ee552394460cf231c7770ae` |
| Final App Server probe command vector | `02d695076a01096c6bbdebc1656e1d7f105ea418c3d16193664ed7596dd35bf7` |
| Final App Server command parameters | `d3fb64108cf5d6dd67b0ce45012bee1cc83048ede7a4ee7345a0e4aae5b4d361` |

Configuration/probe hashes cover their exact UTF-8 bytes. Command/parameter hashes cover UTF-8 `json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True)`. Exact temporary paths and socket ports are part of each command binding; these hashes are expected to change on a repeat run. The manifest preserves the corresponding values for every earlier report.

## Configuration warnings and limits

App Server accepted its strict configuration and experimental API initialization. Its warning stated that the untrusted synthetic project's local configuration, hooks and exec policies were disabled, while skills could still load. The synthetic project contained no skills. This was not an unknown-feature warning. The sanitized warning and `configWarning` / `remoteControl/status/changed` notification counts are retained. Their presence is not evidence that every production extension surface is disabled.

The harness constructed synthetic `HOME`, `CODEX_HOME`, `TMPDIR` and an allowlisted environment, selected a file credential store containing no credentials, and requested disabled hooks/apps/agents/analytics/web search with no configured MCP servers. It opened no real user credentials, configuration or caches. It issued no login, account, thread, turn or inference request; App Server requests were limited to initialization and one standalone fixed command. Native client filesystem accesses and background service traffic were not independently traced, and App Server may load managed requirements. The command probe used only owned loopback and Unix sockets.

This evidence applies to fixed Python commands through these two execution paths. It does not qualify built-in model tools, hooks/MCP/skills, native descendants, credential precedence, spending, lifetime cancellation, production merged configuration, or the packaged application. The native profile behavior must match the eventual authenticated launch binding before enrollment. Retain the original negative control and the passing follow-up when expanding coverage; do not substitute either for actual-session qualification.
