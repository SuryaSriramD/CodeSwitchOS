# Outer Codex App Server V3 research experiment

## Source checkpoint

All 42 synthetic tests, strict all-feature example Clippy, whole-copy formatting and the example build passed. The first 42-test run also passed; test-only reference assertions were then added to remove unused-code warnings, and all 42 passed again. The preserved V3 harness and unchanged helper/runtime passed strict signature and read-only entitlement checks. One separately reviewed native attempt completed with a retained negative result at the configuration guard, detailed below. V1/V2 implementation and evidence remain immutable. This version corrects two initialization assumptions using the same pinned official 0.153.4 source, with no policy expansion.

V2's direct helper control passed all ten checks. Its restricted App Server returned an initialize response, then the frozen validator rejected our own named client because it expected the stock `codex_cli_rs/0.153.4` token. The same raw stream contained a disabled `remoteControl/status/changed` notification. Only initialize was written; no config or command RPC followed. The first UA rejection is distinct from the additional forbidden notification in the raw stream. See [V2's retained negative result](outer-codex-app-server-v2.md).

## Exact initialization correction

Pinned commit `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a` sets an ordinary initialized client's originator to `clientInfo.name`, its UA suffix to the name/version, and the package version to 0.153.4. V3 retains the original client name `codeswitch_outer_research_v1` and version `1`. Its validator requires this exact prefix and suffix:

```text
codeswitch_outer_research_v1/0.153.4 <nonempty platform/terminal metadata> (codeswitch_outer_research_v1; 1)
```

The complete string remains bounded to 1024 bytes without control characters. Platform/terminal text may vary; it is not copied from this machine as an allowlist. The exact four response fields, synthetic home, unix family and macos target checks remain. Wrong identity/version, misplaced tokens, missing or changed suffixes and extra fields are rejected. UA is response metadata; it does not substitute for measured binary identity or prove execution controls.

The initialize request adds only the pinned schema's connection-local capability:

```json
"optOutNotificationMethods": ["remoteControl/status/changed"]
```

The resulting exact compact frame plus LF is 210 bytes, SHA-256 `2b9fa4f7acd993c9fd9eac640e62e0378d92bc090a8a7c10c73abf335711ba35`. The test compares frames 2–5 byte-for-byte against the frozen V2 builder using identical synthetic paths and request IDs. Removing the singleton capability must recover the original 149-byte initialize exactly.

The pinned initialize processor stores the opt-out list in session state. App Server's main loop copies it into outbound state before enqueueing its targeted startup status, and transport suppresses AppServerNotification messages by exact method before writing. The notification is normally emitted after the initialize response, before the client sends `initialized`. This mechanism suppresses output; it does not disable the remote-control subsystem or alter config. The source's initial disabled value includes ordinary unresolved startup state and is not a permanent absence guarantee.

V3 still rejects every received notification, including the requested suppressed method if it appears. Config warnings, errors, duplicates and out-of-order/unsent responses are still failures. No extra frame can authorize the next write. Exact source URLs, line ranges and hashes are recorded in `outer_codex_app_server_v3.sources.json`; the inherited configuration/default source manifest remains separate and unchanged.

## Preserved boundary

V3 directly includes the immutable V2 policy, SHA-256 `43fdbe5e7b864d3e60d07fa1a971f1ea674c4fc2ebbb84eabc31f9588e003dce`, and V1 configuration guard. No new access rule exists. The original V1 and V2 policy hashes are checked before the original attempt deadline begins. Parent V2 result hash `a0b886922663f1c07d2640f918711f89b1e9649a3c0acca862605ad4db84f947` is historical evidence, not live authority.

The runtime pin remains `b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3`; the original preserved helper pin remains `b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981`. A separately verified V3 example may be placed in the original private pinned build layout's `examples` directory under its own name. It cannot replace or rebuild the old artifacts.

