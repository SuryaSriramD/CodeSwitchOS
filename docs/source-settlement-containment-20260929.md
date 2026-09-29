# Source settlement and native containment — 29 September 2026

This is a design note, not an implemented containment capability. The verifier credential/TLS sandbox change remains subject to its separate approval; this investigation neither changes nor bypasses it.

## Current evidence boundary

`NativeRunner` reserves its unreaped leader identity, kills its process group and drains output. That correctly cleans cooperating descendants. A child can call `setsid`, close stdout/stderr and retain file access after the leader and process group stop. Complete output is therefore not descendant quiescence.

The private watchdog already emits `descendant_quiescence_verified: false`; its client rejects a claimed true value. A direct-chat handoff must preserve the same distinction. Bind settlement to the original run/copy/account/runtime/boot and retain the original reservation for unknown outcomes. Terminal labels such as Completed, Failed or Stopped are insufficient. Zero submitted model input also requires either no native launch or independently qualified startup behavior before it can establish no source effects.

The new finite negative-control fixture `runner::tests::complete_stream_and_group_cleanup_do_not_prove_descendant_quiescence` forks an isolated child, calls `setsid`, closes all standard descriptors and exits its leader. After successful group cleanup and stream EOF, the test releases that child to write a temporary marker. It then waits for child exit before deleting the directory. An independent four-second alarm bounds the child; cleanup preserves the directory if exit cannot be observed. It starts no model or network operation. The focused native test passed 1/1 on this macOS 27 host in 0.10 seconds after a 2.52-second build. Command: `CARGO_TARGET_DIR=~/Library/Caches/CodeSwitchOS/cargo-target node scripts/native.mjs cargo test -p codeswitch-providers --lib runner::tests::complete_stream_and_group_cleanup_do_not_prove_descendant_quiescence -- --exact --nocapture --test-threads=1`. This proves the negative control only; it does not qualify containment or descendant quiescence. The new handoff settlement types are not present in this test branch, so integration-level eligibility assertions remain with the handoff owner.

## Native macOS options and limits

Local SDK evidence shows that `NOTE_TRACK`, `NOTE_TRACKERR` and `NOTE_CHILD` have been unsupported since macOS 10.5; `NOTE_FORK` does not return the child PID through the event. Process polling and ordinary kqueue monitoring cannot manufacture a complete descendant history.

On this macOS 27 host, the SDK declares `es_new_descendants_client` and `es_sync_client`. A per-run helper could subscribe before spawning, retain audit-token process identities, detect all event-sequence gaps, signal exact identities using the audit-token API, and drain barriers until every descendant has exited. Any missing event, helper loss, timeout or changed identity must leave settlement unknown. Crash recovery cannot restore a lost proof from a historical success receipt.

The descendant-scoped ES API requires `com.apple.developer.endpoint-security.client`, although it does not require root or Full Disk Access. The current app has no such entitlement. These macOS 27 declarations are a future feasibility route, not an available macOS 14 beta solution. Older system-wide ES requires a separate entitlement/privilege/TCC design. A VM backend is another separate product and authentication boundary.

## Alternative: provider inference with coordinator-owned tools

A future architecture can keep official provider inference/authentication while removing native editing, Bash, hooks, arbitrary MCP and child-agent tools from its qualified runtime profile. The provider receives bounded evidence and only app-owned structured read/edit/command tools. The Rust coordinator then owns every file operation, exact tool grant, root binding and action receipt.

Edits would use held directory identities, allowlisted paths and conflict-checked writes. A model would never hold a writable workspace descriptor. Each command would run in a newly provisioned disposable root with a separately qualified inherited OS sandbox; only bounded outputs and captured artifacts return. Each invocation rechecks its run/grant generation, so revocation blocks new operations immediately. Importing output into the destination still requires an exact review/check receipt and drift validation.

Revoking a tool grant does not stop an already running process or undo prior writes. Disposable roots alone also do not provide containment: escaped children can still use absolute paths, inherited descriptors, IPC, network or writable caches unless the OS profile forbids them. A command whose descendants cannot be proven stopped keeps its original root quarantined. Do not copy unknown live output as an authoritative snapshot, release the old reservation, or claim that a fresh sibling directory is safe without a proved boundary.

This is substantial scope: replace native provider tool integration, qualify tool-less inference for both official runtimes, build first-party file/command protocol adapters, qualify command confinement and artifact capture, and redesign native-session tool compatibility. It can reduce the trusted writable surface but does not itself solve descendant lifecycle. Keep it as an explicit architectural follow-up; the current core-beta path must expose an honest unavailable containment gate wherever proof is missing.

## Local sources inspected

- `crates/providers/src/runner.rs`: process-group cleanup, anchored leader, capture and stream semantics.
- `crates/runner/src/protocol.rs`, `watchdog.rs` and `client.rs`: cleanup observations and false quiescence fields.
- macOS SDK `sys/event.h`: deprecated descendant tracking and fork event limits.
- macOS SDK `EndpointSecurity/ESClient.h`, `ESMessage.h` and `libproc.h`: macOS 27 descendant clients, queue barriers, gap detection, entitlement requirements and audit-token signal declarations.

No EndpointSecurity client, privilege change, entitlement change, VM or new sandbox exception was created or tested by this note.
