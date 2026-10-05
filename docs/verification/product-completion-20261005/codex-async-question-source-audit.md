# Codex asynchronous questions: source and installed evidence audit

Date: 5 October 2026. Read-only audit of CodeSwitchOS candidate `4835321` and the pinned Codex CLI/App Server `0.153.4`. No implementation, build, native test, inference, account inspection, or credential read was performed. The export was inspected with `tarfile.extractfile` for selected regular members; nothing was extracted to disk.

## Finding

The installed runtime emitted a structured asynchronous question. CodeSwitchOS retained the raw observation but projected only its fallback text, losing interactive controls. This is an observed client integration defect, not merely a provider's prose claim or lack of runtime capability.

Source provenance: official OpenAI Codex commit `3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`, the release source pinned by the existing Stop audit. This audit could not locate a retained upstream checkout and read the exact commit's public files. Matching a runtime version to that release does not establish reproducible binary/source identity.

## Exact installed evidence

Archive: `/private/tmp/codeswitch-export-ui-20261005/codex-4835321-attempt1.codeswitch-history.tar`. The integration lead independently verifies the archive and export manifests.

| Member | Bytes | SHA-256 | Observation |
| --- | ---: | --- | --- |
| `raw-0000000000000029-01.json` | 557 | `76c5f44a4276af3870d8c3fabc25e0eb48a24bf0a278c2e2829eb2bb705ea607` | Original `item/completed` asynchronous question |
| `raw-0000000000000036-01.json` | 18944 | `20d98572d82518f3434cf89c9ab014dadc2cf01e5e4bcc22690c4ccb5f419cb3` | Later startup/resume response, RPC ID 3, containing the same question |
| `raw-0000000000000053-02.json` | 27567 | `938e3947224951b20af8cb4f839d79aed55f26ff9aed826d54808143bd8aa9c5` | A further startup/resume response, RPC ID 3, containing the same question |

Original identities:

- Native thread: `01a10cbe-a040-7800-9499-f62c5f98b845`
- Native turn: `01a10cc0-c511-7091-bce4-539aa1e5e734`
- Native item/tool call: `call_y0XjD7FYTohUlIlrkqRxBHh1`
- `completedAtMs`: `1791215335219`; outer `emittedAtMs`: `1791215335221`
- Item type `agentMessage`, delivery `async`, phase `final_answer`.
- Ordered questions: one title, ``How do you assess the one-line arithmetic fix (`return a + b`)?``, with options `Reviewed` and `Needs changes`.

The two later responses retain this same item under the same completed original turn. This proves metadata survival in those observed resumes; it does not prove answer delivery, answer deduplication, or every restart case.

The preceding prose claim in `raw-0000000000000028-06.json` and later display claim in `raw-0000000000000033-05.json` both have null question metadata. Those prose claims are not the evidence qualifying invocation.

## Upstream response contract

