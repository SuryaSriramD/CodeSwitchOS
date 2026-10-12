# External connection native source contract

Current source contract, amended 12 October 2026. Native credential setup and separate local project consent now have retained desktop callers. External transport activation remains after qualified local core beta. These connections are separate from inference-provider accounts. No production beta/transport issuer or remote dispatch is introduced by the local setup/consent implementation. Exact candidate validation and installed results remain separate evidence.

## Central reservations (root-approved)

Existing Store schema9 remains unchanged. No new event/index/schema version is reserved. Four exact primary projection families:

- `external.connection.v1.<connectionUUID>` — application ownership, opaque credential reference and exact native account/configuration generations.
- `project.external.grant.v1.<projectUUID>.<connectionUUID>` — project ownership, exact repository and native working-copy binding, native effect classes and tool allowlist.
- `external.catalog.v1.<connectionUUID>.<catalogSHA256>` — application ownership, immutable catalog digest binds the complete account binding AND sorted bounded remote tool declarations. Remote annotations supply no effect or approval authority.
- `project.external.action.v1.<projectUUID>.<actionUUID>` — project ownership, fixed original scope/account/grant/catalog/tool/run/Core/lifecycle/argument identity and at most three immutable stages.

Root-approved fixed command families:

- `external-connection:v1:<nativeSetupUUID>:record:<revision>`
- `external-grant:v1:<nativeApprovalUUID>:record:<revision>`
- `external-catalog:v1:<connectionUUID>:<catalogSHA256>:record:1`
- `external-action:v1:<actionUUID>:stage:<1|2|3>`

The native setup and approval command identities are globally keyed original requests. Their immutable records bind connection/project/copy scope. This amendment supersedes the undelivered scoped grant spelling in the retained integration90 draft; no old delivered grant records use that spelling. Local consent freezes the native read-policy digest and selected read rights. A remote catalog remains an independently captured dispatch binding, never caller input or an implication of consent.

The action command excludes project/connection/tool from its lookup identity deliberately. Stage1 is consulted globally before scoped-head absence, and the envelope request UUID is exactly that action UUID. Foreign scope is conflict, never a second attempt. Missing original with surviving protected Q/private footprint cannot yield a new successful commit. No ordinary-chat request index is assumed active for external actions.

The journal authenticates the exact primary original, declared ownership, original saved guard recipe, mandatory post-anchor P/Q/private footprint and exact current head. An original attempt is spent before commit. Only the real nonduplicate acknowledged commit is `Written`; duplicates and lost-ACK inspection are historical `Recovered` reads. A terminal result or an absent row is never transport authority. New native IDs must be allocated once by retained admission before durable intent; IPC cannot mint them.

## Compatibility and ownership

All records use format1 within schema9. Existing schema9 binaries do not gain external-service semantics; unmatched authentic new records remain recovery/census blockers, not assumed absence. No migration retroactively grants live authority. Restored records, serialized handles and historical credentials cannot reconstruct the original native service/account session.

Project grants/actions are included in that project's ownership inventory. Connection/catalog records are application/shared records: project deletion cannot delete a shared connection or imply a remote service deletion. Remote response/arguments remain private encrypted native content, not automatic DTO/log/export payload. No cleanup-owned external path or remote object is declared. This slice issues no events; bounded terminal discovery must use an explicitly authenticated original-key paging seam, not guessed global absence.

## Required transport baseline (activation still gated)

Pinned rmcp3.5.0 uses private typed Extensions before Peer queue admission. rmcp adds protocol/client/progress metadata before its transport send; native name/arguments are pinned before Peer, then ALL serialized bytes and generated request ID are frozen before the HTTP worker queue. The custom HTTP dequeue spends that same token once before current native policy and durable DispatchClaimed. No raw high-level call_tool helper, automatic input-required round, session reinitialization, SSE reconnect, HTTP retry or redirected authenticated request is allowed.

The raw HTTP parser bounds JSON at1MiB, SSE event at1MiB, aggregate stream4MiB,1024events,60s before allocating parser input. Catalog remains separately bounded512KiB/128tools, depth64 and16384nodes before description/schema ingestion into durable native values. These are charged input/output limits, not a total serde or TLS heap qualification.

The linearization point is authenticated native handoff of an already constructed request to the HTTP driver. It is not an independent callback before every kernel first byte. Stop/revocation after handoff retains uncertainty. Session and event IDs remain private original protocol observations; no Last-Event-ID/session record can recreate or retry tools/call.

SDK/service/transport tasks run only on a retained dedicated native current-thread runtime with a fixed NoSubscriber default, including runtime-created blocking workers. User log environment cannot override that scope. The enclosing retained owner must not return SDK objects or log remote payload/errors outside the boundary. Own diagnostics contain only typed finite metadata.

## Local request custody and remaining activation work

