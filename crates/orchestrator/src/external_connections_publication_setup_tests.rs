use super::*;
use codeswitch_storage::Store;
struct Fixture {
    directory: tempfile::TempDir,
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(directory.path().join("setup.db"), &[71; 32]).unwrap(),
        ));
        let core = Arc::new(service.begin_execution_lifecycle().unwrap());
        Self {
            directory,
            service,
            core,
        }
    }
    fn setup(&self) -> CredentialSetup {
        NativeAllocation::new(
            GithubPublicationConfiguration::for_repository("org", "repo").unwrap(),
        )
        .unwrap()
        .bind(&self.service, &self.core)
        .unwrap()
    }
    fn sql(&self) -> rusqlite::Connection {
        let sql = rusqlite::Connection::open(self.directory.path().join("setup.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.sql().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections WHERE projection_key LIKE 'project.external.grant.v1.%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
}
#[test]
fn setup_persists_only_original_pending_metadata_and_never_project_grant_or_token() {
    let f = Fixture::new();
    let mut setup = f.setup();
    let before = f.counts();
    assert_eq!(setup.control().phase(), SetupPhase::Retained);
    let permit = setup.begin_entry().unwrap();
    let after = f.counts();
    assert!(after.0 > before.0);
    assert_eq!((after.1, after.2), (before.1, 0));
    let entry = permit
        .enter(Zeroizing::new(b"synthetic_test_token".to_vec()))
        .unwrap();
    setup.retain_entry(entry).unwrap();
    assert_eq!(setup.inspect_original().unwrap(), (true, false));
    assert_eq!(f.counts(), after);
    let saved: String = f.sql().query_row("SELECT value_json FROM projections WHERE projection_key LIKE 'external.github.publish.account.v1.%'",[],|r|r.get(0)).unwrap();
    assert!(!saved.contains("synthetic_test_token"));
    assert!(setup.begin_entry().is_err());
    assert!(setup.register().is_err()); // No native Added evidence.
    setup.control().stop();
    assert!(setup.prepare_native_submission().is_err()); // Does not call Keychain.
}
#[test]
fn abandoning_or_stopping_entry_never_reopens_or_calls_native_vault() {
    let f = Fixture::new();
    let mut setup = f.setup();
    let permit = setup.begin_entry().unwrap();
    drop(permit);
    assert!(setup.control().stopped());
    assert!(setup.begin_entry().is_err());
    assert!(setup.prepare_native_submission().is_err());
    assert!(setup.register().is_err());
    let mut setup = f.setup();
    let permit = setup.begin_entry().unwrap();
    setup.control().stop();
    assert!(permit
        .enter(Zeroizing::new(b"synthetic_token".to_vec()))
        .is_err());
}
#[test]
fn entered_token_cannot_rebind_original_setup() {
    let f = Fixture::new();
    let mut a = f.setup();
    let mut b = f.setup();
    let permit = a.begin_entry().unwrap();
    let _other = b.begin_entry().unwrap();
    let entry = permit
        .enter(Zeroizing::new(b"synthetic_token".to_vec()))
        .unwrap();
    assert!(b.retain_entry(entry).is_err());
    assert!(b.credential.is_none());
    assert!(a.credential.is_none());
}
#[test]
fn replacement_core_refuses_entry_and_registration_without_new_writes() {
    let f = Fixture::new();
    let mut setup = f.setup();
    let permit = setup.begin_entry().unwrap();
    let _new = f.service.begin_execution_lifecycle().unwrap();
    let before = f.counts();
    let entry = permit
        .enter(Zeroizing::new(b"synthetic_token".to_vec()))
        .unwrap();
    assert!(setup.retain_entry(entry).is_err());
    assert!(setup.register().is_err());
    assert_eq!(f.counts(), before);
    assert_eq!(setup.inspect_original().unwrap(), (true, false));
}
#[test]
fn original_write_is_spent_before_unknown_reply_and_exact_read_cannot_redispatch() {
    let f = Fixture::new();
    let allocation = NativeAllocation::new(
        GithubPublicationConfiguration::for_repository("org", "repo").unwrap(),
    )
    .unwrap();
    let mut original =
        OriginalWrite::pending(&f.service, &f.core, allocation.original, allocation.binding)
            .unwrap();
    original.write(&f.core).unwrap();
    let before = f.counts();
    assert!(original.inspect().unwrap());
    assert!(original.write(&f.core).is_err());
    assert_eq!(f.counts(), before);
    original.record.request = Uuid::new_v4();
    assert!(original.inspect().is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn missing_original_protected_receipt_or_footprint_never_becomes_unused() {
    for mode in 0..3 {
        let f = Fixture::new();
        let mut setup = f.setup();
        let _permit = setup.begin_entry().unwrap();
        let original = format!(
            "external-github-publication-setup:v1:{}:record:1",
            setup.allocation.original
        );
        let sql = f.sql();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        let remove = if mode == 0 {
            original.clone()
        } else {
            let (protected,value):(String,String)=sql.query_row("SELECT command_id,projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')=?1",[&original],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
            if mode == 1 {
                protected
            } else {
                let v: serde_json::Value = serde_json::from_str(&value).unwrap();
                v["footprint"]["command"].as_str().unwrap().into()
            }
        };
        assert_eq!(
            sql.execute("DELETE FROM commands WHERE command_id=?1", [remove])
                .unwrap(),
            1
        );
        drop(sql);
        let before = f.counts();
        assert!(setup.inspect_original().is_err());
        assert!(setup.begin_entry().is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn stop_does_not_wait_for_store_dispatch_or_setup_custody() {
    let f = Fixture::new();
    let setup = f.setup();
    let control = setup.control();
    let setup = Arc::new(Mutex::new(setup));
    let _held = setup.lock().unwrap();
    let _gate = f.service.store.dispatch_guard().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        control.stop();
        send.send(control.stopped()).unwrap();
    });
    let result = receive.recv_timeout(std::time::Duration::from_secs(5));
    drop(_gate);
    drop(_held);
    worker.join().unwrap();
    assert!(result.unwrap());
}

#[test]
fn native_add_boundary_holds_actual_core_gate_but_stop_stays_independent() {
    let f = Fixture::new();
    let mut setup = f.setup();
    let permit = setup.begin_entry().unwrap();
    setup
        .retain_entry(
            permit
                .enter(Zeroizing::new(b"synthetic_token".to_vec()))
                .unwrap(),
        )
        .unwrap();
    let service = Arc::clone(&f.service);
    let stop = setup.control();
    let (begin, begun) = std::sync::mpsc::channel();
    let (finished, completion) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        begun.recv().unwrap();
        finished
            .send(service.begin_execution_lifecycle().is_ok())
            .unwrap();
    });
    let submission = setup.prepare_native_submission().unwrap();
    begin.send(()).unwrap();
    assert!(completion
        .recv_timeout(std::time::Duration::from_millis(100))
        .is_err());
    stop.stop();
    assert!(stop.stopped());
    // Deliberately drop the genuine guarded submission without calling Keychain.
    drop(submission);
    assert!(setup.prepare_native_submission().is_err());
    assert!(completion
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap());
    worker.join().unwrap();
    assert!(setup.register().is_err());
}

#[test]
fn read_and_publication_setups_have_separate_originals_slots_and_records() {
    let f = Fixture::new();
    let mut publication = f.setup();
    let read = super::super::setup::NativeAllocation::new(
        super::super::github::GithubReadConfiguration::for_repository("org", "repo").unwrap(),
    )
    .unwrap();
    assert_ne!(read.connection(), publication.allocation.connection());
    assert_ne!(read.original(), publication.allocation.original());
    let mut read = read.bind(&f.service, &f.core).unwrap();
    let _read_entry = read.begin_entry().unwrap();
    let _publication_entry = publication.begin_entry().unwrap();
    let sql = f.sql();
    let count: u64 = sql.query_row("SELECT count(*) FROM projections WHERE projection_key LIKE 'external.github.publish.account.v1.%' OR projection_key LIKE 'external.connection.v1.%'", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 2);
    assert!(publication.register().is_err());
    assert!(read.register().is_err());
    assert_eq!(f.counts().2, 0);
}
