use super::*;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

const ID: &str = "9b1cf4a0-bb08-422f-880c-07957bc9ae20";
const SECOND: &str = "92fe9366-5445-451d-92e3-0b51dc9784d4";
fn hash() -> String {
    "a1".repeat(32)
}
fn prepare_json() -> Value {
    json!({"commandId": ID, "expectedCapacityRevision": 0})
}
fn positive_json() -> Value {
    json!({"experimentId":SECOND,"commandId":ID,"expectedIntentRevision":1,"expectedIntentDigest":hash()})
}
fn restricted_json() -> Value {
    let mut v = positive_json();
    v["expectedPositiveRevision"] = json!(2);
    v["expectedPositiveDigest"] = json!("bc".repeat(32));
    v
}
fn native_stage() -> broker::StageEvidence {
    broker::StageEvidence {
        revision: 1,
        phase: broker::EvidencePhase::Intent,
        command_id: format!("experiment-execution-intent:{SECOND}:1"),
        event_id: ID.into(),
        event_sequence: 37,
        record_digest: hash(),
    }
}
fn native_view() -> broker::ExperimentView {
    broker::ExperimentView {
        revision: 9,
        prepare: broker::PrepareExperiment {
            command_id: Uuid::parse_str(ID).unwrap(),
            expected_capacity_revision: 0,
        },
        experiment_id: Uuid::parse_str(SECOND).unwrap(),
        volume_id: Uuid::new_v4(),
        workspace_id: Uuid::new_v4(),
        phase: broker::ExperimentPhase::Prepared,
        running: false,
        owner_retained: true,
        stop_requested: false,
        active_command_id: None,
        positive_command_id: None,
        restricted_command_id: None,
        persistence_pending: false,
        issue: None,
        evidence: broker::ExperimentEvidence {
            intent: Some(native_stage()),
            ..Default::default()
        },
        execution_available: false,
    }
}
fn native_history() -> broker::ExperimentHistory {
    broker::ExperimentHistory {
        read_core: Uuid::parse_str(ID).unwrap(),
        read_generation: 7,
        experiment_id: None,
        volume_id: None,
        workspace_id: None,
        originating_core: None,
        originating_generation: None,
        evidence: Default::default(),
        execution_available: false,
    }
}

#[test]
fn uuid_wire_accepts_only_canonical_nonnil_strings() {
    let valid: WireUuid = serde_json::from_value(json!(ID)).unwrap();
    assert_eq!(valid.0.to_string(), ID);
    for bad in [
        ID.to_uppercase(),
        ID.replace('-', ""),
        format!("urn:uuid:{ID}"),
        format!("{{{ID}}}"),
        Uuid::nil().to_string(),
        "x".repeat(50_000),
        format!(" {ID}"),
        "".into(),
    ] {
        assert!(serde_json::from_value::<WireUuid>(json!(bad)).is_err());
    }
    for bad in [Value::Null, json!(37), json!([ID]), json!({"id":ID})] {
        assert!(serde_json::from_value::<WireUuid>(bad).is_err());
    }
}

#[test]
fn digests_have_no_normalization_or_unbounded_accepted_text() {
    let valid: WireDigest = serde_json::from_value(json!(hash())).unwrap();
    assert_eq!(valid.0, hash());
    for bad in [
        "A1".repeat(32),
        "ag".repeat(32),
        "a".repeat(63),
        "a".repeat(65),
        "a".repeat(50_000),
        format!("{}\n", hash()),
        "".into(),
    ] {
        assert!(serde_json::from_value::<WireDigest>(json!(bad)).is_err());
    }
}

#[test]
fn all_requests_reject_extra_missing_and_duplicate_fields() {
    fn rejects<T: de::DeserializeOwned>(v: Value) {
        for name in [
            "actor",
            "path",
            "env",
            "argv",
            "permissionProfile",
            "retry",
            "program",
        ] {
            let mut bad = v.clone();
            bad[name] = json!("untrusted");
            assert!(serde_json::from_value::<T>(bad).is_err(), "{name}");
        }
        for key in v.as_object().unwrap().keys() {
            let mut missing = v.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<T>(missing).is_err());
            let rest = serde_json::to_string(&v).unwrap();
            let duplicate = format!(
                "{{{}:{},{}",
                serde_json::to_string(key).unwrap(),
                v[key],
                &rest[1..]
            );
            assert!(serde_json::from_str::<T>(&duplicate).is_err(), "{key}");
        }
    }
    rejects::<PrepareRequest>(prepare_json());
    rejects::<PositiveRequest>(positive_json());
    rejects::<RestrictedRequest>(restricted_json());
    rejects::<StopRequest>(json!({"experimentId":ID}));
}

