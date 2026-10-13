# Foreground priority fixture prerequisites

Native134 on cfbb0bdc failed three positive priority assertions at direct_chat_archive_activity_tests.rs:435,463,477. Each used the legacy Fixture::new raw File lease; actual reviewer_priority uses runtime_inspection::same_leases and requires Retained native application custody. The passing queued Send fixture already uses the genuine constructor.

Only these three positive fixture constructors now use with_provider_current. This preserves actual private application root, original Core/service/BlobStore, retained application lease and native Provider initialization. Every idle metadata, pending contention, foreign link, lost owner, startup and missing-container assertion is unchanged. No production check, deadline, runtime qualifier or automatic warm changed.

Rustfmt and scoped Git specialist source review passed. Native tests have not been run for this patch; root owns the single Cargo run. Original native134 evidence remains unchanged.
