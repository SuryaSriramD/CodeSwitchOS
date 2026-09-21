# Workspace observation ownership and expected evidence

New observation mutations atomically map their intent, expected evidence and final publication to the authenticated originating project. This extends deletion inventory coverage; it grants no deletion, execution, native qualification, owner reconstruction or writer release.

## Three commit boundaries

The original intent projection, command and `workspaceObservationIntent` event receive project-only attribution. Before any observation evidence blob is written, the complete bounded screened bytes determine one exact SHA-256/size BlobRef. A new immutable `workspace.observation-evidence.v1.<observationId>` projection, `observe-evidence-<observationId>` command and `workspaceObservationEvidenceExpected` event retain that expected reference. All three rows map to the original project and that one blob.

The existing final observation projection, command and `workspaceEditedObserved` event retain the same reference. Their original serialized domain payloads and command IDs remain unchanged. The final commit authenticates the immutable original intent and expected-evidence receipt, preserves the exact original guards, and uses the existing held-dispatch inventory transaction.

Expected evidence is not proof that a physical blob exists. A stage commit error stops before blob publication; a later blob failure leaves a durable expected reference. A successful write followed by owner loss or final-commit failure leaves that reference too. The original intent still blocks a new preparation under the same command. The stage does not recreate the original lifecycle permit or prepared owner, authorize publication retries, settle the observation, or remove data.

No full blob/tree IO occurs under the Store dispatch gate. The existing bounded native preflight stays outside it. Same-gate checks retain the exact original held namespace, allocation, local scope, workspace records, core and lifecycle fence. Actual encrypted bytes are written and reopened after the stage transaction, and the returned BlobRef must match the exact expected bytes.

## Source and ownership

Fresh ownership comes from `worker_repository_input::authenticate`: the original authenticated capture publication must match the held allocation and capture revision. When a dependency input exists, its original job, consumption and exact input tree are authenticated as well. Ordinary sealed inspection may have no job, and no job is inferred from an assignment ID. The currently visible project and whether a dependency remains selected do not change the originating project.

Fresh writes reject an older or missing observation head when later immutable primary receipts exist. The new helper is separate from historical `receipt()`, which continues to authenticate exact original command/event bytes. Original intent and expected-evidence rows must each match their latest immutable command, revision, complete value and sole event.

The only direct resource is the observation evidence BlobRef. Source/capture IDs, workspace and volume paths, Git/tree paths and provider stores do not become cleanup capabilities or inferred resource references. There is no new global observation index. Shared lifecycle/execution/allocation records remain outside this adapter's ownership scope.

## Compatibility and reference identity

Both final-commit ACK paths, and prepare's exact receipt branch, remain before new source/stage authentication. Their original current-core/Store/namespace restrictions remain. An authentic old final receipt is returned unchanged and unmapped, even if the new source proof is unavailable; no expected-evidence row or inventory is retroactively created. Changed requests under an old command still reject. An existing interrupted or unclassified intent remains blocked, never guessed into a new attribution.

References are keyed by actual record kind and ID. A single new observation has three expected-evidence edges and, after final commit, three publication edges. Publishing a later observation replaces the latest head's resource edge; the earlier immutable command/event and expected-evidence edges remain. The artifact compatibility tests derive these exact keys from actual receipts and current heads and compare paged edges, instead of assuming every historical observation always contributes six references.

All prior limits remain: evidence at most 16 MiB and original stored inline data at most 64 KiB. The private expected-evidence envelope has a separate 64 KiB + 256-byte encoding bound so its fixed wrapper does not reduce the existing inline limit. Only one direct resource per new row is added; no storage schema or common resource bound changes.

## Verification scope and remaining work

Authored tests use real encrypted temporary Stores and BlobStores, temporary repositories and existing synthetic held mounts. Twelve new external cases cover actual staged/final bytes and ownership, paged/nonpaged exact references, replaced-head history, a read-only blob directory that permits baseline reads but refuses new blob publication, lost prepared owners, real close/reopen, old-API final ACKs, unavailable source, foreign intent/stage rows, dispatch-path failure, navigation and unchanged interrupted-intent refusal. Two private source-authentication cases preserve real later encrypted command/event receipts while substituting only an older/missing sampled current head; these are not physical SQL-corruption tests. Existing observation and worker-artifact suites remain the regression boundary. Verification passed 125 distinct named cases: the 27 external observation cases, two private head cases, 21 artifact-inventory cases, 17 direct artifact cases, 35 consumption cases and 23 candidate cases. Strict orchestrator Clippy with all targets/features and whole-copy formatting passed. The original 25 passing observation cases were carried unchanged; only the two corrected fixtures and remaining 98 cases ran in continuation. Initial failures are retained: first-ACK lifecycle settlement and unsupported project navigation fixture assumptions, a private-field test compile error, and strict lint diagnostics. Final functional bytes differ only by a reviewed unnecessary-borrow removal and two equivalent singleton-slice assertions; strict checks passed on those final Rust bytes. Tests used no provider, UI, Keychain or native APFS operations.

Existing orphan blobs and legacy unmapped rows remain unresolved. This component does not establish global physical blob reachability, complete managed-resource ownership, stopped live work, project deletion readiness, or approval to erase. Physical cleanup and recovery remain separately authorized product work.
