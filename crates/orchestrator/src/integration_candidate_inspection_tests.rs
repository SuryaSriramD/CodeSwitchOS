use super::*;

fn wire(kind: &str, value: &serde_json::Value) {
    if let Some(path) = std::env::var_os("CODESWITCH_INSPECTION_WIRE") {
        let path = PathBuf::from(path).with_extension(format!("{kind}.json"));
        fs::write(path, serde_json::to_vec_pretty(value).unwrap()).unwrap();
    }
}

fn inspect(
    f: &Fixture,
    r: &IntegrationCandidateRequest,
    stop: &VolumeCancellation,
) -> AuthenticatedIntegrationInspection {
    let receipt = f
        .service
        .integration_candidates()
        .receipt(&f.session, r)
        .unwrap()
        .unwrap();
    f.service
        .integration_candidates()
        .inspect(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            1,
            &receipt.record.merge_digest,
            &f.blobs,
            stop,
        )
        .unwrap()
}
fn summary(f: &Fixture, i: &AuthenticatedIntegrationInspection) -> IntegrationInspectionSummary {
    f.service
        .integration_candidates()
        .inspection_summary(&f.session, i)
        .unwrap()
}
fn page(f: &Fixture, i: &AuthenticatedIntegrationInspection) -> IntegrationInspectionPage {
    let s = summary(f, i);
    f.service
        .integration_candidates()
        .inspection_page(&f.session, i, &s.inspection_digest, 0, 64)
        .unwrap()
}
fn file(
    f: &Fixture,
    i: &AuthenticatedIntegrationInspection,
    path: &str,
) -> IntegrationInspectionFile {
    let p = page(f, i);
    let entry = p.entries.iter().find(|e| e.path == path).unwrap();
    f.service
        .integration_candidates()
        .inspection_file(&f.session, i, &p.inspection_digest, &entry.entry_id)
        .unwrap()
}

#[test]
fn clean_inspection_preserves_exact_bom_crlf_unicode_modes_and_binary_identity() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [
            |p| {
                fs::write(p.join("app.txt"), "\u{feff}updated λ\r\n").unwrap();
                fs::set_permissions(p.join("app.txt"), fs::Permissions::from_mode(0o755)).unwrap();
            },
            right,
        ],
    );
    let r = request(&f, &artifacts);
    let saved = publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let s = summary(&f, &i);
    assert!(s.history_only && !s.execution_available);
    assert_eq!(s.total_paths, 2);
    let p = page(&f, &i);
    assert_eq!(
        p.entries
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        vec!["app.txt", "right.bin"]
    );
    let text = file(&f, &i, "app.txt");
    assert_eq!(
        text.sides.baseline.text.as_deref(),
        Some("original captured bytes\n")
    );
    assert_eq!(
        text.sides.merged.text.as_deref(),
        Some("\u{feff}updated λ\r\n")
    );
    assert!(text.sides.merged.fingerprint.as_ref().unwrap().executable);
    assert_eq!(text.entry.change, IntegrationInspectionChange::Modified);
    let binary = file(&f, &i, "right.bin");
    assert_eq!(
        binary.sides.baseline.kind,
        IntegrationInspectionContent::Absent
    );
    assert_eq!(
        binary.sides.merged.kind,
        IntegrationInspectionContent::Binary
    );
    assert!(binary.sides.merged.text.is_none());
    assert_eq!(
        binary
            .sides
            .merged
            .fingerprint
            .as_ref()
            .unwrap()
            .content_hash,
        format!("{:x}", Sha256::digest([0, 255, 42]))
    );
    assert_eq!(p.merge_digest, saved.record.merge_digest);
    // An opt-in test artifact contains only this synthetic fixture's actual
    // Rust output, for strict desktop wire-contract tests.
    wire(
        "clean",
        &serde_json::json!({"summary":s,"page":p,"textFile":text,"binaryFile":binary}),
    );
}

