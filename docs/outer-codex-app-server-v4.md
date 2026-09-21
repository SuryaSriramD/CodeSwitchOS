# Outer Codex App Server V4 research experiment

## Source checkpoint

V4 adds one source-defined configuration-layer check. All 62 synthetic tests, strict all-feature example Clippy, whole-copy formatting and the example build passed on the first attempt. The resulting executable was preserved separately and passed strict signature and read-only entitlement checks with the original helper/runtime. One separately reviewed native attempt ended negatively after a successful direct control, without retained restricted-stage evidence; see the outcome below. All V1–V3 source and evidence remain immutable. The existing V2 policy, V3 protocol production bytes and frame builders, V1 configuration serializer and effective-default predicates are reused without modification. No access grant changes.

The sole V3 attempt passed its direct helper control and initialize handshake, then stopped at the unchanged configuration guard before requirements or command RPC. Its response contained an empty system layer for `/etc/codex/config.toml`. The original native preflight observed the managed directory and fixed preferences absent. A read-only comparison found that all eleven guarded effective sections, exact user/session contents, three content-version hashes and eighteen origin references satisfied the existing predicates; only the extra empty layer differed. This diagnosis did not turn V3 into an accepted run.

V3 result SHA-256 is `498c67e1e3d69871ba13a8f3e62dad0126d33a057d14f610cec37882de5819c4`. Its raw result remains at `/private/tmp/codeswitch-outer-app-server-v3-mVoWaG/result.json`.

## Pinned source semantics

