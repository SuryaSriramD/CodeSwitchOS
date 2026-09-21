# Skills ownership and blob references

New Skills imports and desired scope changes atomically attribute their registry projection, immutable command and original event to the originating project. Each of those records contains the complete saved registry, so every stored bundle remains an explicit encrypted-blob reference. Disabling or rolling back a skill does not erase a saved version or its history.

References use the actual content-addressed blob hash and serialized bundle size, not a renderer path or only the skill version hash. Sorted references are deduplicated by blob identity; conflicting sizes for one identity reject the write. Identical bundles imported by two projects remain shared resources in the storage inventory.

Original command recovery still authenticates the saved domain receipt before any new write. Pre-inventory commands retain their exact legacy receipt and remain visibly unmapped. A subsequent mutation can attribute its new full registry without reclassifying older commands or events. Failed SQL commits publish no ownership mapping; blobs staged before failure may remain unreachable and require separate physical reachability reconciliation.

This mapping supplies evidence for the future deletion workflow. It does not erase records or blobs, settle live resources, remove exported files, classify provider-owned stores, complete other domains, or make deletion confirmation available.

## Verification

The corrected component passed **40 Skills tests** (33 existing and seven new) and **27 storage-inventory tests**, plus strict orchestrator all-target/all-feature Clippy and whole-copy formatting. All 700 recorded inputs stayed unchanged during each run.

The first Skills run passed 37/40; three new assertions incorrectly used event UUIDs for inventory record IDs. The inventory keys events by SQL sequence. The test-only correction uses the original authenticated event sequence and includes that event in the reopen comparison; production code is unchanged. The initial failure and both source checkpoints remain recorded.

Tests cover exact projection/command/event ownership and blob size/hash, complete version history through disable/rollback, sharing across two projects, actual encrypted-store close/reopen and lost acknowledgment, failed SQL with an unclaimed staged blob, unchanged legacy receipt recovery, and changed-request replay rejection. These are focused component checks; complete assembled application and packaged deletion workflows remain unverified.
