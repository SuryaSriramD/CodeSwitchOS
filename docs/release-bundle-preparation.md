# Original local release preparation

This source checkpoint adds local extraction and signature/identity checks to
the retained artifact owner. It does not install, replace, launch or sign an
application. Native compilation and the new native tests are pending central
validation. Production bundle trust is deliberately unprovisioned.

## Qualified archive contract

The supported target is `aarch64-apple-darwin`. A single gzip member contains
plain USTAR directories and regular files, beginning with `CodeSwitchOS.app`.
Parent directories must precede their children. The native reader does not call
`tar::Archive::unpack`: raw iteration rejects PAX/GNU extensions, sparse and
special entries, symlinks and hardlinks before interpreting their bodies. It
refuses non-ASCII names, traversal, alternate roots, repeated/case-aliased paths,
AppleDouble names, privileged modes, hidden tar tails and additional gzip
members. A complete two-block zero tar terminator and valid gzip CRC are required.

Bounds are 10,000 entries, 32 path components, 256 path bytes, 2 MiB aggregate
path bytes, 1 GiB per file and 2 GiB aggregate file data. Decoded header/padding
overhead is separately bounded; ordinary tar terminal padding is at most 10 KiB.
Writes use 64 KiB buffers. Compressed size and SHA-256 must still equal the signed
original artifact; the original held file metadata must remain unchanged.

This format was checked against the retained candidate at
`~/Applications/CodeSwitchOS Candidates/core-beta-20261006-cf624af/CodeSwitchOS.app`:
238 entries including the application root, 234,111,222 regular-file bytes,
120-byte longest archive path, and no symlinks, hardlinks or special files. Read-only
header checks also confirmed that both its app and helper are thin arm64 executables
with the supported CPU subtype. This is format evidence, not signature or public-release qualification.
The new `scripts/release-archive-preflight.mjs` performs this metadata preflight
without writing an archive or changing the bundle. Its three synthetic Node
tests passed. Future bundles with frameworks or linked resources must fail the
preflight until a separately reviewed packaging/link contract supports them;
resources must never be silently dropped or dereferenced.

## Original ownership and recovery

`ArtifactStage::prepare_bundle` borrows the original live Verified stage and its
held descriptor. `ReleaseDownload::prepare_bundle` delegates only after its
original body completed. Neither method accepts a pathname or saved receipt as
a way to adopt an existing file. Native publisher trust is an in-process fixed
anchor, distinct from release-manifest and runtime-policy trust; IPC cannot
provide a key, team or helper identifier.

Before directory creation, the original stage UUID obtains a durable preparation
intent bound to its authenticated stage/manifest, version, actual current core,
measured watchdog and fixed tools, staging directory, native publisher and an
owner nonce. Application-owned inventory authenticates the intent/result and a
bounded 64-entry spent-ID index. There is no eviction or storage migration. The
original stage continues to retain rollback bundle and authenticated-backup
references; preparation does not relabel them as preserved or upgrade-bound.

Extraction uses exclusive `mkdirat`/`openat`, held parent descriptors and
`O_NOFOLLOW`. Created directories are mode 0700; files are 0600 or 0700. No
archive owner, timestamps, xattrs or privileged bits are applied. Actual file
writes, directory creation and command launch/poll are guarded by the original
receipt, current eligible manifest and current core immediately before the
effect. Stop is sticky. The original tree/partial file and any original watchdog
child remain held while their live owner exists; a failure leaves partial paths
for inspection, never for adoption. Failure before a newly created directory FD
can be retained still leaves the UUID fenced and cannot authorize reopening it.

One original submission may produce one frozen terminal record. Lost claim ACKs
can be reconciled by the same retained owner before its first effect; lost result
ACKs only reread/recommit the exact frozen terminal identity. Missing/corrupt
evidence, a missing live owner, failure or cancellation cannot cause extraction
or a verification command to repeat. Failure records remain `RecoveryRequired`,
with a sanitized interruption/validation-or-effect classification. No command
diagnostics, URL queries, credentials or candidate output are persisted.

