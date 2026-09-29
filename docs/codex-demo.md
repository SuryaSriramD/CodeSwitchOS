# Single-turn Codex demo

This development feature runs one prepared coding task through the installed official Codex CLI. Open **Try Codex demo** in the desktop header, or **Settings → Codex demo**. Review the task, then select **Run demo with Codex**.

## What it demonstrates

The app creates a fresh copy of the dependency-free [Fieldnotes task board](../demo-projects/task-board/README.md). Its task filter is deliberately incomplete. Codex receives one fixed request to implement the filter and run the supplied checks, using its existing ChatGPT login. The demo displays reported activity, available usage, and the retained Git diff. There is no token field or credential import.

The sample project is separate from the selected project and its conversations. Entering and leaving the demo preserves the existing conversation draft. Browser preview cannot run the native demo.

## Runtime and data

- The initial adapter supports the installed, inspected Codex CLI **0.153.4**. Runtime status and ChatGPT sign-in are checked before a run. Other versions and authentication modes remain unavailable in this increment.
- It uses the official `codex exec --json` interface, ephemeral session mode, the workspace-write sandbox, disabled sandbox network access, and no approval escalation. User configuration is omitted for this fixed demonstration; provider-owned managed restrictions remain applicable. Provider credential and routing override environment variables are not inherited.
- Codex owns authentication. Its model service still needs connectivity; disabled sandbox network access describes the agent's tools, not the model connection. A workspace sandbox limits writes and is not a claim that all other host files are unreadable.
- A bounded native owner records the original request and progress in the app data directory under `demo-runs`. This development journal contains public-fixture task output and is stored locally with private permissions; it is separate from the encrypted production conversation store.
- The run has a ten-minute limit. Output is bounded and redacted. Stop targets the original owned child. Uncertain and interrupted runs remain visible and are never automatically replayed or deleted.
- Behavioral checks execute within the Codex turn. Command output and any extracted verdict are **reported by Codex**. Native inspection checks the protected fixture files and captures the diff; it does not execute generated JavaScript on the host.

The interface follows the official [non-interactive Codex documentation](https://learn.chatgpt.com/docs/non-interactive-mode) and [authentication documentation](https://learn.chatgpt.com/docs/auth). Login status establishes the observed authentication mode, not a promise of remaining account allowance.

## Boundaries

This is one prepared task, one provider, and one retained run displayed for review. It does not implement arbitrary chat prompts, follow-up turns, session resume, Claude, supervised delegation, or application of changes into a user's repository.

The demo has its own typed native owner and IPC commands. It does not enroll a production worker, bypass failed production admission, modify qualification records, or repeat the earlier outer-sandbox experiment. Successful execution provides evidence for this narrow demo only.
