# Private runner packaging

The macOS app includes its private watchdog as `Contents/MacOS/codeswitch-runner-sidecar`, next to the desktop executable. Its name is deliberately distinct from Cargo's `codeswitch-runner` output: Tauri copies external binaries into the Cargo profile directory during desktop compilation.

## Build path

Use the root `pnpm rust …` and `pnpm desktop …` commands. `scripts/native.mjs` prepares the helper before commands that compile the desktop, including checks and tests. Formatting, metadata and explicitly selected non-desktop packages do not need staging.

Preparation builds the workspace runner for the explicit `aarch64-apple-darwin` target and matching dev/release profile, checks its Mach-O architecture, then atomically stages the exact hashed bytes as `apps/desktop/src-tauri/binaries/codeswitch-runner-sidecar-aarch64-apple-darwin`. This generated directory is ignored by Git. Equal bytes preserve the existing staged file. Failed preparation prevents the outer desktop command from starting; interruption stays a failure even when the child exits successfully.

The wrapper preserves the Rust toolchain selection, locked/offline/frozen flags, `CARGO_TARGET_DIR` and deployment target. Relative output paths are resolved from the invocation directory. Tauri build defaults to release; `--debug`/`-d` selects dev. Desktop development defaults to dev. The initial supported platform is macOS 14+ on Apple Silicon. Custom profiles, universal/other targets, Tauri custom runners and Tauri pass-through arguments are explicitly unsupported. Use top-level target/profile options. A conflicting implicit desktop target fails because no matching staged sidecar exists.

`build.rs` checks that the matching helper has already been staged; it does not invoke Cargo recursively. A direct Cargo desktop invocation without prior staging fails with guidance to use the wrapper. No renderer shell permission or shell plugin is added.

## Runtime boundary

The desktop probe broker resolves the helper as an exact sibling of the canonical current executable. In a packaged app it must be inside `Contents/MacOS`; outside an app bundle a sibling is allowed only in Tauri development mode. A missing, symlinked, non-regular or non-executable helper is unavailable. Packaged debug builds do not gain development fallbacks. The resolver never searches PATH or another bundle directory.

Resolution identifies a file; separate measurement, exact-purpose authorization, workspace ownership and retained process control are still required. Bundling a helper does not qualify a provider, enroll an execution profile or permit model inference.

## Verification

Run `node --test scripts/runner-packaging.test.mjs` for target/profile parsing, atomic replacement, invalid source/destination behavior and interrupted preparation. Native packaging checks inspect the final app and helper architecture, permissions and signatures, then relocate a copy of the bundle and verify the same sibling layout. Hashes are recorded after bundling because code signing changes executable bytes. A helper invocation with an invalid CLI argument proves that the relocated binary starts and rejects the unsupported launch surface; it starts no provider.

The checked-in signing identity is `-`, so local bundles receive an ad-hoc signature that seals resources and nested executables. Distribution builds must supply a Developer ID identity through `APPLE_SIGNING_IDENTITY` and complete notarization. Local ad-hoc signature verification is distinct from Developer ID signing and notarization. Distribution qualification remains open. The implementation follows Tauri's [external binary layout](https://v2.tauri.app/develop/sidecar/) and [macOS signing process](https://v2.tauri.app/distribute/sign/macos/).

### Stable signing for local Keychain access

For repeated local use, select an existing Apple Development identity with `security find-identity -v -p codesigning`, then put its exact certificate fingerprint in the ignored `apps/desktop/src-tauri/tauri.macos.conf.json` file:

```json
{
  "bundle": {
    "macOS": { "signingIdentity": "YOUR_EXISTING_CERTIFICATE_SHA1" }
  }
}
```

[Tauri merges this platform configuration](https://v2.tauri.app/reference/config/) into the base configuration for subsequent macOS builds. The certificate belongs to the local developer and is not checked into the repository. An explicit `APPLE_SIGNING_IDENTITY` override takes precedence. If the selected certificate expires or is removed, select its replacement rather than reverting silently to ad-hoc signing.

The legacy login-Keychain identifies trusted code using its signing requirement. An ad-hoc signature is tied to one compiled version; a stable certificate-backed identity can persist across rebuilds. Changing identity can require a new user authorization for the existing application key. This does not prove that every repeated prompt was caused by signing, and it does not require deleting or replacing the encrypted database key. See [Apple's code-identity explanation](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).

This local configuration grants no experiment entitlement, changes no Keychain access rule, and does not establish native execution qualification or notarized distribution readiness.
