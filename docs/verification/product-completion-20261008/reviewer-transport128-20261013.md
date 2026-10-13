# Reviewer native128 original-input acknowledgment fixture correction

Root source: `1a6cda84`. Source-only patch; no Cargo or native test was run in this checkout.

The native128 `restricted_completion_stop_does_not_discard_partial_or_tool_tail` fixture observed the actual provider completion before the original StartTurn input acknowledgment, then requested completion Stop while the original pending frame remained. `finish_reviewer_output` correctly refused with `BindingMismatch`. The companion successful-output test already waits for both observations.

The correction waits for the same StartTurn `FrameWritten` and provider completion before that fixed cleanup call. A co-batched late-tool fault keeps the existing negative cleanup path and does not require a positive transition from the fenced transport. Subsequent iterations after a known fault only poll the original. The original absolute five-second bound, actual bad-tail observation, actual terminal and unchanged original binding assertions remain. No production code, new input, retry, qualification or settlement authority changes.

Connections peer source review: clear. Rustfmt and scratch `git apply --check`: pass. Native rerun remains assigned to the integration lead.

Patch SHA-256: `4b8395db4a371e6e08640ab09e01e0f4c9150994c3db1ce6eb4c338512454f18`.

Focused selector: `cargo test -p codeswitch-orchestrator --test native_transport reviewer:: --offline --locked -- --test-threads=1 --nocapture` through the existing native harness.
