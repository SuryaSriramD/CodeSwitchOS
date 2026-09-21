# Held configuration after runtime startup

The additive workspace observer reads the configuration retained by the original experiment owner. It does not launch a runtime, modify files, adopt paths, reconstruct an owner, release resources, or establish containment or quiescence. The existing strict prelaunch `HeldExperimentConfiguration::verify()` is unchanged: extra runtime files still invalidate that pristine seal.

## APIs and budget

`verify_fixed_configuration(&VolumeOperationOptions)` checks the original parent, four held directory objects and literal ancestry, private `0700` anchor modes, and the original `provider-home/config.toml` object, `0600` mode, single link, owner, exact bytes and digest. The configuration root still has exactly the three fixed child directories. Their timestamps may differ from the pristine observation because runtime descendants were created. The config filename must retain its exact spelling, including on case-insensitive filesystems.

`observe_runtime_state(&VolumeOperationOptions)` first performs those checks, then reads two bounded inventories beneath `home`, `provider-home` and `runtime-tmp`, excluding the fixed config file. It compares both inventories and directory stamps, repeats the fixed checks, and returns a data-only `ExperimentConfigurationRuntimeObservation` only after the last cancellation check. `fixedNodes` and `baselineObservationDigest` identify the original verified configuration; `generatedNodes` describe current metadata. Deserializing either record cannot reconstruct the held object.

The caller passes its original sticky cancellation token and the remaining time from its absolute operation budget. Each read clamps that remaining duration to a 30-second local ceiling. Expiry cancels the shared token; neither API clears Stop or rearms the caller's absolute deadline. The primitive cannot validate that the caller supplied its original token or truthful remaining duration, so that remains the original orchestrator owner's responsibility. `max_output_bytes` is unused because no helper is invoked. Checks occur before filesystem calls, between directory entries and 4 KiB config reads, between inventories, and before return. A syscall already in progress cannot be interrupted.

## Bounds and supported metadata

The generated inventory has fixed limits: 256 nodes, depth 16 beneath the fixed runtime roots, 64 KiB cumulative literal relative-path UTF-8 bytes, and 64 MiB summed declared regular-file lengths. The five fixed nodes are separate. All additions use checked arithmetic. Sparse-file logical lengths count in full; generated file contents are never opened or read. Enumeration and recursion also have fixed entry/depth bounds. Oversized, unsupported, changed or incomplete observations fail rather than returning a truncated success record.

Traversal uses held descriptors, `openat` and `fstatat` with no-follow flags. Generated files and directories must remain on the original device and belong to the current user. Regular files must have one link. Symlinks, sockets, FIFOs, devices, set-id modes and sticky regular files are unsupported. Ordinary permission bits, including `0644` files and `0755` directories, and sticky directories are recorded as metadata; they do not have to use the fixed anchors' private modes. The original `0700` ancestors remain required. This policy does not prove inherited ACL behavior or access isolation.

Names are literal UTF-8 components; non-UTF-8, control-character and directional-control names are rejected with a fixed diagnostic. No generated content or raw native diagnostic is persisted in the observation. Generated metadata includes names, identities, modes, ownership, link counts, sizes and modification/change timestamps. The digest binds this metadata, not generated file bytes. `generatedContentsObserved`, `executionAvailable` and `quiescenceVerified` remain false; `metadataCoverageComplete` is true only for a successfully returned bounded inventory.

Repeated matching reads are not an atomic snapshot. External processes can modify files after a check, and metadata equality does not prove content equality or absence of writes. The caller separately authenticates original reservation/configuration provenance, mount/application-lock ownership, the immutable canary fixture, measured files, current core and native channel receipts. Requested configuration is not effective runtime containment evidence.

## Failure and verification scope

Every failure retains the original configuration descriptors in the borrowed owner. Temporary read descriptors close normally. No failure or Drop removes generated files, config, directories, or other effects; no failed result provides execution or cleanup authority.

All 25 focused tests passed, covering pristine compatibility, normal generated permissions, exact config and ancestor substitution, unsupported types/links/names, all bounds and checked overflow, cancellation/deadline propagation, read drift, strict serialized data, and retained effects after failure/Drop. The full workspace library regression passed 166 tests with two intentional skips, including these 25. Strict workspace/orchestrator Clippy across all targets/features and the full-copy format check passed.

The initial focused run passed 24 tests and failed during non-UTF-8 fixture creation because APFS rejects that filename. The final test exercises the same directory-entry decoder directly for non-UTF-8 input, then uses a real filesystem control-character name. The initial failure and all final logs are retained in the component handoff.

New tests use temporary local directories and synthetic file changes only. Existing workspace regressions include synthetic helper/crash processes; the opt-in encrypted APFS test and standalone internal crash-child entrypoint remain skipped. No installed provider, Keychain or real APFS volume operation ran. These component tests do not qualify native App Server, APFS, Keychain or provider behavior.