## Native checks and mutation resistance

Both the app executable and bundled runner must have a thin little-endian arm64
Mach-O executable header. Universal, x86, arm64e and script replacements are
outside this exact target contract. The original watchdog invokes only the
measured fixed `/usr/bin/codesign` and `/usr/bin/plutil` tools. Private protocol 7
binds the actual core, original stage UUID, manifest digest and one of six steps;
older protocols and project/inference scopes cannot decode it as that authority.

The app and helper each require successful `codesign --verify --strict
--all-architectures -R ...`; the app also uses `--deep`. The evaluated requirement
requires an Apple-anchored Developer ID chain/application certificate, the exact
native Team ID and exact code-signing identifier. App identity is fixed to
`dev.codeswitchos.desktop`; the helper identifier must be provisioned explicitly.
This uses the Developer ID terms documented in Apple's
[TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements),
not verbose display text. It deliberately excludes Apple Development, ad-hoc
and Mac App Store signing. Four fixed plist extractions require string-typed, exact bundle ID,
executable name, APPL type and signed release version. Every result requires
original process exit 0, complete bounded capture and exact expected stdout.

Each command has a 30-second watchdog runtime, 500 ms heartbeat, zero Stop grace
and 4096-byte capture. Preparation has a five-minute cooperative deadline.
Cancellation retains the original child for cleanup; matching early stdout is
never sufficient. These limits do not promise to interrupt an uninterruptible
kernel syscall. No candidate executable is run.

The tree is sealed before checks using file hashes and device/inode/mode/size/
mtime/ctime stamps. Parent/root stamps, exact child sets, descendant directory
stamps, full file hashes and unchanged tool measurements are checked around the
verification sequence. Directory rename/restoration is refused even if final
bytes and inode match. A successful receipt is historical preparation evidence,
not a filesystem capability or install authorization. Future replacement must
recheck the original held tree and current manifest/trust immediately at its own
effect boundary. Same-user/root hostile mutation immunity is not claimed.

## Dependencies, validation and remaining gates

The two direct parser dependencies were already in the lockfile: `tar =0.4.46`
without default xattr features and `flate2 =1.1.10` with the pure Rust backend.
Offline metadata resolution added no package versions or downloads. Upstream
declares Rust 1.63 and 1.67 respectively; workspace Rust 1.88 execution remains
the integrator's separate compiler gate. Relevant primary contracts are
[raw tar iteration](https://docs.rs/tar/0.4.46/tar/struct.Entries.html) and
[single-member buffered gzip](https://docs.rs/flate2/1.1.10/flate2/bufread/struct.GzDecoder.html).
The fixed gzip implementation bounds each optional filename/comment field and
the extra field at 65,535 bytes; no unbounded extension allocation is admitted.

New unrun native fixtures: 12 extraction/journal/policy cases, 3 original-child
watchdog cases and 1 protocol-purpose case. Synthetic successful completion
injection tests durable result recovery only; it is not codesign qualification.
The three watchdog cases substitute a deterministic local Python child in test
code only, and invoke no signature tool. The orchestrator selector
`release_update::bundle` includes all 15 cases; the separate runner selector is
`protocol::tests::release_preparation_v7`. The full release suite should include
the prior planner/staging/download tests. Run with the native wrapper's prepared
watchdog, jobs=1 and test-threads=1, then strict workspace Clippy.

Still required before installation: a provisioned production release key and
Developer ID team/helper identifier, an actual signed publisher artifact with
the supported packaging contract, signature/Gatekeeper/notarization qualification
on that artifact, original upgrade/backup binding and preserved rollback bundle,
schema-compatible authenticated restoration, atomic replacement, retained launch
health and rollback qualification. None is inferred from this preparation result.
