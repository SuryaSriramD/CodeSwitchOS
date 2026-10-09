# Archive startup corrupted legacy fixture

Candidate87 failed before the startup assertion because the fixture correctly activated first and then tried a prohibited legacy journal commit. The test now requires exact LegacyArchiveSourceFrozen, absence and zero changes, then raw-inserts one malformed visible legacy projection into the keyed disposable fixture. Commands/events/protected originals/activation remain unchanged; no production guard or helper is altered.

Original source-bound open, empty legacy runtime, retained pending owner, no-read/no-repair counts and cached service pointer assertions remain. Source-reviewed by release; unrun.

Recommended selector: codeswitch-desktop --lib actual_archive_startup_never_reads_or_repairs_invalid_legacy_journal (use existing desktop package selector).

Shared existing-file edits are in registration.patch. Copy new files from edited according to manifest.json. No root edits, Git changes, builds or tests were performed.
