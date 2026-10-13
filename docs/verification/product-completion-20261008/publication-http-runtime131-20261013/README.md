# Publication HTTP fixture runtime custody

Native131's two local HTTP failures occurred when the server awaited original client EOF after the current-thread Tokio runtime stopped. The main thread synchronously joined the server while reqwest connection cleanup could no longer be polled.

The test now retains and awaits the actual server thread through spawn_blocking inside the same original runtime. It does not create another request, client attempt, server, or connection. The server retains its original absolute three-second deadline, complete request framing and positive EOF assertions. The exact successful response status/body and one-connection assertions are unchanged; negative responses retain their existing explicit reset allowance. No production transport code changes.

Validation: rustfmt and root-based apply check passed. Native tests are not run in this specialist checkout. Original native128/native126 and native131 evidence remains preserved separately.
