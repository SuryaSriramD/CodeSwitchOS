//! Actual source-bound ChatService and setup-created activity/pending owner.
//! Only archive activation is fixture-only; no qualified provider is fabricated.
use super::*;
use crate::direct_chat::{
    archive_codec::service::StorageSource,
    preparation::{PrepareRequest, PreparedIntents, SubmitRequest},
};
use crate::native_activity::{Family, NativeActivity};

fn backend(f: &Fixture) -> Backend {
    let b = &f.chat.backend;
    Backend {
        service: Arc::clone(&b.service),
        session: Arc::clone(&b.session),
        blobs: Arc::clone(&b.blobs),
        workspace_root: b.workspace_root.clone(),
        _application_lock: b._application_lock.try_clone().unwrap(),
    }
}
fn input(f: &Fixture) -> PrepareRequest {
    PrepareRequest {
        project_id: f.identity.project_id.to_string(),
        conversation_id: None,
        prompt: "Actual source-bound preparation".into(),
        provider: ChatProvider::Codex,
        parallel_enabled: false,
        working_copy_id: Some("original".into()),
        selected_skill: None,
        recall: None,
        settings: None,
    }
}
fn runtime(f: &Fixture) -> Arc<Mutex<DesktopRuntime>> {
    let b = backend(f);
    Arc::new(Mutex::new(DesktopRuntime {
        service: b.service,
        execution_session: b.session,
        blobs: b.blobs,
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
        recovery: crate::recovery::RecoveryJob::new(),
        _inbox_owner: None,
        application_directory: f.temp.path().to_path_buf(),
        workspace_root: b.workspace_root,
        _application_ownership: None,
        _application_lock: b._application_lock,
    }))
}
fn counts(f: &Fixture) -> (u64, u64, u64) {
    let c = db(f);
    c.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}
fn db(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(f.database_path()).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c
}
fn opened(f: &Fixture, broker: &DirectChatBroker) -> Arc<ChatService> {
    broker
        .open_archive_backend(backend(f), || f.chat.tools.clone())
        .unwrap()
}

