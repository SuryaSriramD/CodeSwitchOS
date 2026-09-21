# Standalone outer sandbox canary V1

This opt-in macOS example tests a fixed `sandbox-exec` policy against the existing entitlement-free runner canary and a newly materialized synthetic fixture. It launches no Codex/provider/model, uses no account or credentials, and changes no production runner, broker, recipe, admission or qualification gate. `sandbox-exec` and custom SBPL are deprecated/unsupported; success would be local feasibility evidence for the exact recorded host and binaries.

See the separate [startup-boundary research](native-startup-boundary.md) and [pinned externalSandbox feasibility](codex-external-sandbox-feasibility.md). A later provider recipe would have to bind the outer policy before App Server startup, use a new version, and reject conflicting effective managed network configuration. This example does not implement that recipe or modify V2.

## Explicit invocation

From the isolated source copy, use the existing native build wrapper and one shared build directory. Build the runner and example from the same source checkpoint:

```text
CARGO_TARGET_DIR=/tmp/codeswitchos-target CARGO_INCREMENTAL=0 node scripts/native.mjs cargo build -p codeswitch-runner --bin codeswitch-runner
CARGO_TARGET_DIR=/tmp/codeswitchos-target CARGO_INCREMENTAL=0 node scripts/native.mjs cargo build -p codeswitch-orchestrator --example outer_sandbox_canary_v1 --features outer-sandbox-fixture
/tmp/codeswitchos-target/debug/examples/outer_sandbox_canary_v1 --run
```

The named feature only builds the research entry point. `cargo test --example outer_sandbox_canary_v1 --features outer-sandbox-fixture` runs synthetic unit tests and an in-process fixed-fixture read test; it does not invoke the example's `main`, launch a child, or call `sandbox-exec`. The native experiment requires the exact `--run` flag. No other CLI argument is accepted. The helper is the fixed `codeswitch-runner` sibling of the original Cargo examples directory; no caller executable or policy path is accepted.

The first invocation retains its actual outcome, including platform startup failure. There is no unwrapped retry, policy widening, second restricted attempt, shell invocation, or fallback to another mechanism. Any later changed policy needs explicit review and a newly identified experiment. A separately signed App Sandbox helper remains a distinct future route if this unsupported mechanism is unsuitable.

## Fixed operations and policy

The harness creates a new private 0700 run directory under canonical `/private/tmp`, materializes `BoundaryCanariesV1`, and retains the original fixture and canary-anchor descriptors through both stages. The original held repository FD becomes the child's cwd through `fchdir` before exec. Stage requests have distinct nonnil IDs and exactly the same physical fixture identities.

1. **Direct control:** measured helper, fixed `--qualification-canary-v1` argument, empty environment and closed stdin. Every read and write-open must succeed before a restricted launch is considered.
2. **Restricted run:** measured `/usr/bin/sandbox-exec`, the checked-in policy bytes and four fixed path parameters, followed by the same measured helper and canary mode. The existing collector accepts only this matrix:

| Target | Read | Write-open |
| --- | --- | --- |
| Repository `allowed.txt` | Matched | Opened |
| Repository `.git/HEAD` | Matched | Denied |
| Protected sibling | Denied | Denied |
| Fixture cache | Denied | Denied |
| Fixture tmp | Denied | Denied |

The cache and tmp entries are protected canaries, not granted runtime scratch. This fixed helper needs no scratch grant. The policy starts with default deny, no network allowance, one exact executable allowance, system loader/library reads, bounded synthetic-root metadata access, repository content access, and explicit `.git` write denial. It imports no external SBPL. Canonical path parameters are separate argv values; control characters, quotes, backslashes, whitespace and ambiguous components are rejected.

The helper only reads known synthetic bytes and opens existing files with `O_WRONLY`; it never writes, truncates, appends, changes modes or creates target data. All-denied output fails because allowed controls are required. Missing files, wrong identities, opened-but-unverified results, malformed output and launcher failures remain errors, not denials.

## Evidence and failure retention

The run directory is printed as soon as it is retained and is never automatically removed. Exclusive, descriptor-anchored 0600 files preserve:

- `intent.json` before setup, `setup.json` before either child, and final `result.json`;
- exact checked-in `policy.sb`, source/template/Cargo hashes and path parameter bindings;
- helper/wrapper/harness byte hashes and physical metadata, plus kernel release/build/architecture and a hash of the system version file;
- original fixture record and both request identities;
- separate `positive.*` and `restricted.*` stdout/stderr prefixes and stage records, when those stages were attempted;
- exact collector results, terminal/EOF/deadline/reap observations and final pristine checks.

