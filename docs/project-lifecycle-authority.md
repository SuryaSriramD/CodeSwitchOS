# Project lifecycle authority

The shared lifecycle guard reads the current lifecycle head and its latest original primary command in one storage snapshot. Both records must have authenticated inventory, matching original ownership, identical revision and content, and a valid project lifecycle shape. Discovery uses the indexed original-command locator and reads bounded metadata; it does not scan or rebuild project history.

Only a project with no head, original lifecycle command or retained projection inventory uses legacy active generation zero. A missing or rolled-back head, a missing original command, an inventoried companion without a primary lifecycle command, a foreign owner, and an explicit uninventoried state all require recovery. None can reopen a deleting or deleted project. Explicit generations are positive and remain independent of storage receipt revisions.

Admission and mutation callers must still hold the native dispatch guard and include the returned projection guard in the same transaction. A lifecycle read grants no writer, provider, deletion or physical-cleanup authority. The guard does not prove an arbitrary restored backup is current; restore quarantine and the archive activation fence remain separate work.

Lifecycle records contain only version, project UUID, generation and state. Deletion previews, paths and private content belong in separately attributable records. Future cleanup must retain the minimal lifecycle authority, or atomically replace it with a qualified protected witness, before erasing project content. This increment provides neither a deletion executor nor permission to clean up existing data.

Existing lifecycle fixtures use inventoried original writes so their deletion, redaction, export, process-history and admission assertions continue testing the intended state rather than failing earlier on absent provenance. Source and focused native validation are recorded separately in the completion tracker.
