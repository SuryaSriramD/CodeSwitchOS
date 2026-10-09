# Installed release identity

The current updater cannot derive release eligibility from a renderer value, a
saved manifest, a filename, or compatibility metadata alone. Resource format 1
at `CodeSwitchOS.app/Contents/Resources/resources/release-identity.json` supplies
the release sequence and channel **inside the future app signature**. It also
names the exact application/helper Mach-O build UUIDs and version. Parsing this
JSON is passive observation; it does not authenticate a bundle or grant an
installation, rollout identity, inference permission, or replacement operation.

Packaging supplies an explicit bounded descriptor with exactly `format: 1`,
`releaseSequence` (positive safe integer), `channel` (`local_beta` or `stable`),
and `version` (`major`, `minor`, `patch`). `CODESWITCH_RELEASE_IDENTITY_DESCRIPTOR`
names this local descriptor during the native Tauri packaging wrapper. The new
pre-bundle hook reads the actual built app/helper capability sections without
executing either binary and requires both versions/protocol sets to match.
The resource is written before Tauri signs the bundle. Its field order and byte
shape are shared with the native parser fixture. It contains no signing key,
credentials, account identity, rollout UUID, or archive digest (which would be
circular because the resource is included in that archive).

Absent descriptors produce only `{ "format": 0, "status":
"development-unprovisioned" }`. Every packaging attempt resets stale identity
before an explicit producer can publish format 1. A failed build must not be
signed or published. Development/default ad-hoc signing remains unsupported
for public updater identity. The unsigned candidate handoff now refuses absent,
development, mismatched sequence/channel, or mismatched build resources before
reserving its output directory. Evidence still must include the exact resource
file, and the final whole app archive/content comparisons remain in place.

The generated repository resource follows the existing compatibility resource's
ignore convention. `sourceSnapshot` uses `git ls-files --cached --others
--exclude-standard` over source scopes: an ignored generated resource is omitted
unless deliberately tracked. Its actual bundled bytes are separately covered by
the application file list/hash. Ordinary Cargo/test/development discovery uses
`reset=false` and preserves an existing bounded regular resource byte for byte;
only explicit Tauri packaging resets/rebuilds it. Packaging must not run against
a source-frozen qualification artifact concurrently: the final bundle/resource
reread and recorded artifact hash must still identify the reviewed candidate.

The added native `InstalledIdentityVerifier` retains the original held
`InstalledSource` and independently reads the loaded main executable's unique
bounded Mach-O UUID through the linker-provided `_mh_execute_header`. This is
the native main-image mechanism documented by the local Apple SDK's
`mach-o/ldsyms.h`, not a pathname or resource substitution. It also reads the
fixed kernel `kern.osproductversion` observation. Both are revalidated alongside
the held app/helper tree, passive capabilities and release resource.

Before executing any bundled helper, two fixed measured `/usr/bin/codesign`
processes evaluate the exact native pinned Developer ID Team and app/helper
requirements. They run against the held parent directory with empty environment,
bounded output and original unreaped child/pipe custody. A post-spawn setup
failure retains that child and refuses all draining if either pipe may remain
blocking. After successful signature checks and another complete source/image
recheck, the authenticated helper may run the four fixed `plutil` checks through
the separate protocol 9 `ReleaseInstalledIdentity` purpose. The original Core,
UUID, source/resource digests and fixed measured recipe bind every check. Errors,
Stop, expired checks and lost owners never reconstruct successful verification.

The verifier returns only a borrowed `VerifiedInstalledRelease`; its serialized
observation cannot create a verifier or replacement authority. Original check
owners remain retained, and exit/output completion does not prove descendant
settlement or close a desktop activity ticket. Production publisher trust is
still empty, so the default path refuses before reading any current app.

The central registration adds protocol 9 to the exact passive supported set
(mask 1016, versions 3–9), preserving versions 3–8. Existing exact-set parsers
refuse a future-v9 candidate; the new exact-set parser likewise does not claim
compatibility with an older v8-only installed/previous binary. Legacy bundle
upgrade/rollback support requires an explicit compatible native path. There is
no Store schema or public activation change in this addition.

Stable rollout identity requires a separate exact original native Store producer;
it is not a new random UUID per eligibility check and is not recovered as live
authority from a restored backup. Actual OS version measurement, current Core,
the setup-owned desktop resource/activity ticket, original download/staging
owners, and current trust checks remain necessary for the upcoming broker.
Global install exclusion, all-writer quiescence, live compatible previous bundle
and backup, exact replacement approval, launch health, signing/notarization and
installed acceptance are still independent unfulfilled gates.

Authored fixtures include 7 Node resource cases, 1 candidate case, 3 native
passive-parser cases, 2 loaded-image/OS parser cases, 3 native Core/trust/recipe
cases, 4 retained-process cases and the protocol-v9 purpose case. The process
fixtures use disposable local shell children only when centrally run. Only
syntax/format/diff checks were run locally. Actual native signing verification,
loaded installed-image measurement and supported-host execution remain unrun.
No existing app was read, packaged, copied or launched; no signing, backup,
download, native build, or user-store operation was performed.
