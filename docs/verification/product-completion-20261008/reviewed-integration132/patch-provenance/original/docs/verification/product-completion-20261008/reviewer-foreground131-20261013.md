# Queued ordinary Send foreground priority

Base36d4479d plus the separately reviewed archive-worker-join131 patch. The reviewer observes actual native pending containers under their original activity/resource/link and exact service/Core/blob/lease identities. Every actual queued Send, including one retained before Core registration, and every remaining worker blocks background launch/input. Stop and thread join do not mean that the original is idle or settled. Missing/partial/replaced owners and nonblocking lock contention refuse.

An idle metadata-only archive container can pass this limited priority check only while actual pending mutex guards stay held through the fixed reviewer launch/input. Producer lock order remains pending then activity; this reverse observation uses try_lock only. The check neither retires metadata nor closes global native quiescence. Existing Core and other foreground family checks remain. No reviewer qualifier issuer or IPC start is added.

Validation: rustfmt and standard git apply --check against exact base copies passed; Connections source-reviewed the full fixed join. No Cargo/native tests run. New tests are in direct_chat::archive_codec::pending::activity::tests (reviewer_priority_*) and worker::tests::reviewer_priority_retains_stopped_worker_and_rejects_missing_original_send. Existing reviewer custody scopes should run with these.

Patch SHA256 f7f67e2e161691e30028106164d2c501453fb2c1e854d4ca43395b85d15b1608.
