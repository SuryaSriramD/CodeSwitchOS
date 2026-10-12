# Proposed narrow DNS integration boundaries

Status: design for review only. No changes below are applied. The rejected broad wiring operation remains rejected and unexecuted. Production registration is conditional on central native qualification of 86b58dd3 + 2717ecde + 0b360a1c and explicit review of the individual patches. These tests establish local custody/decoding, not beta or transport qualification.

## Existing sources

- `external_connections_dns.rs`: private original resolver, measured helper, source/session binding, one-use launch, strict terminal/reply decoding and negative cleanup. It is currently registered only under cfg(test).
- `external_connections_broker.rs`: native allocation UUID, one original release latch, independent SessionControl Stop, retained SDK thread and real join owner. ExternalTransportActivation has no production issuer.
- `external_connections_mcp_http.rs`: opaque NativeBrokerDispatch, Store-held preparation, actual first poll with current grant/credential/action checks, and retained HTTP task.
- `native_activity_external_broker.rs`: exact Resources/runtime/grant/application leases, activity.try_lock under runtime and Store, retained original starter/SDK handles.

## Proposed patch A: typed local custody handoff

Add one closed native handoff for the resolver; no generic effect callback, renderer argument, credential read, SDK initialization or HTTP construction. Proposed types are `NativeBrokerResolution` and borrowed `NativeBrokerResolutionSubmission`. The request owns only the original session/source, existing independent SessionControl, the measured resolver binding and an Arc retaining the actual Resolver. Only the same native broker allocation can construct it.

The desktop `NativeBrokerCustody` implementation checks the request's original UUID, retains the existing runtime guard, calls the request's fixed prepare operation, then uses activity.try_lock to validate the same original Resources pointer, setup/grant task, generation, service/Core/blob owners and application leases before executing one fixed resolver step. No synchronous status/Stop command launches, polls, waits or joins the resolver.

Lock order: runtime → Store dispatch → resolver slot → activity.try_lock. Resolver code never calls Store or activity. The negative cleanup path takes only the resolver slot and never waits for runtime, Store or activity. The independent Stop path updates SessionControl and wakes the original thread; it must not take the resolver slot or these positive-admission locks.

The fixed preparation checks exact activation/session/source binding and the current protected grant under the held Store guard. Immediately before launch or positive poll it rechecks the independent Stop/deadline flag. The caller retains that guard and exact native source/resource validation through the fixed operation. Any failed check permanently prevents a new launch for that resolver original; it does not turn a missing client into successful cleanup.

Patch A tests must exercise the real runtime/Store/ledger sources: replacement or Stop before launch produces zero child launches, activity contention refuses safely, and Stop returns while positive work is waiting on Store. No accepting qualification token fixture is introduced.

## Proposed patch B: original broker startup custody

Retain the resolver Arc in the NativeBrokerWorker before its original release latch can open. Its binding comes from the exact source, native allocation and measured helper in the eventual genuine transport qualification; an unqualified activation remains unavailable. The helper identity must be retained in that opaque native qualification object, never supplied by IPC, policy metadata or history.

The existing named broker thread advances only this original resolver through the typed custody handoff. It does not allocate another resolver, retry a failed launch, use another DNS label or reconstruct an owner from a saved address. Each step uses the unchanged three-second resolver bound. Provider and SDK work remain unstarted until a valid native terminal produces the source-bound endpoint.

Stop, revocation and any preparation failure route to negative cleanup of the same actual RunnerClient. Cleanup observations remain distinct from a request to cancel or the SDK thread's join. If cleanup is uncertain, the original resolver remains retained in the native worker/join custody and its resource fence remains unresolved even after the SDK thread ends. Moving the actual thread to NativeBrokerJoin must preserve that retained resolver allocation. No handle, deadline, poison or unknown result permits a replacement worker.

Patch B tests cover Stop/source drift after retain but before release, valid bytes followed by cancellation, launch failure with a retained child, delayed original teardown, lost startup reply and repeated status. They assert both actual thread custody and actual resolver terminal separately.

## Proposed patch C: sealed endpoint consumption

Only after A/B are qualified, replace the raw peer component of the currently unissued activation path with the exact private ResolvedEndpoint observation. Keep qualification identity and DNS observation distinct: DNS cannot mint or upgrade beta/transport permission. The HTTP driver consumes the observation once for the same native session, source, selected fixed host and measured helper. No endpoint constructor or raw socket address crosses IPC/history.

The actual HTTP dequeue/first poll retains today's NativeBrokerDispatch checks: exact action/catalog/session, current protected consent/policy/connection generations, vault-bound native credential, exact request body and original durable dispatch claim. Recheck the original endpoint binding at that same boundary. No new DNS fallback, redirect, reconnect, alternate address attempt or replay is added. Revocation after DNS but before HTTP therefore refuses actual outbound execution and retains the original action status.

Patch C tests use deterministic loopback/protocol fixtures only. They must cover wrong same-grant session, replaced helper/source, revocation between DNS and dequeue, lost original response, co-batched catalog changes and zero second dispatch. Actual GitHub/DNS/provider qualification remains a separate explicit installed prerequisite.

## Admission and acceptance limits

No patch introduces a genuine qualification issuer. Until actual beta/runtime/transport evidence exists, `qualification: None` remains the production entrypoint result and no DNS or HTTP starts. Consent setup, historical grants, completed fixtures, source review and authenticated journals cannot fill that slot. The three patches are proposed review units, not approval to apply or run them.
