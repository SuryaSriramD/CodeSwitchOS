use super::*;
use fs2::FileExt;
use std::{sync::mpsc, time::Duration};

#[test]
fn wire_bounds_count_utf8_escapes_and_preserve_opaque_numeric_text() {
    let text = serde_json::json!({"title":"雪 \"123456789012345678901234567890\" \\ -1.5e99"});
    let bytes = serde_json::to_vec(&text).unwrap();
    checked_json(&text, bytes.len()).unwrap();
    assert_eq!(checked_json(&text, bytes.len() - 1).unwrap_err(), FAILED);
    checked_json(&serde_json::json!({"revision":MAX_SAFE_INTEGER}), 256).unwrap();
    assert_eq!(
        checked_json(&serde_json::json!({"revision":MAX_SAFE_INTEGER+1}), 256).unwrap_err(),
        FAILED
    );
    assert!(checked_json(&serde_json::json!({"revision":-1}), 256).is_err());
    assert!(checked_json(&serde_json::json!({"revision":1.25}), 256).is_err());
}

fn fixture_job(dir: &tempfile::TempDir, active: &Arc<AtomicBool>) -> (Job, File) {
    let lock_path = dir.path().join("application.lock");
    let file = File::create(&lock_path).unwrap();
    file.lock_exclusive().unwrap();
    let probe = File::open(&lock_path).unwrap();
    let service = Arc::new(CoordinatorService::new(
        codeswitch_storage::Store::open(dir.path().join("conversations.db"), &[91; 32]).unwrap(),
    ));
    let session = Arc::new(service.begin_execution_lifecycle().unwrap());
    (
        Job {
            service,
            session,
            _application_lock: file.into(),
            _permit: Permit::acquire(active).unwrap(),
        },
        probe,
    )
}

#[test]
fn abandoned_reply_retains_application_lock_and_excludes_receipt_reads_until_worker_ends() {
    let dir = tempfile::tempdir().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (job, probe) = fixture_job(&dir, &active);
    let (started_send, started_recv) = mpsc::channel();
    let (finish_send, finish_recv) = mpsc::channel();
    let (reply_send, reply_recv) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let result = job.execute(|_, _| {
            started_send.send(()).unwrap();
            finish_recv.recv_timeout(Duration::from_secs(10)).unwrap();
            Ok(())
        });
        let _ = reply_send.send(result);
    });
    started_recv.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(reply_recv);
    assert!(probe.try_lock_exclusive().is_err());
    assert!(Permit::acquire(&active).is_err());
    finish_send.send(()).unwrap();
    worker.join().unwrap();
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&active).unwrap();
}

#[test]
fn worker_error_is_safe_and_releases_owned_lock_and_permit() {
    let dir = tempfile::tempdir().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (job, probe) = fixture_job(&dir, &active);
    let result: Result<(), _> = job.execute(|_, _| {
        Err(codeswitch_orchestrator::Error::InvalidInput(
            "private source details".into(),
        ))
    });
    assert_eq!(result.unwrap_err(), FAILED);
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&active).unwrap();
}

#[test]
fn oversized_success_is_uncertain_to_caller_and_releases_owned_resources() {
    let dir = tempfile::tempdir().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (job, probe) = fixture_job(&dir, &active);
    let result = job.execute(|_, _| Ok("x".repeat(RESPONSE_BYTES)));
    assert_eq!(result.unwrap_err(), FAILED);
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&active).unwrap();
}

#[test]
fn worker_unwind_releases_original_lock_and_permit() {
    let dir = tempfile::tempdir().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (job, probe) = fixture_job(&dir, &active);
    let worker = std::thread::spawn(move || -> Result<(), String> {
        job.execute(|_, _| panic!("synthetic conversation worker panic"))
    });
    assert!(worker.join().is_err());
    probe.try_lock_exclusive().unwrap();
    let _permit = Permit::acquire(&active).unwrap();
}

