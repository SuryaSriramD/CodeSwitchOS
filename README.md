# CodeSwitchOS

Read [Progress.md](Progress.md) for current work, pending tasks, blockers and verification. Agents must read it before starting and log their work there; [AGENTS.md](AGENTS.md) defines the update requirements.

A local-first coding application that combines an integrated editor/workbench with Claude Code and Codex conversations, native Git tools, and shared project context.

## Development

Run `pnpm progress` for current phase and work-item counts, or `pnpm progress EXEC-01` for one item. The commands below develop the existing CodeSwitchOS application. [Workbench development](docs/ide-development.md) describes the integrated editor and native services.

Prerequisites: Apple Silicon macOS 14+, Xcode command-line tools, Node.js, pnpm, and Rust 1.88 or newer. Install Rust using the [official installer](https://rust-lang.org/tools/install/). Desktop packaging follows [Tauri's setup](https://v2.tauri.app/start/create-project/). The locked dependency graph requires Rust 1.88; a newer stable compiler passing does not establish minimum-version compatibility. Install the separate minimum toolchain with `rustup toolchain install 1.88.0 --profile minimal` and run `pnpm check:rust:msrv` for the workspace/all-target compile gate. The selected compiler and exact source belong in each qualification record.

```sh
source "$HOME/.cargo/env"
pnpm install
pnpm desktop dev
```

The native application stores its encrypted database in its macOS application-data directory. Its database key is held in the user's Keychain. Unlock failure is surfaced as an error; there is no plaintext fallback. Provider credentials are not imported or copied.

For recovery on a fresh installation, quit the app and start directly in cold maintenance before opening a workspace:

```sh
open -n "$HOME/Applications/CodeSwitchOS.app" --args --recovery
```

This selects recovery before Keychain or database initialization. Import authenticates the recovery key against a backup and never replaces a different existing application key. [Recovery behavior and qualification](docs/verification/data-recovery-20260926.md).

For a browser-only preview:

```sh
pnpm dev
```

The browser preview uses memory and resets on reload. It is explicitly labeled and does not substitute for testing desktop persistence. The native app always uses Rust IPC.

## Checks

Record check outcomes and pending acceptance in [Progress.md](Progress.md).

```sh
pnpm typecheck
pnpm --filter @codeswitchos/desktop exec vitest run --maxWorkers=1
pnpm build
node --test scripts/runner-packaging.test.mjs
pnpm rust build -p codeswitch-runner --bin codeswitch-runner
pnpm rust test --workspace --all-features -- --test-threads=1
pnpm rust clippy --workspace --all-targets --all-features -- -D warnings
pnpm rust fmt --all --check
```

The recorded assembled checks serialize test scheduling because parallel UI and runner fixtures hit timing failures on this host. Assertions and production deadlines are unchanged.

The assembled native-dispatch fixtures use the prebuilt private runner from the same Cargo target directory and a synthetic native child. Set `CODESWITCH_RUNNER_TEST_HELPER` to an explicit absolute helper path when needed. These tests perform no provider inference or authentication.

Read-only provider discovery:

```sh
pnpm rust run -p codeswitch-providers --example probe
```

Discovery invokes version commands only. It does not authenticate, change accounts, import history, or initiate model turns. An installed runtime is not an eligible execution binding.

Build the local macOS application:

```sh
pnpm desktop build
```

A local build includes the private runner and receives an ad-hoc bundle signature. It is not a Developer ID signed or notarized release. Distribution qualification remains open.

The native development wrapper adds the standard Rust tool location to its child process PATH and places macOS Cargo build artifacts in `~/Library/Caches/CodeSwitchOS/cargo-targets/<checkout-id>`. The ID is derived from the canonical checkout path: independent worktrees have separate caches, while nested commands and path aliases use the same cache. This avoids external-volume metadata failures and stale local-crate reuse between checkouts. `CARGO_TARGET_DIR` overrides the default; use a dedicated directory for candidate qualification. Existing caches are preserved, and no shell profile is modified.

Desktop compilation automatically builds and atomically stages the matching Apple Silicon runner as `codeswitch-runner-sidecar`. Use the wrapper for native checks and builds; direct Cargo desktop compilation requires prior staging. See [runner packaging](docs/runner-packaging.md) for supported flags, signature checks and runtime resolution.

## Layout

- `apps/desktop`: React UI and Tauri command broker.
- `packages/shared`: TypeScript IPC contracts.
- `crates/orchestrator`: state transitions, authority primitives, committed coordination service.
- `crates/storage`: SQLCipher persistence and app-owned encryption.
- `crates/providers`: provider event contracts, admission checks, runtime discovery and process lifecycle primitives.
- `crates/workspace`: independent repository snapshots and encrypted APFS lifecycle primitives.
- `crates/runner`: private action watchdog and bounded parent-side client.

Native services bind file operations, provider runs, context reads and Git operations to their original project and working-copy generation. Context distinguishes observed evidence, model reports, pending delivery and provider acknowledgment. Human editor/manual-terminal ownership is coordinated with agent and Git mutations; uncertain process effects remain fenced. Provider sign-in stays in the official runtimes. See [system architecture](SYSTEM_ARCHITECTURE.md) and [current delivery status](Progress.md).
