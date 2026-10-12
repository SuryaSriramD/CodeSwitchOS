# Passive release compatibility resource

This source checkpoint adds a producer and a native reader for the capabilities of an actual app/helper pair. It does not install, launch or sign anything, bind a store backup, or enable rollback. Production release/publisher trust remains unprovisioned.

The app and runner retain fixed 128-byte Mach-O sections, `__DATA_CONST,__csapp` and `__DATA_CONST,__csrun`. The app stamp uses its own Cargo package version and the actual storage schema, indexed-record format and journal-format constants. Both stamps use the native runner protocol constants. No metadata command is run, so an older binary cannot fall through to normal startup while being inspected.

The stamp explicitly separates the indexed record format from the default journal format, the activation journal format and recognized journal formats. Recognizing journal format 3 does not authorize ordinary consumer activation. `ordinaryActivationSupported` remains false. Data's activation checkpoint supplies `DIRECT_CHAT_JOURNAL_DEFAULT_FORMAT`, `DIRECT_CHAT_JOURNAL_ACTIVATED_FORMAT` and `SUPPORTED_DIRECT_CHAT_JOURNAL_FORMATS`; integrate that prerequisite before compiling this checkpoint. Schema remains 7. The schema minimum records the supported original schema/migration range, not permission to restore or open an arbitrary store.

The packaging wrapper selects the existing supported `aarch64-apple-darwin` target explicitly for Tauri builds and hands the exact app output and staged helper paths to `beforeBundleCommand`. Before compilation it resets the generated resource to a deliberately invalid `not-built` placeholder. The hook reads each real artifact's thin arm64 Mach-O load commands, exactly one nonzero `LC_UUID`, and exactly one capability section. It bounds load commands to 1 MiB/1,024 commands and the section to 128 bytes. It permits a regular data section with optional no-dead-strip attribute; links, zero-fill and instruction sections are refused. It reads at most the bounded header/commands/stamp, never the whole executable. Metadata stamps before/after reject path replacement or changes during packaging observation. The helper and app must match the configured version and protocol set.

The hook creates `resources/release-compatibility.json` atomically before bundling. Existing IDE resources are unchanged. The expected in-app location is `CodeSwitchOS.app/Contents/Resources/resources/release-compatibility.json`. The resource must be included in the app signature envelope by the later distribution signing process. Its presence alone does not prove a signature or a release build.

After the original live previous-bundle owner has completed the fixed source/copy signature checks, `PreservedPreviousBundle::compatibility()` reads the original held app/helper/resource descriptors and compares the resource to both actual binary UUIDs and capability sections. It revalidates the original source, copied tree, original receipts and native owner before and after the read. Missing legacy metadata returns no compatibility observation. Malformed, placeholder, stale, foreign or unsupported metadata fails closed. Serialized observations cannot recreate the owner or prove backup/source compatibility.

Remaining producers/gates:

- The storage-owned backup handoff must retain the actual application lock and selected store identity, bind an original upgrade UUID, quiesce live native owners, publish/authenticate the package once, and keep the source fenced through replacement. A serializable backup summary cannot supply this capability.
- Compatibility must be evaluated against that exact backup's authenticated schema and journal/activation state. Current ordinary activation support is false.
- A final installer must consume live candidate/previous-bundle/backup capabilities under an exact preview acknowledgment, recheck current release/publisher policy and physical identities immediately before replacement, preserve uncertainty on interruption, and retain the original launch-health owner. None of those replacement or launch effects are performed here.
- Central native compilation, actual Mach-O section retention, the before-bundle resource destination, real signed app/helper verification and signed release qualification remain required. Only disposable JavaScript fixtures were executed in this checkpoint.

Validation selectors: `release_update::compatibility::tests` (5 new native tests); `build_compatibility::tests` (1 new helper test); existing `release_update::bundle::preservation::tests` now checks missing legacy metadata; `node --test scripts/release-compatibility.test.mjs scripts/runner-packaging.test.mjs scripts/release-archive-preflight.test.mjs` (23 fixture tests).

## Request-index format compatibility (12 October 2026)

The current schema is 9. Newly compiled app/helper stamps use CSWBUILD-CAPS-V2, payload version2, and the same128-byte bounds. Bytes89–96 carry the application's actual SUPPORTED_REQUEST_CLAIM_ARCHIVE_FORMATS mask (bitN means formatN); helper data capabilities remain zero. Native and packaging readers independently accept exact V1 or V2 layouts. The current application still opens only request format1; typed reviewer decoding does not activate format2.

V1 observations omit recognizedRequestClaimArchiveFormats and remain unknown, even for schema9. V2 resources use format2; legacy-only resources keep format1 and their serialized fields. Unknown bits, inconsistent magic/version, nonzero helper data masks and unbound JSON capability changes refuse. No existing app or store is modified.

The live verified-backup owner now retains the actual request_claim_archive value read from its keyed, schema-authenticated package. Install-input comparison requires explicit support by both the previous and candidate binaries. Missing legacy capability, missing package format or a format mismatch adds RequestClaimFormatUnsupported. Equal schema numbers cannot remove that blocker. The installer and rollback execution gates remain separately incomplete.

Seventeen JavaScript compatibility/identity checks passed with exact file digests in [the evidence record](verification/product-completion-20261008/release-request-format-20261012/result.json). New native stamp/decision/package assertions await the next frozen native batch.
