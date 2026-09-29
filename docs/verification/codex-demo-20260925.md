# Codex demo verification — 25 September 2026

## Scope

One explicit official Codex CLI turn against a fresh copy of the fixed public Fieldnotes task board. Authentication remains with the installed Codex CLI. This is separate from production worker admission and the earlier outer-sandbox experiment.

## Automated evidence

- 17 demo-screen tests passed, including interrupted replies, navigation, Stop, duplicate starts, and login-preflight recovery.
- 19 conversation/navigation tests passed, including preservation of an unsent conversation draft while visiting the demo.
- A later narrow-window Settings correction shares the demo launcher with the header and closes the drawer. Its new regression could not execute: two single-fork attempts and one single-thread attempt timed out during worker startup, before transforms, setup, imports, or assertions. The earlier 19-case result does not validate this final navigation edit.
- 15 native demo tests passed against synthetic CLI processes and disposable Git repositories. Cases cover argument/environment construction, retained receipts, restart fencing, cancellation, timeouts, malformed/oversized output, lost process ownership, protected files, diff capture, and explicit no-run preflight failures.
- Desktop Clippy passed with warnings denied.
- TypeScript passed. The packaged frontend build repeats type checking.
- The unchanged fixture baseline has six behavioral checks: three pass and three intentionally fail before the filter is implemented. These expected failures are separate from the application test results.
- Browser visual inspection covered 1280 × 720 and the 900 × 640 minimum. Browser preview exposes no native start capability and shows no simulated live completion.

These are targeted checks, not a complete application test-suite result. The synthetic native tests do not establish live provider compatibility.

## Packaged and live verification

- Final TypeScript/Vite and ARM debug desktop packaging passed. The existing large frontend-chunk warning remains nonblocking.
- The bundle and installed copy passed strict deep signature verification using the existing Apple Development identity. Installed at `~/Applications/CodeSwitchOS.app`, with the previous copy retained under `~/Library/Application Support/CodeSwitchOS/AppBackups/20260925-132327-CodeSwitchOS.app`. This is a locally signed development build, not a notarized distribution.
- The installed app detected Codex CLI 0.153.4 and its existing ChatGPT login. One explicit **Run demo with Codex** click created run `3b824194-f4f2-4a20-8c80-30e14a45107c`.
- The real run reached **completed** with no recorded error. Codex changed only `task-filter.mjs`, implementing strict `done === false` / `done === true` filtering while retaining the All copy behavior.
- The actual reported command was `/bin/zsh -lc 'node --test filter.demo-check.mjs'`; its retained output records six tests, six passes, zero failures. No second host execution of generated JavaScript was performed.
- Native inspection accepted the protected files and original Git baseline and retained the actual diff. The desktop visibly showed **Run completed**, the diff, and reported usage: 58,361 input tokens, 54,144 cached input tokens, and 355 output tokens.
- No credential was pasted, imported, or displayed. The normal workspace opened without an observed Keychain prompt during this launch.
- After quitting and reopening the installed app, **Try Codex demo** restored the same completed run ID, diff, and usage. No second start was clicked and no second run was created. The restart also opened without an observed Keychain prompt.

## Evidence limits

Behavioral checks run inside the Codex turn. Their output is reported by Codex; the native app independently verifies the protected sample files and captures the Git diff without executing generated JavaScript on the host. Ordinary CLI command events do not include a working directory, so command output can appear without a separately extracted test-verdict card.

Production coding conversations, arbitrary follow-up turns, Claude support, and multi-agent execution remain unfinished. This demonstration does not change the existing native qualification record.