#[test]
fn stage_revisions_require_exact_expected_values() {
    for bad in [1_u64, 2, MAX_SAFE, MAX_SAFE + 1, u64::MAX] {
        let mut v = prepare_json();
        v["expectedCapacityRevision"] = json!(bad);
        assert_eq!(
            serde_json::from_value::<PrepareRequest>(v)
                .unwrap()
                .validated()
                .unwrap_err(),
            INVALID
        );
    }
    for bad in [0_u64, 2, MAX_SAFE + 1, u64::MAX] {
        let mut v = positive_json();
        v["expectedIntentRevision"] = json!(bad);
        assert_eq!(
            serde_json::from_value::<PositiveRequest>(v)
                .unwrap()
                .validated()
                .unwrap_err(),
            INVALID
        );
    }
    for field in ["expectedIntentRevision", "expectedPositiveRevision"] {
        let mut v = restricted_json();
        v[field] = json!(MAX_SAFE + 1);
        assert_eq!(
            serde_json::from_value::<RestrictedRequest>(v)
                .unwrap()
                .validated()
                .unwrap_err(),
            INVALID
        );
    }
    for bad in [json!(-1), json!(1.5), json!("0"), Value::Null] {
        let mut v = prepare_json();
        v["expectedCapacityRevision"] = bad;
        assert!(serde_json::from_value::<PrepareRequest>(v).is_err());
    }
}

#[test]
fn identical_retries_preserve_all_supplied_ids_revisions_and_hashes() {
    let p = serde_json::from_value::<PrepareRequest>(prepare_json()).unwrap();
    assert_eq!(p.clone().validated().unwrap(), p.validated().unwrap());
    let p = serde_json::from_value::<PositiveRequest>(positive_json()).unwrap();
    let (id, a) = p.clone().validated().unwrap();
    let (_, b) = p.validated().unwrap();
    assert_eq!(id.to_string(), SECOND);
    assert_eq!(a, b);
    assert_eq!(a.command_id.to_string(), ID);
    assert_eq!(a.expected_intent_revision, 1);
    assert_eq!(a.expected_intent_digest, hash());
    let p = serde_json::from_value::<RestrictedRequest>(restricted_json()).unwrap();
    let (id, a) = p.clone().validated().unwrap();
    let (_, b) = p.validated().unwrap();
    assert_eq!(id.to_string(), SECOND);
    assert_eq!(a, b);
    assert_eq!(a.command_id.to_string(), ID);
    assert_eq!(a.expected_intent_revision, 1);
    assert_eq!(a.expected_intent_digest, hash());
    assert_eq!(a.expected_positive_revision, 2);
    assert_eq!(a.expected_positive_digest, "bc".repeat(32));
}

#[test]
fn live_view_whitelists_bounded_fields_and_preserves_explicit_nulls() {
    let native = native_view();
    let v = serde_json::to_value(view(native).unwrap()).unwrap();
    assert_eq!(
        v,
        json!({
            "version":1,"revision":9,"prepare":{"commandId":ID,"expectedCapacityRevision":0},
            "experimentId":SECOND,"phase":"prepared","running":false,"ownerRetained":true,
            "stopRequested":false,"activeCommandId":null,"positiveCommandId":null,"restrictedCommandId":null,
            "persistencePending":false,"issue":null,"executionAvailable":false,
            "evidence":{"reservation":null,"preparation":null,"configuration":null,"positive":null,"restricted":null,
            "intent":{"revision":1,"phase":"intent","commandId":format!("experiment-execution-intent:{SECOND}:1"),
                "eventId":ID,"eventSequence":37,"recordDigest":hash()}}
        })
    );
    assert!(v.get("volumeId").is_none());
    assert!(v.get("workspaceId").is_none());
}

