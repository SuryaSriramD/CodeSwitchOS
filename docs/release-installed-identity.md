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

The next native owner must reuse the original held `InstalledSource`, measure
the *loaded* main image UUID independently, match passive resource/compatibility
bytes to the held actual app/helper files, and evaluate the fixed app/helper
designated publisher requirements. The loaded image must not be inferred from
the file currently occupying its pathname. It must not execute an unverified
bundled helper merely to authenticate that same helper. Any fixed native check
keeps its original process on uncertain launch/output; a saved JSON receipt
cannot reconstruct the owner. Protocol 9 `ReleaseInstalledIdentity` is centrally
reserved, but is not emitted by this passive-resource checkpoint.

Stable rollout identity requires a separate exact original native Store producer;
it is not a new random UUID per eligibility check and is not recovered as live
authority from a restored backup. Actual OS version measurement, current Core,
the setup-owned desktop resource/activity ticket, original download/staging
owners, and current trust checks remain necessary for the upcoming broker.
Global install exclusion, all-writer quiescence, live compatible previous bundle
and backup, exact replacement approval, launch health, signing/notarization and
installed acceptance are still independent unfulfilled gates.

This checkpoint has source-only fixtures: 7 Node resource cases, 1 new candidate
case and 3 native passive-parser cases. Only syntax/format/diff checks were run
locally. No existing app was read, packaged, copied or launched; no signing,
backup, download, native build, or user-store operation was performed.
