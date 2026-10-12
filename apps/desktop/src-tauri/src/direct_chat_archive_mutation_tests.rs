use super::*;
use codeswitch_storage::ordinary_archive::{ArchiveBodyView, ArchiveTurnView};
use serde_json::json;

struct Case {
    identity: RequestIdentity,
    copy: WorkingCopyBinding,
    root: PathBuf,
    header: Conversation,
    turn: Turn,
}
impl Case {
    fn new() -> Self {
        let identity = RequestIdentity {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let copy = WorkingCopyBinding {
            project_id: identity.project_id,
            working_copy_id: "original".into(),
            root_generation: "native-original-copy".into(),
        };
        let root = PathBuf::from("/not-a-live-project");
        let header = serde_json::from_value(json!({"id":identity.conversation_id,"projectId":identity.project_id,"title":"Archive request","updatedAt":10,"turns":[],"provider":"codex","workingCopy":copy,"workingCopyRoot":root})).unwrap();
        let turn = serde_json::from_value(json!({"id":identity.turn_id,"commandId":identity.request_id,"prompt":"Original request","phase":"queued","events":[],"usage":null,"error":null})).unwrap();
        Self {
            identity,
            copy,
            root,
            header,
            turn,
        }
    }
    fn original(&self) -> OriginalRequest<'_> {
        OriginalRequest {
            identity: &self.identity,
            provider: self.header.provider,
            prompt: &self.turn.prompt,
            requested_settings: &self.turn.requested_settings,
            parallel_enabled: self.turn.parallel_enabled,
            working_copy_id: self.turn.working_copy_id.as_deref(),
            working_copy: &self.copy,
            working_copy_root: &self.root,
            selected_skill: self.turn.selected_skill.as_ref(),
            recall: self.turn.recall.as_ref(),
        }
    }
    fn append(&self) -> LiveArchiveMutation {
        append(AppendInput {
            baseline: AppendBaseline::New {
                epoch: Uuid::new_v4(),
                lifecycle_revision: 2,
            },
            original: self.original(),
            header: &self.header,
            turn: &self.turn,
        })
        .unwrap()
    }
    fn next(&self) -> Self {
        let identity = RequestIdentity {
            turn_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            ..self.identity.clone()
        };
        let mut turn = self.turn.clone();
        turn.id = identity.turn_id.to_string();
        turn.command_id = identity.request_id.to_string();
        turn.prompt = "Next original request".into();
        let mut header = self.header.clone();
        header.updated_at += 1;
        Self {
            identity,
            copy: self.copy.clone(),
            root: self.root.clone(),
            header,
            turn,
        }
    }
}
fn blob(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
fn records(plan: &LiveArchiveMutation) -> Vec<ArchiveRecordChange> {
    plan.bind_staged_bodies(
        &blob(plan.header_body()),
        plan.turn_body().map(blob).as_ref(),
    )
    .unwrap()
}
struct Baseline {
    header: ArchiveConversationView,
    latest: ArchiveLatestTurnView,
    active: ArchiveActiveTurnView,
}
impl Baseline {
    fn from_append(plan: &LiveArchiveMutation) -> Self {
        let changes = records(plan);
        let ArchiveRecordChange::Conversation {
            record,
            expected_revision,
        } = &changes[0]
        else {
            panic!("header");
        };
        let header = ArchiveBodyView {
            record: record.clone(),
            body: plan.header_body().to_vec(),
            revision: expected_revision + 1,
            epoch: plan.epoch(),
            lifecycle_revision: plan.lifecycle_revision(),
        };
        let ArchiveRecordChange::Turn {
            record,
            expected_revision,
        } = &changes[1]
        else {
            panic!("turn");
        };
        let latest = ArchiveLatestTurnView {
            turn: Some(ArchiveTurnView {
                record: record.clone(),
                body: plan.turn_body().unwrap().to_vec(),
                revision: expected_revision + 1,
            }),
            epoch: plan.epoch(),
            lifecycle_revision: plan.lifecycle_revision(),
            conversation_revision: header.revision,
        };
        let ArchiveRecordChange::ActiveTurn {
            record,
            expected_revision,
        } = &changes[2]
        else {
            panic!("active");
        };
        let active = ArchiveActiveTurnView {
            record: record.clone(),
            revision: expected_revision + 1,
            epoch: plan.epoch(),
            lifecycle_revision: plan.lifecycle_revision(),
        };
        Self {
            header,
            latest,
            active,
        }
    }
    fn borrowed(&self) -> ExistingConversation<'_> {
        ExistingConversation {
            header: &self.header,
            latest: &self.latest,
            active: &self.active,
        }
    }
    fn apply(&mut self, plan: &LiveArchiveMutation) {
        for change in records(plan) {
            match change {
                ArchiveRecordChange::Conversation {
                    expected_revision,
                    record,
                } => {
                    assert_eq!(expected_revision, self.header.revision);
                    self.header.record = record;
                    self.header.body = plan.header_body().to_vec();
                    self.header.revision += 1;
                    self.latest.conversation_revision = self.header.revision;
                }
                ArchiveRecordChange::Turn {
                    expected_revision,
                    record,
                } => {
                    assert_eq!(
                        expected_revision,
                        self.latest.turn.as_ref().unwrap().revision
                    );
                    self.latest.turn = Some(ArchiveTurnView {
                        record,
                        body: plan.turn_body().unwrap().to_vec(),
                        revision: expected_revision + 1,
                    });
                }
                ArchiveRecordChange::ActiveTurn {
                    expected_revision,
                    record,
                } => {
                    assert_eq!(expected_revision, self.active.revision);
                    self.active.record = record;
                    self.active.revision += 1;
                }
                _ => panic!("unexpected record"),
            }
        }
    }
    fn terminal(case: &Case) -> Self {
        let mut value = Self::from_append(&case.append());
        let mut turn = case.turn.clone();
        turn.phase = Phase::Completed;
        let plan = update(UpdateInput {
            baseline: value.borrowed(),
            original: case.original(),
            header: &case.header,
            turn: TurnUpdate::Replace(&turn),
        })
        .unwrap();
        value.apply(&plan);
        value
    }
}
#[test]
fn append_plans_one_header_one_turn_and_one_exact_held_owner_without_io() {
    let case = Case::new();
    let plan = case.append();
    let header: Value = serde_json::from_slice(plan.header_body()).unwrap();
    assert!(header.get("turns").is_none());
    assert_eq!(plan.identity(), &case.identity);
    let changes = records(&plan);
    assert_eq!(changes.len(), 3);
    let ArchiveRecordChange::Conversation {
        expected_revision,
        record,
    } = &changes[0]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 0);
    assert_eq!(record.last_turn_ordinal, 1);
    assert_eq!(record.closed_through_ordinal, 0);
    assert_eq!(record.first_turn.as_ref(), Some(&case.identity));
    let ArchiveRecordChange::ActiveTurn {
        expected_revision,
        record,
    } = &changes[2]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 0);
    assert_eq!(record.identity.as_ref(), Some(&case.identity));
}
#[test]
fn terminal_phase_closes_content_but_preserves_the_exact_original_active_pointer() {
    let case = Case::new();
    let baseline = Baseline::from_append(&case.append());
    let mut turn = case.turn.clone();
    turn.phase = Phase::Failed;
    turn.error = Some("Transport remains unresolved".into());
    let plan = update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::Replace(&turn),
    })
    .unwrap();
    let changes = records(&plan);
    let ArchiveRecordChange::Turn {
        expected_revision,
        record,
    } = &changes[1]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 1);
    assert!(record.closed);
    let ArchiveRecordChange::Conversation { record, .. } = &changes[0] else {
        panic!();
    };
    assert_eq!(record.closed_through_ordinal, 1);
    let ArchiveRecordChange::ActiveTurn { record, .. } = &changes[2] else {
        panic!();
    };
    assert_eq!(record.identity, baseline.active.record.identity);
}
#[test]
fn updates_refuse_changes_to_original_request_fields_even_with_same_turn_identity() {
    let case = Case::new();
    let baseline = Baseline::from_append(&case.append());
    for field in 0..8 {
        let mut turn = case.turn.clone();
        match field {
            0 => turn.prompt.push_str(" changed"),
            1 => turn.requested_settings.model = Some("different-model".into()),
            2 => turn.parallel_enabled = true,
            3 => turn.working_copy_id = Some("another-copy".into()),
            4 => {
                turn.selected_skill = Some(codeswitch_orchestrator::skills::SkillVersionRef {
                    namespace: "user".into(),
                    name: "new-skill".into(),
                    version: "1".into(),
                    bundle_hash: "b".repeat(64),
                })
            }
            5 => turn.command_id = Uuid::new_v4().to_string(),
            6 => turn.id = Uuid::new_v4().to_string(),
            _ => {
                turn.recall = Some(codeswitch_orchestrator::recall::RecallSelection {
                    max_bytes: 8192,
                    items: vec![],
                })
            }
        }
        assert!(
            update(UpdateInput {
                baseline: baseline.borrowed(),
                original: case.original(),
                header: &case.header,
                turn: TurnUpdate::Replace(&turn)
            })
            .is_err(),
            "field {field}"
        );
    }
}
#[test]
fn proposed_original_binding_cannot_rewrite_the_authenticated_prior_request() {
    let mut case = Case::new();
    let baseline = Baseline::from_append(&case.append());
    case.turn.prompt = "Reconstructed different original".into();
    assert!(update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::Replace(&case.turn)
    })
    .is_err());
}
#[test]
fn closed_prior_body_is_immutable_and_legacy_defaults_are_never_written_as_original_bytes() {
    let case = Case::new();
    let mut baseline = Baseline::terminal(&case);
    let mut turn: Value =
        serde_json::from_slice(&baseline.latest.turn.as_ref().unwrap().body).unwrap();
    for key in [
        "requests",
        "messageEvents",
        "requestedSettings",
        "launchSettings",
        "parallelEnabled",
        "workingCopyId",
        "selectedSkill",
        "skillDelivery",
        "effectiveModel",
        "effectiveEffort",
    ] {
        turn.as_object_mut().unwrap().remove(key);
    }
    let original = bytes(&turn).unwrap();
    let saved = baseline.latest.turn.as_mut().unwrap();
    saved.body = original.clone();
    saved.record.body = blob(&original);
    let interpreted: Turn = serde_json::from_value(turn).unwrap();
    assert!(update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::Replace(&interpreted)
    })
    .is_err());
    let plan = update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::PreserveOriginal,
    })
    .unwrap();
    assert!(plan.turn_body().is_none());
    assert!(!records(&plan)
        .iter()
        .any(|change| matches!(change, ArchiveRecordChange::Turn { .. })));
    assert_eq!(baseline.latest.turn.as_ref().unwrap().body, original);
}
#[test]
fn changed_closed_progress_body_is_rejected_while_header_only_bookkeeping_preserves_it() {
    let case = Case::new();
    let baseline = Baseline::terminal(&case);
    let mut turn: Turn =
        serde_json::from_slice(&baseline.latest.turn.as_ref().unwrap().body).unwrap();
    turn.error = Some("late replacement".into());
    assert!(update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::Replace(&turn)
    })
    .is_err());
    let mut header = case.header.clone();
    header.title = "Updated title".into();
    header.updated_at += 1;
    let plan = update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &header,
        turn: TurnUpdate::PreserveOriginal,
    })
    .unwrap();
    assert!(plan.turn_body().is_none());
    assert_eq!(records(&plan).len(), 2);
}
#[test]
fn append_can_advance_beyond_the_former_hundred_turn_limit_without_loading_prior_turns() {
    let case = Case::new();
    let mut baseline = Baseline::terminal(&case);
    let next = case.next();
    baseline.active.record.identity = None;
    baseline.header.record.last_turn_ordinal = 100;
    baseline.header.record.closed_through_ordinal = 100;
    baseline.latest.turn.as_mut().unwrap().record.ordinal = 100;
    let plan = append(AppendInput {
        baseline: AppendBaseline::Existing(baseline.borrowed()),
        original: next.original(),
        header: &next.header,
        turn: &next.turn,
    })
    .unwrap();
    let changes = records(&plan);
    let ArchiveRecordChange::Conversation { record, .. } = &changes[0] else {
        panic!();
    };
    assert_eq!(record.last_turn_ordinal, 101);
    assert_eq!(record.closed_through_ordinal, 100);
    let ArchiveRecordChange::Turn {
        record,
        expected_revision,
    } = &changes[1]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 0);
    assert_eq!(record.ordinal, 101);
}
#[test]
fn append_never_overwrites_a_terminal_but_still_held_original_owner() {
    let case = Case::new();
    let baseline = Baseline::terminal(&case);
    let next = case.next();
    assert!(append(AppendInput {
        baseline: AppendBaseline::Existing(baseline.borrowed()),
        original: next.original(),
        header: &next.header,
        turn: &next.turn
    })
    .is_err());
}
#[test]
fn mixed_revision_epoch_lifecycle_or_foreign_active_baselines_are_rejected() {
    let case = Case::new();
    for corruption in 0..6 {
        let mut baseline = Baseline::from_append(&case.append());
        match corruption {
            0 => baseline.latest.conversation_revision += 1,
            1 => baseline.latest.epoch = Uuid::new_v4(),
            2 => baseline.active.lifecycle_revision += 1,
            3 => baseline.active.record.project_id = Uuid::new_v4(),
            4 => baseline.active.record.identity.as_mut().unwrap().request_id = Uuid::new_v4(),
            _ => baseline.latest.turn.as_mut().unwrap().revision = 0,
        }
        assert!(
            update(UpdateInput {
                baseline: baseline.borrowed(),
                original: case.original(),
                header: &case.header,
                turn: TurnUpdate::PreserveOriginal
            })
            .is_err(),
            "corruption {corruption}"
        );
    }
}
#[test]
fn ordinal_overflow_and_noncontiguous_closed_predecessors_refuse_append_and_update() {
    let case = Case::new();
    let next = case.next();
    let mut baseline = Baseline::terminal(&case);
    baseline.active.record.identity = None;
    baseline.header.record.last_turn_ordinal = i64::MAX as u64;
    baseline.header.record.closed_through_ordinal = i64::MAX as u64;
    baseline.latest.turn.as_mut().unwrap().record.ordinal = i64::MAX as u64;
    assert!(append(AppendInput {
        baseline: AppendBaseline::Existing(baseline.borrowed()),
        original: next.original(),
        header: &next.header,
        turn: &next.turn
    })
    .is_err());
    let mut baseline = Baseline::from_append(&case.append());
    baseline.header.record.last_turn_ordinal = 3;
    baseline.latest.turn.as_mut().unwrap().record.ordinal = 3;
    assert!(update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::PreserveOriginal
    })
    .is_err());
    baseline.active.record.identity = None;
    assert!(append(AppendInput {
        baseline: AppendBaseline::Existing(baseline.borrowed()),
        original: next.original(),
        header: &next.header,
        turn: &next.turn
    })
    .is_err());
}
#[test]
fn provider_project_and_copy_changes_or_embedded_transcript_cannot_be_smuggled_in_a_header() {
    let case = Case::new();
    let baseline = Baseline::from_append(&case.append());
    for corruption in 0..5 {
        let mut header = case.header.clone();
        match corruption {
            0 => header.provider = ChatProvider::Claude,
            1 => header.project_id = Uuid::new_v4().to_string(),
            2 => header.working_copy.as_mut().unwrap().root_generation = "replaced".into(),
            3 => header.working_copy_root = Some(PathBuf::from("/foreign-project")),
            _ => header.turns.push(case.turn.clone()),
        }
        assert!(update(UpdateInput {
            baseline: baseline.borrowed(),
            original: case.original(),
            header: &header,
            turn: TurnUpdate::PreserveOriginal
        })
        .is_err());
    }
}
#[test]
fn aggregate_body_budget_and_wrong_staged_body_references_fail_before_publication() {
    let case = Case::new();
    let baseline = Baseline::from_append(&case.append());
    let mut turn = case.turn.clone();
    turn.events.push(
        serde_json::from_value(
            json!({"sequence":1,"kind":"message","text":"x".repeat(LIVE_BODY_BUDGET)}),
        )
        .unwrap(),
    );
    let error = update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::Replace(&turn),
    })
    .err()
    .unwrap();
    assert!(error.contains("budget"));
    let plan = case.append();
    let mut wrong = blob(plan.header_body());
    wrong.hash = "f".repeat(64);
    assert!(plan
        .bind_staged_bodies(&wrong, plan.turn_body().map(blob).as_ref())
        .is_err());
    assert!(plan
        .bind_staged_bodies(&blob(plan.header_body()), None)
        .is_err());
}
#[test]
fn fresh_append_accepts_only_queued_or_preparing_original_turns() {
    let mut case = Case::new();
    case.turn.phase = Phase::Running;
    assert!(append(AppendInput {
        baseline: AppendBaseline::New {
            epoch: Uuid::new_v4(),
            lifecycle_revision: 0
        },
        original: case.original(),
        header: &case.header,
        turn: &case.turn
    })
    .is_err());
    case.turn.phase = Phase::Preparing;
    assert!(append(AppendInput {
        baseline: AppendBaseline::New {
            epoch: Uuid::new_v4(),
            lifecycle_revision: 0
        },
        original: case.original(),
        header: &case.header,
        turn: &case.turn
    })
    .is_ok());
}