#[test]
fn enum_wire_names_are_exact_and_exhaustive() {
    macro_rules! cases {
        ($target:ident,$source:ident,$($case:ident=>$name:literal),+ $(,)?) => {
            $(assert_eq!(serde_json::to_value($target::from(broker::$source::$case)).unwrap(),json!($name));)+
        };
    }
    cases!(Phase,ExperimentPhase,Checking=>"checking",Preparing=>"preparing",Prepared=>"prepared",
        PositiveRunning=>"positiveRunning",PositiveObserved=>"positiveObserved",RestrictedRunning=>"restrictedRunning",
        RestrictedObserved=>"restrictedObserved",PersistencePending=>"persistencePending",Stopped=>"stopped",
        PreflightUnavailable=>"preflightUnavailable",ReservationUncertain=>"reservationUncertain",HistoryOnly=>"historyOnly",
        ReconciliationRequired=>"reconciliationRequired");
    cases!(Issue,ExperimentIssue,SigningUnavailable=>"signingUnavailable",CandidateUnavailable=>"candidateUnavailable",
        CandidateMismatch=>"candidateMismatch",Stopped=>"stopped",Persistence=>"persistence",
        ReservationUncertain=>"reservationUncertain",HistoricalReservation=>"historicalReservation",OwnerLost=>"ownerLost",
        NativeUncertain=>"nativeUncertain",SourceUnavailable=>"sourceUnavailable");
    cases!(EvidencePhase,EvidencePhase,Reserved=>"reserved",Intent=>"intent",AllocationStarted=>"allocationStarted",
        AllocationObserved=>"allocationObserved",PreparationStarted=>"preparationStarted",Prepared=>"prepared",
        StagingStarted=>"stagingStarted",Staged=>"staged",Claimed=>"claimed",Observed=>"observed",Stopped=>"stopped",
        ReconciliationRequired=>"reconciliationRequired");
}

#[test]
fn evidence_rejects_unsafe_numbers_ids_paths_and_oversized_receipt_text() {
    let original = native_stage();
    for revision in [0, 9, u64::MAX] {
        let mut v = original.clone();
        v.revision = revision;
        assert!(stage(Some(v), 8).is_err());
    }
    let mut v = original.clone();
    v.revision = 8;
    assert!(stage(Some(v), 8).is_ok());
    for sequence in [0, MAX_SAFE + 1, u64::MAX] {
        let mut v = original.clone();
        v.event_sequence = sequence;
        assert!(stage(Some(v), 8).is_err());
    }
    for command in [
        "".into(),
        "x".repeat(257),
        "/private/path".into(),
        "bad\ntext".into(),
        "🦀".into(),
    ] {
        let mut v = original.clone();
        v.command_id = command;
        assert!(stage(Some(v), 8).is_err());
    }
    for event in [
        Uuid::nil().to_string(),
        ID.to_uppercase(),
        "private-detail".into(),
    ] {
        let mut v = original.clone();
        v.event_id = event;
        assert!(stage(Some(v), 8).is_err());
    }
    let mut v = original.clone();
    v.record_digest = "x".repeat(64);
    assert!(stage(Some(v), 8).is_err());
    let mut v = original;
    v.command_id = "qualification-experiment-capacity-reserved-v1".into();
    assert!(stage(Some(v), 1).is_ok());
}

#[test]
fn slot_revision_caps_match_each_independent_journal() {
    for (slot, max) in [(0, 1), (1, 8), (2, 4), (3, 2), (4, 2), (5, 2)] {
        for revision in [max, max + 1] {
            let mut v = broker::ExperimentEvidence::default();
            let mut s = native_stage();
            s.revision = revision;
            *match slot {
                0 => &mut v.reservation,
                1 => &mut v.preparation,
                2 => &mut v.configuration,
                3 => &mut v.intent,
                4 => &mut v.positive,
                _ => &mut v.restricted,
            } = Some(s);
            assert_eq!(evidence(v).is_ok(), revision == max);
        }
    }
}