#[test]
fn conflicted_inspection_retains_all_three_sides_and_never_shows_partial_merge() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [
            |p| {
                left(p);
                fs::write(p.join("left-only.txt"), "independent").unwrap();
            },
            |p| fs::write(p.join("app.txt"), "right conflicting change\n").unwrap(),
        ],
    );
    let r = request(&f, &artifacts);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    assert_eq!(
        summary(&f, &i).receipt.record.outcome,
        IntegrationCandidateOutcome::Conflicts
    );
    let p = page(&f, &i);
    assert_eq!(p.entries.len(), 2);
    assert!(p.entries.iter().all(|e| e.merged.is_none()));
    let v = file(&f, &i, "app.txt");
    assert_eq!(v.entry.change, IntegrationInspectionChange::Conflict);
    assert_eq!(
        v.entry.conflict_reasons,
        vec![SnapshotMergeConflictKind::Content]
    );
    assert_eq!(v.sides.left.text.as_deref(), Some("left changes\n"));
    assert_eq!(
        v.sides.right.text.as_deref(),
        Some("right conflicting change\n")
    );
    assert_eq!(v.sides.merged.kind, IntegrationInspectionContent::Absent);
    assert_eq!(
        file(&f, &i, "left-only.txt").sides.merged.kind,
        IntegrationInspectionContent::Absent
    );
    wire(
        "conflict",
        &serde_json::json!({"summary":summary(&f,&i),"page":p,"conflictFile":v,"independentFile":file(&f,&i,"left-only.txt")}),
    );
}

#[test]
fn deletion_and_mode_only_changes_are_visible_without_inventing_text_edits() {
    for (edit, expected) in [
        (
            (|p: &Path| fs::remove_file(p.join("app.txt")).unwrap()) as fn(&Path),
            IntegrationInspectionChange::Deleted,
        ),
        (
            (|p: &Path| {
                fs::set_permissions(p.join("app.txt"), fs::Permissions::from_mode(0o755)).unwrap()
            }) as fn(&Path),
            IntegrationInspectionChange::ModeOnly,
        ),
    ] {
        let f = Fixture::new();
        let a = outputs(&f, [edit, no_edit]);
        let r = request(&f, &a);
        publish(&f, &r);
        let i = inspect(&f, &r, &VolumeCancellation::default());
        let v = file(&f, &i, "app.txt");
        assert_eq!(v.entry.change, expected);
        if expected == IntegrationInspectionChange::Deleted {
            assert!(v.sides.merged.fingerprint.is_none());
        } else {
            assert_eq!(v.sides.baseline.text, v.sides.merged.text);
        }
    }
}

#[test]
fn oversized_text_is_explicit_without_truncation_and_exact_limit_is_preserved() {
    let f = Fixture::new();
    let a = outputs(
        &f,
        [
            |p| {
                fs::write(p.join("limit.txt"), vec![b'x'; 65536]).unwrap();
                fs::write(p.join("large.txt"), vec![b'y'; 65537]).unwrap();
                fs::write(p.join("control.txt"), b"text\x1b[31m").unwrap();
            },
            no_edit,
        ],
    );
    let r = request(&f, &a);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let limit = file(&f, &i, "limit.txt");
    assert_eq!(limit.sides.merged.text.as_ref().unwrap().len(), 65536);
    let large = file(&f, &i, "large.txt");
    assert_eq!(
        large.sides.merged.kind,
        IntegrationInspectionContent::TooLarge
    );
    assert!(large.sides.merged.text.is_none());
    assert_eq!(
        large.sides.merged.fingerprint.as_ref().unwrap().bytes,
        65537
    );
    assert_eq!(
        file(&f, &i, "control.txt").sides.merged.kind,
        IntegrationInspectionContent::Binary
    );
    wire(
        "limits",
        &serde_json::json!({"summary":summary(&f,&i),"page":page(&f,&i),"limitFile":limit,"largeFile":large,"controlFile":file(&f,&i,"control.txt")}),
    );
}

#[test]
fn paged_manifest_covers_every_sorted_change_and_rejects_unbound_reads() {
    let f = Fixture::new();
    let a = outputs(
        &f,
        [
            |p| {
                for n in 0..70 {
                    fs::write(p.join(format!("entry-{n:03}.txt")), n.to_string()).unwrap();
                }
            },
            no_edit,
        ],
    );
    let r = request(&f, &a);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let first = page(&f, &i);
    assert_eq!(first.entries.len(), 64);
    assert_eq!(first.next_after, Some(64));
    let api = f.service.integration_candidates();
    let last = api
        .inspection_page(&f.session, &i, &first.inspection_digest, 64, 64)
        .unwrap();
    assert_eq!(last.entries.len(), 6);
    assert_eq!(last.next_after, None);
    assert_eq!(first.total_paths, 70);
    assert_eq!(last.entries[5].path, "entry-069.txt");
    for (offset, limit) in [(0, 0), (0, 65), (71, 1)] {
        assert!(api
            .inspection_page(&f.session, &i, &first.inspection_digest, offset, limit)
            .is_err());
    }
    assert!(api
        .inspection_page(&f.session, &i, &"0".repeat(64), 0, 1)
        .is_err());
    assert!(api
        .inspection_file(&f.session, &i, &first.inspection_digest, "../entry-000.txt")
        .is_err());
    assert!(api
        .inspection_file(&f.session, &i, &first.inspection_digest, &"0".repeat(64))
        .is_err());
    wire(
        "pages",
        &serde_json::json!({"summary":summary(&f,&i),"first":first,"last":last}),
    );
}

