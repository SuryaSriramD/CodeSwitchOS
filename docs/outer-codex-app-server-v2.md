# Outer Codex App Server V2 research experiment

## Review checkpoint

All 27 synthetic tests, strict all-feature example Clippy, whole-copy formatting and the example build passed on their first attempts. Root reviewed the exact final source, logs and measured artifacts before authorizing one native V2 attempt. That attempt reached an initialize reply but was rejected by the frozen protocol validator. No retry or adaptation occurred. V1 source, policy, config, guard, protocol, schema, source manifest and negative evidence remain unchanged.

V1's sole run stopped before initialization completed: the optional `/etc/codex/requirements.toml` lookup returned EPERM. An exact PID/time-bounded kernel query reported repeated metadata denials on literal `/etc`. Parent metadata observations showed that `/etc` is a root-owned symlink to `private/etc`, and both spellings of the `codex` directory were absent. The pinned loader accepts only NotFound as absence and propagates EPERM. These observations support the next hypothesis; they do not prove the following rule is sufficient for startup.

## Exact delta

V2 appends exactly one policy form to the unchanged V1 forms:

```scheme
(allow file-read-metadata (literal "/etc"))
```

This allows metadata observation of the path/symlink itself. It adds no descendant metadata, file data, subtree, write, network, Mach service, executable or scratch grant. Every denial/backstop and existing literal/system-library/synthetic-scratch grant remains as described in [V1](outer-codex-app-server-v1.md). In particular, no managed-source contents become readable by this addition and no nested sandbox bypass is introduced.

The new tests parse balanced policy forms with quoted strings and comments. Removing this single unique form must reproduce all V1 forms in order. Negative cases reject data or subtree grants on either `/etc` spelling, requirements-file data, Mach/network/process additions and a duplicate metadata form. Parser malformed-input cases verify that the comparison cannot silently accept incomplete syntax.

## Preserved implementation

The separately named V2 entry, evidence directory and report protocol avoid overwriting V1. The support file is a mechanical V1 copy with only those names, the policy include, parent/access-delta evidence, a fixed parent-policy hash check and the new test module hook changed. Its original process ownership, IO loops, cancellation/deadlines, byte caps, terminal rules, fixture/config operations and executable pins are unchanged. A mechanical reconstruction manifest and unified support diff are provided for review.

V2 directly includes the immutable V1 guard and protocol modules. The synthetic config, profile/client identity, exact RPC methods/fields, strict source/default allowlists, schema hashes and all 24 existing tests are reused unchanged. Fresh run paths and nonce identities are still measured/bound as before; reusing frame construction does not claim byte equality between runs with different original fixtures.

Evidence pins the parent App Server V1 policy SHA-256 `d3ee79385f37b4195206474a673fe751831c714c81af4b24b94814d61e70a36c` and result SHA-256 `0f973a4ae804cbeee264c8ac19a21640843e5590c8dc6debfe869a738eeba358`. The compiled V1 policy is checked against that fixed pin before beginning the original 30-second deadline. The parent result hash is immutable historical provenance, not a live authorization token.

The same runtime SHA-256 `b973d440acac501fd2594a43e7ca9ce41e0a65b9dfb28d0d7a7837c99e1261e3` and original helper SHA-256 `b901e6a92bb7dda0c22fcddfe75330834cbd9950bc094ec2693dfb5df5c25981` are required. The helper remains preserved in the original private build layout `/private/tmp/codeswitchos-outer-codex-app-server-v1-pinned-build-20260917`. A verified V2 example may later be copied into that layout's `examples` child, with its own filename and fresh measured physical identity. No rebuild of the helper, replacement of V1 artifacts or arbitrary helper selection is needed.

## Interpretation and limits

At most one separately approved direct-control plus restricted App Server attempt may test whether the metadata rule allows the optional system-path lookup to reach absence and whether startup progresses. A negative result must be retained without retry, fallback, response adaptation or permission widening. A complete fixed matrix would still provide only unsupported, OS-specific zero-inference research evidence.

The runtime's captured startup proxy remains unobserved. Reloaded config/requirements guards do not attest it. Nested stdout/stderr/exit remain provider-reported, without independent nested native EOF; only the App Server's own pipes/terminal have direct outer observations. Command `env` remains intended overrides merged by the provider. The fixed command timeout stays 10 seconds and the original outer attempt deadline stays 30 seconds. No account/model RPC, actual byte-write test, active network-denial test, descendant-quiescence proof, Keychain/APFS acceptance, qualification admission or real-worker execution is added.

## Single native result (2026-09-17)

Evidence is retained at `/private/tmp/codeswitch-outer-app-server-v2-sjL2Sf`. `result.json` SHA-256 is `a0b886922663f1c07d2640f918711f89b1e9649a3c0acca862605ad4db84f947`. The private V2 harness was `2275d62a4075677462a43f379bcb2e8d2eb228e070232cb85005e444eddabc42`. The unchanged helper/runtime pins and all four executable signature checks passed before execution.

The direct helper (PID 78356) passed all ten positive read/write-open operations, exit 0, both EOFs and observed leader reap. The restricted App Server process (PID 78362) produced 517 stdout bytes and zero stderr bytes. Its raw initialize response used the configured client prefix `codeswitch_outer_research_v1/0.153.4`; the frozen validator requires the token `codex_cli_rs/0.153.4`, so it rejected the reply. The same raw stream also contained `remoteControl/status/changed` with status `disabled`, a notification forbidden by the frozen protocol. Raw notification parameters remain in private evidence; they are not copied into this document.

Only the 149-byte initialize frame was written. No initialized, config/read, configRequirements/read, command, account or model frame followed. After rejection the original owner issued its one cancel request, observed signal 9, both EOFs and leader reap; `killErrno` was null. The process stage lasted 74 ms. `matrixAccepted` remains false and no command canary or captured-proxy proof exists. The sole metadata delta got startup past V1's fatal optional-source lookup on this run; it does not establish a complete boundary or future success.

A separate post-attempt read-only audit matched the complete original fixture node set, physical identities, modes and exact file bytes, plus all four executable identities/modes/timestamps/hashes. This is a bounded later data audit, not an original-owner post-success check or descendant-quiescence proof. All original resources and evidence remain retained.

The result can motivate a pinned-source review of user-agent construction and explicit notification opt-out capabilities. It does not authorize V2 to relax its validator, change startup configuration, broaden access or launch again.
