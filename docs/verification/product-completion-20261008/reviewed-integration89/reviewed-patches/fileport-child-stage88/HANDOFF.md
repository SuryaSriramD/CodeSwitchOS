# Fixed child-stage88 fileport diagnostic

Diagnostic only, three central source files, no new production mechanism. Final patch db883da9fd1b3dc1dbb263a4ad495fdace23e737f9754d9bf10ad4a908a03f3f; manifest 78f08edbc1ddb08b3c21cc9bd35e233eb9b5bd3743e8e15cbefe9502e5b5ce64; root and release diagnostic reviews clear. All tests UNRUN. Use manifest hashes and regenerated final handoff from parent coordination.

Actual88 failure188041 means receive timeout, child old combined exit50, outer retained original observed, group EPERM, original reaped. That does not distinguish a missing inherited SERVICE_SLOT from registration syscall/readback/mismatch. New child fixed statuses53–56 map only after the unchanged timeout to92–95, and outer carries them. Old88 label stays historical. Parent set_registered boolean operations and every cleanup/message/audit/fileport/competitor assertion remain unchanged. Inner3s and outer9s unchanged; zero is the only success.

Primary source assessment: pinned Apple XNU f6217f891ac0bb64f3d375211650a4c1ff8ca1ea osfmk/kern/ipc_tt.c copies all registered parent rights in ipc_task_init and its fixed lookup clones all3. Same pinned libsyscall/mach/mach_init.c _mach_fork_child refreshes cached task/reply/page/pthread state without registered-table mutation. Apple Libc main/sys/fork.c and Libsystem main/init.c show child handlers including xpc_atfork_child before user fork return; they do not establish a registered-slot clearing cause. The main versions are supplementary and not a measured shipping-OS match. The old secondary2014 broken-inheritance claim is not relied upon.

Sources:
- https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/osfmk/kern/ipc_tt.c
- https://github.com/apple-oss-distributions/xnu/blob/f6217f891ac0bb64f3d375211650a4c1ff8ca1ea/libsyscall/mach/mach_init.c
- https://github.com/apple-oss-distributions/Libc/blob/main/sys/fork.c
- https://github.com/apple-oss-distributions/Libsystem/blob/main/init.c

No root cause or containment qualified. Bootstrap and all special ports remain untouched; no raw-fork/libSystem bypass. A socketpair/SCM_RIGHTS method would change the Mach-audit assertion and therefore is not silently substituted. This is still a standalone single-threaded disposable fixture, not official-runtime post-exec proof.

Focused selectors for root only: ordinary_runtime_owner::endpoint_fileport_probe::tests:: (three actual modes + existing and new pure diagnostic fixtures). Root can run this focused after88; no agent job requested.