1. [Pinned asynchronous handler](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/core/src/tools/handlers/request_user_input_async.rs#L61): the tool returns immediately; a human reply arrives later as a user message. Lines 117–132 emit an AgentMessage with its ID copied from the tool call, `delivery: Async`, and the typed questions, then return `accepted: true` to the model. There is no pending RPC for the answer. Options are suggestions, free text is always allowed, and a preselected suggestion is not automatically submitted. `final_answer` here does not prove the surrounding turn has ended.
2. [Pinned App Server contract](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server/README.md#L1682): asynchronous question replies are ordinary user messages. The fallback text remains readable. The same document's turn APIs support ordinary user input in `turn/start` and exact-active-turn input in `turn/steer`; `thread/resume` restores a saved thread. `clientUserMessageId` is echoed as `userMessage.clientId`; this is correlation evidence, not a documented exactly-once guarantee. Its `toolOutput` example describes standalone tool-authority content, not a human answer to this question.
3. [Pinned turn processor](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server/src/request_processors/turn_processor.rs#L539): `toolOutput` constructs an unpaired FunctionCallOutput; normal input constructs UserInput with the client message identity. `turn/start` uses start-or-steer behavior. Lines 941–1067 handle `turn/steer`, require a nonempty expected turn ID, and propagate no-active-turn/mismatch refusals. No async-question-specific response envelope is required or established here.
4. [Pinned protocol item conversion](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/app-server-protocol/src/protocol/v2/item.rs#L239) preserves delivery and questions when translating the native item. [Core question type](https://github.com/openai/codex/blob/3d2ee51ca2d5db578f328aa75e20aa22c0197c9a/codex-rs/protocol/src/items.rs#L129) has title and optional ordered string options; it has no individual question ID.

The retained runtime-generated schema independently agrees: `/private/tmp/codeswitch-stop-audit-schema-20261005/ServerNotification.json`, lines 151, 525 and 4517. SHA-256: `1a59e2cecb8e7930c4358f7a92245d9d52c96adb0e02b210fc39772ed10610fc`.

## Current client integration points

- `apps/desktop/src-tauri/src/direct_chat_codex_stream.rs:76` retains the original raw frame before its normalized effects. Lines 490–503 project an AgentMessage to ID/text only. This is the immediate loss.
- `apps/desktop/src-tauri/src/direct_chat.rs:1489` updates message events by original item ID. Typed asynchronous metadata should be persisted with that original message identity and its enclosing app turn, separately from live `PendingRequest` records.
- `direct_chat.rs:1335` expires live requests at turn completion; `:1806` requires an active original turn for a wire reply. Neither rule should be weakened for asynchronous messages.
- `apps/desktop/src/DirectConversation.tsx:52` renders transcript messages and live request cards separately. Add a distinct asynchronous-question presentation; do not pass it to `owner.reply`.
- `apps/desktop/src/direct-chat-owner.ts:27` owns drafts per API/project/conversation and already retains lost-send uncertainty. `:112` sends ordinary user input with a frozen command ID and settings; preserve this path.
- `DirectConversation.tsx:148` disables Send while running, uncertain, or blocked. The minimal repair can retain this restriction instead of adding active-turn steering.

## Proposed minimal design (not implemented)

The lead owns the final Rust/TypeScript contract. Proposed additive shape on an app turn:

```ts
type DirectAsyncQuestionGroup = {
  schemaVersion: 1;
  provider: "codex";
  nativeThreadId: string;
  nativeTurnId: string;
  itemId: string;
  messageSequence: number;
  contentDigest: string;
  questions: { title: string; options: string[] | null }[];
};
// DirectChatTurn.asyncQuestionGroups?: DirectAsyncQuestionGroup[]
```

The enclosing persisted project/conversation/app-turn provides application ownership. Native account/runtime/working-copy binding remains native-owned. If the existing canonical evidence reference is available, include it rather than inventing a second evidence identity. `contentDigest` covers the ordered validated question payload and original native identities with a versioned encoding. Individual UI question keys are the original item plus ordinal, not title text. Never invent provider question IDs.

On a matching completed item, atomically preserve its typed bounded metadata and message association using existing persistence. Accept identical duplicates; reject or disable conflicting reuse of an original item identity. Validate original native thread/turn, item ID bounds, nonempty trimmed titles/options, counts and aggregate bytes before rendering. Bound the projection without silently turning omitted questions into an answerable partial group. Unknown, malformed, conflicting or incomplete groups keep readable text and a concise unavailable state. Additive defaults must preserve old conversations. Backfill only from authenticated original raw observations; no prose parsing or new provider call.

Render the original question titles, suggested options, and free-text input. A button labelled `Add answer to draft` stages a clearly attributed ordinary message (question title plus selected/free-text answer) into the same conversation's draft. This serialization is an application choice, not a special upstream answer format. Keep unsent existing text; append only after checking the exact current draft revision/text, or ask the user to finish the existing draft. Do not overwrite it. Show `Added to draft`, not `Answered` or `Delivered`.

The local staging operation should capture and recheck project ID, app conversation ID, app turn ID, native thread/turn/item, content digest, API/owner identity, UI selection generation, working-copy generation and expected draft revision. Require the current snapshot to contain the identical original group. Check again after any asynchronous boundary. A stale card from project/copy/conversation switching must not write to the newly selected draft. No staging from missing, conflicting, inactive or uncertain ownership. A new authoritative refresh can restore availability; it cannot itself submit an answer.

Use the existing explicit Send action and ordinary native message admission; no new answer RPC or automatic inference is necessary. In this minimal slice, staged answers wait for the existing Send gates to permit a normal follow-up. Never send `toolOutput`, reuse the original tool call as a JSON-RPC reply ID, restore an old execution grant, or treat a suggested/preselected answer as approval. Selected answers cannot bypass native permission controls.

A restart restores typed questions as historical message content, not pending live provider requests. Revalidate same-conversation ownership before staging a new draft. Do not automatically reconstruct/replay an uncertain previous answer from question history or a missing answer marker. Existing receipt uncertainty stays authoritative. Durable unsent-draft recovery or an `answered` badge would require separately qualified draft/answer provenance; this minimal UI must not claim either from prose or selection alone.

## Focused verification to require later

- Exact installed event fixture renders options and free text; null questions and prose-only lookalikes do not.
- Duplicate identical original item is idempotent; changed questions under the same identity are not silently accepted.
- Completion does not expire a staged historical question; live RPC behavior remains unchanged.
- Add-to-draft performs zero API calls/inference and preserves other draft text; Send remains explicit.
- Wrong project/conversation/native thread/turn/item/digest/copy generation and stale UI callbacks cannot modify another draft.
- Running, pending-send, Stop and uncertain states preserve existing send/replay fences.
- Reopen displays retained metadata; missing/partial evidence does not synthesize controls or retry an answer.
- Lost explicit Send reply recovers the original message command ID without redispatch; staging never becomes a native execution grant.

The observed missing-control failure remains recorded until source tests and a fresh installed journey verify this integration.
