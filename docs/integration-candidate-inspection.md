# Exact integration candidate inspection

`IntegrationCandidates::inspect` opens one saved candidate at an explicit revision and merge digest. It authenticates the originating project, immutable receipt, common baseline and both exact artifact pins, decodes encrypted archives, repeats the existing merge, and compares the complete frozen merge record. It does not read live repositories or replace a pinned artifact with a newer version.

The returned `AuthenticatedIntegrationInspection` retains immutable source bytes, the computed merge, a sorted change manifest and the original cancellation token. It is not serializable. Existing candidate records and their hash format are unchanged. An inspection digest binds version 1, the exact candidate receipt/source, display limits and every manifest entry. This digest identifies a view; it is not approval, a passed check or application authority.

## What the user can inspect

For a clean candidate, the manifest contains every baseline-to-candidate change. It distinguishes additions, content changes, removals and executable-mode-only changes. Baseline, left worker, right worker and merged fingerprints retain exact SHA-256, Git blob identity, byte count and mode.

For a conflicted candidate, the manifest contains the union of changed worker paths and all conflicts, including directory/file collision roots. Each side remains independently inspectable. There is no merged side anywhere when the overall candidate is conflicted; a conflict-free path does not imply a partially approved candidate.

Pages contain at most 64 entries and use an explicit candidate-bound inspection digest and offset. An entry payload budget of 1 MiB can end a nonempty page early; the cursor names the next full entry. A single oversized entry fails explicitly. No change is silently omitted. File requests use an opaque manifest entry ID, never a renderer-supplied path.

Each file side returns complete exact UTF-8 text only if it is at most 64 KiB and contains no control characters other than LF, CR and tab. BOMs, CRLF and Unicode remain unchanged. Binary, unsupported text and larger files have explicit labels and exact fingerprints; no lossy or truncated preview substitutes for original bytes. Up to four text sides total 256 KiB before JSON escaping.

## Scope and retained resources

Every summary/page/file request rechecks the current reader core, registered originating project, current saved record/index and original immutable input provenance. A changed plan does not erase history or grant new eligibility. An old core cannot read through the service. The original Stop token permanently disables the retained inspector; a caller cannot replace it in a later read.

The desktop broker must retain at most one inspector and run decoding/computation away from the UI thread. The raw file-byte bound is four existing 256 MiB input/candidate limits (1 GiB), plus bounded archive/manifest metadata and allocation overhead. Conflicted results retain only three trees. This is not a 1 GiB total process-memory claim. Fingerprints and metadata hashes stream rather than constructing another complete JSON representation; metadata hashing has a 128 MiB ceiling. Individual bounded blob/SQL/hash operations are not preemptible. Cancellation is checked between source reads, file hashes, metadata writes and returned results.

Closing an inspector drops immutable memory. It does not stop a worker, release a writer or settle a managed resource. Fresh inspection can reconstruct historical data from authenticated archives; it cannot reconstruct a live execution owner.

## Verification scope

The isolated component passed **92 unique Rust tests**: ten new encrypted-pipeline inspection tests, 24 candidate regressions, 31 workspace-preparation regressions, four archive tests and 23 merge tests. Strict workspace/orchestrator Clippy passed for all targets and features. All 376 recorded inputs remained unchanged during those runs. The initial formatting check failed because four files used Rust 2024 formatting; a reviewed Rust 2021 formatting-only correction passed the final formatting check. Behavioral tests and Clippy apply to the pre-format checkpoint; the final checkpoint differs only by that mechanical formatting correction. Four actual Rust DTO fixtures were exported for desktop wire-contract tests. The [component report](verification/integration-candidate-inspection-component-20260917.json) preserves both checkpoints, the failed formatting attempt and the successful correction. There is no provider, APFS, Keychain, check execution or original-checkout write in this component.

The full product still requires actual combined checks, exact user approval and journaled application as uncommitted working-tree changes. This view supplies the inspection data for that workflow; it does not close those remaining steps.
