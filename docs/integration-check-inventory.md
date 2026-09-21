# Integration-check record and output ownership

Fresh check history now uses the existing atomic ownership inventory at its original commit boundary. This is deletion-preview metadata for one domain. It does not execute additional checks, qualify a runtime, release a writer, establish descendant quiescence, approve application, or enable project deletion.

## Original history and acknowledgments

The original check owner retains its pending record and output bytes. Its existing exact committed acknowledgment remains first, before new stage, inventory or current-eligibility checks. A pre-inventory receipt returns its original historical result and stays unmapped; no retry backfills ownership. A second exact ACK check under the final dispatch gate handles a concurrent completed commit before fresh attribution.

Fresh attribution authenticates the original prepared workspace/candidate receipt, approved check-definition history and optional explicit required-check selection through existing bounded readers. Later revisions authenticate the complete original check ledger and exact predecessor, immutable fields, retained results, claim and lease generation. Current visible project selection does not replace the original project. Reservation and launch keep their current eligibility checks. Observed/Finished history may still record original stopped or revoked work without restoring eligibility.

No serialized check record, command/event identity, legacy selection omission or immutable digest changes. The ledger's first-check-only and false validation/quiescence fields remain enforced. The new module cannot recreate an owner from records.

## Expected output before publication

An actual pending terminal output gets a separate immutable revision-1 expectation before `BlobStore::put`. Its namespace is `integration.check.output-publication.v1.<batch>.<target-revision>`, with a distinct command/event domain. The expectation retains schema 1, the exact predecessor source and the complete bounded pending check record, including its expected output hash/size. The envelope is capped at the existing 1 MiB record bound plus 4 KiB overhead. It is persisted with ownership and a guard on the original batch predecessor.

The original redacted bytes must match that retained hash and size. Blob IO occurs outside the Store dispatch gate. Before the final record commit, the owner authenticates the expectation's exact head, latest command, single original event and predecessor again and includes the immutable stage revision guard in the atomic record/inventory transaction.

A stage is expected historical data. It does not prove the blob exists, publish a check result, grant recovery/execution authority or permit a different owner to resume. Failed final SQL may leave a staged reference and a physical blob; lost acknowledgments retry the original pending bytes. A completed ACK never rewrites a subsequently missing blob. Existing authenticated output reads still check actual blob integrity and can fail while the original result remains historically committed.

## Exact ownership and references

- Batch projection, original commands and progress events belong to the authenticated original project and retain the directly embedded candidate `frozen_record` and every actual result `output` BlobRef.
- Initial workspace-to-batch binding and per-batch reservation events belong to that project and carry no blob references.
- The whole shared execution projection and the additional initial application reservation event remain application-owned. They are never relabeled as private data of the currently selected project.
- Stage projection, command and event retain precisely the direct references in their full recorded check result.

References deduplicate by exact content hash and size; inconsistent sizes for the same hash fail. Raw output digests, check executable/environment hashes, source receipt identifiers, scope paths and managed volume identifiers are not invented blob references or unlink capabilities. Immutable older commands/events keep their original reference edges when the current batch projection advances. Later ordinary shared writers do not inherit this adapter's projection attribution.

## Remaining boundary

The adapter does not attribute legacy records, integration workspace journals, general admission/execution, other context/routing/dependency or lifecycle/storage writers. It does not inventory all physical files or coordinate original directories, volumes, keys and live work. `domainCoverageComplete`, `liveWorkSettled`, `physicalBlobInventoryComplete` and `confirmationAvailable` remain false. Root-level deletion fencing and exact confirmed erasure are later work.

## Verification status

Sixteen new tests passed using the existing real encrypted capture/artifact/candidate/preparation/check service fixture and scoped fixed child programs. Mount and check runtime qualification in those tests are explicitly synthetic. They cover exact project/application row and resource edges, expected stage before put, stage/final ACK loss, real SQL guard rollback, reopen history, stage/source corruption, Stop/revocation/navigation, missing bytes after ACK, exact old unmapped ACK behavior and later ordinary-write invalidation.

Verification passed on its first attempt: all 16 new cases, 26 existing check-owner cases, 24 required-selection cases and 10 authenticated check-inbox cases (76 distinct named tests), strict orchestrator Clippy with all targets/features, and whole-copy formatting. All 979 assembled source/config/resource inputs were unchanged throughout. No compile, functional or lint corrections were needed. The source-matched helper was built after explicit host/arm64 cache cleanup and retained separately with its exact bytes/identity pinned for every phase. The original logs and hashes are recorded in the [component report](verification/integration-check-inventory-component-20260918.json).

These results do not establish the cause or resolution of the earlier unrelated check-execution interruption. No production native qualification, provider/GUI call, real mount/Keychain action or protected runtime-policy experiment occurred. The only post-check source change is this verification prose.
