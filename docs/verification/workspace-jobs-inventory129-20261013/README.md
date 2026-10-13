# workspace-jobs publication ownership

Root-based patch; SHA-256 `9219682b92be537b13d1d345de539a0fcb0e7bfd28362896ab0efbbf22ac6b3a`.

Actual job creation and transitions are project-owned; the multi-project index remains application-owned. TeamBaseline references only its capture; JobInputPointer references only its actual target/source workspace and source capture. Full job records retain their logical workspace/volume/capture lineage. Actual creation and owner-ended original ownership/resource assertions were added.

Original bodies/events/guards and original-first recovery remain unchanged. These logical references do not establish physical reachability, safe deletion or execution qualification. Source reviewed by the Learning specialist (managed workspace) and Connections specialist (jobs). Rustfmt and root apply check passed. No Cargo or native tests run here; central selectors: `workspace_jobs::tests::`.
