# Outer App Server V5: bounded failure evidence and optimized harness

## Scope

V4 retained a generic failure after a successful direct control. It did not retain a restricted-stage record, so restricted spawn, input and terminal state remain unknown. V5 addresses that evidence gap. It does not assume hashing caused V4's failure.

Seven owned files in a new isolated copy of current main:

- `crates/orchestrator/Cargo.toml`: one additive example registration.
- `crates/orchestrator/examples/outer_codex_app_server_v5.rs`: exact `--run` opt-in and fixed redacted setup/report errors.
- `crates/orchestrator/examples/support/outer_codex_app_server_v5.rs`: versioned orchestration and explicit post-spawn settlement.
- `crates/orchestrator/examples/support/outer_codex_app_server_v5_evidence.rs`: bounded typed progress and failure records.
- `crates/orchestrator/examples/support/outer_codex_app_server_v5_tests.rs`: synthetic fault/evidence/regression cases.
- `crates/orchestrator/examples/support/outer_codex_app_server_v5.sources.json`: immutable source, parent result and policy bindings.
- `docs/outer-codex-app-server-v5.md`.

Reuse the exact V4 protocol/guard, V1 inherited guard, V2 policy and configuration serializer. Preserve all V1–V4 files and evidence. Pin V4 result `fb5e5addd11f50ffc6ecaba3176b2f8b6dbfb22d6c0c2b7b1f25ff10daec6777`. Mechanical manifests distinguish version/evidence changes from diagnostic/process settlement changes. No new RPC, access rule, command argument, environment value, effective-config predicate, fallback or retry.

## Progress contract

One `Progress` owner borrows the original held evidence directory throughout the attempt. Every immutable `progress-NNN.json` record is exclusive-created relative to that descriptor, private mode 0600, bounded to 4096 serialized bytes, synced, read back through the original file descriptor, identity/length/bytes checked, followed by directory sync. Parent path/descriptor identity must still agree. There is no reopening or adoption authority.

At most 96 records (384 KiB maximum): fixed stage/event enums, run UUID, sequence, original evidence-directory device/inode, previous record hash, elapsed and remaining milliseconds, last completed phase, direct/restricted process snapshots and exact completed frame counters. No raw OS errors, command output, credentials or arbitrary error strings. Existing bounded stdout/stderr artifacts retain their established separate semantics.

Phases distinguish initial presence, each executable measurement, fixture/configuration setup, direct prelaunch/direct process, restricted prelaunch/restricted process, pre-command revalidation, and post-server observation. Measurement records bracket each original measurement without removing or caching any check. Frame progress records mark only attempt and complete-write boundaries for the five fixed frames; existing bounded per-write receipt records retain partial byte offsets/hashes.

Before either `Command::spawn`, append an attempt record. Immediately after a successful return, retain the original child in `LiveChild` and record its PID/owned state **before extracting/configuring pipes**. An evidence failure fences any not-yet-attempted spawn or input. A post-spawn evidence failure enters original-owner cancellation/settlement and remains failed even if valid bytes subsequently arrive.

Process states distinguish `notAttempted`, `spawnEntered`, `spawnReturnedError`, `owned`, `ownershipLost`, `reaped` and `unresolved`. They describe observations through their recorded boundary. An absent later record, or even an earlier `notAttempted` record, never proves that no later process existed. A spawn call interrupted before its result is durably recorded remains uncertain. Descendant quiescence always remains false.

The final report includes structured fixed phase/failure classification, last successfully published progress sequence/hash, in-memory last process snapshot, progress-publication completeness and any incomplete stage evidence. Failed evidence writes are never silently upgraded to durable observations. A fixed stderr message is the final fallback if original-directory publication itself is unavailable.

## Post-spawn control

Refactor both direct and restricted observers so ordinary error paths after a successful spawn cannot escape before producing a `ChildObservation`/`ServerObservation`. Missing stdin/stdout/stderr, nonblocking setup failure, read/write/wait/protocol/guard failures and evidence failures all converge on one bounded settlement path. Pipe availability/nonblocking readiness is explicit; never perform a potentially blocking read from a failed setup.

Keep existing unreaped-leader/WNOWAIT ownership, one-shot process-group cancellation, ECHILD fencing, 1 second drain and 250 ms reap bounds. Capture actual kill-request/errno, observed leader status, ownership, stdout/stderr EOF/byte coverage and successful input writes after settlement. No successful-signal, nested-native-EOF or quiescence inference. Finalize before copying process fields so Drop cannot add unreported normal-path effects. A contained body panic is a fixed failure and settles the retained original child; process abort/OS kill remains an explicitly incomplete evidence boundary.

