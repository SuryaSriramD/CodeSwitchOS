# Live evidence staging after archive cutover

The ordinary-history migration freezes `ordinary-chat.outbox-stage.v1` along with the old conversation journal. New live evidence therefore needs a separate stage segment after activation. The common legacy write fence remains enforced.

`chat_evidence_stage_index.rs` reads the authenticated activation observation and both original stage heads beneath the caller's dispatch guard. Before activation, new stages retain their original v1 namespace and command fingerprints. After activation, new stages use `ordinary-chat.outbox-stage.v2`; the authenticated frozen v1 watermark is their fixed ordering offset. Command IDs, pending delivery records, canonical evidence, retirement receipts and recovery cursor format remain unchanged.

The global stage revision is the original v1 revision or the frozen v1 watermark plus the original v2 revision. Checked arithmetic rejects unsupported ranges. Reads authenticate the exact original command and application ownership before using its revision. A wrong-namespace result is retried only against the single approved live namespace; corruption and missing retained bodies are errors, never unused identities. The command table's global primary key preserves the original one-delivery identity across namespaces.

Recovery selects at most 16 contiguous original stage identities under one read guard, including a page that crosses the segment boundary. It releases that guard before flushing each independently revalidated original, then advances the shared cursor under a new guard. This preserves fixed watermarks, concurrent recovery, late arrivals, deletion handling and original pending delivery recovery without nested dispatch locking or provider inference.

The authenticated stage head is a bounded head proof; it is not a claim of the stronger exhaustive retained-family accounting used for native writer ownership. Gaps inside a requested recovery prefix and missing exact original receipts fail closed.

This source integration alone does not activate any store. Normal startup activation, all live conversation consumers, native owner settlement and the complete producer gate still require integration and qualification. The eight new ordering/corruption fixtures are source tests awaiting the combined native run, alongside the unchanged existing outbox regressions.