The support owner is a mechanical V2 copy except for version/evidence names, V2 parent pins, source/report metadata, the extra policy hash check and V3 protocol/test routing. All process ownership, original held resources, fixture/config writes, IO limits, received-versus-retained hashes, actual input-write records, cancellation/drain/reap logic and collector checks remain. The fixed outer 30-second budget and command RPC's fixed 10-second timeout are unchanged; the latter is not recomputed as remaining time.

The same fixed CLI, cleared outer environment, config serializer, effective/layer guard, source/default allowlists, presence-only managed-source preflight and frames 2–5 remain. Config/read and null requirements must pass before the one fixed-helper command. The opt-out modifies session output preference, not startup configuration. V2 never observed effective config, so V3 cannot claim a prior identical effective observation; the unchanged guard still has to pass. Fresh synthetic paths and nonces are recorded per run, so unrelated runs do not have identical entire frame streams.

## Tests and acceptance boundary

The example retains the original guard, owner, parsed-policy and protocol regressions. It also compiles the frozen V2 protocol as a test-only reference, running its synthetic regressions and comparing exact frame output. New tests cover named-client UA positive/negative cases, strict initialize shape, exact singleton opt-out, rejected notifications before/after initialize, coalesced reply/notification failure, and immutable policy/guard/schema pins. Tests contain synthetic data and temporary local files only; they do not invoke Codex, Keychain or APFS.

Any native attempt requires the separate source/test/build/artifact review and authorization. At most one fresh direct control and one restricted App Server attempt may run, without fallback, retry, policy expansion or response-driven guard changes. Preserve every negative result and original resource.

A complete matrix would support only this fixed zero-inference OS-specific research experiment. The captured startup proxy remains unobserved. Actual outer stream/terminal observations are distinct from provider-reported nested stdout/stderr/exit; no independent nested native EOF is claimed. The collector remains provenance-unverified. No account/model RPC, actual byte-write coverage, active network-denial test, descendant-quiescence proof, Keychain/APFS acceptance, production qualification admission or real-worker flow is added.

## One retained native result

The reviewed private V3 executable ran once on 2026-09-17 local time. Evidence remains at `/private/tmp/codeswitch-outer-app-server-v3-mVoWaG`; `result.json` has SHA-256 `498c67e1e3d69871ba13a8f3e62dad0126d33a057d14f610cec37882de5819c4`. The harness returned exit 1. It was not retried, and no policy, guard or protocol source changed after the attempt.

The direct helper control (PID 90578) passed all ten read/write-open observations, with exit 0, 616 stdout bytes, zero stderr, both EOF and the original leader reaped. The restricted App Server (PID 90581) produced the expected named-client initialize response and no startup notification. The frozen protocol then wrote `initialized` and `config/read`. The returned configuration response failed the unchanged configuration guard. This is progress through initialization, not successful effective-configuration or command validation.

Exactly three pipe writes completed: 210 initialize bytes, 25 initialized bytes and 142 config/read bytes, totaling 377 bytes. The retained stdout has two response lines (IDs 1 and 2), 10,622 bytes, SHA-256 `af3493aad277c6c5cbac1428e96ecdba18050b2de797a9dd16b00b38072a816b`; stderr is empty. No configRequirements/read, command/exec, account or model RPC was sent. The before-command guard did not pass and no restricted matrix was produced.

The owner requested one cancellation signal; the system call returned success. The actual outer terminal recorded signal 9, both EOF, no timeout or output truncation, and the original leader reaped after 126 ms. Ordered input close was not attempted or acknowledged. These are original process/pipe observations, not descendant-quiescence proof.

An independent bounded post-attempt read checked the exact fixture tree, original fixed configuration nodes and all four measured executables against retained identities, modes and hashes. Those observations matched. The check does not reconstruct the original owner, claim an atomic snapshot, or assert that runtime scratch remained pristine. The negative configuration response is retained for separate pinned-source diagnosis; this version does not learn a more permissive guard from it.
