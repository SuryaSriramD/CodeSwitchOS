# Native dispatch fixture current-source repair

Both affected constructor families register a project through a second actual encrypted Store, which invalidates the original Store's protected Admission and Provider caches. Their next policy setup previously failed at the shared revision reader, before any individual corruption/legacy/lost-reply oracle ran.

The constructors now drop the second service, assert that the first Store current snapshot is unavailable, then perform the existing bounded original source inspection before policy/work setup. Shared revision() remains unchanged. No refresh occurs after test tampering, missing-original deletion, legacy writes or reopening recovery cases. Original inference-free synthetic observations and all later oracles are unchanged.

Validation: rustfmt, root-based patch apply check, and independent Git-specialist source review passed. No Cargo/native tests ran in this specialist checkout. Native131 original failure evidence remains preserved.