Local consent preview, approval and original-record inspection execute on named retained native workers. Actual stage handles are stored before start release. Status/Stop do not wait for runtime, Store, repository or unfinished threads; status consumes only finished original handles and publishes their metadata after join. Preview and approval each have one stage attempt. A subsequent explicit read-only inspection may allocate a fresh native poll identity after the prior poll joined; this never retries approval. Exact final approval holds runtime → local owner → Store → nonblocking activity with all original source/lease/lifecycle/policy checks. Joined local metadata does not release native resource fences or grant execution authority.

### Still incomplete before activation

The broker source now includes retained native submit/status/cancel handles, a dedicated SDK worker with a stored-before-release thread handle, original action stages and paged original reads, full catalog receipts, private Extensions through the actual Peer, fixed serialized bytes through dequeue, real live consent/vault custody, held-Store revalidation and dispatch recording, fixed HTTPS handoff, and joined HTTP-task result publication. These source paths are not yet compiled or qualified. Remaining actual joins include the genuine native beta/transport activation issuer, executable SDK/MSRV qualification, restored-history desktop inspection, product callers and installed network/cancellation journeys. The desktop native IPC and NativeActivity adapter now exist in source; their queued handoff holds exact runtime, setup/grant/broker resources and application leases around the fixed Store-held submission. There is no production issuer for ExternalTransportActivation; metadata, serialized history and a caller boolean cannot create it. Remote writes additionally require a distinct exact native publication approval; a tool grant alone is insufficient. No placeholder accepting bool or reconstructed DTO is allowed.

16live/8outstanding are active-resource bounds only. Durable terminal receipts must remain paged and readable without a session-lifetime cap. Failed/unknown joins remain charged. No transport response or callback return proves remote settlement or global all-writer quiescence.

## Broker source increment (unqualified)

The pinned SDK is used through a custom `Transport`, not its default HTTP worker. Only one initialize, one initialized notification, one full unpaginated catalog capture, and privately bound native read calls are accepted. SDK-generated IDs and metadata are frozen before the bounded HTTP queue. Input-required/task continuations, GET, DELETE, reconnect, retries, remote header/routing annotations and redirects are absent. A catalog-change notification stops the session; there is no silent rebind. A new qualified linked session segment still needs a dedicated native transition.

Each tool action has immutable Prepared → DispatchClaimed → terminal records. A rejection before handoff uses the explicit RejectedBeforeDispatch stage, never a transmission claim. Missing/corrupt P/Q/private commit evidence prevents recovery or dispatch. The active owner retains eight unresolved actions; terminal history uses bounded immutable-key paging and has no session-lifetime count cap. Remote bodies are limited before JSON/SDK parsing; retained per-action result content is bounded at 256 KiB. A truncated, unsupported or oversized result remains uncertain and does not repeat the action.

`retain` consumes the live acknowledged grant and moves the actual native vault owner from its original setup only once. It returns a named native worker with an unreleased start latch and actual thread handle. The desktop driver puts that owner under existing NativeActivity before release and retains failed/unknown joins. The opaque qualification input still has no production issuer: fixture mechanics and completed local consent do not establish local-beta or transport acceptance.

### Native execution handoff correction

Creating a reqwest future or spawning an async block is not the dispatch gate. The desktop custody adapter receives a non-clone opaque `NativeBrokerDispatch`; it holds runtime, prepares the actual Store/vault-guarded fixed submission, obtains `activity.try_lock`, verifies the exact original setup/grant/broker resource entries and leases, and calls `handoff`. Handoff checks the same native source and cancellation again and synchronously polls the exact single exchange future once under these guards. That same already-started future is retained in the HTTP child and never recreated. This is native execution/dequeue fencing, not a claim of interception before every kernel byte.

Setup Stop and grant Stop are linked to the same broker cancellation control, including an in-flight original. Revocation wakes and drops that original exchange; its outcome remains uncertain and cannot be retried. The response stream is consumed through bounded EOF, so a co-batched or later catalog-change notification, duplicate terminal, unsupported request or truncated tail cannot be discarded behind a successful result. The explicit RejectedBeforeDispatch record carries no SDK request ID or wire digest and survives serialization as a non-transmission observation.

The seven desktop broker commands retain native IDs and metadata only. Until a genuine qualification issuer exists, preparation remains `qualificationRequired`; start creates no worker, reads no credential and dispatches no network request. There is no IPC mechanism to fill the private qualification slot. NativeActivity still reports external connections/broker qualification as missing coverage, and a worker callback or joined thread does not release its global resource fences.

### Durable action preparation and exact original submission

`prepare_github_read` freezes the bounded read input and awaits an authenticated stage1 record before returning the native action UUID. Preparation never calls the SDK tools interface. A native Queued observation represents pending preparation, not durable acceptance. The renderer retains this original before calling `submit_github_read`, which accepts only broker and action UUIDs; it cannot accept new arguments or allocate a new action. The native owner spends its one-attempt submission latch before queueing. Repeated submit calls after a lost reply observe that same owner and cannot enqueue a second SDK call. No lock spans either asynchronous IPC await, and Stop stays independently callable.

