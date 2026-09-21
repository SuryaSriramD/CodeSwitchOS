# Qualification experiment runner correlation

The private runner protocol now has a distinct V5 `qualificationExperiment` purpose. This is correlation data only. It supplies no experiment reservation, retained workspace owner, native launch authorization, passed qualification gate, model permission or cleanup authority. No owner, journal, launch builder, renderer endpoint or runtime policy is added by this slice.

## Wire contract

`QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION` is `5`. Its scope is exactly:

```json
{
  "type": "qualificationExperiment",
  "experimentId": "33333333-3333-4333-8333-333333333333",
  "attemptId": "44444444-4444-4444-8444-444444444444",
  "stage": "positiveControl"
}
```

The typed `QualificationExperimentStage` allows only `positiveControl` and `restricted`. A stage name does not prove that the positive control passed or that a restricted process was contained. Future trusted core integration must authenticate the original reservation and retained workspace, immutable candidate and recipe, exact stage inputs and separate native admission before constructing a launch.

| Version | Allowed scope | Identity rules |
| --- | --- | --- |
| V3 | `projectWriter`, `supervisor` | Nonzero generation; nonnil run/action/dispatch IDs |
| V4 | `runtimeProbe` | Nonnil probe ID; nil run/action/dispatch IDs |
| V5 | `qualificationExperiment` | Nonnil experiment and attempt IDs; nil run/action/dispatch IDs |

All scopes require a nonnil core instance and runner instance, positive core generation, and the existing bounded authority-digest format. The digest is echoed correlation, not independently authenticated authority. A scope cannot use another version. Missing, mixed-purpose, unknown or malformed fields fail closed.

V3 and V4 constants, serialization field order, command and policy fields, frame limits, and validation behavior are unchanged. No timeout, output, environment, path or process-cleanup bound is widened. The new variant uses explicit camelCase field names without changing existing variant attributes.

## Transport boundary

`NativeTransport::attach` explicitly allows only `ProjectWriter` and `Supervisor`. Runtime probes and qualification experiments cannot attach to that model-turn bridge. Existing private runner clients still correlate every control/result frame to the full original binding; changing experiment, attempt, stage or purpose is a protocol violation.

Anchored execution still requires an actual inherited held directory descriptor. Serialized scope identity cannot open a directory, create a workspace or reconstruct a retained owner. Terminal process observations keep effects unknown and do not prove descendant quiescence or workspace reconciliation.

## Verification status

Isolated component verification passed 104 tests: nine new protocol tests, eight unchanged V3/V4 compatibility tests, 14 watchdog tests (one existing ignored fixture), 16 runner unit tests, five anchored tests, 15 client tests, five duplex tests, 15 native-transport tests and 17 managed/low-level probe tests. Strict runner/orchestrator Clippy across all targets and features, plus workspace formatting, passed. There were no failed attempts or source changes during verification. This is component evidence, not assembled or native qualification evidence.

The 12 new cases cover exact V5 and legacy V4 frame bytes, cross-version and identity rejection, unknown fields and object-form stage aliases, existing caps, both stages through the actual anchored helper with a synthetic `/bin/cat` child, explicit Stop, cross-experiment/attempt/stage/purpose controls, and the model-transport purpose boundary. The existing V3 golden-byte and launch-digest-input tests remain unchanged. No provider, Keychain, APFS image or actual qualification experiment has been invoked.

Related: [qualification prerequisites](native-qualification-next-steps.md), [fixed canary protocol](qualification-runner-canary.md), [managed runtime probe](managed-runtime-probe-desktop.md).
