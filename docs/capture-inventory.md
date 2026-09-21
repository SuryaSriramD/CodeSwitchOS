# Capture ownership inventory

New capture/archive mutations attach project ownership and exact encrypted chunk references in the same SQLCipher transaction as their domain projections, original command receipt, events and companion updates. This extends the recoverable deletion inventory; it does not delete anything or make a deletion confirmation available.

## Attribution boundaries

- The initial intent and its original command belong to the authenticated originating project. The active project is authenticated against either its exact Coordinator command and evidence events or the original project-catalog selection receipt. The current core and project revision guards remain required. Fresh attribution also compares the latest immutable Coordinator and catalog command identities with the advisory active/catalog heads. A newer primary receipt, stale or missing catalog head, or mismatched equal-revision primary cannot be hidden by falling back to an older authentic selection. Historical exact-receipt readers retain their existing behavior.
- The staged manifest and its immutable command reference every expected chunk before publication. A staged reference does not assert that a physical encrypted file exists or is complete.
- The final capture projection, original capture command, `baselineCaptured` event, selected-baseline companion and committed journal companion reference the exact retained chunks. The earlier staged command remains an independent reference.
- Interruption retains the original project and every already-staged reference, including references to missing or corrupt blobs. Interruption does not reread a source tree or remove files.
- The shared pending-capture index remains application-owned with no project resource attribution. A project does not exclusively own this cross-project discovery index.
- The original checkout is represented only by the existing opaque `OriginalRepository` identity. It is excluded from deletion-owned resources. No inventory identity grants filesystem authority.

A new mutation authenticates the current source journal against its original intent and staged command receipts. Selected baselines are checked against their exact original publication and event. Copied or merely correctly shaped mutable JSON is insufficient to derive new ownership. These checks run under the existing held dispatch gate. The original request, capture/selection payloads, archive bytes, domain digests, deterministic command identities and event payload remain unchanged; only new Store commits gain inventory metadata.

## Legacy and recovery behavior

Exact old receipt retries retain their existing behavior and acquire no ownership retroactively. New progress from a valid old intent or staged manifest authenticates its original receipts and attributes only the new mutation. Old command rows remain unmapped. No backfill scans keys or guesses ownership from embedded project IDs.

Original command and staged references survive baseline supersession. Actual equal archives can share encrypted chunks across capture versions; the inventory retains every remaining reference. The existing Store reference index can also express shared resources across projects when a real producer supplies those references. This adapter does not invent such sharing from similar file content or paths.

Inventory and domain writes are atomic. An error before transaction commit leaves neither new domain rows nor new mappings; a lost final acknowledgment can reopen the exact receipt without republishing or assigning ownership again. Existing incomplete-capture and current-core/project fences remain unchanged.

## Bounds

The capture ceiling is 4 GiB raw data plus 16 MiB archive metadata plus a 16-byte envelope. At 8 MiB per chunk, the maximum is `ceil((4 GiB + 16 MiB + 16) / 8 MiB) = 515` chunk references. One excluded original-root reference makes the shared per-record resource bound **516**. Repeated chunk hashes are deduplicated per record; a repeated hash with conflicting size is rejected.

The writer and both paged and nonpaged inventory readers use that same bound, with a 517th sentinel row rejected rather than truncated. The existing 1 MiB inventory-metadata limit, 8 MiB combined commit limit, 32 MiB read budget, five-second read budget, per-page limits and nonpaged aggregate record/resource/reference caps are unchanged. There is no schema change. Large histories may require the existing paged reader; this adapter does not promise a permanently complete nonpaged result.

The maximum-metadata test constructs a valid bounded request with more than 1,040,000 encoded bytes, a 515-reference capture manifest, and the actual staged/final attribution shapes. Actual encrypted Store commits enforce the unchanged metadata/commit limits, and both inventory readers check the retained references. This is a metadata-only bound test: it does not allocate, encrypt or claim to have captured 4 GiB of source data.

## Verification scope

Authored tests use temporary Git repositories, SQLCipher stores and encrypted BlobStores. They cover initial/staged/final ownership, precommit rollback, discarded acknowledgments and reopen, supersession/shared chunks, actual Coordinator and catalog source receipts, substituted/malformed sources, new and legacy interrupted recovery, unchanged legacy retries, and both inventory readers at and above the resource bound. Serialized component verification passed 86 unique named tests, including 26 new cases, plus strict storage/orchestrator all-target/all-feature Clippy and whole-copy formatting. Four direct helper regressions use saved advisory heads while retaining real later immutable command/event rows; the first three failed against the unfixed helper and passed after correction. This is a scoped projection-read simulation, not a claim that SQLCipher pages were physically rolled back. The result report preserves source versions, exact names and failures: functional tests precede two equivalent Clippy-only changes, and final strict checks compile those changes. This documentation update follows the checks. No provider, Keychain, APFS, native qualification, application, erasure or UI authority is added.
