# Learning data lifecycle fences

The native proposal preview retains its original project lifecycle generation and authenticated lifecycle revision. A newly active generation or changed lifecycle head requires a fresh preview. This state is process-local; it is not accepted from the renderer or reconstructed from a saved proposal.

Fresh proposal staging checks the original scope, source evidence and lifecycle while holding the Store dispatch gate across the actual metadata and optional Skill-bundle blob writes. Final publication rechecks the same retained lifecycle and binds its current guard in the original atomic ledger commit. Deletion that wins before content writing prevents those writes. Deletion after a completed blob write prevents publication; unlinked encrypted content remains for the separate authenticated reachability/cleanup workflow. It is not immediately deleted or treated as another project's unused data.

An exact already-committed request still returns its authenticated original receipt before fresh-admission checks, including while deletion is pending. Recovery neither rewrites missing blobs nor generates a new command identity.

The legacy evaluation ledger now checks an active authenticated project lifecycle for every mutation under its actual commit gate, including preparation records, claims, promotion and rollback. Output linking additionally retains its original lifecycle-generation comparison. Read-only historical ledger access remains separate.

Four proposal regressions cover preparation/write boundaries, changed active generations and revisions, unlinked content after a deletion race, and exact receipt recovery without restoring removed bytes. Two evaluation regressions cover deleting/deleted write refusal and the existing frozen output generation. Source review passed; the next assembled native run must execute them.

This increment does not complete evaluation copy provisioning, check subprocess admission, future context revalidation, legacy ownership partitioning, deletion or cleanup. Original Stop signaling remains independent of this positive-write fence. No user store is opened, migrated or deleted by implementation.
