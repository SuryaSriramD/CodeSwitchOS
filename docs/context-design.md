# Bounded context compiler and preview

The Rust context compiler produces a deterministic provider-input document plus a local manifest. It performs no inference, filesystem mutation, context delivery, or acknowledgment. The desktop Context view previews this output for the existing simulation team; real-provider delivery remains an integration task.

## Inputs and provenance

`ContextInput` is assembled by trusted Rust retrieval code. It does not implement `Deserialize`; the renderer sends only recipient, expected project revision, byte limit and optional event exclusions. Compilation rejects cross-project evidence, unselected conversations, unauthorized event IDs, duplicate IDs, future source revisions/watermarks and simulation evidence in a live binding.

Required content includes the objective, scope, policy/denials, immutable skill/artifact pins, assignments with dependencies and acceptance checks, run/authority bindings, and compact roster. Roster descriptions remain declared work; evidence retains its declared/observed/validated kind. Provider-specific observation coverage stays explicit.

New simulation events persist their original team ID, synthetic conversation ID and committing project revision. A new team cannot relabel earlier conversations as its own. Older stored events lacking those fields remain readable in project history but are omitted from context until a supported provenance-preserving import exists. The simulation preview uses only the current team's authorized evidence; multi-conversation selection remains future workspace work.

Critical dependency events are marked at their source. The simulation marks the changed contract, stale dependency, and later consumption receipt required, retaining the transition evidence along with current roster state. The production [first-use dependency path](artifact-consumption.md) binds an explicitly selected producer artifact/version and a completed physical consumption receipt into required worker `artifactPins`. Worker setup and admission reject missing or stale consumption proof. A published reference or compiled context alone still does not make code available in the recipient workspace. Mid-work dependency events, actual context refresh/delivery and safe updated materialization remain separate work.

## Bounds and exclusions

The compiler enforces the serialized UTF-8 byte length of the exact provider-input string, including JSON escaping, required metadata and evidence wrappers. It selects required evidence first, then explicit relevance and recent evidence, with stable ID ordering for ties. It reports omitted event IDs and whether exclusion or the byte budget caused omission. Omitted text is absent from both the provider document and omission manifest.

If required policy, roster or dependency evidence cannot fit, compilation fails. It never truncates those requirements to make a package appear valid. User exclusions cannot remove critical evidence. Known secret patterns are redacted from content before provider-bound serialization; sensitive identity fields are rejected rather than silently rewritten. This is the existing known-pattern screen, not a universal secret detector.

Limits currently include 10,000 candidate evidence items, 32 MiB candidate evidence input, 64 roster entries and a 2 MiB maximum provider-input package. The UI offers 8–64 KiB previews. The omission manifest is local metadata and is not included verbatim in the provider document. Provider token counts remain unknown until an exact destination tokenizer/budget is integrated; byte limits are not advertised as token or spending limits.

The package hash binds the exact provider-input bytes, local omission decisions and selected limit. Changing a binding, evidence value or exclusion changes package identity. It is not a signature or an execution permit; authenticated storage protects persisted manifests when the dispatch path is added.

## Delivery and desktop behavior

Every compiled preview returns `deliveryStatus: notDelivered`. Its source evidence watermark is not a recipient's received cursor. Preview does not modify events, outbox, agent state, permissions or spending authority. The existing simulation delivery receipts remain separate.

Native IPC: `preview_context({ request })`. The broker reads one committed project snapshot and rejects a stale expected revision. The UI selects an agent, exposes optional exclusions, preserves required evidence and shows the exact compiled string, included/omitted counts and package identity. It invalidates stale results when scope or inputs change. The browser fixture deliberately does not replace the native compiler; compilation is unavailable in browser preview.

Before live dispatch, persist the immutable startup package/manifest and exact selected evidence, bind it to the admitted run, and record later authorized inputs separately. Advance delivery state only from actual adapter inclusion/acceptance evidence; record acknowledgment only where supported and observed. Remaining work includes persisted context preferences/export, selected-conversation retrieval, token-aware allocation, mid-work dependency context refresh and safe updated materialization, durable delivery and live-provider verification.

## Checks

Rust tests cover deterministic selection/hashes, byte bounds including Unicode, explicit omissions, required-input rejection, redaction, scope/revision/provenance errors, exact source preservation across team changes, and side-effect-free preview. Frontend tests cover request binding, exclusions, stale/mismatched responses, required evidence and native/browser separation. The packaged native preview was verified with required evidence and an optional exclusion, without advancing delivery. Live provider delivery remains unqualified; [durable context delivery](context-delivery-design.md) now supplies the persistence and observation service.


## Explicit planning phase

Schema version 2 adds a phase binding. `draftPlanning` includes the exact draft revision, selected project evidence, account and policy, with no fabricated approved plan, assignment or writable workspace. `approvedExecution` requires the approved plan; worker context also requires its assignment, immediate parent and workspace bindings. Supervisor execution cannot claim worker workspace authority. The simulation preview has an explicit `simulation` phase. Historical records lacking a phase deserialize as `legacy` for reading and cannot be recompiled as current execution input.

Phase changes affect the exact serialized content and package hash. Required dependency receipts lacking source provenance fail preview visibly while preserving their history. The compiler remains an input validator, not proof that an account, plan or spend policy is currently eligible; the admission service must validate those records at dispatch.
