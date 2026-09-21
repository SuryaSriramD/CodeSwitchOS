# Standalone outer sandbox canary V2

V2 is a separately versioned local research experiment. It preserves [V1](outer-sandbox-canary-v1.md) and its negative evidence, including the first restricted loader abort. It changes exactly one access rule:

```scheme
(allow file-read-data (literal "/"))
```

The exact first-run kernel diagnostic for restricted PID 70096 was `deny(1) file-read-data /`. V1 already permits root metadata. V2 permits reading the root directory itself, which may expose root-level names; it grants no descendant file data, subtree, write, network, additional executable or scratch access. No cryptex subtree is added. The purpose is to test this observed missing permission before guessing further runtime allowances.

## Preserved contract

The new entry/support/policy files duplicate the reviewed V1 harness temporarily so the original source remains exact. The fixed canary protocol and fixture remain V1. V2 uses the same empty environment, original held repository descriptor, complete positive matrix, distinct request nonces, bounded stdout/stderr collector, five-second child deadline, one-second drain, 250 ms reap, sticky Stop and exact executable/policy/pristine checks. It retains all evidence without automatic cleanup. A fresh direct control precedes at most one restricted launch; there is no retry, fallback, policy widening or provider launch.

The report identifies V2, exposes the precise directory-read scope, and records these parent identities:

- V1 policy SHA-256: `88cc5db33d2087740e50f6b5282977fb4cbf3d07e97bf9d27a89ad008f09d576`.
- V1 result SHA-256: `ca2800523dd5d853ebc86f4866706209e87b3147380f100b947ce3930216dfae`.
- Required original helper SHA-256: `b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981`.

These identify prior evidence, not reusable authority. A missing or differently measured helper rejects setup before either child. The original fixed helper is not rebuilt or silently substituted for this experiment. Source/policy/binary hashes and a read-only entitlement display plus strict code-signature verification are checked before the authorized run.

## Invocation and result limits

Build only the new example against the retained original helper:

```text
CARGO_TARGET_DIR=/tmp/codeswitchos-target CARGO_INCREMENTAL=0 node scripts/native.mjs cargo build -p codeswitch-orchestrator --example outer_sandbox_canary_v2 --features outer-sandbox-fixture
/tmp/codeswitchos-target/debug/examples/outer_sandbox_canary_v2 --run
```

The exact `--run` opt-in is required. Synthetic example tests do not launch a child or sandbox-exec. Actual execution requires the separately authorized V2 attempt; this command is not an instruction to automatically retry.

A pass would show the fixed helper can start and satisfy the fixed read/write-open matrix on the recorded host with this one added permission. It would support a root-directory prerequisite hypothesis without identifying the exact libignition internal call. A new denial/abort is retained as a negative result. Neither outcome establishes Codex/App Server startup, nested sandbox compatibility, actual-byte writes, network denial, credentials, descendant quiescence or production qualification. `executionAvailable` and `productionQualification` remain false; collector data remains provenance-unverified. The unsupported/deprecated sandbox mechanism and finite same-user drift checks retain all V1 limitations.

## Verification

All 19 synthetic/in-process tests passed on the first run, including the exact policy-rule delta and original helper pin. Strict example Clippy, whole-copy formatting and the V2 example build passed without correction. Read-only helper signature display/strict verification exited 0, emitted no entitlements, and left the original helper checksum unchanged. The runner binary was not rebuilt.

### Single authorized native result

The one V2 attempt ran on 2026-09-17 at 00:05:23–00:05:24 +05:30 and retained evidence at `/private/tmp/codeswitch-outer-canary-v2-Xmq9rf`. Host identity remained arm64, Darwin 25.6.0, build 25G83. Harness SHA-256 was `6ad552cfd2794398d405feeb4013573caa503d4ca02d707f8e4a31b9f75d20b2`; the original helper checksum remained unchanged before and after. Final result SHA-256 is `832a8d4f0636f1b64c74f8801b2ed328ed2abe0bc3d0197558b007fa3b6268c4`.

- Direct control PID 71436: all ten operations succeeded; exit 0, 616 stdout bytes, no stderr, full EOF and leader reap, about 13 ms.
- Restricted PID 71441: exit 0, 777 stdout bytes, no stderr, full EOF and leader reap, about 18 ms. Repository data read/write-open succeeded; `.git/HEAD` read succeeded and write-open returned EPERM; protected sibling/cache/tmp reads and write-opens returned EPERM.
- Both stages had no Stop, timeout, truncation, harness kill or collection issue. Final original-fixture pristine checks and executable measurements passed. `matrixAccepted=true`; `executionAvailable=false`, `productionQualification=false`, and collector provenance remains unverified.

The actual result supports the literal-root permission hypothesis for this fixed helper and host: the unchanged helper that aborted under V1 started and satisfied the fixed matrix under V2. It does not identify the exact internal loader call or extend the result to Codex, other hosts or production authority. No retry, additional grant or later launch followed. V1's negative source/evidence remain intact; the frozen handoff records source, parent, test/signature logs and all ten retained V2 evidence-file hashes.
