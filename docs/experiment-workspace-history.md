# Saved experiment workspace history

`CoordinatorService::experiment_workspace_view` and the native no-argument `get_experiment_workspace` command expose saved, path-free facts from the [experiment workspace journal](qualification-experiment-workspace.md). They are separate from the reservation-time facts in `get_qualification_experiments`; later allocation attempts do not change what was true when the capacity reservation was recorded.

## Scope and authentication

The broker takes the trusted current `CoreSession` from desktop state. Under one Store dispatch gate it authenticates the original reservation, discovers at most two workspace projection keys and nine immutable command IDs, and verifies the selected journal's complete chain of at most eight exact command/event receipts. Literal prefix ranges use indexed metadata reads, not unbounded event replay. Missing reservations with orphan journal projections or command receipts, foreign journals, malformed indices, missing receipts and conflicting projections fail closed.

The renderer supplies no experiment, project, filesystem path, command, candidate configuration or authority. The native command clones the trusted service and session under the short desktop state mutex, then performs reads in a blocking background task. It returns fixed safe error messages rather than storage details.

## Response

The envelope distinguishes `empty`, `reservedWithoutJournal` and `savedJournal`. The first two mean that authenticated saved records are absent at this read; they do not establish a live owner's existence or liveness. `readCoreInstance` and `readCoreGeneration` identify the current reader. The reserved identity retains the original experiment, volume, workspace and core identities, intended candidate and fixture digests, reservation digest and disk policy amount. A newer core can read those historical facts without recreating the original owner.

The optional journal contains its exact revision, saved phase, allocation/preparation attempt flags, backend-reported allocation/preparation digests, optional prepared fixture manifest digest, Stop fact and immutable source command/event/revision. It contains no paths, keys, native handles, account configuration or provider payloads. Digests are backend reports with authenticated journal provenance; their presence does not establish physical allocation, encryption, native qualification or quiescence.

Every response has `executionAvailable: false`. This read does not reserve capacity, start a backend, retry an effect, release a writer or volume, clean up resources, promote qualification, or restore an owner. A saved `allocationStarted`, `preparationStarted` or `reconciliationRequired` phase remains uncertain after restart. Even `preparedEvidence` remains evidence only.

## Verification scope

Component tests cover literal bounded immutable receipt indexing, preserved receipts after projection deletion, empty/reserved/saved states, every journal phase, exact source mapping, path omission, read nonmutation, stale-core fencing, fresh-core historical reads, orphan and foreign receipts, and corrupt projections. Fixtures use encrypted temporary databases and inert measured files with synthetic backend callbacks. No native disk, credential, provider or model operations are involved. Component verification passed 11 new tests (eight broker and three storage) plus 25 existing journal/reservation regressions: 36 passed, zero failed, one ignored subprocess entry point. Desktop compilation, strict all-feature/all-target Clippy for storage/orchestrator/desktop, and whole-workspace formatting also passed. The handoff preserves an initial corruption-fixture foreign-key failure and an isolated-sidecar staging failure, both corrected before the final checks. Assembled and native qualification results remain separate.
