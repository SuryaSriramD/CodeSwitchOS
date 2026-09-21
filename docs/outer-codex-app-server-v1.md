# Outer Codex App Server V1 research experiment

## Status and scope

The 24 synthetic tests, strict all-feature example Clippy check, whole-copy formatting check and example build passed on their first attempts. Root reviewed the exact frozen source and measured artifacts before authorizing one native run. That run was negative: the direct helper control passed, but App Server stopped while reading the absent system requirements path under the outer sandbox. No retry or policy expansion occurred. The earlier outer-canary V1/V2 evidence and production qualification recipes are unchanged.

This is one zero-inference, synthetic research attempt on the current macOS host. It can observe whether the pinned official Codex App Server starts under an outer `sandbox-exec` policy, accepts a fixed `externalSandbox` command and reports the fixed helper matrix. It cannot admit a runtime, produce execution authority, qualify a provider, certify Keychain/APFS behavior or start a worker. `sandbox-exec` is an unsupported, OS-dependent research mechanism.

## Fixed inputs and reviewed sources

The official runtime is `/opt/homebrew/Caskroom/codex/0.153.4/bin/codex`, SHA-256 `b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3`. The only nested program is `codeswitch-runner`, SHA-256 `b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981`, using its fixed read/write-open-only canary argument. No arbitrary program, arguments, environment, paths or policy are accepted from a caller. There is only exact `--run` opt-in; no retry or fallback.

The helper is resolved as the sibling of the executable's `examples` directory and measured again in that layout. To prevent unrelated shared builds from replacing the pinned bytes, the original helper is preserved under the exclusive private `/private/tmp/codeswitchos-outer-codex-app-server-v1-pinned-build-20260917` layout. The separately built research example can later be copied into its `examples` child. That relocation preserves bytes and introduces a newly measured physical identity; it does not claim the old inode. The parent layout and copied artifacts are retained. No copy is executed during preparation.

`outer_codex_app_server_v1.sources.json` records official source at commit `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`. The exact CLI source defines both `app-server --stdio` and `--strict-config`; the sole CLI override is `cli_auth_credentials_store="file"`. This was checked against that source, without invoking the runtime for help/version/schema output. The manifest includes packaged defaults, config/requirements loaders, macOS managed preferences, shell environment and permission serialization, feature defaults, App Server processors and sandbox selection. The retained schema files and synthetic rendered TOML are frozen before any native result.

## Managed configuration observations

Before provider startup, the parent checks presence only for the three fixed system config names under an authenticated `/private/etc/codex` directory and the two fixed `com.openai.codex` managed-preference keys. Any present value, unreadable file state or unsafe system directory rejects the experiment. Managed preference contents are never converted, decoded, logged or persisted. A null preference result is an absence observation through that API, not an atomic attestation or a proof distinguishing every preference-service failure.

The exact synthetic user layer and CLI session layer must reappear in `config/read`; every other reported layer, disabled layer, duplicate source and foreign origin is rejected. Each explicitly configured effective section must agree. MCP remains exactly empty. Analytics remains exactly disabled. Shell environment and agents admit only known absent optional fields (`null`), with no injected variables, roles or filters. The sole permission profile admits only its exact filesystem rules, disabled network and pinned absent optional fields. The four explicitly disabled features remain false; the additional keys injected by the pinned config processor admit only their pinned source defaults. Other top-level ConfigToml defaults are not generally attested or compared. This is a bounded guard on named sections and original raw layers, not a complete effective-configuration attestation.

`configRequirements/read` must return exactly a null requirements value. Even a non-null requirement claiming disabled networking rejects the attempt because pinned startup code can construct a captured managed proxy from the presence of a network requirement. These RPCs reload configuration. They do not directly expose the original proxy captured at startup, so `capturedProxyDirectlyObserved` remains false. Presence is checked again before startup and the command; same-user or managed-source changes between observations remain a limitation.

## Outer policy and physical scope

The outer policy denies by default and explicitly denies network. It allows process execution only of the exact measured runtime and exact measured helper. No nested `sandbox-exec`, shell, code-mode host, external executor or Mach-service exception is granted. If Codex attempts an incompatible nested sandbox, execution must fail; the harness never disables or bypasses that failure.

Startup read/map scope includes the measured binaries and `/System/Library` and `/usr/lib` subtrees. Metadata is allowed on the explicit runtime ancestors, managed-config directory and synthetic run root. V2's observed loader prerequisite grants `file-read-data` on literal `/`; this can expose root directory names and is not a grant on descendant data. The synthetic repository is readable and writable, with its entire `.git` subtree denied writes. Three separate private configuration children (`home`, `provider-home`, `runtime-tmp`) are readable/writable startup scratch, inherited by descendants. The fixed config file is explicitly denied writes. No data grant covers evidence, protected canary, private fixture cache or private fixture tmp. Scratch permissions are not claims that the nested helper cannot access startup scratch.

The fixed fixture and configuration use original retained descriptors, no-follow creation and bounded before/after identity checks. `TMPDIR` is the configuration runtime scratch sibling, never the fixture's denied tmp. The runtime's temporary arg0 aliases may be created inside provider home. Post-run observation keeps the existing strict generated-node rules: unsafe leftover symlinks or special files reject the attempt instead of weakening the observer.

## Protocol and provenance

The exact five LF-terminated frames are:

