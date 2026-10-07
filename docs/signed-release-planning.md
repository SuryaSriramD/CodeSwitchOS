# Signed release metadata and inert update planning

OPS-01 source foundation, pending native qualification. This module verifies
publisher metadata, retains exact original acceptance receipts, and describes
eligibility and recovery requirements. The planner does not download an artifact,
install a bundle, start a process, or activate a backup. The subsequent
[original-owner staging checkpoint](release-artifact-staging.md) adds bounded
native byte writes and physical digest checks, pending its own qualification.
Every plan explicitly has `executionAvailable: false`.

## Native trust and metadata

`release_update::ReleaseUpdateService::new` uses an empty compiled release
keyring. Absence is an explicit provisioning gate. The native-only alternate
constructor accepts `NativeReleaseTrust`; neither keys nor native installation
context have a renderer registration or deserialization API. Synthetic signing
keys exist only in test code. A runtime policy keyring cannot be passed as a
release keyring.

The signature domain is `CodeSwitchOS\0publisher-release-manifest\0v1\0`, distinct
from runtime restriction policy. Ed25519 uses the existing exact
`ed25519-dalek = 2.2.0` resolution, rejects weak keys and verifies with
`verify_strict`. No new dependency is added. Dependency source/MSRV evidence is
in [the runtime policy contract](signed-runtime-policy.md); executed minimum-Rust
qualification is still a separate gate.

Canonical signed bytes are that domain followed by compact serde JSON in the
fixed `ReleaseManifest` field order, with numeric version tuples and no maps,
floats or optional fields. This is a schema-specific format, not RFC 8785.
Unknown and duplicate fields are refused. Documents are bounded to 32 KiB,
canonical payload to 16 KiB, keyrings to eight entries, signature encoding to
128 lowercase hex characters, validity to 31 days and artifact size to 8 GiB.

A manifest binds generation, validity, native-selected channel, release
sequence/version, platform, artifact format, minimum macOS version, exact
artifact SHA-256/byte count, schema read/write range, source evidence digest,
rollout salt and basis points. The evidence digest is a reference; it does not
prove tests or public release acceptance passed. No URL, arbitrary command,
credential or installer path is accepted. The only declared artifact format is
a macOS app tar.gz descriptor; no archive extraction capability is implemented.

## Durable freshness and original requests

One application-owned inventory-authenticated stream
`application.release-manifest.v1` retains `release-manifest:<original UUID>`
receipts. A fresh acceptance holds the Store dispatch guard across the original
lookup, authenticated latest-head read and inventory-aware commit. Generations
must strictly increase, build sequence and version cannot decrease, and an
existing build cannot be assigned a different version/artifact. Higher
generations may adjust rollout for the same exact artifact. Channel/platform
switching requires a future explicit migration; a manifest cannot switch them.

Lost replies recover the exact original receipt across reopen, newer metadata
and expiry. Reusing that UUID for a different envelope is refused. Historical
inspection grants no fresh plan: planning always authenticates the latest
head, checks current expiry and repeats native-context compatibility checks.
Missing or rolled-back mutable heads, missing commands with retained inventory,
and forged ownership are errors, not an unused stream.

This is authenticated local freshness, not protection against a whole-database
rollback or a compromised clock. Trusted freshness/time, key rotation/revocation
and delivery remain external design/acceptance gates. Inventory-aware archival
must retain original request replay evidence and the highest accepted release
before pruning this stream; no history eviction is added here.

## Eligibility and rollback boundaries

The native composition supplies an installed build identity, channel/platform,
macOS version and stable opaque local rollout UUID. Provisioning/measuring that
actual installed identity and durably retaining the rollout UUID are still
integration gates; there is no IPC planner that accepts renderer claims.
The current data schema is taken directly from the running storage binary
(`supported_schema_version`, schema 7 at this checkpoint), not from metadata.

Rollout is deterministic SHA-256 over a separate domain, the local UUID and
signed salt, mapped to 0..9999. Eligibility is `bucket < basis_points`; zero
admits none and 10000 admits all. No telemetry is sent. A not-newer release or
excluded cohort yields an inert explanation. Platform/channel/OS/schema
incompatibility and downgrade attempts fail before fresh metadata persistence.

Every plan requires an authenticated pre-upgrade backup, physical artifact
digest/size verification, bundle signing checks and launch health. If the
candidate writes a schema newer than the running binary supports, rollback
requires restoration from a compatible authenticated pre-upgrade backup; the
old binary must never open the migrated store. Equal schema does not prove
record-format compatibility, which remains an explicit additional requirement.

`inspect_rollback_backup` calls storage's actual full package authentication and
returns a sealed, non-deserializable observation. Its display reports request,
database digest, schema and inspection time. Even a matching schema retains
`requiresOriginalUpgradeBinding: true` and `requiresReauthentication: true`.
An unrelated or old but valid backup cannot become an original upgrade proof.
The existing upgrade backup gate and authenticated active-store pointer are
future integration foundations, not capabilities created by this planner.

## Remaining OPS-01 work and qualification

The source-only staging increment retains original staging intent, bounded
bytes and exact artifact verification. Next work requires transport integration,
a durable original install intent, safe extraction and retained
bundle identity, compatible backup capture bound to that intent, an installer
process with atomic/recoverable replacement, exact launch-health acknowledgement,
and explicit rollback reconciliation. Unknown replacement outcomes must not be
blindly replayed. Disk-full and interrupted download/replacement fixtures belong
to those effects once implemented.

Publisher trust keys, feed/hosting, Developer ID/notarization/stapling, native
build identity, trusted freshness and clean-machine installed acceptance remain
release gates. This source increment does not close OPS-01 or OPS-04.

Nine synthetic tests are authored for signatures/domain separation, strict
bounds, original UUID recovery, generation/build floors, native compatibility,
rollout boundaries, schema rollback requirements, actual backup authentication
and damaged current heads. They have not yet run. Central qualification:

```sh
CARGO_BUILD_JOBS=1 node scripts/native.mjs cargo test -p codeswitch-orchestrator --lib release_update:: --offline -- --test-threads=1
CARGO_BUILD_JOBS=1 node scripts/native.mjs cargo clippy -p codeswitch-orchestrator --all-targets --all-features --offline -- -D warnings
```
