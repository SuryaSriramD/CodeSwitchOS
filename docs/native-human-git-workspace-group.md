# Original human workspace groups in Git folders

Attempt55 found a genuine guard conflict: the synchronous terminal resize test
failed before its callback because `check_git_alias` rejected the terminal's own
held Git-common-directory lease. The existing human workspace overlap exception
ran only after that rejection. The same ordering affected editor writes and a
second human/native-file admission in a Git repository.

The repair uses a private borrowed `HumanWorkspaceGroup` view of the exact
already-authenticated execution snapshot. Its only constructor checks the
original current Core, project, and the complete ordered physical scope set.
Only unfinished, non-unknown human owners with no native-file flag and all Held,
current-Core-generation leases over precisely that set qualify. The view is
bound by pointer to its original snapshot and cannot be supplied with a copied
or replacement snapshot. Only the exact original lease reference is admitted;
an equal cloned lease cannot inherit the exception. It is neither a live writer
token nor a release proof.

Synchronous file/control writes and human/native-file admission pass that view
to both Git-alias and ordinary overlap checks. The generic Git-alias checker,
agent/SCM admission and settled-copy inspection remain strict. Native-file,
unknown, foreign-project, incomplete-scope and newly discovered linked-worktree
owners still refuse. The callback remains under the original dispatch gate and
existing exact lifecycle/current-Core checks. No lease or saved owner is altered
by the exception itself.

The original failing desktop fixture and its assertions are unchanged: the
resize callback should succeed, but real Git guard probes mean no `NoGitLaunches`
proof exists and the control's native activity remains held for recovery. This
repair does not qualify process descendants or retire that activity. Existing
deletion, stale-Core, lost-proof and original-parent tests remain required.

Five new source fixtures cover Git human sharing with agent/unknown refusal,
native-file admission and subsequent held/unknown exclusion, foreign project,
linked copy added after the original grant, and exact snapshot/Core binding.
They are authored but unrun in this checkout. Central selector is
`execution::direct_chat::tests::human_group_tests::`; rerun the original
`git_backed_terminal_control_success_keeps_the_unsettled_probe_scope` alongside
the broader workbench group. Shared source integration is in
`/private/tmp/codeswitch-human-workspace-repair.patch`.