#[test]
fn authenticated_empty_existing_header_appends_its_first_turn_at_existing_revisions() {
    let case = Case::new();
    let mut baseline = Baseline::from_append(&case.append());
    baseline.header.record.first_turn = None;
    baseline.header.record.last_turn_ordinal = 0;
    baseline.header.record.closed_through_ordinal = 0;
    baseline.header.record.catalog.phase = None;
    baseline.latest.turn = None;
    baseline.active.record.identity = None;
    let plan = append(AppendInput {
        baseline: AppendBaseline::Existing(baseline.borrowed()),
        original: case.original(),
        header: &case.header,
        turn: &case.turn,
    })
    .unwrap();
    let changes = records(&plan);
    let ArchiveRecordChange::Conversation {
        expected_revision,
        record,
    } = &changes[0]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 1);
    assert_eq!(record.first_turn.as_ref(), Some(&case.identity));
    assert_eq!(record.last_turn_ordinal, 1);
    let ArchiveRecordChange::ActiveTurn {
        expected_revision,
        record,
    } = &changes[2]
    else {
        panic!();
    };
    assert_eq!(*expected_revision, 1);
    assert_eq!(record.identity.as_ref(), Some(&case.identity));
}

#[test]
fn omitted_closed_turn_and_empty_active_writes_keep_complete_original_read_guards() {
    let case = Case::new();
    let mut baseline = Baseline::terminal(&case);
    baseline.active.record.identity = None;
    let plan = update(UpdateInput {
        baseline: baseline.borrowed(),
        original: case.original(),
        header: &case.header,
        turn: TurnUpdate::PreserveOriginal,
    })
    .unwrap();
    assert_eq!(records(&plan).len(), 1);
    assert_eq!(
        plan.baselines().header(),
        Some((baseline.header.revision, &baseline.header.record))
    );
    let latest = baseline.latest.turn.as_ref().unwrap();
    assert_eq!(
        plan.baselines().latest_turn(),
        Some((latest.revision, &latest.record))
    );
    assert_eq!(
        plan.baselines().active(),
        Some((baseline.active.revision, &baseline.active.record))
    );
    let fresh = case.append();
    assert!(fresh.baselines().header().is_none());
    assert!(fresh.baselines().latest_turn().is_none());
    assert!(fresh.baselines().active().is_none());
}
