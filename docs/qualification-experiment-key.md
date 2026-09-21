# Fresh experiment key enrollment

`codeswitch_storage::experiment_key` supplies an add-only Keychain boundary and an opaque retained asynchronous owner. It does not authenticate a reservation, commit an experiment journal record, qualify a runtime, create a volume, or grant execution. The calling experiment owner must already hold its authenticated `AllocationStarted` record, unique reservation and process-lifetime app lock before invoking `begin_fresh`.

## Exact address and native policy

`ExperimentKeyBinding::new` accepts only distinct nonnil experiment/volume UUIDs and a 64-character lowercase reservation SHA-256 digest. It is a bounded address, not authority. Service and account are fixed:

- Service: `dev.codeswitchos.desktop.qualification-experiment-volume`.
- Account: `experiment-volume-v1:{experimentId}:{volumeId}` using canonical UUID formatting.

The native worker obtains its own signed `com.apple.application-identifier`, requires the fixed desktop bundle suffix with a ten-character uppercase alphanumeric App ID prefix, and explicitly uses that exact group. It never defaults to a potentially shared first access group. Security.framework independently enforces access-group entitlement authorization. Missing/malformed identity or denied entitlement fails closed.

The query requires the data-protection Keychain, disables synchronization, uses `WhenUnlockedThisDeviceOnly`, and passes a newly created `LAContext` with `interactionNotAllowed = true`. There is no legacy Keychain fallback, authentication attempt, provider credential lookup, shell command or renderer-facing API. The existing `storage::app_key` behavior is unchanged.

Enrollment invokes `SecItemAdd` exactly once. Duplicate items report `Collision`; no existing key is retrieved, updated, deleted or replaced. In particular, the `security-framework` convenience setter is unsuitable because it falls back to `SecItemUpdate` after a duplicate. This component exposes neither a lookup-for-key nor a retry API.

## Retained completion and Stop

`ExperimentKeyEnrollment::begin_fresh(binding, timeout, keepalive)` creates at most one worker for that owner; the positive enrollment budget is capped at 30 seconds. The caller-supplied opaque `Send + 'static` keepalive must hold the actual app-lock guard. The worker retains it until completion even when the caller and enrollment owner are dropped; storage cannot authenticate what the keepalive represents. `poll()` inspects bounded in-memory facts only. It reports original binding, possible native call entry, worker completion, returned native outcome, abandonment and one-time key consumption separately.

The native call is synchronous and may outlive its caller's budget. Stop/deadline/Drop permanently disarms consumption and never claims to cancel the OS transaction. `abandon(Stopped)` is the adapter's bridge from its original `VolumeCancellation`; a bounded caller wait may poll and return once its budget ends. Drop does not wait for the native thread. The worker's own shared state and input remain retained until it completes, and any late Added outcome remains visible as an abandoned native observation. A stopped or expired owner cannot consume that key or automatically continue to APFS.

`Added` means only that the original `SecItemAdd` returned success. It is not an authenticated durable journal acknowledgment. The caller still needs its original current authority and durable journal admission covering each later effect. A fixed key-and-create sequence can share the already acknowledged `AllocationStarted` admission; the key result itself adds no authority. `take_key_once()` hands out the generated key once only while the original result is Added, unexpired and un-abandoned. The enrollment deadline ends at that handoff; subsequent native volume operations need their own operation budgets and current Stop/authority checks. Stop cannot retroactively undo a completed handoff or native effect.

The owner and `FreshExperimentKey` have no Clone, Debug, serialization or restart/recovery constructor. The key supports a trusted-Rust borrowing closure and has no direct owned-byte extraction method; trusted Rust can still copy a borrowed array. The caller must retain the owner after persistence failures; saved status or a key digest cannot reconstruct it. An abandoned/failed attempt leaves the original experiment reservation quarantined. This module performs no cleanup or reservation release. Unclassified errors returned after `SecItemAdd` are `Unknown`, since a reply failure can follow an insertion; explicit collision/interaction/signing errors remain separate observations.

## Memory

The worker fills a fresh `Arc<Zeroizing<[u8; 32]>>`. `CFData::from_arc` references that allocation without another application-owned data buffer. A blocked native call must retain its input; disarming cannot overwrite bytes still in use by Security.framework. On failure or abandonment, the last application-owned reference is released and zeroized after the native call returns. A consumed key zeroizes when its original owner is dropped. Security.framework internal copies are outside this guarantee. Neither key bytes nor raw OS error text is serialized or logged by this module.

The authentication context remains an Objective-C `Retained<AnyObject>` owned by the native worker. It is never cast into Rust's generic `CFType` wrapper. The native dictionary uses the documented `CFDictionary`/`NSDictionary` and `CFString`/`NSString` bridges, then Foundation's `setObject:forKey:` retains the context normally. The dictionary and original context both outlive the synchronous call; the worker has an autorelease pool. A synthetic NSObject test exercises dictionary retention and release without creating an authentication context or invoking Keychain. This follows Apple's [toll-free bridging contract](https://developer.apple.com/library/archive/documentation/CoreFoundation/Conceptual/CFDesignConcepts/Articles/tollFreeBridgedTypes.html).

## Verification and current limits

Tests inject a private native boundary compiled only for the test harness; production constructors accept no backend. They cover exact namespace/group rules, budget bounds, one-time handoff, duplicates and rejected calls, Stop before/during add, expiry before/during/after completion, late success, owner Drop, native panic, poisoned state, and exact native dictionary construction without invoking Keychain or authentication.

Validation passed: all 18 new synthetic key tests; the storage library regression suite (69 passed, 2 fixture-entry tests intentionally ignored); strict storage all-target/all-feature Clippy; and workspace formatting. Actual Keychain acceptance/signing and locked/unlocked-device behavior remain unverified. The current desktop bundle uses ad-hoc signing; this component intentionally reports unavailable when app-private data-protection access is not authorized. No Keychain operations are part of the synthetic tests.

Primary references: Apple's [SecItemAdd documentation](https://developer.apple.com/documentation/security/secitemadd(_:_:)) documents the blocking call; [data-protection Keychain](https://developer.apple.com/documentation/security/ksecusedataprotectionkeychain), [noninteractive authentication context](https://developer.apple.com/documentation/localauthentication/lacontext/interactionnotallowed), and [access groups](https://developer.apple.com/documentation/security/sharing-access-to-keychain-items-among-a-collection-of-apps) define the fixed native policy.
