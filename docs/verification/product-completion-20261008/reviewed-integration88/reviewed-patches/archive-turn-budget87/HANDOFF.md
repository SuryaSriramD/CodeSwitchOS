# Turn original sticky budget refusal

Candidate87's missing-file counter fixture exposed that read_ordinary_archive_request_with_dispatch maps InvalidInput to content recovery, while the compound caller returned that observation before checking the sticky shared budget. Both initial and final reads now check that same budget before mapping any observation/error. Underlying storage classification is unchanged.

The existing two1MiB bodies/42 real700KB SQL values/missing repeated body assertion remains exact; completed SQL count and bounded result diagnostics are added. Original32MiB/five-second limits remain unchanged. Source-reviewed by release; no tests/builds.

Recommended selector: codeswitch-orchestrator --lib ordinary_history::turn_original::tests::.

Shared existing-file edits are in registration.patch. Copy new files from edited according to manifest.json. No root edits, Git changes, builds or tests were performed.
