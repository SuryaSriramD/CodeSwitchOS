//! Real frozen originals and activation; only the existing native classifier is
//! stubbed by the fixture. These tests never qualify production activation.
use super::*;
fn activated() -> Fixture {
    let f = Fixture::new(1, false);
    f.finish();
    activate(&f);
    f
}
fn selected(f: &Fixture) -> (ArchiveMigrationFreeze, ArchiveSourceReceipt, u64) {
    let c = f.store.lock().unwrap();
    let freeze = source_owner::metadata_freeze(&c, &APP_KEY).unwrap();
    let record = original(&c, &APP_KEY, f.quarantines[0]).unwrap().unwrap().1;
    (freeze, record.source.unwrap(), record.item_ordinal)
}
#[test]
fn activated_historical_quarantine_control_census_is_read_only_and_does_not_reopen_producer() {
    let f = activated();
    let (freeze, source, ordinal) = selected(&f);
    let blobs = BlobStore::open(f.dir.path().join("blobs"), &APP_KEY).unwrap();
    let gate = f.store.dispatch_guard().unwrap();
    let before = f.store.lock().unwrap().total_changes();
    {
        let c = f.store.lock().unwrap();
        let item = items::open_for_accounting(&c, &APP_KEY, &freeze, &source, ordinal).unwrap();
        assert_eq!(item.source(), &source);
        assert_eq!(item.ordinal(), ordinal);
        assert!(matches!(
            items::open_in(&c, &APP_KEY, source.revision, ordinal),
            Err(Error::InvalidInput)
        ));
        assert!(matches!(
            items::validate_in(&c, &APP_KEY, &item),
            Err(Error::InvalidInput)
        ));
        let mut bytes = 0usize;
        let (pages, _) = capture_blocker_controls(&c, &APP_KEY, &freeze, &mut |n| {
            bytes += n;
            if bytes > 32 * 1024 * 1024 {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .unwrap();
        assert!(!pages.is_empty());
        let retained:usize=c.query_row("SELECT count(*) FROM projections WHERE projection_key LIKE 'ordinary.archive.v1.blocker-page.%'",[],|r|r.get(0)).unwrap();
        assert_eq!(pages.len(), retained);
    }
    // Actual full census must classify the same controls after activation;
    // unresolved domain work remains blocked rather than becoming ready.
    let _census = f
        .store
        .observe_archive_domain_origins(&gate, &blobs)
        .unwrap();
    assert!(f.store.prepare_next_archive_body_item(&gate).is_err());
    assert!(matches!(
        f.store.commit_guarded_with_dispatch(
            &gate,
            SourceNamespace::Journal.key(),
            source.revision,
            "forbidden-after-activation",
            &json!({"conversations":[]}),
            &[],
            &[]
        ),
        Err(Error::LegacyArchiveSourceFrozen)
    ));
    assert_eq!(f.store.lock().unwrap().total_changes(), before);
    assert!(publication::activation(&f.store.lock().unwrap()).is_ok());
}
#[test]
fn postactivation_accounting_rejects_changed_or_missing_original_source_without_writes() {
    for changed in [false, true] {
        let f = activated();
        let (freeze, source, ordinal) = selected(&f);
        let c = Connection::open(f.dir.path().join("blockers.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(APP_KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if changed {
            assert_eq!(
                c.execute(
                    "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
                    params![
                        json!({"conversations":[],"failoverPolicies":{}}).to_string(),
                        source.command_id
                    ]
                )
                .unwrap(),
                1
            );
        } else {
            assert_eq!(
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [&source.command_id]
                )
                .unwrap(),
                1
            );
        }
        drop(c);
        let gate = f.store.dispatch_guard().unwrap();
        let before = f.store.lock().unwrap().total_changes();
        {
            let c = f.store.lock().unwrap();
            assert!(items::open_for_accounting(&c, &APP_KEY, &freeze, &source, ordinal).is_err());
            assert!(capture_blocker_controls(&c, &APP_KEY, &freeze, &mut |_| Ok(())).is_err());
        }
        let blobs = BlobStore::open(f.dir.path().join("blobs"), &APP_KEY).unwrap();
        assert!(f
            .store
            .observe_archive_domain_origins(&gate, &blobs)
            .is_err());
        assert_eq!(f.store.lock().unwrap().total_changes(), before);
    }
}
#[test]
fn accounting_reconstruction_requires_exact_frozen_manifest_and_selected_source() {
    let f = activated();
    let (freeze, source, ordinal) = selected(&f);
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    let mut foreign = freeze.clone();
    foreign.manifest.epoch = Uuid::new_v4();
    assert!(items::open_for_accounting(&c, &APP_KEY, &foreign, &source, ordinal).is_err());
    let mut changed = source.clone();
    changed.raw_json_sha256 = "0".repeat(64);
    assert!(items::open_for_accounting(&c, &APP_KEY, &freeze, &changed, ordinal).is_err());
    assert!(items::open_for_accounting(&c, &APP_KEY, &freeze, &source, u64::MAX).is_err());
    assert_eq!(c.total_changes(), before);
}