#[test]
fn empty_candidate_has_an_explicit_complete_empty_manifest() {
    let f = Fixture::new();
    let a = outputs(&f, [no_edit, no_edit]);
    let r = request(&f, &a);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let p = page(&f, &i);
    assert_eq!(p.total_paths, 0);
    assert!(p.entries.is_empty());
    assert!(p.next_after.is_none());
}

#[test]
fn original_stop_revokes_all_retained_inspection_reads() {
    let f = Fixture::new();
    let a = outputs(&f, [left, right]);
    let r = request(&f, &a);
    publish(&f, &r);
    let stop = VolumeCancellation::default();
    let i = inspect(&f, &r, &stop);
    let p = page(&f, &i);
    stop.cancel();
    let api = f.service.integration_candidates();
    assert!(api.inspection_summary(&f.session, &i).is_err());
    assert!(api
        .inspection_page(&f.session, &i, &p.inspection_digest, 0, 1)
        .is_err());
    assert!(api
        .inspection_file(&f.session, &i, &p.inspection_digest, &p.entries[0].entry_id)
        .is_err());
    assert!(api
        .inspect(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            1,
            &p.merge_digest,
            &f.blobs,
            &stop
        )
        .is_err());
}

#[test]
fn fresh_reader_can_inspect_history_after_plan_stop_but_stale_core_cannot() {
    let f = Fixture::new();
    let a = outputs(&f, [left, right]);
    let r = request(&f, &a);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let before = summary(&f, &i);
    stop_plan(&f, &r);
    assert_eq!(summary(&f, &i).inspection_digest, before.inspection_digest);
    let next = f.service.begin_execution_lifecycle().unwrap();
    let api = f.service.integration_candidates();
    assert!(api.inspection_summary(&f.session, &i).is_err());
    assert_eq!(
        api.inspection_summary(&next, &i).unwrap().inspection_digest,
        before.inspection_digest
    );
    let opened = api
        .inspect(
            &next,
            r.selection.expected_project_id,
            r.command_id,
            1,
            &before.receipt.record.merge_digest,
            &f.blobs,
            &VolumeCancellation::default(),
        )
        .unwrap();
    assert_eq!(
        api.inspection_summary(&next, &opened)
            .unwrap()
            .inspection_digest,
        before.inspection_digest
    );
}

#[test]
fn wrong_project_pins_and_tampered_saved_projection_never_produce_inspection() {
    let f = Fixture::new();
    let a = outputs(&f, [left, right]);
    let r = request(&f, &a);
    let receipt = publish(&f, &r);
    let api = f.service.integration_candidates();
    let stop = VolumeCancellation::default();
    assert!(api
        .inspect(
            &f.session,
            Uuid::new_v4(),
            r.command_id,
            1,
            &receipt.record.merge_digest,
            &f.blobs,
            &stop
        )
        .is_err());
    assert!(api
        .inspect(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            2,
            &receipt.record.merge_digest,
            &f.blobs,
            &stop
        )
        .is_err());
    assert!(api
        .inspect(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            1,
            &"f".repeat(64),
            &f.blobs,
            &stop
        )
        .is_err());
    let i = inspect(&f, &r, &stop);
    let _override = Override::set(record_key(&r), None);
    assert!(api.inspection_summary(&f.session, &i).is_err());
    assert!(api
        .inspect(
            &f.session,
            r.selection.expected_project_id,
            r.command_id,
            1,
            &receipt.record.merge_digest,
            &f.blobs,
            &stop
        )
        .is_err());
}

#[test]
fn frozen_inspection_never_rereads_live_sources_or_switches_to_newer_artifact() {
    let f = Fixture::new();
    let versions = output_versions(
        &f,
        0,
        &[left, |p| {
            fs::write(p.join("app.txt"), "later left").unwrap()
        }],
    );
    let b = output_versions(&f, 1, &[right]).remove(0);
    let a = [versions[0].clone(), b];
    let r = request(&f, &a);
    publish(&f, &r);
    let i = inspect(&f, &r, &VolumeCancellation::default());
    let before = summary(&f, &i);
    fs::remove_dir_all(&f.source).unwrap();
    let reopened = inspect(&f, &r, &VolumeCancellation::default());
    assert_eq!(
        summary(&f, &reopened).inspection_digest,
        before.inspection_digest
    );
    assert_eq!(
        file(&f, &reopened, "app.txt").sides.merged.text.as_deref(),
        Some("left changes\n")
    );
}
