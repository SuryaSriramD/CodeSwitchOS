# Core beta provider qualification — 29 September 2026

## Read-only preflight

The official runtimes were inspected using the application's clean environment, home working directory, and documented status commands. No model prompt was submitted.

| Provider | Installed version | Official authentication |
| --- | --- | --- |
| Codex | 0.153.4 | Logged in using ChatGPT |
| Claude Code | 2.1.283 | `loggedIn: true`, `authMethod: claude.ai`, `apiProvider: firstParty` |

Claude status returned signed out inside the command sandbox but signed in outside it. The latter allowed the official runtime to access its macOS Keychain authentication. The sandbox result is not evidence that the user must sign in again. No account identifiers, tokens, or credential contents were emitted.

The source baseline accepts Claude 2.1.278. The new installed version requires explicit qualification before the supported-version pin changes; successful authentication does not establish coding compatibility.

## New acceptance coverage

`direct_chat_provider_acceptance_tests.rs` adds a deterministic native CLI subprocess journey and an explicitly enabled live equivalent through `ChatService`:

1. Create a disposable repository and separate encrypted store; normal app history is untouched.
2. Create calculator and unittest files; approve only the exact `/usr/bin/python3 -m unittest -v` command.
3. Retain actual command output and native file-change evidence; require a scoped project-context tool invocation.
4. Reopen the encrypted broker and extend the same native conversation with subtraction and a second test.
5. Verify both tests independently, retain the first turn, and verify the same native session and working-copy binding.
6. Approve only `/usr/bin/python3 -u stop_probe.py`, wait until that exact child starts, invoke Stop, and verify the child is gone without its completion marker.

A separate fixture rejects unsupported runtime versions before provider invocation. Both-provider metadata qualification requires exact supported versions, signed-in official accounts and nonempty native model catalogues; it cannot silently skip Claude.

The live test is fixed to Claude 2.1.283 and additionally requires `CODESWITCH_VERIFY_LIVE_CLAUDE=1`. It approves only the commands listed above, never arbitrary Bash input. Existing lower-level transport qualification and installed Wry UI qualification remain separate.

## Commands and evidence state

Focused deterministic fixtures, run with the native build mutex:

```sh
pnpm rust test -p codeswitch-desktop --lib direct_chat::tests::provider_acceptance -- --nocapture --test-threads=1
```

Use the exact test executable emitted by that build for subsequent qualification, not a historical binary path. Run outside the sandbox when official Keychain access is required:

```sh
CODESWITCH_VERIFY_MODEL_CATALOGUE=1 "$TEST_BINARY" direct_chat::tests::provider_acceptance::installed_metadata_requires_both_qualified_provider_accounts --ignored --exact --nocapture
CODESWITCH_VERIFY_LIVE_CLAUDE=1 "$TEST_BINARY" direct_chat::provider::claude::tests::installed_claude_edits_checks_resumes_and_stops --ignored --exact --nocapture
CODESWITCH_VERIFY_LIVE_CLAUDE=1 "$TEST_BINARY" direct_chat::tests::provider_acceptance::installed_claude_broker_edits_checks_reopens_and_stops --ignored --exact --nocapture
```

Initial focused run: native compilation passed in 39.64 seconds. Unsupported-runtime admission passed; the full broker fixture failed at its expected actual-Bash-output assertion; two account-backed/metadata tests remained ignored. Test execution took 2.51 seconds. The failure confirms that the original Claude adapter discards Bash results. Follow-up/reopen/Stop assertions have not yet been reached and remain pending the coordinated adapter correction. Embedded Python syntax and the new Rust file formatting also passed. Never infer an exit code solely from a non-error tool result; independently executed approved checks provide exact exit status when the runtime does not.

These broker tests do not certify the installed application's folder picker, diff/commit controls, accessibility, release signature, or public distribution. Those require evidence tied to the final installed artifact.
