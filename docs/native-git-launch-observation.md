# Synchronous Git launch exclusion for activity retirement

Source-only correction. No fixture, process, build or application operation was run in this checkout. The central adapter patch is required together with these modules.

The original Explorer retirement proof covered its fixed filesystem callback and authenticated final file/writer result. Its surrounding working-copy validation can also run Git. A child returning or pipes closing does not prove escaped descendants ended. The proof now requires a sealed `NoGitLaunches` token covering the entire synchronous `observe_entry` interval, including native validation, reservation, callback, result retention and exact original readback. An attempted Git launch preserves the activity record even when the file result and writer release are known.

The reviewed synchronous call graph is:

- Desktop admission/resource binding only hashes input and retains native owners. `observe_entry` starts observation before `Backend::from_activity` and `perform_file_entry_reply`.
- Working-copy resolution calls `generation`; managed/linked copies also use `GitEngine::open` and working-copy listing. Writer admission calls `direct_chat::scopes`, which opens repositories and reads status/linked copies. These functions do not hand validation to a detached thread.
- The `source_control` modules route Git reads and writes through `GitEngine::command` / `command_guarded` in `source_control_process.rs`. That is the only production `Command::new` and `spawn` in this closed GitEngine family. Its draining loop stays on the caller thread. It records an attempt immediately before `spawn`, including a failed spawn. The counter is not restored by inner scope completion, error or panic.
- The fixed filesystem callback does descriptor-relative synchronous operations and returns owned metadata, with no child/thread creation. Exact file receipt readback does not create a process.

`GitLaunchObservation` and its token are non-Send, non-Clone, not serializable, and contain no restart constructor. All nested observations see the same monotonic per-thread counter. Counter overflow disables absence evidence permanently on that thread. There is no public mark/reset/restore method and no global process count. The token proves only zero GitEngine spawn attempts during this one source-audited synchronous interval; it is not a process settlement, inference, publication, backup or all-writer capability. A future guard that uses another launcher or detaches work must expand the observation boundary before any positive retirement is allowed.

Plain-folder Explorer operations retain their existing positive retirement path. Git-backed operations retain their activity until a separately qualified native child/descendant owner can settle the process scope. A saved file result cannot retroactively retire an earlier unknown scope. Editor and subordinate terminal retirement must use this same whole-operation exclusion, not callback-only return.

Six fixtures are authored: nested/empty observation, nested attempt retention, unwind retention, checked-counter exhaustion, actual fixed launcher success/failed spawn, and a real disposable Git-backed Explorer operation that saves its final file result but retains activity. These are not native qualification results.