No parser/collector acceptance changes: actual outer native observations stay separate from provider-reported nested output. Post-spawn infrastructure errors permanently reject acceptance. Pre-command guards still run before the same fifth frame and may fail without sending it.

## Budget and build

Use the existing Cargo release profile (`lto = thin`, one codegen unit, strip) to build only the new example. Do not alter profiles, remove measurements or increase the fixed 30 second total / 5 second direct / 1 second drain / 250 ms reap budgets. Require the native V5 harness to be a non-debug build; tests remain able to inspect pure logic without launching the experiment.

Preserve the release harness under a new exclusive filename in the existing private pinned `examples` layout so `helper_path` resolves the same original helper. Do not rebuild or replace that helper/runtime. Record release build invocation, new harness bytes/metadata/signature, exact original helper/runtime/wrapper identities and all previous evidence hashes. Optimized execution is an experiment condition, not proof of a V4 cause or guaranteed budget fit.

## Validation and acceptance

The complete success journey has 84 progress records and at most four additional failure records, below the 96 record cap. The single observed V5 attempt retained 75 records before its negative result, with a complete verified hash chain.

Source review precedes heavy checks. Synthetic cases cover phase errors before restricted launch; spawn-return uncertainty; missing pipes/nonblocking setup; panic/error settlement; original-owner loss; failed kill; terminal/EOF distinctions; partial input and command-not-sent boundaries; evidence overwrite/substitution/size/count caps; failed progress publication fencing; and immutable policy/config/five-frame/budget equality against V4. Tests use fixed synthetic children or injected process state, never installed Codex/APFS/Keychain.

After scoped tests, strict example Clippy, formatting, release build and exact artifact/signature review, root may authorize one concrete native attempt. No invocation is authorized by this design. Successful acceptance still requires the same full control, guards, five-frame protocol, nested fixed matrix, actual outer terminal/EOF and post-run seals. Any negative/uncertain result is retained without retry, new grants or production qualification credit.

Transport snapshot counters name their observation event. Frame-written and ordered-close records update the actual accumulated input hash/count and observed stream hashes/counts/EOF before publication. Earlier records do not imply later reads or termination. An absent settlement remains unknown. Failure settlement reuses an already-started drain boundary and cannot reset it.

## Verification and single native result (2026-09-17)

The final release artifact passed all 82 scoped tests (20 V5 and 62 inherited), strict example/all-feature Clippy, whole-copy formatting and release build. The initial 82-test pass was followed by one retained Clippy failure for redundant pattern matching; the sole correction used `attempt.is_err()`, then all final checks passed. Seven owned files remain the component scope. Three reviewed ordinary-runner dependency updates were borrowed and excluded from this patch; the historical measured research helper was preserved unchanged.

Root executed the preserved release harness exactly once. It returned exit 1 in 4.554 seconds, with evidence under `/private/tmp/codeswitch-outer-app-server-v5-a8wgyy`. The direct control exited 0 with its full fixed matrix. The restricted App Server accepted initialization, effective config and null requirements responses; all five fixed input frames were completely written (1,541 bytes). Its final response was JSON-RPC id 4, error -32603, reporting `failed to spawn command: Operation not permitted (os error 1)`. This is a provider-reported spawn failure, not a nested process identity or proof that a canary executed. The exact denied operation remains undetermined.

The strict parser rejected the error response; the original owner requested cancellation and observed outer PID 14101 terminated by signal 9, both output EOFs, and reaped ownership. No timeout occurred. Retained restricted stdout was 10,769 bytes and stderr was empty; no ordered input close was attempted and no canary reply or matrix was accepted. All 75 progress records were published; the pre-command phase completed at sequence 67 before the fifth frame was entered/written at 68/69.

`guardBeforeCommandPassed` is false in the frozen stage record because the existing expression combines the completed guard with the absence of any later issue. It therefore becomes false on this later protocol rejection. The completed pre-command progress record and populated managed-source observation preserve the actual guard boundary; this is not evidence of a guard bypass. A future diagnostic version should separate guard completion from overall stage success without changing this retained result.

A later read-only audit matched all 24 fixture nodes, five fixed configuration anchors/config bytes, progress-chain hashes and four executable artifacts. That data observation does not recreate the original owner, establish descendant quiescence, or substitute for the original post-success checks, which were not reached. V4's cause remains unresolved; V5's faster completion does not prove hashing caused V4. No extra access grant, retry, account/model RPC, Keychain/APFS acceptance, or production qualification credit followed.
