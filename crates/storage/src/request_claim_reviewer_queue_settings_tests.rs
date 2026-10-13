use super::*;
use serde_json::json;

struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    project: Uuid,
    setting: String,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("settings.db"), &[177; 32]).unwrap();
        let project = Uuid::new_v4();
        let setting = format!("learning.review.settings.v1.{project}");
        let f = Self {
            _dir: dir,
            store,
            project,
            setting,
        };
        f.settings(0, true);
        f
    }
    fn settings(&self, revision: u64, enabled: bool) -> String {
        let command = Uuid::new_v4().to_string();
        self.store
            .commit_with_inventory(
                &self.setting,
                revision,
                &command,
                &json!({"format":1,"project":self.project,"revision":revision+1,"enabled":enabled}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&self.project.to_string(), 0),
            )
            .unwrap();
        command
    }
    fn warm(&self) -> Result<()> {
        let gate = self.store.dispatch_guard()?;
        let mut current = self
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::LearningReviewSettings {
                    project: self.project,
                },
            )?
            .ok_or(Error::IntegrityFailed)?;
        let mut complete = current.progress().complete;
        for _ in 0..1000 {
            if complete {
                return Ok(());
            }
            complete = self
                .store
                .advance_native_namespace_current_with_dispatch(&gate, &mut current)?
                .complete;
        }
        if complete {
            Ok(())
        } else {
            Err(Error::InvalidInput)
        }
    }
    fn body(&self, digit: char, settings: u64) -> Value {
        let digest = digit.to_string().repeat(64);
        json!({"format":1,"original":queue_id(self.project,&digest),"project":self.project,
            "revision":1,"sequence":0,"lifecycleGeneration":0,"settingsRevision":settings,
            "queuedAtMs":1,"evidenceDigest":digest,"evidence":{"redactedContext":"Original native fixture observation"},
            "phase":"queued","attempts":0,"deadlineSeconds":120,"executionAvailable":false})
    }
    fn publish(&self, body: &Value) -> Result<CommitResult> {
        let job = uuid(body["original"].as_str().unwrap()).unwrap();
        let gate = self.store.dispatch_guard()?;
        self.store.commit_reviewer_job_with_dispatch(
            &gate,
            self.project,
            &format!("learning.review.job.v1.{job}"),
            0,
            job,
            body,
            &[],
            &[ProjectionGuard {
                key: self.setting.clone(),
                expected_revision: body["settingsRevision"].as_u64().unwrap(),
            }],
            &CommitInventory::project(&self.project.to_string(), 0),
        )
    }
    fn counts(&self) -> (u64, u64, u64, u64) {
        self.store.lock().unwrap().query_row(
            "SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM request_claim_roots),(SELECT count(*) FROM projections WHERE projection_key LIKE 'learning.review.quota.v1.%' OR projection_key='learning.review.scheduler.v1')",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).unwrap()
    }
}
#[test]
fn fresh_jobs_need_actual_current_enabled_settings_and_do_not_reserve_attempts() {
    let f = Fixture::new();
    let body = f.body('a', 1);
    let before = f.counts();
    assert!(
        f.publish(&body).is_err(),
        "authentic but uninspected enabled is insufficient"
    );
    assert_eq!(f.counts(), before);
    f.warm().unwrap();
    let first = f.publish(&body).unwrap();
    assert!(!first.duplicate);
    let after = f.counts();
    assert_eq!(after.1, before.1);
    assert_eq!(after.2, before.2);
    assert_eq!(
        after.3, before.3,
        "enqueue never creates quota or scheduler ownership"
    );
    assert_eq!(body["attempts"], 0);
    assert_eq!(body["executionAvailable"], false);
    f.settings(1, false);
    let disabled = f.body('b', 2);
    let before = f.counts();
    assert!(f.publish(&disabled).is_err());
    assert_eq!(f.counts(), before);
    let original = f.publish(&body).unwrap();
    assert!(
        original.duplicate,
        "historical ACK survives later disabled settings"
    );
    assert_eq!(original.revision, first.revision);
    assert_eq!(f.counts(), before);
    let mut changed = body;
    changed["evidence"]["redactedContext"] = json!("Changed original input");
    assert!(f.publish(&changed).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn format_one_fresh_cancellation_is_not_mistaken_for_an_existing_command() {
    let f = Fixture::new();
    f.warm().unwrap();
    let mut body = f.body('c', 1);
    f.publish(&body).unwrap();
    f.settings(1, false);
    body["revision"] = json!(2);
    body["phase"] = json!("cancelled");
    let job = uuid(body["original"].as_str().unwrap()).unwrap();
    let command = Uuid::new_v4();
    let gate = f.store.dispatch_guard().unwrap();
    let first = f
        .store
        .commit_reviewer_job_with_dispatch(
            &gate,
            f.project,
            &format!("learning.review.job.v1.{job}"),
            1,
            command,
            &body,
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(!first.duplicate);
    let before = f.counts();
    let duplicate = f
        .store
        .commit_reviewer_job_with_dispatch(
            &gate,
            f.project,
            &format!("learning.review.job.v1.{job}"),
            1,
            command,
            &body,
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(f.counts(), before);
}
#[test]
fn coherent_old_enabled_public_head_cannot_override_a_protected_later_disable() {
    let f = Fixture::new();
    f.warm().unwrap();
    let old = f.store.load_projection(&f.setting).unwrap().unwrap();
    let attribution:(String,String,String) = f.store.lock().unwrap().query_row(
        "SELECT origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
        [&f.setting],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).unwrap();
    let later = f.settings(1, false);
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id=?1", [&later])
                .unwrap(),
            1
        );
        c.execute(
            "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
            params![
                old.revision,
                serde_json::to_string(&old.value).unwrap(),
                f.setting
            ],
        )
        .unwrap();
        c.execute("UPDATE data_inventory_records SET origin_command_id=?1,content_hash=?2,ownership_json=?3 WHERE record_kind='projection' AND record_id=?4",
            params![attribution.0,attribution.1,attribution.2,f.setting]).unwrap();
        assert!(
            execution_receipts::command_evidence_present(&c, &later, &mut |_| Ok(())).unwrap(),
            "later private original must survive the public rollback"
        );
    }
    let gate = f.store.dispatch_guard().unwrap();
    let historical = f
        .store
        .read_learning_review_projection_with_dispatch(&gate, f.project, &f.setting)
        .unwrap()
        .unwrap();
    assert_eq!(
        historical, old,
        "old exact original still authenticates as history"
    );
    drop(gate);
    let before = f.counts();
    assert!(f.publish(&f.body('d', 1)).is_err());
    assert!(
        f.warm().is_err(),
        "full protected inspection cannot certify the old public head"
    );
    assert!(f.publish(&f.body('e', 1)).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn missing_settings_locator_or_original_receipt_never_mints_a_job() {
    for original in [false, true] {
        let f = Fixture::new();
        f.warm().unwrap();
        let old = f.body('f', 1);
        f.publish(&old).unwrap();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            if original {
                let job = old["original"].as_str().unwrap();
                assert_eq!(
                    c.execute("DELETE FROM commands WHERE command_id=?1", [job])
                        .unwrap(),
                    1
                );
            } else {
                assert_eq!(
                    c.execute(
                        "DELETE FROM projections WHERE projection_key=?1",
                        [&f.setting]
                    )
                    .unwrap(),
                    1
                );
                c.execute("DELETE FROM commands WHERE projection_key=?1", [&f.setting])
                    .unwrap();
            }
        }
        let before = f.counts();
        assert!(f.publish(&f.body('a', 1)).is_err());
        if original {
            assert!(f.publish(&old).is_err());
        } else {
            assert!(f.publish(&old).unwrap().duplicate);
        }
        assert_eq!(f.counts(), before);
    }
}
