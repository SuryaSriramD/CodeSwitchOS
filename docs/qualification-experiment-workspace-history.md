# Experiment workspace history

Connections contains a read-only **Experiment workspace history** panel. Its only action is **Refresh workspace history**. It never automatically reads, reserves a slot, starts allocation or preparation, probes a runtime, requests Stop, cleans up, or releases resources. Browser preview rejects the API without invoking native code or supplying simulated evidence.

## Native read contract

`get_experiment_workspace` takes no arguments and returns `ExperimentWorkspaceView`. The native broker derives the app-wide reservation itself under the current core's dispatch gate. It authenticates the original capacity receipt and the bounded workspace journal, including command/event associations, the contiguous journal prefix, and absence of orphan journal records. The result contains no native paths, credentials, account data, or effect owner.

The three response states are exact:

| State | Reservation revision | Reservation | Journal |
| --- | --- | --- | --- |
| `empty` | 0 | absent | absent |
| `reservedWithoutJournal` | 1 | original reservation | absent |
| `savedJournal` | 1 | original reservation | latest authenticated journal snapshot |

The reservation source command is `qualification-experiment-capacity-reserved-v1`, at revision 1. The user's original reservation command is a separate UUID. Journal sources use `experiment-workspace:{experimentId}:{revision}` and a matching revision between 1 and 8. The original reservation core remains immutable. `readCoreInstance` and `readCoreGeneration` identify the current authenticated reader and may change after a core restart.

## Display and retention

The UI copies only fixed, bounded DTO fields before retaining or comparing them. It validates canonical nonnil UUIDs, distinct reservation IDs, safe integer bounds, fixed disk policy, digest lengths, source identities, state/phase consistency, and monotone revisions, progress and saved observations. It permits skipped reads along the journal's allowed transition graph. The same journal revision cannot change its source or content. A later core reader does not replace the original reservation identity.

One latest verified snapshot per API is weakly retained across navigation. Each component fences in-flight responses against its current API, browser mode and request epoch. An unmounted or superseded response cannot update this cache. Failed or inconsistent refreshes preserve the previous verified snapshot and original IDs, with a generic error and the original read time. Reads do not accumulate pages or arbitrary payloads.

Reservation-time `nativeEffectsStarted: false` and `capacityPhysicallyAllocated: false` belong to the separate capacity panel's original reservation facts; they are not current workspace assertions. The history panel displays later journal progress independently. A 256 MiB policy reservation is not physical disk allocation. An absent journal does not establish absence of an owner or native effects. Observation digests do not establish current physical state. **Stop recorded** includes backend uncertainty and does not identify a user action or prove native termination, quiescence, cleanup, or release. Prepared evidence never enables execution or qualification.

## Validation scope

Focused frontend tests cover explicit-only reads, all saved phases, original versus reader core after restart, missing journal semantics, malformed/source-inconsistent responses, monotone observation retention, API/browser/unmount races, bounded snapshot replacement and navigation, native no-argument IPC, and browser rejection. These tests use synthetic response fixtures and make no native workspace, Keychain, APFS, provider or model calls.
