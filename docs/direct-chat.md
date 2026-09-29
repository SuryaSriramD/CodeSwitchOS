# Direct coding conversations

## Normal flow

1. Open a project folder.
2. Type a message and press Enter or Send.
3. Codex responds in the conversation and works in the selected project.
4. Send a follow-up in the same chat, or review its changes in Source Control.

There is no mandatory plan review, team creation, supervisor selection, or assignment form. New chat starts another conversation in the selected project. Saved chats appear beneath the project. The composer stays available while opening tool panels, and Stop targets the current response.

Earlier team plans and their history remain available under Settings → Advanced → Saved team history. The prepared demo is under Settings. Neither is part of starting a normal chat.

## Current provider support

This first direct conversation adapter uses the installed official Codex CLI with its existing ChatGPT login. Claude Code direct conversations and multi-agent delegation are not enabled yet. Browser preview shows the same conversation layout but cannot execute native coding tasks. It never supplies simulated assistant responses.

The adapter uses the official [non-interactive Codex interface](https://learn.chatgpt.com/docs/non-interactive-mode): JSONL progress, ephemeral turns, and the workspace-write sandbox. Each follow-up supplies bounded prior user and assistant messages. This is continuity from the saved conversation, not a resumed provider-side session. The implementation does not transfer hidden model state.

## Behavior

- Send saves the message and starts a real turn directly. Exact message identities recover lost replies without automatically repeating work.
- Messages and activity use the application's existing encrypted local store. Account credentials remain with Codex; the application has no token-entry form.
- Edits happen in the selected local project. Already-made edits remain after Stop. Review changes before committing.
- Codex tools keep the workspace-write sandbox and disabled tool network access. Commands needing unsupported permissions fail visibly; the app does not silently run them outside the sandbox.
- Only one response runs in this initial adapter at a time. Foreground commands are supported; long-running background servers are outside this increment.
- Direct turns reserve the actual project and shared Git metadata against conflicting application-managed Git, agent, check, or integration writes. External editors and terminals are not globally locked by the app.
- Completed turns release that reservation after the owned CLI process group ends and its output is drained. Deliberately detached descendants are not independently contained by this lifecycle check. Interrupted or uncertain ownership remains reserved for inspection.
- Reopening restores saved chats. An unfinished response is shown as interrupted and is never automatically resent.
- Prompt/history/output limits are bounded. A conversation that exceeds its context limit needs a new chat; earlier context is not silently omitted to continue it.

This adapter is separate from the older production-team runtime and does not change its qualification record.
