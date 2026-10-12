# Publication credential setup validation — 12 October 2026

The isolated source increment adds the separate github.publish.v1 profile, original account journal, retained native setup/Stop and metadata-only Connections controls. No Keychain prompt/add, provider inference, GitHub request, push or PR was executed during validation.

- Full desktop TypeScript check: passed (`tsc --project apps/desktop/tsconfig.json --noEmit`).
- Focused frontend: 29 tests in four files passed, 65.80 seconds. Both new publication suites and existing read-credential suites ran with one worker and no parallel files. Tests cover secret/unknown-field rejection, cross-profile response rejection, original retention and rebinding refusal, independent Stop, late replies, source replacement, remount and browser restrictions.
- First Vitest startup could not write Vite's generated config under the isolated checkout's sandbox (EPERM). The authorized worktree-writing retry passed; no deadline or assertion changed.
- Rust source formatting: passed for changed/new Rust files.
- New Rust tests: source added for independent native resource/Keychain identity, wrong-profile IDs, unknown reply/replay, source replacement, protected original witness corruption, dropped guarded add, and independent Stop. Not executed here; the integration lead owns central native compilation and tests.
- Installed macOS credential entry, successful add-only Keychain registration, project publication consent/revocation, exact publication approval, remote reconciliation and genuine beta/transport activation remain separate acceptance/implementation gates.
