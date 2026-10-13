# HTTP134 original socket fixture correction

Native134 retained two publication HTTP fixture failures: the original accepted server read returned WouldBlock before peer closure despite asynchronous original server join. The listener is explicitly nonblocking for bounded accept. Darwin inherits that socket property on acceptance; set_read_timeout does not clear O_NONBLOCK.

A separately authorized one-second local-loopback flag probe confirmed the accepted descriptor was nonblocking and became blocking after explicit setblocking. The first sandbox bind denial and first accept-readiness race remain recorded in probe-results.json. No provider/GitHub/external endpoint was contacted.

This test-only patch sets the same accepted stream blocking and checks its actual descriptor flags before using existing timeouts. It changes no production transport, request, runtime, server count, literal positive EOF, 201/body oracle, negative-only reset exception, or absolute three-second deadline. Existing per-I/O remaining-time bounds remain unchanged. Git specialist source review and rustfmt passed; native Rust rerun remains central and not run for this patch.