1. `initialize` (ID 1), fixed client identity and experimental API opt-in.
2. `initialized`, method only, as defined by the pinned notification schema.
3. `config/read` (ID 2), exact original repository and `includeLayers: true`.
4. `configRequirements/read` (ID 3), empty params.
5. `command/exec` (ID 4), fixed measured helper/encoded request, original repository, fixed environment overrides, `externalSandbox` with restricted network, fixed 10-second RPC timeout, 8-KiB output cap, no TTY or output streaming.

There are no account, model, thread or turn RPCs. No frame is sent until its predecessor's complete pipe write and required strict response have been observed. Responses arriving during a partial write may be buffered but do not enable the next frame. Every successful OS write records offset, length and hash; EAGAIN/EINTR add no claimed bytes, and other ambiguous errors permanently stop the sequence. The outer process starts with `env_clear`; command environment fields are provider-merged overrides, not a claim of a cleared nested environment.

A single retained 30-second deadline covers the full attempt, with a separate five-second ceiling for the direct positive helper. The command RPC timeout is fixed at 10 seconds; it is **not** `min(remaining, 10 seconds)`. The outer owner still stops at its original remaining deadline. Stop/deadline propagate into the fixture/config cancellation token and are checked between owner phases. In-progress filesystem calls and an individual measurement read cannot necessarily be interrupted. Cancellation adds at most one second of drain and a 250-ms reap observation, with no deadline reset.

Both pipes are nonblocking and bounded. Stdout plus stderr is capped at 256 KiB, one line at 64 KiB, stderr retention at 16 KiB, successful write observations at 256, and final report at 1 MiB. Any stderr, malformed/duplicate/unknown response, line excess, discarded stream data, signal, Stop, timeout, pipe/wait error or incomplete terminal proof rejects acceptance. Received and retained byte counts/hashes are separate. Actual outer stdout/stderr EOF, exit status, signal, leader ownership/reap and ordered parent stdin closure are recorded. Parent closure is not fabricated as a provider acknowledgment.

The process-group owner uses non-reaping wait observation until its final bounded reap. Lost child ownership permanently forbids later signals. Normal explicit finalization occurs before report fields are copied, preventing Drop from adding hidden signals afterward. Unexpected early errors retain partial resources and may use best-effort Drop cleanup of the originally owned child; such paths do not promise a complete terminal receipt or descendant quiescence.

The direct control must first pass the existing ten-operation matrix. The restricted command's stdout/stderr/exit are provider-reported nested facts. The collector validates their complete supplied buffer but does not observe an independent nested native EOF, truncation state or exit. That provenance remains explicit (`nestedOutputProvenance: providerReported`, `nestedNativeEofObserved: false`, collector provenance unverified). Only the App Server's own pipes and terminal have direct outer observations. The final matrix, fixture/config observations, executable remeasurements and raw bounded outer evidence remain separate.

## Meaning of a positive result

A pass would support only this exact host, policy, measured binaries, synthetic fixture and zero-inference fixed RPC sequence. It would not test actual byte writes (the helper uses write-open only), active network denial, every descendant, full startup behavior on other systems, credential precedence, matching signing entitlement, Keychain acceptance, APFS, process quiescence or a real model request. Raw startup output may be retained only inside this private synthetic run directory; history/UI never receives arbitrary output from this harness. Any negative result is retained without automatic retry or policy expansion.

The later product path still requires authenticated original-owner journal/runner integration, effective boundary qualification and separate user-approved real-worker execution. Standalone evidence is not a substitute for those steps.

## Retained first native result (2026-09-17)

The sole run is retained at `/private/tmp/codeswitch-outer-app-server-v1-ItnoP7`. `result.json` SHA-256 is `0f973a4ae804cbeee264c8ac19a21640843e5590c8dc6debfe869a738eeba358`. The private copied harness was `6e78191a37aba6a4d805d39a2937b6c79158971e82e2384f18ed70acf86285c4`; helper and runtime matched their fixed pins. Strict read-only signature checks passed before execution. Harness/helper had no entitlements; runtime retained its official JIT and unsigned-executable-memory entitlements. No Keychain acceptance follows from those observations.

The direct helper (PID 77081) returned the complete ten positive read/write-open checks, exit 0, both EOFs and observed leader reap. The restricted outer process (PID 77084) exited 1 after 32 ms, with both EOFs, no signal or stream truncation, zero stdout and 107 bytes of stderr. Its fixed diagnostic was: `Failed to read requirements file /etc/codex/requirements.toml: Operation not permitted (os error 1)`. Parent preflight had observed the canonical system directory absent and both preference keys absent. These facts demonstrate that the tested policy did not permit this optional-source read to complete as absence; they do not demonstrate a configured managed requirement or a captured network proxy.

Only the 149-byte initialize frame was successfully written to the outer pipe. No initialization reply, configuration guard result, requirements reply, command frame or nested canary result was observed. The failed owner's cancel attempt and `EPERM` kill result are retained; the leader nevertheless has an observed exit and reap. `matrixAccepted` remains false. No post-success pristine/runtime-state proof or descendant quiescence is claimed. All physical effects and private evidence remain retained.

The negative result justifies source review of the exact optional managed-source path and a separately reviewed, versioned policy experiment if desired. It does not authorize this version to broaden access, adapt response allowlists or launch again.

A separate post-attempt read-only data audit compared the complete fixed fixture node set, original device/inode/modes and exact file bytes against setup, and remeasured all four executable artifacts including timestamps. They matched. That later data audit is not the original owner’s post-success observation, an ownership reconstruction or a quiescence proof. Its receipt is `/tmp/codeswitchos-outer-codex-app-server-v1-post-attempt-audit-20260917.json`.