/// Export is optional. Every run still verifies actual encrypted service output;
/// the renderer fixture is copied only from a successful explicit export.
#[test]
fn encrypted_conversation_journey_exports_original_native_wire() {
    use codeswitch_orchestrator::{Actor, Command, Operation};
    use serde_json::{json, Value};
    use uuid::Uuid;
    let dir = tempfile::tempdir().unwrap();
    let active = Arc::new(AtomicBool::new(false));
    let (job, _probe) = fixture_job(&dir, &active);
    let root = dir.path().to_string_lossy().to_string();
    let output = job.execute(|service, session| {
        let created_project = service.execute(Command {
            command_id: Uuid::new_v4().to_string(), expected_revision: 0, actor: Actor::User,
            operation: Operation::CreateProject { name: "Conversation wire 雪".into(), root_path: root },
        })?;
        let project_id = Uuid::parse_str(&created_project.project.unwrap().id).unwrap();
        let list = ConversationListRequest { expected_project_id: project_id, expected_project_revision: created_project.revision };
        let catalog = service.conversation_catalog(session, &list)?;
        assert!(catalog.conversations.is_empty());
        assert!(catalog.selected_conversation_id.is_none());
        let mut cases: Vec<Value> = vec![json!({"name":"emptyCatalog", "request":&list,"response":catalog})];
        let make = |catalog: &ConversationCatalogView, operation: Value| -> ConversationRequest {
            serde_json::from_value(json!({
                "commandId":Uuid::new_v4().to_string(), "expectedProjectId":project_id,
                "expectedProjectRevision":created_project.revision,"expectedCatalogRevision":catalog.revision,
                "expectedSelectionRevision":catalog.selection_revision,
                "expectedConversationId":catalog.selected_conversation_id,"operation":operation
            })).unwrap()
        };
        let first = make(&catalog, json!({"kind":"create","title":"Backend café","objective":"Implement the backend","supervisorProvider":"codex"}));
        checked_json(&first, REQUEST_BYTES).unwrap();
        let first_receipt = service.change_conversation(session, &first)?;
        assert!(!first_receipt.duplicate);
        let first_id = first_receipt.conversation_id;
        cases.push(json!({"name":"createFirst","request":first,"response":first_receipt}));
        let catalog = service.conversation_catalog(session, &list)?;
        assert_eq!(catalog.selected_conversation_id, Some(first_id));
        assert_eq!(catalog.conversations.len(), 1);
        assert_eq!(serde_json::to_value(&catalog.conversations[0]).unwrap()["planState"], "registered");
        cases.push(json!({"name":"firstCatalog","request":list,"response":catalog}));
        let second = make(&catalog, json!({"kind":"create","title":"Frontend 雪","objective":"Implement the frontend","supervisorProvider":"claude"}));
        let second_receipt = service.change_conversation(session, &second)?;
        let second_id = second_receipt.conversation_id;
        assert_ne!(first_id, second_id);
        assert_ne!(first_receipt.team_id, second_receipt.team_id);
        cases.push(json!({"name":"createSecond","request":second,"response":second_receipt}));
        let catalog = service.conversation_catalog(session, &list)?;
        cases.push(json!({"name":"secondCatalog","request":list,"response":catalog}));
        let select = make(&catalog, json!({"kind":"select","conversationId":first_id}));
        let selected = service.change_conversation(session, &select)?;
        assert_eq!(selected.selected_conversation_id, first_id);
        cases.push(json!({"name":"selectFirst","request":select,"response":selected}));
        let catalog = service.conversation_catalog(session, &list)?;
        let rename = make(&catalog, json!({"kind":"rename","conversationId":second_id,"title":"Frontend revised"}));
        let renamed = service.change_conversation(session, &rename)?;
        assert_eq!(renamed.selected_conversation_id, first_id);
        assert_eq!(renamed.selection_revision, catalog.selection_revision);
        cases.push(json!({"name":"renameSecond","request":rename,"response":renamed}));
        let before = serde_json::to_value(service.conversation_catalog(session, &list)?).unwrap();
        let duplicate = service.change_conversation(session, &second)?;
        assert!(duplicate.duplicate);
        assert_eq!(duplicate.selected_conversation_id, second_id);
        cases.push(json!({"name":"duplicateSecondCreate","request":second,"response":duplicate}));
        let recovered = service.conversation_receipt(session, &second)?.unwrap();
        assert!(recovered.duplicate);
        cases.push(json!({"name":"recoverSecondCreate","request":second,"response":recovered}));
        let catalog = service.conversation_catalog(session, &list)?;
        assert_eq!(before, serde_json::to_value(&catalog).unwrap());
        assert_eq!(catalog.selected_conversation_id, Some(first_id));
        cases.push(json!({"name":"finalCatalog","request":list,"response":catalog}));
        let missing = make(&catalog, json!({"kind":"select","conversationId":second_id}));
        let absent = service.conversation_receipt(session, &missing)?;
        assert!(absent.is_none());
        cases.push(json!({"name":"absentReceipt","request":missing,"response":absent}));
        Ok(json!({"schema":1,"source":"encrypted-native-conversation-test","cases":cases}))
    }).unwrap();
    checked_json(&output, RESPONSE_BYTES).unwrap();
    if let Some(path) = std::env::var_os("CODESWITCH_CONVERSATION_WIRE") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&output).unwrap())
            .unwrap();
        file.write_all(b"\n").unwrap();
        file.sync_all().unwrap();
    }
}

#[test]
fn valid_maximum_escaped_objective_and_title_fit_native_request_envelope() {
    let request: ConversationRequest = serde_json::from_value(serde_json::json!({
        "commandId": "maximum-escaped-request",
        "expectedProjectId": uuid::Uuid::new_v4(),
        "expectedProjectRevision": 1,
        "expectedCatalogRevision": 0,
        "expectedSelectionRevision": 0,
        "expectedConversationId": null,
        "operation": {
            "kind": "create",
            "title": "\"".repeat(256),
            "objective": "\"".repeat(16384),
            "supervisorProvider": "codex"
        }
    }))
    .unwrap();
    request.validate_shape().unwrap();
    let serialized = serde_json::to_vec(&request).unwrap();
    assert!(serialized.len() > 32 * 1024);
    checked_json(&request, REQUEST_BYTES).unwrap();
}
