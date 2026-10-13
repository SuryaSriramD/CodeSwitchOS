# Native128 qualification fixture corrections

Source-only patch against frozen root `1a6cda84`; no Cargo/native jobs were run in this specialist checkout. The native128 failed results remain the original evidence.

`native_qualification_current_is_project_scoped_and_has_no_initializer` tried to open a second Store while the first completed inspection still held its dispatch guard. Releasing that guard before open preserves the foreign Store/old-owner refusal and avoids testing recursive lock acquisition.

`valid_old_public_qualification_cannot_hide_protected_revocation` already reached the intended `IntegrityFailed` refusal during candidate preparation: its old public head conflicted with the still-present newer original. The fixture now accepts only that explicit integrity refusal at preparation or within the original 500-step bound. A second variant removes the newer public original while retaining its protected receipt and private footprint, with a healthy later original so the missing receipt is inside the chain. Both variants assert the exact rollback, protected survivors, no currentness, and unchanged row counts; a created owner must become interrupted and cannot resume. Production proof predicates are unchanged.

Storage independently source-reviewed both fixes with no blocker. Rustfmt and patch application checks passed. Patch SHA-256: `0c3d7fb761b0b9a9ac808c06c45b2ef3c38e95c933edad21dafce7282d25e024`.

Central selectors: `native_qualification_current_is_project_scoped_and_has_no_initializer` and `valid_old_public_qualification_cannot_hide_protected_revocation` (or the complete `namespace_initialization::tests` group). This is fixture repair, not runtime qualification.
