# Claude control-response replay correction

The installed f77d748 journey on 2026-10-04 failed with `Claude replied to an unknown host request`. The original installed attempt remains a failure; the old journal did not preserve the failing raw envelope, so attribution to replay is **likely**, pending a repaired installed run.

Read-only inspection of the local official Claude Code 2.1.283 executable identified a reproducible protocol mismatch. Binary SHA-256: `d8cb1e5c79684cc12a8bfc813e3a2073406921b6245744b3009be3ab5651d21e`. No runtime or account probe was launched for this investigation, and no credential/configuration files were read.

Its structured input handler returns a successfully processed host `control_response` when `replayUserMessages` is enabled (embedded source around byte 198333589). The print loop then sends that same response back to output (around byte 199185925). CodeSwitchOS enables `--replay-user-messages` to acknowledge user input, but previously recognized only replies to its initialize/interrupt requests. A valid MCP or permission-response replay was therefore rejected as an unknown request, including MCP initialization before any model input.

The correction retains at most 512 response identities with content digests per transport turn, only after the entire outbound frame was written. An exact echoed response is accepted as a replay without granting permission, replaying a native action, resolving a tool, or confirming an effect. Unsent, unknown and changed responses remain errors. Initialize and interrupt replies additionally require a fully written outstanding host request and a single success. No raw response payload or account data is added to errors.

Existing subprocess fixtures for MCP, approval, decline, questions and resume now echo the actual host response envelopes. Two focused correlation tests cover unknown/unsent/changed responses, repeated exact echoes, and premature/rejected/repeated initialization and interruption replies. Rustfmt and diff checks passed when authored. Native tests and repaired installed acceptance are still pending; this is not a runtime qualification or release receipt.
