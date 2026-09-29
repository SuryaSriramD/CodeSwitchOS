# Encrypted data recovery qualification — 2026-09-26

## Implemented scope

The existing CodeSwitchOS app now backs up its encrypted database, blobs, and private managed working copies. It does not copy original user project folders or export provider account credential stores.

- Version 1 database/blob packages remain readable. Version 2 adds an authenticated streaming `workspaces.enc` archive. Paths, link targets, modes, and file bytes are encrypted. File, byte, frame, and path limits are enforced before extraction.
- Restore first creates a new sealed data directory. Explicit activation authenticates that directory, extracts managed files into a new private generation, verifies database/blob/file contents again, and publishes an encrypted selection pointer last. Original and earlier generations remain intact. Interrupted prepared copies are verified before any retry can select them.
- Native application ownership now retains both the base activation lock and selected-store lock. The restored app starts a fresh execution generation. Root integration rejects historical managed roots outside the newly selected store's workspace directory; saved absolute paths cannot silently point execution back at the old store.
- Recovery-key export uses a separate authenticated wrapper (Argon2id, 64 MiB, three iterations; AES-256-GCM). Passwords and keys stay in native code and secure macOS dialogs. Import authenticates a selected encrypted backup first and adds a missing Keychain item without replacing a different existing key. A fresh private application directory can be prepared for import.
- Read-only restored-file inspection maps authenticated saved managed-copy locations to files in the restored generation, even when the original machine or project is absent. It neither rewrites catalog bindings nor grants execution authority. The native preview supports ordinary UTF-8 files up to 32 KiB; symlinks and traversal are rejected. Binary files remain in the archive but are not shown by this preview.
- Retention defaults to keeping every generation. An explicit native selection/confirmation may move an inactive, authenticated generation into the system Trash only after the all-owner quiescence predicate succeeds. Original and active stores are never eligible. Unknown or unfinished agent, terminal, supervisor, or task ownership blocks removal. No PID-absence inference, recursive delete, or automatic cleanup is used.
- Request identities are retained in the renderer and native broker. A lost response refreshes the original operation instead of repeating it. Secrets and arbitrary paths are not part of recovery IPC.

## Coverage boundary

Future peer-integration and learning-evaluation copies are created under `workspaces`. Earlier builds could create sibling `peer-integrations` or `learning-evaluations` directories. Backup now refuses when either legacy location exists, including if one appears during capture; it cannot claim complete managed-copy coverage while omitting those results. Those legacy locations require explicit migration/reconciliation before backup.

Restoring data does not prove old process ownership has settled. Managed-copy execution, resuming uncertain runs, and deletion remain fenced until the corresponding native lifecycle reconciliation is complete. Read-only inspection is available independently of the old original project path. No automatic executable rebinding is implemented.

## Observed validation

- `pnpm rust test -p codeswitch-storage --lib backup::tests -- --nocapture`: **68 passed**. Includes encrypted nested/binary/executable/symlink round trips, version 1 compatibility, SQLite/WAL integrity, source drift, interrupted/prepared activation, edited-copy retry refusal, retained base/selected locks, absent-machine recovered-file mapping, symlink/traversal refusal, active/uncertain retention, settled generation Trash, exact-directory replacement, and legacy uncovered managed-root rejection.
- Final compiled storage test binary, filter `recovery_key --nocapture`: **2 passed** (wrong password, authentication tampering, fixed resource bounds, and no plaintext key export).
- `pnpm rust test -p codeswitch-desktop --lib offline_recovery -- --nocapture`: **3 passed**. Verifies exclusive private key-file creation, rejection of renderer secrets/paths, and safe fresh-install directory preparation without replacing existing data or following a selected root symlink.
- Final compiled native test binary, filter `offline_backup --nocapture`: **15 passed**. Covers real lock exclusion, lost replies, chooser cancellation, stale sessions, wrong selection kinds, interrupted worker ownership, and actual wire serialization.
- `NODE_OPTIONS=--no-experimental-webstorage pnpm --filter @codeswitchos/desktop exec vitest run src/OfflineBackup.test.tsx src/OfflineRecovery.test.tsx src/offline-backup-validation.test.ts src/offline-backup-api.test.ts --maxWorkers=2`: **30 passed**. After inspection/retention UI actions were added, the focused maintenance and recovery suites also passed **15 tests**. A final recovery-only rerun passed **3 tests** after clearing a stale status-refresh error on acknowledged completion.
- `pnpm --filter @codeswitchos/desktop typecheck`: **passed** after all new recovery action variants and typed mocks.
- The final full storage library suite passed **205 tests with 2 ignored**, including the final retention additions. The assembled workspace/Git library suite also passed **315 tests with 2 ignored**. Log: `/tmp/codeswitch-storage-workspace-final.log`.

The native build used `/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-target/debug/deps/codeswitch_desktop-758172a1df29ada7`. All filesystem mutation tests used disposable temporary roots and a test Trash directory; the personal application store was not changed.

## Native cold-recovery entry

A fresh installation can launch with `--recovery` before a replacement key or empty store is created:

```sh
open -n "$HOME/Applications/CodeSwitchOS.app" --args --recovery
```

Quit other CodeSwitchOS instances first. Native launch configuration sets the initial webview URL to `index.html?startup=recovery` before the webview exists and enters the native maintenance state before accepting renderer commands. Normal launches retain automatic startup. Verification-profile validation is unchanged, and recovery-key operations remain disabled in verification profiles.

Verification: native `application_profile` suite **4 passed** (`/tmp/codeswitch-cold-recovery-native.log`), including initial recovery URL, zero normal-initializer callbacks, ordinary launch preservation and verification-profile validation. Frontend `startup-mode.test.ts` + `useAutomaticWorkspaceStartup.test.tsx`: **19 passed**, including recovery before the first status reply and across StrictMode/remount. Assembled TypeScript passed. Installed first-launch dialog behavior still requires the unlocked desktop.

Import accepts a missing application key or the same existing key; it refuses a different existing key. This is not a migration facility between two independently encrypted personal stores. No Keychain item is overwritten to make recovery succeed.

## Installed acceptance still required

No personal Keychain recovery item was exported/imported and no personal restored store was activated or trashed during development. Secure macOS dialog interaction and installed-app restore/reopen still require an unlocked desktop. Native/core/storage tests are not evidence that those installed UI journeys have been exercised.

## Architecture/status documentation audit

The 26 September summaries in `README.md`, `PROJECT_CONTEXT.md`, `SYSTEM_ARCHITECTURE.md` and `docs/IMPLEMENTATION_STATUS.md` now describe the integrated React/Tauri workbench and independent-agent scheduler, link the central tracker, and explicitly supersede historical fixed-team/separate-IDE feature-status claims. All new summary links resolved and affected whitespace checks passed. The audit identified the cold-recovery entry gap above; that source fix and its targeted checks are complete. No further severe recovery regression was identified in the audited activation, mapping and retention paths; installed recovery acceptance remains separate.
