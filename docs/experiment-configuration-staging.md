# Original-owner experiment configuration staging

This phase writes only private configuration resources for the fixed V2 sidecar recipe. It creates no canary request, RPC frame, runner launch, process, model authority or qualification. App Server startup remains uncontained. There is no desktop Start endpoint.

## Original owner and companion journal

`NativeExperimentWorkspaceOwner::advance_configuration()` advances one transition on the original live owner. `configuration_record()` exposes its last acknowledged historical record; `configuration_persistence_pending()` reports an immutable pending commit. Existing `request_stop()` and `stop_token()` retain the same sticky cancellation token. There is no constructor from history, public staging backend, owner clone, mount reopening, automatic retry after restart or cleanup.

The first call requires that exact owner's acknowledged `PreparedEvidence`, no pending workspace commit, a fresh current core/reservation and original prepared resources. The reserved candidate must match every current fixed V2 command/environment/configuration/permission/test component, profiles, provider/version metadata and enabled surfaces; the measured runtime/helper identities must still match. This is a file-identity check, not a new byte measurement, observed runtime version or executed-image claim. New staging can reject an older candidate after a source-bound recipe change; existing saved histories remain readable.

Configuration uses a separate projection `qualification.experiment.configuration.v1.<experiment>` and immutable command IDs `experiment-configuration:<experiment>:<revision>`. Its event domain is per experiment. The original workspace record format, eight-revision cap and original preparation receipt are unchanged.

The companion has at most four revisions:

1. `Intent` binds the original reservation/core/experiment identity, exact original PreparedEvidence command/event/global sequence/revision and preparation digest, current V2 recipe, concrete paths, parent physical identity, fixture seal and exact component hashes.
2. `StagingStarted` durably records that the bounded staging attempt may begin.
3. `StagedEvidence` records the observed private tree, or `ReconciliationRequired` retains uncertainty after an attempted failure, Stop or caught panic.
4. A later Stop after staged evidence appends `ReconciliationRequired` while preserving the earlier observation. Stop at Intent produces `StoppedBeforeStaging` without creating the configuration child.

The separate journal does not silently rewrite the original preparation history. An explicit call to the older workspace advance API may still append its already-supported Stop transition; the companion authenticates its immutable original PreparedEvidence receipt even after that transition. New physical staging requires the exact original prepared head still current.

Before any new physical operation, the existing Store dispatch gate protects current authority and exact saved heads through the callback. The callback calls no Store service. Each effect is attempted once, after its durable Started acknowledgment. A storage retry first acknowledges the identical retained pending record and never repeats filesystem work. A successful effect with a lost acknowledgment keeps its original file/directory handles and exact staged payload; a subsequent Stop is a separate record after acknowledgment recovery. A new core can read history but cannot publish through the old owner or reconstruct resources.

Reads authenticate the original command result, exact event and transition chain. Bounded inventories require exactly the companion's receipt IDs and scoped events: at most five entries are read to detect overflow beyond four. Missing heads with receipts/events, unknown revision commands, orphan/later events, changed payloads and rolled-back heads fail closed. No historical read creates execution authority; `executionAvailable` is always false.

## Fixed physical layout

The original held mounted parent is retained and revalidated. The pristine `codeswitch-qualification-fixture/` remains unchanged. An exclusive sibling is created:

```
codeswitch-qualification-configuration/   0700
  home/                                 0700
  provider-home/                        0700
    config.toml                         0600
  runtime-tmp/                          0700
```

`HeldExperimentConfiguration::from_held_parent` clones the already-held verified descriptor and performs no effects. Its single `stage` call accepts bounded TOML bytes, never a relative path, file list or child name. This workspace primitive provides no mount or core authority; only the sealed native owner composes it with the original mounted volume and journal. Existing children are rejected, never adopted. File and directory creation uses fixed FD-relative names and exclusive/no-follow opens. Each successfully obtained descriptor is stored before later validation, writes or sync; failure before a child descriptor can be obtained leaves the original parent/mount as the reconciliation anchors. Drop closes handles and never deletes, detaches or releases resources.

