# Canonical ordinary-chat evidence

The coordinator `chat_evidence` service retains ordinary-chat observations independently of the bounded desktop journal. This is a storage/service increment; desktop emission, archive navigation, full exports, and removal of the old application lifetime caps must be integrated and qualified before those product cards are complete.

## Commit and replay

`append_chat_evidence` takes an original command UUID, expected conversation revision, project/conversation/turn/request identities, explicit provider provenance, and up to 32 observations. Unknown run, native-session, account, runtime, admission, or effective model values remain absent. An input batch is limited to 1 MiB; oversized evidence is rejected rather than silently truncated.

One inventory-aware SQL transaction records a bounded conversation head, the original command response, immutable project-scoped events, search/outbox rows, ownership and raw-blob references. It checks the core authority and shared project lifecycle revisions. A durable response grants no dispatch authority. A lost reply is reconciled using the original command and complete input descriptor; changed input under that command is rejected. Native command-result observations are labeled as provider-protocol observations and do not claim an independently run application check.

`read_chat_evidence` pages immutable append batches through the original command receipts, with a frozen upper conversation revision and at most 16 batches per page. Historical content is independent of the 128-chat/100-turn/256-view-event caps. Those caps remain in the old desktop integration until its archive navigation and dispatch flows are changed.

Raw capture means permitted parsed provider JSON after explicit credential redaction, stored as an authenticated encrypted BlobRef. It does not promise original wire framing, unavailable protocol fields, or provider reasoning. Redaction is marked; omitted and unavailable raw evidence carry reasons. `read_chat_raw_evidence` requires an original conversation/command/event reference and rechecks project scope and lifecycle before reading the blob. Pattern-based redaction is not a complete secret detector. A failed SQL commit can leave an unreferenced encrypted blob; physical reachability cleanup is separate lifecycle work.

## Legacy backfill

`initialize_chat_evidence_backfill` durably freezes the current journal's immutable command-revision watermark, including an empty source. `backfill_chat_evidence_step` initializes if necessary, then visits at most 32 historical entries per call. The current head must match its retained original command response; unsupported or inconsistent source shapes stop conversion without changing the original journal.

The cursor records the original command, revision, snapshot digest and conversation/turn/entry position. Each new canonical event and its advanced cursor commit atomically. Deterministic identities coalesce repeated snapshots while retaining changed message text. Restart resumes from committed progress; no provider process is launched or resumed.

Recovered entries use `HistoricalSnapshot`, with original source command/revision/digests and legacy event sequence where present. A command-looking string is not converted into a native check result. Raw protocol and earlier truncated text are marked unavailable; no missing bytes or original timestamps are invented. Later conversation-level native sessions are not retrospectively attributed to earlier turns. Empty imported-history conversations and other journal collections remain in their original records and are explicitly outside this ordinary-turn conversion.

Begin the first backfill after startup journal recovery/migration saves and before new turn dispatch. New journal writes beyond the frozen watermark must already emit canonical evidence. Live emission and backfill share conversation revisions: on a stale revision, reconcile the original local evidence command before refreshing and retrying persistence; never repeat provider inference to repair local history.

## Deletion boundary

Both live evidence and backfill use `project.lifecycle.v1.{project_id}` with schema version, project identity, generation, and active/deleting/deleted state. Missing legacy state is active generation zero. Malformed or mismatched records fail closed. Writes bind the lifecycle projection revision in the same transaction, and reads/raw exact reads recheck it. Historical receipt metadata never reactivates a writer. Completing project-wide erasure, shared legacy receipt redaction, restored deletion propagation, and physical cleanup remains the shared lifecycle implementation's responsibility.

Completed deletion is authenticated through the typed lifecycle snapshot. Backfill commits a metadata-only `projectHistoryOmitted` event and its advanced cursor against that exact lifecycle revision, without copying historical text or raw data. This application-owned maintenance audit records the deleted project, generation and original source position so another project in the same snapshot can continue. Pending deletion pauses; malformed identity or lifecycle state still fails closed. Integration with redacted legacy command envelopes must retain authenticated source/owner locators and let these deletion omissions progress without interpreting tombstones as historical text.