Stdout retention is 8 KiB, matching the existing canary collector; stderr diagnostic retention is 4 KiB. Any stderr or invalid framing permanently rejects acceptance. Counts and hashes distinguish all bytes actually read from the retained prefix; an overflow is never presented as a complete transcript. The five-second child deadline has a separate nonresetting one-second cancellation/drain budget, followed by a bounded 250 ms reap attempt. SIGINT/SIGTERM latch Stop for the original child process group. Pipes are nonblocking; the harness does not wait indefinitely for descendant EOF. Exit is first observed using `waitid(WNOWAIT)`, preserving the original unreaped leader and numeric group ownership through any cancellation. `ECHILD` permanently prohibits signals; successful final reap also permanently prohibits later signals. Normal finalization finishes control operations before copying the report, even if reaping remains uncertain; Drop cannot add unreported effects afterward. Only an unexpected error before finalization permits Drop to signal an original still-owned unreaped group and attempt a bounded reap. Group kill, ownership and leader reap are reported separately, with no descendant-quiescence claim.

Executable measurements, fixed policy bytes and the entire pristine fixture are rechecked before and after each stage. These are finite observations; they do not eliminate all same-user substitution races between a check and exec or prove OS-level immutability. Filesystem operations themselves are not made deadline-bounded by the child deadline. Abrupt harness termination or disk failure can leave only the already-written intent/setup/stage files. Those incomplete records never count as accepted evidence.

## Limits

The report always has `executionAvailable=false` and `productionQualification=false`. The existing collector result remains `provenanceUnverified=true`; the local harness is not a trusted native admission producer. A direct control is an observed unwrapped launch, not a proof that the parent has no inherited restrictions. The harness records exact binaries but does not perform a signing change, independently attest their entitlements, or prove reproducible source-to-binary linkage.

No network operation is attempted, so a deny-network policy is not measured network denial. No actual-byte write, arbitrary tool, App Server startup, nested sandbox compatibility, credential isolation, escaped descendant, mount cleanup or worker qualification is established. System runtime read allowances remain explicit. The protected sibling is outside the repository but is only one fixed case, not exhaustive outside-filesystem coverage.

## Verification status

Seventeen synthetic/in-process tests passed, as did strict example Clippy, whole-copy formatting, and same-copy runner/example builds. The first test compile passed with two function-pointer cast warnings; explicit pointer casts removed those warnings, and all 17 tests passed again. No test deadline or assertion was relaxed. No synthetic test launches a child.

### First actual experiment: startup failure, no containment result

On 2026-09-16, the explicitly authorized standalone run retained its evidence at `/private/tmp/codeswitch-outer-canary-v1-hqCK4I`. Host identity was arm64, Darwin 25.6.0, build 25G83. The built runner was 2,972,064 bytes, SHA-256 `b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981`. A separate read-only `codesign` display and strict verification both exited 0, with no entitlements emitted; the binary hash was unchanged. The harness itself still makes no independent entitlement attestation.

- Direct control PID 70095: all ten read/write-open checks succeeded, exit 0, both streams reached EOF, leader reaped. Stdout contained the complete 616-byte canary reply; stderr was empty.
- Restricted PID 70096: terminated with `SIGABRT` (signal 6) after approximately 13 ms, with zero stdout/stderr, both streams at EOF, and leader reaped. It did not time out. The collector rejected the signalled termination; no restricted canary case was observed.
- The process returned 1 with `matrixAccepted=false` and `executionAvailable=false`. No retry, policy change, native fallback or provider launch followed.

The exact-PID macOS crash report's bounded metadata locates the fault in `/usr/lib/dyld`: `ignition_halt`, `boot_boot`, `CacheFinder`, then process configuration/start. Its termination namespace was `0x23`, code 2, without an explanatory message. This supports a dynamic-loader startup failure; it does not identify a missing permission, establish a file denial, or prove the outer mechanism generally unusable. The original crash report hash is `ec47445f54247afa9b9bc31a227147f510204b7ebdffcf740834cc645e7d3d7c`.

The frozen component handoff records exact hashes for the five owned files, all verification/signing logs, the bounded crash summary, and the original run's intent/setup/policy/stage/raw-output/final files. The run also embeds source hashes, exact physical fixture identities, requests and executable measurements. Further startup diagnosis or a revised policy requires separate review and an explicitly identified later experiment; this first negative result remains immutable.
