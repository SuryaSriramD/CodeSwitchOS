# Claude sign-in flow — 27 September 2026

## Problem and verified runtime

The composer exposed only Refresh while Claude was signed out. Refresh read status and did not start authentication. Official Claude Code 2.1.278 is installed at `~/.local/bin/claude`; its sanitized status reported `loggedIn: false`, `authMethod: none`, `apiProvider: firstParty`.

Installed help confirms `claude auth login --claudeai` selects subscription authentication. Official [authentication documentation](https://code.claude.com/docs/en/authentication) describes browser authorization and fallback code entry; the [CLI reference](https://code.claude.com/docs/en/cli-reference) documents login and status. Public strings from the installed runtime confirm standalone login supports pipes/readline, an authorization endpoint at `https://claude.com/cai/oauth/authorize`, and full `code#state` fallback input. No credentials were inspected for this research.

## Scope

- Explicit Sign in with Claude action; retained native attempt with status, cancel, reopen browser and supported manual-code fallback.
- Native URL validation; credentials and raw provider output stay out of application settings, history and logs.
- Completion verifies official subscription status before clearing cached signed-out/model discovery results.
- Preserve conversation/draft/settings ownership, avoid duplicate login after uncertain replies, and never silently select API billing.

## Verification

Implemented retained native sign-in and the composer connection card. Verification so far:

- 78 targeted frontend tests passed: 11 ClaudeSignIn, 36 DirectConversation, and 31 model-picker/application-shell tests.
- TypeScript check passed.
- Chromium and WebKit each passed eight screen cases at 1400 × 900 and 900 × 640 and two sign-in journeys, with zero page errors. These use synthetic native replies through the real IPC bindings. [Browser evidence](claude-login-ui-20260927/).
- 13 native authentication tests passed against disposable official-runtime fixtures: verified account mode, duplicate request identities, code fallback, bounded output, trusted URL parsing, cancel, timeout and shutdown/reaping. The additional cache invalidation regression passed, confirming immediate sign-in refresh without reprobing Codex.
- Development-signed build installed and strict signature verification passed. Source SHA-256: `7e83e891acb2ec83034fae9c567334e198193484639d4e111f3f5ab6271a35d5`.

Account login completion requires the user to complete any password or account challenge in the official browser flow.

## Installed acceptance

Installed at `/Users/suryasriramduvvuri/Applications/CodeSwitchOS.app`. Versioned release and previous-app backup are under `~/Library/Caches/CodeSwitchOS/releases/0.1.0-claude-login-20260927-7e83e891acb2/`.

- Observed the real installed login in Waiting with Open browser, Cancel sign-in and Use a sign-in code controls. It subsequently completed and automatically removed the sign-in card. The initial button click and browser consent were not captured by this verification.
- Composer exposed **Claude Code · Sonnet · Medium effort**. Native model catalogue showed Provider default, Default (recommended), Sonnet, Fable, Opus and Haiku, with **Uses your Claude Code account**.
- Official `auth status --json` run with the application's exact clean environment and home working directory returned exit 0, `loggedIn: true`, `authMethod: claude.ai`, `apiProvider: firstParty`. Only these fields were emitted; no account identifiers or credentials were recorded. An inherited-shell-environment probe returned signed out, so this result is scoped to the verified native launch environment used by the app.
- Quit and reopened the installed application. A new chat defaults to Codex; selecting Claude reloaded the signed-in composer and Sonnet/Medium without another sign-in card. Left Claude selected. Existing CodeAgentTool project selection remained intact.
- No coding prompt was sent and no repository changes were made by a provider during this authentication check. Full Claude edit/test/follow-up qualification remains a separate product gate.

The account is connected. Passwords, authorization codes and raw login URLs are excluded from this evidence.