struct LegacyReadFault;
impl LegacyReadFault {
    fn arm() -> Self {
        crate::direct_chat::LEGACY_STARTUP_READ_FAULT.with(|fault| {
            assert!(fault.replace(Some(0)).is_none());
        });
        Self
    }
    fn calls(&self) -> usize {
        crate::direct_chat::LEGACY_STARTUP_READ_FAULT.with(|fault| fault.get().unwrap())
    }
    fn reset_count(&self) {
        crate::direct_chat::LEGACY_STARTUP_READ_FAULT.with(|fault| fault.set(Some(0)));
    }
}
impl Drop for LegacyReadFault {
    fn drop(&mut self) {
        crate::direct_chat::LEGACY_STARTUP_READ_FAULT.with(|fault| fault.set(None));
    }
}
#[test]
fn actual_archive_startup_never_reads_or_repairs_unavailable_legacy_journal() {
    let f = Fixture::new();
    let fault = LegacyReadFault::arm();
    // Exercise the actual legacy reader helper: the fault really is armed.
    // Source/activation integrity remains untouched and is still authenticated
    // by every archive open. This does not claim damaged sources are accepted.
    assert_eq!(
        crate::direct_chat::read_legacy_startup_journal(&backend(&f)).unwrap_err(),
        "Fixture legacy startup reader is unavailable"
    );
    assert_eq!(fault.calls(), 1);
    fault.reset_count();
    let before = counts(&f);
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let chat = opened(&f, &broker);
    assert!(matches!(chat.storage_source, StorageSource::Archive(_)));
    assert!(chat.inner.lock().unwrap().journal.conversations.is_empty());
    assert!(chat.archive_runtime.lock().unwrap().is_some());
    assert_eq!(counts(&f), before);
    let same = broker
        .open_archive_backend(backend(&f), || panic!("same original must be reused"))
        .unwrap();
    assert!(Arc::ptr_eq(&same, &chat));
    assert!(Arc::ptr_eq(
        &same.pending_publications,
        &chat.pending_publications
    ));
    assert_eq!(fault.calls(), 0);
    assert_eq!(counts(&f), before);
}
#[test]
fn unanchored_legacy_head_refuses_archive_startup_without_repair_or_cache_replacement() {
    let f = Fixture::new();
    let key = "desktop.direct-chat-journal.v1";
    let malformed = json!({"conversations":"invalid legacy content"});
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let chat = opened(&f, &broker);
    let pristine = counts(&f);
    assert!(matches!(
        f.store
            .commit(key, 0, &Uuid::new_v4().to_string(), &malformed, &[]),
        Err(codeswitch_storage::Error::LegacyArchiveSourceFrozen)
    ));
    assert!(f.store.load_projection(key).unwrap().is_none());
    assert_eq!(counts(&f), pristine);
    // The visible head contradicts the authenticated frozen range. Preserve the
    // negative corruption control; do not turn this into an accepted archive.
    let c = db(&f);
    assert_eq!(
        c.execute(
            "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,?2)",
            rusqlite::params![key, malformed.to_string()],
        )
        .unwrap(),
        1
    );
    drop(c);
    let before = (pristine.0, pristine.1, pristine.2 + 1);
    assert_eq!(counts(&f), before);
    let fault = LegacyReadFault::arm();
    assert!(broker
        .open_archive_backend(backend(&f), || panic!("no source replacement"))
        .is_err());
    assert!(Arc::ptr_eq(
        broker.service.lock().unwrap().as_ref().unwrap(),
        &chat
    ));
    let fresh = DirectChatBroker::with_activity(NativeActivity::new());
    assert!(fresh
        .open_archive_backend(backend(&f), || panic!("no legacy fallback"))
        .is_err());
    assert!(fresh.service.lock().unwrap().is_none());
    assert_eq!(fault.calls(), 0);
    assert_eq!(counts(&f), before);
    assert_eq!(
        f.store.load_projection(key).unwrap().unwrap().value,
        malformed
    );
}
#[test]
fn actual_normal_prepare_refuses_before_mint_and_legacy_provider_inspection() {
    let f = Fixture::new();
    let runtime = runtime(&f);
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let before = counts(&f);
    for _ in 0..3 {
        let refusal = broker.prepare_from_source(&runtime, input(&f)).unwrap_err();
        assert!(refusal.contains("No message was prepared or submitted"));
        assert!(refusal.starts_with("Continuity sending is unavailable"));
        assert_eq!(broker.prepared.lock().unwrap().retained_count(), 0);
    }
    let chat = broker.service.lock().unwrap().clone().unwrap();
    assert!(chat
        .pending_publications
        .lock()
        .unwrap()
        .activity_snapshot()
        .is_empty());
    assert!(chat.inner.lock().unwrap().runtime.is_empty());
    assert!(chat.inner.lock().unwrap().inspected.is_empty());
    assert_eq!(counts(&f), before);
}
#[test]
fn source_bound_archive_service_refuses_legacy_save_recovery_and_dispatch() {
    let f = Fixture::new();
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let chat = opened(&f, &broker);
    let before = counts(&f);
    let mut inner = chat.inner.lock().unwrap();
    assert!(chat.save(&mut inner).is_err());
    assert!(chat.save_candidate(&mut inner, Journal::default()).is_err());
    drop(inner);
    assert!(chat.inspect(ChatProvider::Codex, true).is_err());
    assert!(chat.recover_pending_chat_evidence().is_err());
    assert!(chat
        .retain_accepted_input(&f.original, &f.original.turns[0])
        .is_err());
    assert!(chat
        .take_replies(&f.original.id, &f.original.turns[0].id)
        .is_err());
    let request = SubmitRequest {
        intent_id: Uuid::new_v4().to_string(),
        input: SendRequest {
            command_id: f.identity.request_id.to_string(),
            project_id: f.identity.project_id.to_string(),
            conversation_id: Some(f.identity.conversation_id.to_string()),
            prompt: "Do not send".into(),
            provider: ChatProvider::Codex,
            parallel_enabled: false,
            working_copy_id: Some("original".into()),
            selected_skill: None,
            recall: None,
            settings: None,
        },
    };
    assert!(chat
        .submit_prepared_message(&broker.prepared, request)
        .is_err());
    assert_eq!(counts(&f), before);
    assert!(chat
        .pending_publications
        .lock()
        .unwrap()
        .activity_snapshot()
        .is_empty());
}
#[test]
fn collection_closure_refuses_archive_startup_before_tools_or_any_mutation() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = DirectChatBroker::with_activity(Arc::clone(&activity));
    let collection = activity.collect().unwrap();
    let original = collection.observe().unwrap();
    let before = counts(&f);
    assert!(broker
        .open_archive_backend(backend(&f), || panic!("collection closed"))
        .is_err());
    collection.revalidate(&original).unwrap();
    assert!(original.entries().is_empty());
    assert!(broker.service.lock().unwrap().is_none());
    assert_eq!(counts(&f), before);
}
#[test]
fn failed_archive_startup_retains_original_admission_and_never_remints() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = DirectChatBroker::with_activity(Arc::clone(&activity));
    let service = Arc::clone(&f.chat.backend.service);
    assert!(broker
        .open_archive_backend(backend(&f), || {
            service.begin_execution_lifecycle().unwrap();
            f.chat.tools.clone()
        })
        .is_err());
    let mut current = backend(&f);
    current.session = Arc::new(service.begin_execution_lifecycle().unwrap());
    assert!(broker
        .open_archive_backend(current, || panic!(
            "same original cannot retry initialization"
        ))
        .is_err());
    assert!(broker.service.lock().unwrap().is_none());
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
    assert_eq!(
        collection
            .observe()
            .unwrap()
            .entries()
            .iter()
            .filter(|e| e.family == Family::ArchivePublications)
            .count(),
        1
    );
}
#[test]
fn lost_service_and_foreign_resources_never_become_reopened_native_custody() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = DirectChatBroker::with_activity(Arc::clone(&activity));
    let chat = opened(&f, &broker);
    let mut other = backend(&f);
    other.blobs = Arc::new(
        codeswitch_storage::BlobStore::open(f.temp.path().join("other-blobs"), &KEY).unwrap(),
    );
    assert!(broker
        .open_archive_backend(other, || panic!("foreign blob owner"))
        .is_err());
    let weak = Arc::downgrade(&chat.pending_publications);
    drop(chat);
    drop(broker);
    assert!(weak.upgrade().is_some());
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
}
#[test]
fn concurrent_archive_opens_reuse_one_actual_pending_container() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = Arc::new(DirectChatBroker::with_activity(Arc::clone(&activity)));
    let before = counts(&f);
    let barrier = std::sync::Barrier::new(4);
    let chats = std::thread::scope(|scope| {
        let mut jobs = vec![];
        for _ in 0..4 {
            jobs.push(scope.spawn(|| {
                barrier.wait();
                opened(&f, &broker)
            }));
        }
        jobs.into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(chats.iter().all(|c| Arc::ptr_eq(c, &chats[0])));
    assert_eq!(counts(&f), before);
    let collection = activity.collect().unwrap();
    assert_eq!(
        collection
            .observe()
            .unwrap()
            .entries()
            .iter()
            .filter(|e| e.family == Family::ArchivePublications)
            .count(),
        1
    );
}
#[test]
fn damaged_mode_and_wrong_stored_source_never_open_or_prepare_legacy() {
    let mut f = Fixture::new();
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let b = backend(&f);
    f.chat.storage_source = StorageSource::Legacy; // represents an already-retained pre-cutover service
    let (old, _files) = f.into_cached();
    *broker.service.lock().unwrap() = Some(Arc::clone(&old));
    assert!(broker
        .open_archive_backend(b, || panic!("must not replace old source"))
        .is_err());
    assert!(Arc::ptr_eq(
        broker.service.lock().unwrap().as_ref().unwrap(),
        &old
    ));
    let f = Fixture::new();
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    assert_eq!(
        db(&f)
            .execute(
                "UPDATE storage_format_versions SET version=2 WHERE format='direct_chat_journal'",
                []
            )
            .unwrap(),
        1
    );
    let before = counts(&f);
    assert!(broker
        .open_archive_backend(backend(&f), || panic!("bad mode"))
        .is_err());
    assert!(broker.service.lock().unwrap().is_none());
    assert_eq!(counts(&f), before);
}
#[test]
fn actual_archive_service_keeps_internal_original_stop_and_no_effects_before_qualification() {
    let f = Fixture::with_provider_current();
    let activity = NativeActivity::new();
    let broker = DirectChatBroker::with_activity(Arc::clone(&activity));
    let chat = opened(&f, &broker);
    let mut prepared = PreparedIntents::default();
    // Existing input-only helper remains internal. This is not the production
    // Prepare API, which has no accepting qualification producer.
    let value = prepared
        .prepare_archive(backend(&f), Arc::clone(&chat.lifecycle), input(&f))
        .unwrap();
    let request = SubmitRequest {
        intent_id: value.intent_id,
        input: value.input,
    };
    let consumed = prepared
        .consume_archive(&chat.backend, &request)
        .unwrap()
        .unwrap();
    assert!(prepared
        .consume_archive(&chat.backend, &request)
        .unwrap()
        .is_none());
    let before = counts(&f);
    let key = chat.retain_archive_send(consumed).unwrap();
    assert_eq!(counts(&f), before);
    assert!(submit_recovery::send(&chat.backend, &request, || panic!("no legacy")).is_err());
    let control = chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    let id = control.identity().clone();
    let _pending = chat.pending_publications.lock().unwrap();
    let _inner = chat.inner.lock().unwrap();
    let stopped = controls::stop_before_runtime(
        &chat.lifecycle.archive_controls,
        &StopRequest {
            project_id: id.project_id.to_string(),
            conversation_id: id.conversation_id.to_string(),
            turn_id: id.turn_id.to_string(),
        },
        || panic!("negative control before unavailable runtime"),
    )
    .unwrap();
    assert!(matches!(stopped, controls::StopRoute::Original(_)));
    assert!(control.requested());
    assert_eq!(counts(&f), before);
    drop(_inner);
    drop(_pending);
    let collection = activity.collect().unwrap();
    let observed = collection.observe_archive_publications().unwrap();
    assert!(!collection.archive_publications_empty(&observed).unwrap());
}

#[test]
fn reused_service_requires_the_same_actual_base_and_selected_lock_owners() {
    use crate::application_lock::{ApplicationLockLease, ApplicationOwnership};
    use codeswitch_storage::RetainedApplicationLock;
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new();
    let root = tempfile::tempdir().unwrap();
    let directory = |name: &str| {
        let path = root.path().join(name);
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path.canonicalize().unwrap()
    };
    let original = ApplicationOwnership {
        base: RetainedApplicationLock::acquire(directory("base")).unwrap(),
        selected: Some(RetainedApplicationLock::acquire(directory("selected")).unwrap()),
    };
    let foreign_base = RetainedApplicationLock::acquire(directory("foreign-base")).unwrap();
    let foreign_selected = RetainedApplicationLock::acquire(directory("foreign-selected")).unwrap();
    f.chat.backend._application_lock = original.lease().unwrap();
    let broker = DirectChatBroker::with_activity(NativeActivity::new());
    let chat = opened(&f, &broker);
    let same = opened(&f, &broker);
    assert!(Arc::ptr_eq(&chat, &same));
    for changed_base in [true, false] {
        let mut changed = backend(&f);
        changed._application_lock = ApplicationLockLease::Retained {
            base: if changed_base {
                foreign_base.lease().unwrap()
            } else {
                original.base.lease().unwrap()
            },
            selected: Some(if changed_base {
                original.selected.as_ref().unwrap().lease().unwrap()
            } else {
                foreign_selected.lease().unwrap()
            }),
        };
        assert!(broker
            .open_archive_backend(changed, || panic!("must not replace lease owner"))
            .is_err());
        assert!(Arc::ptr_eq(
            broker.service.lock().unwrap().as_ref().unwrap(),
            &chat
        ));
    }
}
