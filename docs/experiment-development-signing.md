# Opt-in local development signing

The regular `scripts/native.mjs` and Tauri build still produce the existing ad-hoc bundle. The separate `scripts/sign-experiment-development.mjs` command prepares a new, locally development-signed copy for the CodeSwitchOS private experiment Keychain group. It never builds, launches, installs, registers an experiment, or accesses an experiment key.

## Required local inputs

Supply a **macOS development provisioning profile for `dev.codeswitchos.desktop`**. It must have `Platform = [OSX]`, be currently valid, authorize that exact application identifier and the private application Keychain group, contain this Mac's provisioning UDID, and include a currently valid local Apple Development signing identity. An unrelated iOS profile is not suitable.

The script reads available signing identity metadata. If exactly one valid Apple Development identity matches the profile certificates, it selects that identity. Otherwise pass its exact certificate SHA-1 using `--identity`. Certificate SHA-1 here identifies the selected certificate for Apple's tools; it is not a content-integrity algorithm chosen for application data. The profile's application identifier prefix is distinct from its team identifier and is checked separately.

Obtain the matching profile through the Apple developer account for the intended team. Keep the profile, local certificate selectors, and team identifiers outside the repository. This script does not create certificates, export private keys, install profiles, modify Keychain settings, or silently switch teams. Actual signing uses the existing private key and may require the system's normal signing-key authorization; no signing-key access was exercised during implementation.

## Explicit command

Build the normal bundle using the existing [runner packaging flow](runner-packaging.md). Choose an existing output parent directory and a **new** `CodeSwitchOS.app` path outside the input app:

```sh
node scripts/sign-experiment-development.mjs \
  --app /absolute/build/CodeSwitchOS.app \
  --profile /absolute/private/CodeSwitchOS-macOS.provisionprofile \
  --output /absolute/development/CodeSwitchOS.app
```

For an ambiguous identity match, add `--identity <40-character-certificate-SHA1>`. The command prints the resolved local identity and group before signing. No personal selector is stored in project configuration. This is opt-in local development support, not Developer ID distribution, notarization, or a profile installer.

## Validation and signing sequence

1. Resolve input/output locations, require a fresh output, and validate the current fixed ARM64 bundle layout: `codeswitch-desktop`, the private `codeswitch-runner-sidecar`, `Info.plist`, and `icon.icns`. Reject symlinks inside the app, multiply linked files, extra nested code and unknown resources. Ancestor aliases such as `/tmp` are resolved once. Both executables must be exactly ARM64, and the input helper must have no entitlements.
2. Decode the supplied CMS profile and check bounded metadata, exact app/team/group relationships, certificate inclusion and validity, the local identity list, and `system_profiler`'s **provisioning UDID**. The hardware UUID is not substituted. A profile's prefix wildcard group may authorize the exact private group; the signed app itself never claims a wildcard.
3. Copy bounded regular files into a newly created output app. Compare source file identity/stamps before and after copying and the source inventory afterward. Preserve bytes and executable modes. Do not copy the old profile or outer resource seal; embed the exact supplied profile bytes at `Contents/embedded.provisionprofile`.
4. Sign the helper first with the resolved certificate and hardened runtime, **without entitlements or metadata preservation**. Verify its strict signature against the selected leaf certificate and check its entitlement dictionary is absent/empty.
5. Sign the outer app with exactly these three entries, then perform deep strict bundle verification against the selected certificate and app identifier and read back the exact entitlements:

   - `com.apple.application-identifier = <AppIDPrefix>.dev.codeswitchos.desktop`
   - `com.apple.developer.team-identifier = <TeamIdentifier>`
   - `keychain-access-groups = [<AppIDPrefix>.dev.codeswitchos.desktop]`

No `--deep` signing is used. The default Tauri setting is unchanged: Tauri 2.11.4's global entitlements option is passed to every executable signing target, which would also give the sidecar the main app's private entitlements. This separate command handles those targets explicitly. [Pinned Tauri signing implementation](https://github.com/tauri-apps/tauri/blob/tauri-cli-v2.11.4/crates/tauri-bundler/src/bundle/macos/sign.rs).

## Limits, failure and trust boundaries

The input profile is at most 2 MiB; decoded/command output is bounded to 4 MiB. Property lists allow at most 8,192 values and depth 32, with no external entity resolution. At most 16 profile certificates, 512 provisioned device IDs and 32 allowed groups are read. The fixed bundle copy is at most 2 GiB, streamed in 1 MiB chunks. Ordinary commands have 30-second ceilings; signing commands have 60-second ceilings, all within one five-minute operation deadline. SIGINT/SIGTERM, overflow or expiry terminates the active direct child, escalates after one second, and awaits its close. Arguments use direct process spawning with no shell and a restricted command environment.

A failure after output creation leaves that partial output for explicit inspection/removal; it is **unverified** and is never reused automatically. The input app is not signed or modified. Temporary entitlement data outside the bundle is removed after the signing phase. A killed Node process may leave that local temporary file as well. The script has no atomic or adversarial filesystem snapshot guarantee; callers must not concurrently edit, replace or launch either bundle during the operation. The supported layout is intentionally limited to the current app; adding frameworks or resources requires an explicit implementation update.

CMS **decoding and metadata matching do not authenticate Apple profile trust**. `codesign --verify` establishes structural/cryptographic signature integrity and the requested signing requirements, not OS entitlement policy, Gatekeeper acceptance, or Keychain acceptance. No `spctl` assessment or app launch is performed. Apple's profile authorization and subsystem policy remain separate checks. [Apple TN3125](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles), [Apple TN2206](https://developer.apple.com/library/archive/technotes/tn2206/_index.html).

The resulting app may subsequently report metadata compatibility through the existing [read-only signing setup inspection](signing-setup-inspection.md). That state remains `MetadataCompatibleUnverified`; it does not create a key or enable execution. Actual noninteractive data-protection Keychain acceptance is still a separate native observation under the [experiment key policy](qualification-experiment-key.md). No qualification gate or model/native launch permission is inferred from this command.

## Verification of this implementation

`node --test --test-concurrency=1 scripts/sign-experiment-development.test.mjs` runs synthetic profile/identity/bundle fixtures. All security, profile conversion, architecture, signing and hardware commands in the flow tests are injected. Command-runner limits use short synthetic Node child processes. No real code signing, profile installation, signing-key access, Keychain item call, app launch, provider call or native experiment was performed for this slice.
