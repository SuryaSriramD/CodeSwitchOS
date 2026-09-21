# Fixed App Server transcript data

This pure parser accepts a deliberately narrow successful transcript for the fixed sidecar recipe V2. It launches nothing, generates no outbound requests, writes no Store records and creates no execution or qualification authority. All results keep `provenanceUnverified: true` and `executionAvailable: false`.

## Primary retained evidence

The new fixture directory `crates/orchestrator/tests/fixtures/codex-0.153.4-qualification-transcript` pins exact retained local `InitializeResponse.json` and `JSONRPCResponse.json` bytes and their provenance. These came from the previously generated experimental schema directory; no runtime was invoked for this change. The directory's InitializeParams and CommandExecResponse files match the hashes already recorded by the historical permission-profile report. That report did **not** separately hash these two newly pinned schemas, and it did not preserve a raw InitializeResponse transcript. This is retained schema evidence, not a new native observation.

Upstream schemas allow additional properties. This parser deliberately accepts only the fixed fields below. It also rejects notifications that the historical native experiment observed, including configuration warnings. A native session producing those messages will fail this narrower contract; historical success does not imply parser success.

## Contract

`AppServerTranscriptCollector::new(expected_codex_home, &pair)` binds the pair's restricted request and a claimed exact CODEX_HOME string. The home must be an absolute lexical path of 2–4096 UTF-8 bytes, with no empty, dot or parent components, trailing slash, control character or NUL. No filesystem canonicalization or authentication occurs.

The first LF-terminated line is exactly an `id: 1, result` envelope. Its result contains only `codexHome`, `platformFamily`, `platformOs` and `userAgent`. Home must equal the claim, platform values must equal `unix`/`macos`, and the nonempty user agent is bounded to 256 bytes with no control characters. The user agent does not authenticate the actual version or executed image.

The caller must explicitly call `expect_command_response()` after validated initialization and before supplying the next line. This is a phase claim, not proof that `initialized` or a command was written. No response to the initialized notification is accepted. The second line is exactly an `id: 2, result` envelope with `exitCode: 0`, `stdout` and empty `stderr`. Decoded stdout is passed unchanged to the existing restricted canary collector. Its nonce, framing, five cases and exact fields must validate; permission-matrix comparison remains a separate `CanaryPairExpectations::evaluate` step.

The fixed envelope excludes `jsonrpc`, error results, requests, notifications, unexpected fields and duplicate fields. IDs are numeric 1 and 2, as in the recipe/historical harness. Early, swapped, repeated and extra responses reject permanently. Empty input chunks remain harmless; trailing whitespace, CR/CRLF, extra lines and bytes after completion are rejected.

## Bounds and terminal claims

Each line, including LF, is at most 65536 bytes; the exact retained outer transcript is at most 131072 bytes. Caps are checked before appending. Any nonempty outer stderr or first framing/schema/phase failure poisons the collector permanently. These parser bounds are separately recorded and narrower than the recipe's 262144-byte aggregate bound. They do not change its 65536-byte command cap or any runner policy.

`finish(AppServerTerminalClaims)` requires both responses, LF completion, claimed input closure, both outer EOFs, exit zero, no signal, timeout, Stop or truncation. Truncation claims cover both outer and buffered command output. CommandExecResponse reports only exitCode/stdout/stderr; it provides no independent command signal, truncation or pipe-EOF evidence. The embedded canary terminal values remain claims derived from that buffered response and caller completion assertions. The parser cannot authenticate request writes, terminal events, sandboxing, native process origin or physical identity.

The immutable collected wrapper has no deserializer or authority conversion. It retains exact outer received bytes/hash separately from the decoded canary stdout bytes/hash; neither is reserialized before hashing. Both can be borrowed as inert data. Debug output excludes raw transcript, CODEX_HOME and initialization text. Nothing is wired to a renderer or production provider path.

Tests use synthetic in-memory streams only, including chunk boundaries, caps, duplicate/unknown fields, every completion guard, wrong phases/IDs, inner canary rejection and independent outer/inner hashes. No native process, credential, network or Store call is involved.
