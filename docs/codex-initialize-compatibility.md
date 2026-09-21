# Product Codex initialization compatibility

## Scope

The trusted shared initialize builder now requests exactly one connection-local notification opt-out: `remoteControl/status/changed`. The client name/title/version and experimentalApi default remain unchanged; named-permission sessions still set experimentalApi to true. No caller can supply a notification list.

Codex 0.153.4's pinned source emits this status after initialize and supports exact opt-out filtering before the targeted send. The ordinary worker setup path otherwise receives it as an unsupported event and rejects initialization or the later consent wait. Suppression avoids that known unwanted startup output without widening any parser or changing the worker's rejection policy.

This change affects newly constructed ordinary initialization frames used by provider sessions, status inspection and managed runtime probes. The status/probe parsers already accepted named-client user-agent strings and discarded bounded non-account notifications. Their account consistency, output bounds, server-request refusal and other handling remain unchanged.

The capability does not disable remote control, establish network containment, verify the runtime's user-agent, qualify a permission profile, or authorize model input. Existing runtime/profile admission and fresh exact turn consent remain required. A notification arriving despite the opt-out still causes the existing strict worker setup/consent-wait rejection.

## Exact identity and persistence

New initialization frames have a new wire digest. Existing session/transport objects retain their original sealed frame bytes; no pending write, old receipt or saved owner is rewritten or replayed. SessionProfile serialization and digests are unchanged. A named profile's experimentalApi flag and permission references are preserved.

The separately frozen qualification recipes, execution-intent builders, histories and original-owner experimental transcript parser are untouched. They require a separately versioned initialization/recipe change before this compatibility result can apply to that path. The standalone V3 research and its evidence also remain separate and immutable; its acceptance is not assumed here.

## Synthetic regressions

The source checkpoint adds six tests, all passing:

- An actual `CodexSession` produces the exact singleton capability, accepts source-shaped `codeswitchos` UA metadata, and retains its original frame digest without acquiring turn authority.
- An actual session continues reporting both the opted-out method and an unknown startup notification as unsupported; neither completes initialization or retains raw host/installation fields.
- Legacy and named session profiles keep their original serialization/digests and experimentalApi flags.
- A temporary synthetic child checks the actual initialize request received through the packaged runner, honors suppression and allows the prepared consent-wait state without model input.
- A coalesced initialize response plus forbidden notification rejects setup before admission/model input, without an initialization resend.
- A fixture barrier sends the notification only after preparation; the same retained owner rejects it while waiting for consent, keeps the exact original turn digest and remains fenced.

The worker tests use the existing synthetic child and mounted backend fixtures. No installed Codex binary, credentials, account/model call, actual APFS operation or native Keychain operation is involved. Production changes are limited to the shared fixed initialize builder; the lifecycle/transport/parser code is unchanged.

Verification passed on the first attempt: all 90 provider tests (51 unit, 11 named-profile and 28 session tests), all 10 admission native-worker tests, strict all-target/all-feature Clippy for providers and orchestrator, and whole-copy formatting. The 100 unique passing tests include all six new regressions. All reviewed Rust bytes remained unchanged through verification; only this verification paragraph was added afterward.

## Source evidence

Pinned official commit: `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`. Relevant implementation: `app-server/src/request_processors/initialize_processor.rs` stores the opt-out set; `app-server/src/lib.rs` copies it before startup notification emission; `app-server/src/transport.rs` applies exact method filtering. `app-server-protocol/src/protocol/common.rs:1909` declares the remote status notification without an experimental annotation.

The read-only product trace and exact inspected source hashes are retained in `/tmp/codeswitchos-production-codex-initialize-review-20260917.{md,json}`. Synthetic tests remain necessary to validate this product adaptation; no research result substitutes for those checks or production admission.