Losing a preparation reply leaves an inert prepared original available to status/history. Losing a submit reply cannot remint its action. Restored history is readable under a current Core session but has no native `Action` owner or submission latch; an original UUID from history cannot recreate them. Regression coverage exercises exact original resubmission from another thread, lost submission reply, one queued call, duplicate durable dispatch claim refusal, and new-Core history with no restored submission owner.

The opaque qualification token must match the exact native session allocation at both broker retention and each dispatch preparation, in addition to its Core/setup/approval/configuration bindings. The original SDK startup latch shares the broker's negative control: Stop or failed final source validation wakes that same unreleased thread so it can be joined without entering the SDK runtime. A callback error, cancellation request, or join observation still grants no fence release.

### Product controls

Connections now shows retained read sessions beneath explicit project consent, including the unresolved qualification state and independently repeatable negative Stop. Remote reads are unavailable in browser preview. The renderer prepares a bounded issue, pull-request, or qualified-ref file read, retains the acknowledged native UUID, and requires a separate Send prepared read action. Lost replies, remounts, missing list rows, or replaced native adapters cannot automatically retry it. It never sends credentials, tool catalogs, approval booleans, owner/repository routing, or new arguments with submission. These controls expose readiness and original action status. The independent history panel below authenticates persisted results without recreating native execution authority.

### Original read-only history delivery

The fixed history reader accepts only a project-scoped page request or exact original action UUID. Its native prepare handle is retained before a named process-free SQL worker starts. `read_github_history` waits asynchronously for that original worker, with separately callable status and negative Stop. The current Core, project access, lifecycle fence, complete original commit witnesses and bounded page are checked under the actual Store guard; only the original response-slot publication runs inside that guard. Native runtime/resource/lease checks enclose publication. The response omits account-vault metadata and cannot construct a broker, credential, grant or submission owner.

The actual thread is joined before read delivery. Dropped IPC waits leave the handle retained; a later status joins it and discards stale content. A new explicit read-only poll uses a distinct native identity, rather than reviving the old read or action. This closed family cannot reach an SDK or native child process. Its joined resources are retired with a compact recent read observation; an unresolved worker still consumes the eight-owner active bound. History pages and exact action evidence remain durable independently of these transient read owners. This does not settle external broker workers or qualify global capture.

History reader source and publication correction: native preparation now retains the exact service, Core, blob store and application-lock owner before recording the activity. The original read compares those owners again; replacing the runtime contents cannot rebind it. Publication waits for its response slot before acquiring the actual Store guard, and keeps the activity check nonblocking. Status polling therefore cannot permanently discard a valid original read. Dedicated regressions cover replacement between prepare/start, actual response-slot contention and independent Stop while the original waits on Store. These new regressions require the central native run.

Local GitHub history is now connected to the Connections screen independently of a live credential, project consent or broker. `prepare_github_history_read` allocates the exact read owner, `read_github_history` consumes that original once, and `github_history_read_status` / `cancel_github_history_read` observe or stop it. The bounded `get_github_history_reads` metadata list recovers unacknowledged preparation without starting a discovered read. It never returns a credential, grant or SDK handle.

The frontend freezes a scoped page/action selection, retains the native UUID before awaiting its read, fences source replacement and preserves independent Stop across remount. Exact reads validate project/action identity and expose bounded escaped recorded JSON with original catalog/consent provenance. Unknown results remain explicitly unknown. Paging carries the original upper bound; a fresh snapshot is an explicit local read and never resubmits a GitHub action. Frontend active/recent read projections are bounded and disclose omitted rows while native active-read discovery remains available. See `docs/verification/connections-history-ui-20261012/result.json` for the separate 31-test/5-file and typecheck pass; new native reader tests still require central validation.

The initialized-notification ACK also requires actual empty-body EOF. A 202 status with missing Content-Length does not authorize ignoring a chunked body, a hidden catalog notification, or truncation. The response-parser regression uses a local HTTP fixture with empty, nonempty and truncated chunked bodies; it creates no production activation, vault or dispatch owner.

### Retained original negative receipts

Only a retained action journal can append a no-result terminal after consent Stop or connector-policy revocation. It authenticates its complete original action chain, exact immutable account/setup/approval binding, original registration and consent commit footprints, and current Core. It also binds the unchanged active project lifecycle generation and both current write guards in the same held Store transaction. Deletion, a reopened lifecycle generation, Core replacement, a different original source, or missing protected provenance blocks the append without creating a new stage. This negative path returns no credential, SDK owner, permission or native resource settlement.

The original dispatch claim determines the recorded outcome: an unclaimed request may be StoppedBeforeDispatch or FailedBeforeDispatch; any claimed request remains Uncertain. No result content or caller-selected successful outcome can enter this path. A completed response still needs full current positive admission; if revocation prevents that admission, only the guarded no-result receipt may be retained. SDK shutdown processes unfinished originals only after the actual service/HTTP driver join, preserving native activity fences and occupied replay identities. New regressions cover revocation before/after claim, original driver publication, wrong source, changed Core/lifecycle/deletion, missing registration/consent/action footprints, and new-Core history without redispatch. Native validation remains with central integration.
