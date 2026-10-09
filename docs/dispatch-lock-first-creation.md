# Dispatch lock first creation

Native attempt 73 isolated the concurrent first-open failure to `openat` of the dispatch lock leaf with `O_RDWR | O_CREAT`. The parent directory and database remained present; one opener succeeded while the others returned `ENOENT`.

An independent [upstream Go reproduction](https://github.com/golang/go/issues/81246) reports the same Darwin first-create race, including a plain C reproducer and successful exclusive-create control. It is an open investigation, not an Apple-confirmed diagnosis. [Apple's published `vn_open_auth`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/vfs/vfs_vnops.c) contains a combined create fallback after `EEXIST`.

The proposed helper avoids combined create-or-open: one `O_CREAT | O_EXCL` call, followed only on `EEXIST` by a noncreating open through the same retained directory and leaf. There is no ENOENT retry, loop, delay, path lookup, replacement, truncation or permission repair. No-follow/CLOEXEC/nonblocking flags and all caller identity/ownership/mode/link checks remain. Both dispatch and workspace lifecycle lock creation use it; database creation already used the exclusive split and is unchanged.

The original four-way Store creation test is unchanged. Four new helper tests cover exact existing-file identity/bytes, eight racing creators retaining every descriptor, symlink refusal, and invalid mode/hardlink refusal. They are authored source only. This is a source-backed repair hypothesis until the original failure and focused security controls are rerun centrally; no runtime qualification is claimed here.
