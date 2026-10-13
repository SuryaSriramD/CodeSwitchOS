# Integration workspace exact originals and ownership

Source-only patch against `cfbb0bdcb620c56dbf5819e82ed45a13e32fe126`. The one real `IntegrationWorkspaceOwner::flush_pending` publisher now inventories its exact retained project, primary command and progress event. First publication also owns its immutable candidate/workspace binding and binding event. Fixed command IDs, five phases, current source/volume/Core guards, original acknowledgment recovery, Stop, lifecycle and materializer behavior remain unchanged.

New journals declare optional `inventoryVersion: 1`; the field is absent from genuine legacy bytes. A successor to a legacy original declares its own new inventory without retrofitting the old receipt. Marker and declared inventory are checked against the authenticated original P/Q/private evidence, so erasing all inventory or the public marker cannot select a legacy fallback.

The closed lower reader derives only the five fixed `integration-workspace:<workspace>:<revision>` originals. One chain read uses one database snapshot and a 32 MiB / five-second aggregate budget. Public sizes are bounded before decoding; exact primary, first immutable binding, event contents, protected write footprints and inventory are authenticated. Missing public originals with protected survivors refuse. All five probes run even when the public mutable head is older, preventing hidden later originals from being treated as absence. `None` is only a fixed-original observation, never namespace or unused-ID authority.

Historical variable candidate/project/team/volume guard lists were not stored separately. This reader joins their saved original fingerprint to protected Q, fixed writes, companion and events; it does not reconstruct unknown old guards from current heads or authorize another write. Existing live owners still revalidate their actual sources and guards before effects. Historical reads create no materializer, grant, allocation, settled lifecycle or release permission.

The actual source candidate is authenticated before inventory publication. Its genuine `frozen_record` BlobRef is a direct physical reference with its authenticated hash and byte count. Source workspace, destination integration workspace, candidate and volume entries are logical links with no fabricated sizes. The small binding companion and binding event contain only their own candidate/destination links. These records do not establish transitive archive-blob reachability, verify files physically or authorize cleanup; other unowned families and legacy records remain explicit limitations.

Six lower encrypted-store groups cover all five originals, later Core/head and cold reads, the unchanged legacy recipe, exact first companion, P/Q/private/marker/inventory damage, hidden later receipt and bounded future probes. The lower fixture uses actual BlobStore bytes but its synthetic journal fields remain historical-only. Two added upper tests use the real candidate producer and retained integration materializer: full five-phase attribution/cold read/no-repeat, and original phase-one lost ACK followed by missing public or declared inventory with no materialization or extra native/database effects. Existing phase-by-phase retry and recovery tests remain.

Storage reviewed lower production and all six lower groups. Connections reviewed upper production and the two actual-owner groups. All six Rust files pass rustfmt; standard `git apply --check --whitespace=error` passed against the exact base. No Cargo/native tests ran in this agent.

Focused central selectors, checked against actual module declarations:

- Storage: `execution_receipts::integration_workspace::tests` (6 declared tests).
- Orchestrator: `worker_artifact::tests::integration_candidate::integration_workspace` (34 declared tests, including 2 additions).

Counts are source declarations, not execution results. Central validation must report nonzero executed tests. The only shared source merge is the additive `execution_receipts.rs` child declaration; preserve independently added artifact/experiment/coordinator modules. No schema, activation, protocol, new initializer or current-proof selector is introduced.
