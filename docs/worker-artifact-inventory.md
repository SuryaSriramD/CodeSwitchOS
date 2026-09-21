# Worker artifact ownership inventory

New worker artifact journal mutations map their originating project and directly retained encrypted blobs through the existing held-dispatch inventory commit. This records recoverable deletion inputs; it grants no deletion, execution, writer release, lifecycle recovery or native qualification authority.

## Atomic rows and resources

The five existing journal revisions and original deterministic command identities are unchanged. The primary journal, its immutable command and `workerArtifactProgress` event belong to the project authenticated by the original job, capture, observation and optional consumption. Each contains the original observation evidence BlobRef. From `ManifestStaged` onward, each also retains every output archive chunk reference. Equal references are deduplicated by content hash; contradictory sizes reject attribution. A staged reference does not claim physical publication or complete bytes.

The workspace artifact head and its change event belong to that same authenticated project. Their payloads contain ordered artifact IDs and source metadata, so they do not acquire fabricated direct chunk references. Before extending a head, the adapter authenticates its original publication and project/workspace source.

The shared pending index and its change event remain application-owned, with no project owners or blob references. Other projects may have pending work in this index. It is never relabelled to the latest producer.

All domain rows, original commands, events, companions and inventory commit together under the original dispatch gate and guards. An interrupted owner retains its last durable phase and references; interruption remains an in-memory condition rather than a new journal phase. Drop performs no settlement, eviction, disposal or cleanup.

## Original proofs and retries

Fresh attribution authenticates the original observation command and its entire saved record, the immutable workspace-job input and original capture publication, and any exact historical consumption pin. New progress must preserve the prior journal's owner nonce, original request and full source. No source tree or encrypted blob is read to generate ownership metadata.

This proof is about the originating project. It does not depend on the project currently selected in the desktop or on a still-current dependency selection. Existing fresh-operation guards remain unchanged; later settlement can record its original history after navigation or dependency withdrawal without acquiring new execution authority.

Both exact-acknowledgment branches remain ahead of the new adapter. Old request payloads, archive bytes, digests, command/event shapes and legacy Store fingerprints are unchanged. Exact pre-inventory receipts remain unmapped and are returned without new attribution or new source checks. A later valid mutation maps only newly written rows; it does not backfill historical commands/events. Losing the original owner still cannot recreate a lifecycle permit or resume an interrupted capture.

## Bounds and limits

The existing worker output limit is 256 MiB raw data plus 16 MiB archive metadata and a 16-byte envelope. At 8 MiB per chunk this permits at most 35 archive references. Including the original observation evidence gives at most 36 direct BlobRefs per complete journal/command/progress event, within the existing shared storage bound. No schema, metadata, commit, read, cancellation or lifetime bound is enlarged. The five-receipt journal, 64 versions per workspace and 16 unresolved app-wide publications remain explicit limits.

Original checkout and provider-owned history are not deletion-owned. Managed paths in the source record do not become cleanup capabilities. Separate observation, workspace-job, storage/mount/preparation and global lifecycle/execution writers still need their own ownership coverage. Historical unmapped references and physical orphan blobs remain unresolved. Neither this adapter nor a complete inventory page proves physical blob reachability, settled live work or permission to delete.

## Verification scope

Verified fixtures use actual SQLCipher stores, encrypted BlobStores, local repositories and the existing synthetic held mount. They cover phase-specific resources and application rows, SQL guard failure, lost acknowledgments and Stop, reopen, repeated real archive sharing, malformed original proofs, exact legacy bytes and partial progress, navigation, dependent output and withdrawal, and paged/nonpaged references. A maximum-shape fixture commits expected metadata only; it does not allocate or claim a 256 MiB output capture.

Component verification passed 96 unique tests: 21 new inventory cases, 17 existing artifact cases, 35 consumption cases and 23 candidate cases. Strict orchestrator all-target/all-feature Clippy and whole-workspace formatting also passed. Original failures from two overly narrow test error expectations and an omitted synthetic helper build are retained in the component evidence; their affected cases passed after test-oracle and driver corrections, with production bytes unchanged. No live provider, Keychain, APFS, GUI or native qualification operation was performed.
