# Original-owner execution-intent preparation

This Rust-only phase prepares and persists fixed requested input data. It does not start a provider or canary, send runtime input, claim an execution attempt, create a model action, change qualification or release resources. There is no renderer endpoint or automatic call from reservation/preparation. The explicit request is unverified requested data, not a fabricated User actor token or evidence of approval.

## APIs and retained ownership

`NativeExperimentWorkspaceOwner::prepare_execution_intent(&ExperimentExecutionIntentRequest)` requires the original acknowledged staged owner. The request contains only fresh command/attempt UUIDs and the expected configuration revision and binding digest. There are no caller paths, commands, flags, environments, frame bytes or actor fields.

`execution_intent_record()` returns acknowledged history; `execution_intent_persistence_pending()` reports a retained immutable commit. The existing sticky Stop token is shared. `ExperimentWorkspaceService::execution_intent_snapshot(session, experiment_id)` reads authenticated original history after restart without returning ownership or recreating prepared inputs.

The private intent state owns a canary anchor with duplicated original fixture/parent/repository descriptors, exact prepared input data and any pending record. The containing native owner keeps its original mount, root, configuration stager, application lock and allocation. No self-reference, Clone, path/history constructor, public RunnerLaunch conversion, launch claim, cleanup or retry constructor is added.

Fresh preparation checks the exact acknowledged configuration `StagedEvidence` and immutable original preparation/reservation receipts, current core and original owner, absence of prior intent, no pending old journal commit, and Stop. It verifies the original mount, application lock, held roots, complete pristine fixture and exact five-node configuration seal. In production, existing read-only native volume status helpers participate in mount verification; this phase adds no provider/canary process execution. All implementation tests inject that native boundary.

## Fixed inputs and honest claims

Two V5 descriptions use nil model run/action/dispatch IDs. Both bind the same six original fixture identities; positive/restricted canary nonce IDs and runner IDs are distinct. The positive-control description points to the measured sidecar's fixed canary CLI. The restricted description is the fixed staged Codex App Server command with its explicit outer environment.

Exactly three LF-terminated canonical JSON frames are prepared:

1. Fixed V2 initialize request, ID 1.
2. Fixed initialized notification.
3. ID 2 `command/exec`, with `command`, `cwd`, `env`, `permissionProfile`, `timeoutMs`, `outputBytesCap`, `streamStdin: false`, `streamStdoutStderr: false`, and `tty: false`. The argv is only the exact measured helper, fixed canary mode and the encoded restricted request. `size`, `processId`, `sandboxPolicy`, and `disable*` are absent.

The command `env` field is a set of intended overrides merged by the provider. It is not evidence that the provider's effective child environment was cleared. Fixed outer environment isolation and requested shell-environment policy remain separate inputs. Requested permission profiles do not contain App Server startup or prove enforcement.

The binding includes fresh runtime/helper byte measurements compared against the reserved exact artifact identities and checksums, the recipe and its provenance, original source receipts, frame bytes and digests, and source hashes for schemas, parser, collector, V5 protocol, canary, anchor, configuration serializer and measurement implementation. Measurement proves neither observed runtime version nor executed image identity.

Limits are distinct: the runner terminal mirror stays 64 KiB; the fixed duplex aggregate cap is 256 KiB; App Server line/transcript caps are 64/128 KiB; the canary reply is 8 KiB. The fixed command timeout/output settings are preserved. Existing runner limits are not widened.

## Cycle-free hashes

The `experimentExecutionInputsV1` canonical preimage serializes the complete binding with the following derived fields explicitly empty: shared `authorityDigest`, both runner binding authority digests, both final launch JSON byte strings and their hashes, and the final binding digest. The shared digest is then filled in both V5 descriptions. The exact final two V5 launch JSON byte strings are serialized and independently SHA-256 hashed. Finally `experimentExecutionBindingV1` hashes the complete binding with only its own `bindingDigest` empty. No digest is claimed to bind itself.

These bytes are data descriptions; the component imports no RunnerClient or runtime writer. Saved records cannot recreate the retained anchor or a live preparation.

## Companion receipts, failures and Stop

A separate one-shot per-experiment journal has at most two revisions: `Intent` then `StoppedBeforeLaunch`. A unique index is committed atomically with revision 1. The explicit request's UUID remains immutable input data; actual receipt IDs use the fixed per-experiment revision namespace, so deleting a projection alone cannot permit another intent. Old workspace/configuration journal formats and revision caps, reservation capacity, execution state and writer state are unchanged.

Reads require exact bounded receipt and event inventories (at most three to detect overflow), the atomic index, original command results, strict global event order and original preparation/configuration/reservation sources. Missing heads, rollback, unknown later receipts, orphan events and tampered index/bindings fail closed.

An exact already-committed lost acknowledgment is recovered before live resource checks. That is historical acknowledgment only and can remain readable after Stop or physical drift. Conversely, a still-uncommitted revision-1 payload must pass current Stop/core/source/retained-seal and measured-file identity checks before a new commit. It never regenerates measurements, nonces or frame bytes. On failed fresh revalidation, the original pending bytes and handles remain retained, no Intent is published, and the sticky token is cancelled. A subsequent different request cannot clear or rearm that state.

Preparation has a separate 30-second deadline on the original sticky token. It spans initial reads and any still-uncommitted retry and is never reset. A retained bridge propagates expiry to Stop; successful acknowledgment or terminal failure ends the bridge without joining it. The additive measurement checkpoint API checks before/between measurements, before both final identity reads and before sealing a complete result; the original API delegates with a no-op checkpoint. Existing per-file 15-second and byte limits remain. A current read or filesystem syscall cannot be interrupted by the checkpoint. Measurement and physical verification occur outside the Store gate, followed by exact authority/source checks before commit.

## Remaining execution work

A later separately reviewed stream owner must make durable at-most-once launch/frame claims, bind explicit authorization before effects, authenticate current original resources again, validate the full positive control before restricted spawn, prove actual InputWritten/InputClosed plus outer terminal/EOF, and tie parser claims to those native receipts. Startup containment, effective environment, credential/network behavior, executed images, quiescence, cleanup and runtime qualification remain unproved. This intent is not a substitute for those checks.

## Verification

Verified 129 unique tests: 72 experiment workspace/configuration/native-owner/intent tests (including 20 new intent cases), 13 V1/V2 recipe tests, 36 fixture/configuration/anchor tests, and 8 provider measurement/inspection tests (including one new checkpoint case). Strict provider and orchestrator Clippy passed for all targets/features; whole-copy formatting passed. Tests ran serially.

The first core compile found two missing borrowed parser schema fixture files in the isolated copy. Refreshing their exact merged bytes resolved it; no implementation or test correction was needed. One initial provider regression filter matched no tests and was rerun with the correct module path. Both logs are retained in the handoff.

Coverage includes fixed frames/schema membership, separate limits, cycle-free hash recomputation, original receipts and unchanged authority/capacity, lost ACK versus fresh-pending retry, Stop/drift/deadline, restart, competing identities, rollback/orphan evidence and measurement checkpoints. All fixtures are synthetic; no actual provider, APFS or Keychain service is invoked.