Official commit `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a` always pushes a system layer. When the required config file is absent, the loader constructs an empty TOML table; other read and parse errors propagate. The Unix path is fixed. [Pinned loader](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/config/src/loader/mod.rs#L294).

The version is SHA-256 of recursively sorted compact JSON. Empty content therefore has the fixed version `sha256:44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a`, independently calculated from `{}`. An empty table contributes no leaf origins. [Pinned fingerprint implementation](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/config/src/fingerprint.rs).

Config/read reloads layers for its supplied cwd and returns layers in descending precedence, filtering packaged defaults. The API preserves the empty system layer. This reports current reload data; it does not directly expose the captured startup proxy. [Pinned config manager](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server/src/config_manager_service.rs#L115).

Exact source paths, line ranges and hashes are recorded in `outer_codex_app_server_v4.sources.json`. The fixed shape follows these sources, not a permissive default set learned from the native response.

## Narrow validation adapter

The V4 adapter requires exactly three ordered layers: sessionFlags, original user, then system. The system name must contain exactly `type: system` and literal `/etc/codex/config.toml`; its config must be exactly `{}`, its version must be the fixed empty-content hash, and disabledReason must be absent or null. Extra name/layer fields, changed paths, nonempty contents, missing or duplicate layers, other ordering and any origin naming the empty system layer are rejected.

Only after these checks, a bounded local validation view omits that authenticated empty layer and delegates to the unchanged V1 guard. The raw value is never mutated; the original three-layer reply remains in the protocol transcript and raw stdout evidence. The delegated guard still checks the effective controls, exact user/session settings and original origin/version bindings. V4 does not allow MCP entries, environment overrides, network enablement or new effective defaults.

Before cloning, the adapter checks depth 16, 4,096 value nodes, 256 keys per object, 256 elements per array, 1,024-byte keys, 32-KiB strings and a 64-KiB compact serialized byte cap using a counting writer. This protects direct synthetic calls as well as the already bounded production parser. The bound is on serialized data, not an exact heap-allocation measurement.

The adapter is pure data validation. It cannot replace the original run's managed-input absence observations before startup or the equality recheck before command. Presence, read error or observed change still stops the original owner. Empty reported contents and their hash are not filesystem existence or startup-proxy proof.

## Unchanged execution boundary

The support owner is a mechanical V3 copy with separate V4 evidence/version names, parent pins, guard routing and source metadata. The literal policy remains SHA-256 `43fdbe5e7b864d3e60d07fa1a971f1ea674c4fc2ebbb84eabc31f9588e003dce`. The V4 protocol copy has production bytes identical to V3, including the fixed startup notification opt-out, source-shaped client identity and rejection of every received notification. Only its test fixture changes to the source-shaped three-layer reply. Frozen V3/V2 reference tests are isolated under their original V1 guard, while the actual V4 protocol separately exercises full-handshake and managed-requirements rejection with the V4 guard. This adds one protocol file to the originally proposed seven-file scope. The same five frames, environment, configuration, measured private helper/runtime, fixture, actual-write latches, process ownership, stream caps and cancellation/drain/reap logic remain.

The owner budget remains 30 seconds and command timeout remains a fixed 10 seconds. Config/read plus null requirements and the original before-command guard must pass before one fixed externalSandbox helper command. No account/model RPC, fallback executor, nested sandbox-exec or policy expansion exists. Required shared signing/profile/Keychain/APFS acceptance is not claimed by this synthetic standalone research.

## Tests and native acceptance

The verified total is 62 synthetic tests: twelve new adapter cases, 42 inherited/reference cases under their original semantics, and eight actual V4 protocol cases with the adapted test fixture. They cover the source-shaped empty layer, independently calculated version, unchanged raw response, strict shape/path/version/order/origin rejection, unchanged effective controls, bounded validation view, duplicate-field parsing, original configuration/environment/policy/protocol pins and response-before-write ordering. Fixtures are synthetic and derived from fixed source semantics. Tests do not run installed Codex, Keychain or APFS.

Any actual V4 attempt requires separate source/test/build/artifact review and authorization. It may run at most one fresh direct control and one restricted App Server, with no retry or silent response adaptation. A result can establish only the exact zero-inference research observations reached by that attempt. The captured proxy remains unobserved; nested output remains provider-reported; collector provenance remains unverified. No actual-byte-write coverage, active network-denial test, descendant quiescence, production qualification or real-worker admission follows.

## One retained native outcome

The reviewed private executable ran once on 2026-09-17. Invocation intent was recorded before spawn; the original harness PID was 93919 and its terminal exit code was 1. Evidence remains at `/private/tmp/codeswitch-outer-app-server-v4-MHEG1a`. The result hash is `fb5e5addd11f50ffc6ecaba3176b2f8b6dbfb22d6c0c2b7b1f25ff10daec6777`. No retry or source adaptation followed.

The direct helper (PID 93944) passed all ten controls, exited 0 after 25 ms, and produced 616 stdout bytes with no stderr. Both streams reached EOF and the original leader was reaped. No cancellation signal was requested for that direct child.

The saved result contains only the direct stage and the generic fixed experiment failure. There is no `restricted.json`, `restricted.stdout` or `restricted.stderr`. Consequently, restricted process launch, input writes, command state and terminal outcome are **unknown**, not established as absent. The fixed protocol contains no account/model RPC, but this evidence does not establish which of its restricted configuration/command phases, if any, occurred.

The invocation-to-terminal interval was 34.425 seconds against the fixed 30-second owner budget. Deadline expiry during repeated executable measurement after direct control is consistent with this interval and the code's checkpoints. The exact error boundary was not retained, so this remains an inference. Later fallible paths can also skip restricted evidence publication. The missing files alone are insufficient to prove that no restricted child or input existed. Filesystem calls and a bounded active read can extend elapsed wall time before the next deadline check; the configured budget was not enlarged.

An independent bounded post-attempt read confirmed the exact fixture tree, original fixed configuration nodes and all four executable identities/modes/hashes. This observation does not recreate original ownership or prove atomicity, runtime-scratch pristineness or descendant quiescence. The native summary and audit are retained at `/tmp/codeswitchos-outer-codex-app-server-v4-native-result-20260917.json` and `/tmp/codeswitchos-outer-codex-app-server-v4-post-attempt-audit-20260917.json`.

No restricted matrix, effective-configuration acceptance, captured-proxy observation or production qualification is claimed. Any follow-on requires a separately reviewed version and concrete authorization; V4 remains immutable negative/uncertain evidence.
