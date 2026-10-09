# Original release-tree creation custody

This source increment keeps a preparation's newly created directory descriptor
inside the actual original native owner before fallible metadata, sync, visible
identity, or enclosing effect-gate checks. Both candidate extraction and the
existing previous-bundle preservation producer use the same private constructor.
It adds no public capability, schema, protocol, install caller, or launch action.

The existing durable preparation/preservation claim still precedes the physical
attempt. The private creation owner retains the original UUID, original private
ancestor descriptor and path before mkdir. It spends its attempt before mkdir,
records successful creation, observes the fixed leaf without following symlinks,
and installs any acquired root descriptor immediately after open. A completed
PreparedTree moves directly into the actual owner's slot inside the existing
gated effect, before final checks and before the gate can reject its result.
Errors and unwinds retain either the partial creation or completed tree. There
is no retry, adoption, unlink, automatic cleanup, or release on error. Existing
receipt-only recovery remains historical; it cannot reconstruct these handles.

mkdirat does not return a descriptor. A failure before open therefore retains
only the original path/ancestor and spent attempt, not a directory handle that
never existed. The no-follow descriptor-relative first observation is compared
with the acquired descriptor and later visible identity. Replacement between
that observation and open, symlink replacement, and later visible replacement
refuse. A coherent same-user replacement between mkdir and the first observation
is not atomically excluded by these primitives. The existing private-directory
and original-custody assumption remains required; this change does not claim a
kernel-backed atomic mkdir-and-open capability.

The actual native owner continues to retain these resources across an unknown
or failed result. Owner teardown can close descriptors but never deletes or
adopts the partial path. This increment does not establish all-writer readiness,
backup compatibility, replacement, launch health, rollback, descendant cleanup,
or a production signed positive download/install path. The separate artifact
file constructor and child-entry extraction helpers remain outside this narrow
root-directory custody audit.

Eight source test functions cover empty disposable directories: exact transfer,
post-create refusal boundaries, occupied path, opening races, visible replacement,
unwind, enclosing postcheck failure, and the actual BundlePreparation error and
unwind routes before extraction or verification launch. The last route preserves
the original durable failure receipt and staged bytes through read-only recovery
and refuses a second run. Tests are authored, not executed in this handoff. No
existing installed app, signing, network transfer, backup/copy package or user
store was accessed by this work.
