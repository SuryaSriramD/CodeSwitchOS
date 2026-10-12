//! Exact original admission/profile history, including pre-inventory recipes.
//! Read-only P/Q/private authentication never retrofits ownership or issues a
//! permit; absent damaged witnesses cannot become a new original command.
use super::*;
impl Store {
    /// Authenticate the observed public admission head's original recipe,
    /// including a companion. This does not prove protected latestness and is
    /// historical metadata only; current policy/counter consumers must use
    /// read_native_namespace_current after native inspection. None is not absence.
    pub fn read_admission_projection(&self) -> Result<Option<Projection>> {
        let at = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 64 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        let name = "execution.admission.v1";
        charge(512)?;
        let metadata:Option<(u64,usize)>=tx.query_row("SELECT revision,length(CAST(value_json AS BLOB)) FROM projections WHERE projection_key=?1",[name],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        let latest = crate::latest_command::latest_command_id_in(&tx, name)?;
        let origin:Option<String>=tx.query_row("SELECT origin_command_id FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[name],|r|bounded(r,0,256)).optional()?;
        let Some((revision, len)) = metadata else {
            if latest.is_some() || origin.is_some() {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        };
        if len > MAX_COMMIT_BYTES {
            return Err(Error::InvalidInput);
        }
        charge(len)?;
        let bytes = tx.query_row(
            "SELECT value_json FROM projections WHERE projection_key=?1",
            [name],
            |r| bounded(r, 0, MAX_COMMIT_BYTES),
        )?;
        let projection = Projection {
            revision,
            value: serde_json::from_str(&bytes)?,
        };
        let origin = origin.or(latest).ok_or(Error::IntegrityFailed)?;
        let primary: String = tx.query_row(
            "SELECT projection_key FROM commands WHERE command_id=?1",
            [&origin],
            |r| bounded(r, 0, 256),
        )?;
        if primary == name {
            original_companion::authenticate_primary(
                &tx,
                &self.key,
                name,
                &origin,
                &projection,
                &mut charge,
            )?;
        } else {
            original_companion::authenticate(
                &tx,
                &self.key,
                &primary,
                &origin,
                name,
                &projection,
                &mut charge,
            )?;
        }
        tx.commit()?;
        Ok(Some(projection))
    }
    pub fn read_admission_original(&self, name: &str, command: &str) -> Result<Option<Projection>> {
        validate_id(command)?;
        if name != "execution.admission.v1"
            && !name
                .strip_prefix("conversation.execution-profile.v1.")
                .is_some_and(|id| Uuid::parse_str(id).is_ok_and(|id| !id.is_nil()))
        {
            return Err(Error::InvalidInput);
        }
        let at = std::time::Instant::now();
        let mut spent = 0usize;
        let mut charge = |n: usize| {
            spent = spent.checked_add(n).ok_or(Error::InvalidInput)?;
            if spent > 64 * 1024 * 1024 || at.elapsed() > Duration::from_secs(5) {
                return Err(Error::InvalidInput);
            }
            evidence_read_budget::charge(n).map_err(Into::into)
        };
        let mut c = self.lock()?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Deferred)?;
        charge(512)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE command_id=?1)",
            [command],
            |r| r.get(0),
        )?;
        if !exists {
            if command_evidence_present(&tx, command, &mut charge)? {
                return Err(Error::IntegrityFailed);
            }
            tx.commit()?;
            return Ok(None);
        }
        // Public legacy originals may legitimately predate inventory. Budget
        // their bounded bytes without requiring (or inventing) attribution; the
        // protected Q/private original authentication below remains mandatory.
        charge(512)?;
        let lengths: (usize, usize, usize, usize, usize) = tx.query_row(
            "SELECT length(CAST(projection_key AS BLOB)),length(CAST(request_hash AS BLOB)),length(CAST(result_json AS BLOB)),length(CAST(projection_json AS BLOB)),length(CAST(recorded_at AS BLOB)) FROM commands WHERE command_id=?1",
            [command], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        if lengths.0 > 256
            || lengths.1 > 64
            || lengths.2 > 1024
            || lengths.3 > MAX_COMMIT_BYTES
            || lengths.4 > 128
        {
            return Err(Error::InvalidInput);
        }
        charge(lengths.0 + lengths.1 + lengths.2 + lengths.3 + lengths.4 + command.len())?;
        let row = original_charged(&tx, command, &mut charge)?.ok_or(Error::IntegrityFailed)?;
        if row.key != name {
            return Err(Error::IdempotencyConflict);
        }
        let result: CommitResult = serde_json::from_str(&row.result_json)?;
        let projection = Projection {
            revision: result.revision,
            value: serde_json::from_str(&row.projection_json)?,
        };
        original_companion::authenticate_primary(
            &tx,
            &self.key,
            name,
            command,
            &projection,
            &mut charge,
        )?;
        tx.commit()?;
        Ok(Some(projection))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn legacy_and_new_originals_stay_authenticated_without_retrofitting_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("admission.db"), &[181; 32]).unwrap();
        let name = "execution.admission.v1";
        let value = json!({"revision":1,"legacy":"immutable original"});
        store
            .commit(name, 0, "legacy-admission", &value, &[])
            .unwrap();
        assert_eq!(
            store
                .read_admission_original(name, "legacy-admission")
                .unwrap()
                .unwrap()
                .value,
            value
        );
        assert_eq!(
            store.read_admission_projection().unwrap().unwrap().value,
            value
        );
        let owner = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let inventory = CommitInventory {
            primary: owner.clone(),
            command: owner.clone(),
            events: vec![],
            companions: Default::default(),
        };
        store
            .commit_with_inventory(
                name,
                1,
                "new-native-admission",
                &json!({"revision":2}),
                &[],
                &[],
                &[],
                &inventory,
            )
            .unwrap();
        assert_eq!(
            store
                .read_admission_original(name, "legacy-admission")
                .unwrap()
                .unwrap()
                .value,
            value
        );
        assert_eq!(
            store.read_admission_projection().unwrap().unwrap().revision,
            2
        );
        let before = store.lock().unwrap().total_changes();
        assert_eq!(
            store
                .read_admission_original(name, "new-native-admission")
                .unwrap()
                .unwrap()
                .revision,
            2
        );
        assert_eq!(store.lock().unwrap().total_changes(), before);
        assert_eq!(
            store.projection_revision_with_ownership(name).unwrap(),
            Some((2, owner.ownership))
        );
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE commands SET projection_json=?1 WHERE command_id='legacy-admission'",
                [json!({"revision":1,"legacy":"changed"}).to_string()],
            )
            .unwrap();
        assert!(store
            .read_admission_original(name, "legacy-admission")
            .is_err());
    }
    #[test]
    fn missing_public_original_with_retained_witness_and_changed_head_fail_closed() {
        for cause in 0..2 {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(dir.path().join("admission.db"), &[182; 32]).unwrap();
            let name = "execution.admission.v1";
            store
                .commit(name, 0, "known-admission", &json!({"revision":1}), &[])
                .unwrap();
            let c = store.lock().unwrap();
            if cause == 0 {
                c.execute(
                    "DELETE FROM commands WHERE command_id='known-admission'",
                    [],
                )
                .unwrap();
            } else {
                c.execute(
                    "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                    params![json!({"revision":1,"changed":true}).to_string(), name],
                )
                .unwrap();
            }
            drop(c);
            if cause == 0 {
                assert!(store
                    .read_admission_original(name, "known-admission")
                    .is_err());
            }
            assert!(store.read_admission_projection().is_err());
        }
    }
    #[test]
    fn legacy_guarded_approval_original_authenticates_events_and_companions_without_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("admission.db"), &[183; 32]).unwrap();
        let name = "execution.admission.v1";
        let command = "legacy-guarded-profile-approval";
        store
            .commit(
                "fixture.lifecycle",
                0,
                "lifecycle",
                &json!({"active":true}),
                &[],
            )
            .unwrap();
        let value = json!({"revision":1,"lastCommandDigest":"a".repeat(64)});
        store
            .commit_with_updates(
                name,
                0,
                command,
                &value,
                &[crate::NewEvent::new(
                    Uuid::new_v4().to_string(),
                    "legacyApproval",
                    json!({"approved":true}),
                )],
                &[crate::ProjectionUpdate {
                    key: "fixture.profile".into(),
                    expected_revision: 0,
                    value: json!({"version":1}),
                }],
                &[crate::ProjectionGuard {
                    key: "fixture.lifecycle".into(),
                    expected_revision: 1,
                }],
            )
            .unwrap();
        let before = store.lock().unwrap().total_changes();
        assert_eq!(
            store
                .read_admission_original(name, command)
                .unwrap()
                .unwrap()
                .value,
            value
        );
        assert_eq!(store.lock().unwrap().total_changes(), before);
        assert_eq!(
            store
                .lock()
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM data_inventory_records WHERE origin_command_id=?1",
                    [command],
                    |r| r.get::<_, u64>(0)
                )
                .unwrap(),
            0
        );
        let receipt = store.load_command_evidence(name, command).unwrap().unwrap();
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE events SET payload_json='{}' WHERE event_id=?1",
                [&receipt.events[0].id],
            )
            .unwrap();
        assert!(
            store.read_admission_original(name, command).is_err(),
            "legacy public bytes still require exact protected original authentication"
        );
    }
}
