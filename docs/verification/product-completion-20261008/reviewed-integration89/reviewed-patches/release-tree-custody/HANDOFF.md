# Release tree creation custody — source only

Central patch: `registration.patch` (four existing files). Copy the four `new`
manifest entries from `edited/`, then apply the patch. Exact base and edited
SHA256 values are in `manifest.json`. No root/Git changes or native jobs were
performed. Scoped rustfmt and copied-base patch dry-run passed.

The existing preparation/preservation record recipe and serialized receipts are
unchanged. Each real owner now retains a private TreeCreation before mkdir and
any acquired FD before metadata, sync and path checks. Completed PreparedTree
is installed in that same owner inside its existing gated effect, so postcheck
refusal cannot discard the only tree handle. The attempt remains spent. No
retry/adoption/unlink, installer, replacement or launch authority is added.

The exact mkdir-to-first-observation limitation is documented in
`docs/release-tree-creation-custody.md`. A directory FD cannot be retained before
open returns one; those failures retain original parent/path/attempt only.
A coherent same-user substitution before the first nofollow observation is not
atomically excluded. The existing private staging ancestor assumption remains.

## Authored checks (all UNRUN)

- `codeswitch-orchestrator release_update::bundle_fs::creation::tests::`
  seven functions: exact one-use transfer, six post-create error boundaries,
  occupied directory refusal, directory/symlink replacement before open,
  replacement after open, unwind with FD, outer gate postcheck failure.
- `codeswitch-orchestrator release_update::bundle::tests::tree_owner_tests::`
  one function with error/unwind subcases through actual BundlePreparation::run,
  retaining FD and same durable failure receipt, zero extraction/check commands,
  unchanged staged archive, read-only exact recovery and second-run refusal.
- Existing `codeswitch-orchestrator release_update::bundle::tests::` and
  `codeswitch-orchestrator release_update::bundle::preservation::tests::`
  remain root's compatibility validation. No preservation/copy fixture was run.

The test-only legacy constructor remains for existing extraction helpers; both
production construction sites use create_retained. Test hooks are cfg(test),
thread-local and scoped/reset on unwind; they are not public runtime controls.
Only fake archives and empty disposable directories are used by new fixtures.
No installed/previous real app, signing, network, user store or backup was used.

Root and data independently reviewed both production construction sites, the
private creation owner and all eight new fixture groups, with no scoped blocker.
All tests remain UNRUN. No qualification, full live-owner census, or all-writer
readiness is claimed.