#[test]
fn invalid_live_metadata_never_leaks_or_reports_execution_authority() {
    let mut v = native_view();
    v.revision = MAX_SAFE + 1;
    assert!(view(v).is_err());
    let mut v = native_view();
    v.revision = 0;
    assert!(view(v).is_err());
    let mut v = native_view();
    v.execution_available = true;
    assert!(view(v).is_err());
    let mut v = native_view();
    v.experiment_id = Uuid::nil();
    assert!(view(v).is_err());
    let mut v = native_view();
    v.prepare.command_id = Uuid::nil();
    assert!(view(v).is_err());
    let mut v = native_view();
    v.active_command_id = Some(Uuid::nil());
    assert!(view(v).is_err());
    let mut v = native_view();
    v.prepare.expected_capacity_revision = 1;
    assert!(view(v).is_err());
}

#[test]
fn empty_and_reserved_history_preserve_actual_original_identities_only() {
    let v = serde_json::to_value(history(native_history()).unwrap()).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["readCore"], ID);
    assert_eq!(v["readGeneration"], 7);
    for field in [
        "experimentId",
        "volumeId",
        "workspaceId",
        "originatingCore",
        "originatingGeneration",
    ] {
        assert!(v[field].is_null());
    }
    assert_eq!(v["readOnly"], true);
    assert_eq!(v["executionAvailable"], false);
    let mut native = native_history();
    native.experiment_id = Some(Uuid::parse_str(SECOND).unwrap());
    let volume = Uuid::new_v4();
    let workspace = Uuid::new_v4();
    let origin = Uuid::new_v4();
    native.volume_id = Some(volume);
    native.workspace_id = Some(workspace);
    native.originating_core = Some(origin);
    native.originating_generation = Some(2);
    let mut reserved = native_stage();
    reserved.phase = broker::EvidencePhase::Reserved;
    native.evidence.reservation = Some(reserved);
    let v = serde_json::to_value(history(native).unwrap()).unwrap();
    assert_eq!(v["experimentId"], SECOND);
    assert_eq!(v["volumeId"], volume.to_string());
    assert_eq!(v["workspaceId"], workspace.to_string());
    assert_eq!(v["originatingCore"], origin.to_string());
    assert_eq!(v["originatingGeneration"], 2);
    assert_eq!(v["readCore"], ID);
}

#[test]
fn history_rejects_partial_identities_or_evidence_without_reservation() {
    let mut v = native_history();
    v.experiment_id = Some(Uuid::new_v4());
    assert!(history(v).is_err());
    let mut v = native_history();
    v.evidence.intent = Some(native_stage());
    assert!(history(v).is_err());
    let mut v = native_history();
    v.evidence.reservation = Some(native_stage());
    assert!(history(v).is_err());
    let mut v = native_history();
    v.read_generation = MAX_SAFE + 1;
    assert!(history(v).is_err());
    let mut v = native_history();
    v.execution_available = true;
    assert!(history(v).is_err());
    let mut v = native_history();
    v.read_core = Uuid::nil();
    assert!(history(v).is_err());
}

#[test]
fn status_and_stop_use_inert_broker_without_runtime_or_owner_creation() {
    let broker = broker::DesktopExperimentBroker::new();
    for _ in 0..3 {
        assert!(status_for(&broker).unwrap().is_none());
        assert_eq!(
            stop_for(
                &broker,
                serde_json::from_value(json!({"experimentId":ID})).unwrap()
            )
            .unwrap_err(),
            STOP
        );
        assert_eq!(
            current_experiment(&broker, Uuid::parse_str(ID).unwrap()).unwrap_err(),
            ACTION
        );
        assert!(status_for(&broker).unwrap().is_none());
    }
}

#[test]
fn blocking_adapter_calls_once_off_thread_and_redacts_private_errors() {
    let current = std::thread::current().id();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let result = tauri::async_runtime::block_on(background(ACTION, move || {
        assert_ne!(current, std::thread::current().id());
        observed.fetch_add(1, Ordering::SeqCst);
        Ok(37)
    }))
    .unwrap();
    assert_eq!(result, 37);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let result = tauri::async_runtime::block_on(background::<()>(HISTORY, || {
        Err("private native path and diagnostic".into())
    }));
    assert_eq!(result.unwrap_err(), HISTORY);
    let result = tauri::async_runtime::block_on(background::<()>(ACTION, || {
        panic!("synthetic private detail")
    }));
    assert_eq!(result.unwrap_err(), ACTION);
}
