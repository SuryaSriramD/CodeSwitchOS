# Shared context on worker turns

## Implemented path and limits

`TeamContextService` connects production recipient inboxes to the existing context compiler and worker request path. `worker_request.rs` seals the shared context before native setup and reauthenticates it before constructing the transport. This path uses approved production plan, assignment, parent and workspace identities. It starts no inference and grants no runtime qualification.

The current producer supports a fresh directed Codex worker turn. A separate [production preview and scoped evidence retrieval](production-context-preview.md) now inspects current recipient evidence without sealing, queueing, ingesting or advancing delivery. [Supervisor planning/review and freshly admitted worker follow-up APIs](supervisor-team-context.md) are implemented; their production request producers and real native delivery remain separate. Authenticated [first-use dependency consumption](artifact-consumption.md) now supplies exact selected artifact pins and physically prepared input to the worker request path. Mid-work dependency refresh and safe updated materialization, real native children and automatic supervisor triggers remain open. The production launch registry remains closed until qualification. Component fixtures use synthetic native children and explicitly synthetic profile/mount evidence.

## Compilation and selection

Before the first snapshot, the service reconciles at most 16 committed project events. This does not depend on the user refreshing the inbox panel. The [continuous collector](team-inbox-ingestion.md) also advances durable source checkpoints independently; both paths use the same idempotent routing service. The snapshot records the ingestion cursor, whether more events remain, rejected-event counts, capture time and queue bound. Partial ingestion is visible in the model input; it is not presented as complete current awareness.

The compiler supplies the approved assignment and constraints, a compact current team roster, recorded execution states and selected inbox evidence. Worker activity is labeled as observed core state; unavailable native-child or unrecorded activity stays unknown. Peer observations cannot issue instructions. Source details retain their author/parent visibility restriction.

A separate fair-selection cursor examines at most 64 queue positions and selects at most 16 not-yet-included updates per new snapshot. It wraps to unresolved earlier positions, so an excluded or oversized entry cannot indefinitely prevent later entries from being considered. Sealing the snapshot and advancing this selection cursor is one transaction. Selection is not delivery, and read operations advance neither cursor.

The existing compiler enforces byte limits, source authorization, exclusions and required constraints. The snapshot retains exactly the updates that survived compilation, their original command/event references and queue positions, the immutable package and explicit omissions. Required content that does not fit blocks preparation.

## Immutable input and retries

Snapshots bind the original core, run/action, recipient and hierarchy generations, approved plan, request digest and exact compiled package. Each stored snapshot authenticates its original command/event receipt and included inbox entries.

Snapshot sealing precedes context queueing. If only the seal commits, an exact same-core service retry queues the stored package rather than recompiling newer arrivals. Concurrent callers use the durable winning package. Changed arguments, plan/generation or core cannot reuse that identity. No provider frame is available until the queued package agrees with the seal.

The original same-core worker owner can settle a sealed partial request while retaining the same run/action and still-prepared, unclaimed authority. It rechecks the held workspace, original configuration/account/policy, current plan and absence of native setup; it creates no replacement writer or action. Earlier incomplete intents and old-core requests remain quarantined. Saved state never recreates a live owner. Native setup rechecks the shared snapshot against the queued input and original request. Admission still binds the exact input/frame, profile, account, policy and borrowed workspace before sending.

## Delivery and recovery

After native context synchronization, the dispatcher reconciles recipient facts from authenticated original context receipts. Startup performs the same bounded reconciliation after importing the original native observation chain. Neither path resends provider input.

For each included update, store these independent facts and their exact source receipts:

- **Included:** the complete matching admitted `StartTurn` input was written.
- **Provider accepted:** the matching native acceptance was observed.
- **Acknowledged:** a supported explicit event/manifest acknowledgment was observed. Missing support remains unknown.

Acceptance and acknowledgment can arrive independently. Acknowledgment before acceptance remains valid; duplicate acceptance cannot manufacture a new fact. Handshakes, approval replies, queued bytes, preview and provider completion cannot establish these delivery states.

Each recipient prefix advances only through contiguous proved entries. A receipt for entry 5 cannot skip an unresolved entry 4. Individual later receipts remain durable and fill the prefix once the gap closes. Receipt scans are bounded; pending continuation remains explicit. Routing a new update never resets delivery. Historical facts preserve their original scope and do not reactivate a writer, approval or send permit.

The existing inbox `pendingCount` is the backlog beyond the contiguous Included prefix. Later entries in that backlog may already have out-of-order receipts; it is not an exact count of unseen updates. The UI explains this distinction, allows receipt progress without a new routing revision and rejects stale or regressing responses for the same recipient generation.

## Verification

Focused tests cover source/roster binding, queue-without-delivery, immutable post-seal retries, partial ingestion, fair selection, independent acknowledgment/acceptance, out-of-order receipt gaps, concurrent reconciliation, corrupt proofs and repeated restart. The production worker fixture captures the actual child input, checks it against the sealed package and frame hash, verifies inbox receipt prefixes and proves restart does not replay the turn. A replaced shared snapshot is rejected before native setup.

The [implementation status](../Progress.md#current-completion-baseline) records assembled check results and remaining native gates. These fixtures do not establish a live supervisor, simultaneous real workers, effective runtime containment or model understanding.
