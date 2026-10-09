# Baseline capture lifecycle publication

Fresh baseline captures bind their original project and lifecycle revision before preparation. Their durable staged manifest records the expected blob references before physical publication. Each bounded blob read/write checks the exact original staged commit and current Core, project and lifecycle while retaining the same native dispatch guard. Errors and callback unwind interrupt the writer permanently; resuming an original manifest reads its original chunks without recapturing changed source.

The journal binding is additive. Missing legacy fields retain their original serialization, but unfinished legacy captures cannot acquire fresh publication permission. Exact completed acknowledgments recover from authenticated metadata before source or blob access, including after content deletion. The desktop recovery path checks its returned scope under that same guard.

Twelve native and one desktop regressions are authored for lifecycle drift, partial publication, original recovery, missing authentication evidence, legacy compatibility and interrupted writers. Integrated execution is pending. No schema activation or user-store migration occurred.

Source traversal remains outside the short dispatch lock, with revalidation before publication and fresh content return. The historical raw archive reader, other artifact codec callers, previously returned snapshots and complete native activity coverage need their own caller protections. This increment does not establish complete deletion or capture qualification.