Verification checks canonical original paths against retained descriptors, same device/current owner/private modes, single-link regular config file, fixed parent-child relationships, exact bounded directory contents and exact config bytes. A five-node observation binds physical identities, modes, byte count and hash. Substituted same-byte files, hardlinks, symlinked parents/children, extra files and directory changes invalidate the observation. These are finite observations, not an atomic snapshot against a same-user mutator. Future native work must reauthenticate the original resources before use. This exact five-node check is a pristine prelaunch seal: runtime-created home or scratch files invalidate it. A later execution phase must define separate post-run anchor/config observations instead of weakening this check or claiming the original seal remains current.

The fixed fixture's `PrivateCache` and `PrivateTemp` remain its original `cache/.keep` and `tmp/.keep` targets. `RuntimeTemp` and `TMPDIR` refer to the separate configuration `runtime-tmp/`; no runtime-cache environment variable is introduced. HOME and CODEX_HOME refer only to the new empty home and provider-home. No credential file is copied or created.

## Deterministic TOML and path bindings

The serializer emits the fixed V2 recipe fields and profiles in a fixed order, quoting keys/values and producing at most 64 KiB. Paths are derived only from original prepared resources and the reserved measured files. They are bounded to 4096 bytes and reject controls, ambiguous spelling, backslashes, colon aliases and glob metacharacters `* ? [ ] { }`. TOML quoting does not neutralize provider glob interpretation, so dynamic physical paths cannot use that syntax. The fixed recipe's deliberate system-temp glob rules remain allowed. Resources under those fixed system-temp denials, overlapping executable/resource paths and the old unresolved interpreter-root slot are rejected.

The binding hashes exact UTF-8 TOML bytes, the complete concrete command/environment/profile mapping, parent physical identity, pristine fixture seal and recipe provenance. Component names are data descriptions; no `RunnerLaunch`, native permit or command/exec request can be obtained from them. Configuration files are intended settings, not observations of effective provider controls.

The reviewed synthetic-path example is `crates/orchestrator/tests/fixtures/experiment-configuration/sidecar-v2.toml`. Its test compares exact generated bytes and independently compares common root tables, builtins and glob denials against the retained native configuration with SHA-256 `608190680a9cc0098949b2607202eb15d751b9c3d4e6ed2b4b5bc8e55a076b32`. The locked TOML parser is a test-only dependency. Existing pinned schemas describe RPC shapes; parsing and fixture equality do not establish that a current provider accepts or enforces this new configuration.

## Stop, deadline and remaining work

Staging has its own fixed 30-second budget on the same original Stop token. It does not reset or reuse the finished preparation budget. Its retained deadline bridge cancels that token; completion/Drop wake the bridge without a blocking join. Checks occur before filesystem mutations, bounded observation phases and original mount/app-lock/pristine fixture validation. An in-progress filesystem syscall cannot be interrupted, and required uncertainty publication can occur after cancellation. Errors and caught panics retain the original native owner and partial stager and disclose reconciliation.

Actual APFS/Keychain/provider acceptance, concrete canary request generation, launch/session ownership, process containment, positive controls, effective configuration, credential/network behavior, quiescence and resource release remain separate. All authored tests use synthetic filesystem resources and injected key/volume boundaries; native provider services are not invoked.

## Verification status

All 27 new tests passed: eight physical stager, five serializer and fourteen companion journal/original-owner tests. Affected checks also passed: workspace library 109 (one opt-in APFS fixture and one crash-child entry ignored), experiment workspace 52, reservation ledger 10 (one ignored crash child exercised by its parent), V1/V2 recipes 13 and the cross-crate fixture contract. Strict workspace/orchestrator all-feature/all-target Clippy passed. The post-lint nineteen-test core rerun and whole-copy formatting check also passed; exact logs are recorded in the source-bound handoff.

Tests cover preserved pristine fixtures, strict layout/identity checks, partial retained effects, exact TOML/historical semantic comparison, glob-path rejection, current-core fencing, immutable lost-ACK recovery, no repeated physical operation, orphan/later evidence, restart history, independent deadline and caught-panic reconciliation. Independent physical-source review found no remaining confirmed issue. Root review identified dynamic glob expansion and missing orphan/later evidence checks; both fixes passed their regressions.

Initial logs are retained: an empty filename-based test filter/stale shared artifact, a missing callback borrow in test code, stale runner metadata, and visibility of reused test-only associated types. Strict Clippy first reported two needless borrows in event constructors; these were removed without changing event bytes. No behavioral test failed, no deadline/assertion was relaxed, and no actual native provider, APFS or Keychain service was invoked.
