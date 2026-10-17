//! Test-fixture effort bounds only. Counts never establish currentness or
//! replace the original native inspection, its source stamp or per-page budget.
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::{NativeNamespaceCurrentProgress, NativeNamespaceSelection, Store};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::{path::Path, time::Instant};

#[derive(Debug, PartialEq, Eq)]
struct FixtureAllowance {
    originals: u64,
    physical_rows: u64,
    advances: usize,
}

fn allowance(path: &Path, key: &[u8; 32]) -> FixtureAllowance {
    let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open exact disposable census fixture read-only");
    let encoded: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
    connection
        .pragma_update(None, "key", format!("x'{encoded}'"))
        .expect("unlock exact disposable census fixture");
    let transaction = connection
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .expect("begin read-only census count snapshot");
    let originals: u64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM commands WHERE projection_key=?1",
            ["execution.continuity.head.v1"],
            |row| row.get(0),
        )
        .expect("count protected original rows");
    let mut physical_rows = 0u64;
    for table in [
        "commands",
        "data_inventory_commits",
        "data_inventory_records",
        "projections",
        "events",
        "outbox",
        "event_search",
        "data_inventory_references",
    ] {
        let count: u64 = transaction
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("count fixed physical census surface");
        physical_rows = physical_rows
            .checked_add(count)
            .expect("fixture census physical count overflow");
    }
    let advances = usize::try_from(
        originals
            .checked_add(physical_rows)
            .and_then(|count| count.checked_add(1))
            .expect("fixture census allowance overflow"),
    )
    .expect("fixture census allowance exceeds loop type");
    // Release this snapshot before advancing the retained native owner. Its own
    // source stamp must reject any intervening write; this count grants nothing.
    transaction
        .commit()
        .expect("finish read-only census counts");
    FixtureAllowance {
        originals,
        physical_rows,
        advances,
    }
}

pub(super) fn warm_provider_for_fixture(
    service: &CoordinatorService,
    core: &CoreSession,
    path: &Path,
    key: &[u8; 32],
) {
    let mut original = service
        .prepare_provider_connection_inspection(core)
        .unwrap()
        .unwrap();
    let bound = allowance(path, key);
    for _ in 0..bound.advances {
        if original.progress().complete {
            break;
        }
        let before = original.progress();
        service
            .advance_provider_connection_inspection(core, &mut original)
            .unwrap_or_else(|error| {
                panic!("original fixture provider census refused after {before:?}: {error:?}")
            });
    }
    let progress = original.progress();
    assert!(
        progress.complete && !progress.interrupted,
        "original fixture provider census exhausted {bound:?}: {progress:?}"
    );
}

pub(super) fn warm_admission_for_fixture(
    service: &CoordinatorService,
    core: &CoreSession,
    path: &Path,
    key: &[u8; 32],
) {
    let mut original = service
        .prepare_admission_current_inspection(core)
        .unwrap()
        .unwrap();
    let bound = allowance(path, key);
    for _ in 0..bound.advances {
        if original.progress().complete {
            break;
        }
        let before = original.progress();
        service
            .advance_admission_current_inspection(core, &mut original)
            .unwrap_or_else(|error| {
                panic!("original fixture admission census refused after {before:?}: {error:?}")
            });
    }
    let progress = original.progress();
    assert!(
        progress.complete && !progress.interrupted,
        "original fixture admission census exhausted {bound:?}: {progress:?}"
    );
}

pub(super) fn warm_store_for_fixture(
    store: &Store,
    path: &Path,
    key: &[u8; 32],
) -> Vec<NativeNamespaceCurrentProgress> {
    warm_store_for_fixture_inner(store, path, key, None)
}

// Optional fixed-size test diagnostics, never a source of currentness. The
// caller owns these reports and prints them only after the live work/unwind.
#[derive(Debug)]
pub(super) struct FixtureCensusTiming {
    namespace: &'static str,
    stage: &'static str,
    prepare_us: Option<u128>,
    count_us: Option<u128>,
    advance_us: Option<u128>,
    allowance: Option<(u64, u64, usize)>,
    attempted_advances: usize,
    successful_advances: usize,
    progress: Option<NativeNamespaceCurrentProgress>,
}
impl FixtureCensusTiming {
    pub(super) fn emit(&self, refresh: usize) {
        eprintln!(
            "navigation-census refresh={refresh} namespace={} stage={} prepare_us={:?} count_us={:?} advance_us={:?} allowance={:?} attempted_advances={} successful_advances={} progress={:?}",
            self.namespace, self.stage, self.prepare_us, self.count_us, self.advance_us,
            self.allowance, self.attempted_advances, self.successful_advances, self.progress
        );
    }
}

// Closed native pair used after an independent write. The standalone helper
// below and its effort-bound controls keep their original one-key inspections.
// One report describes actual shared work; the second fixed slot remains empty.
pub(super) fn warm_provider_admission_for_fixture(
    store: &Store,
    path: &Path,
    key: &[u8; 32],
    mut reports: Option<&mut [Option<FixtureCensusTiming>; 2]>,
) -> NativeNamespaceCurrentProgress {
    let gate = store.dispatch_guard().unwrap();
    let mut report = reports.as_mut().map(|reports| {
        assert!(
            reports.iter().all(Option::is_none),
            "retain original census timing"
        );
        reports[0].insert(FixtureCensusTiming {
            namespace: "provider+admission",
            stage: "prepare",
            prepare_us: None,
            count_us: None,
            advance_us: None,
            allowance: None,
            attempted_advances: 0,
            successful_advances: 0,
            progress: None,
        })
    });
    let started = report.as_ref().map(|_| Instant::now());
    let prepared = store.prepare_native_provider_admission_current_with_dispatch(&gate);
    if let Some(report) = report.as_mut() {
        report.prepare_us = started.map(|start| start.elapsed().as_micros());
        report.stage = "prepare-returned";
    }
    let mut original = prepared.unwrap().unwrap();
    if let Some(report) = report.as_mut() {
        report.stage = "count";
    }
    let started = report.as_ref().map(|_| Instant::now());
    let bound = allowance(path, key);
    // Both original passes remain; the physical walk and terminal advance run
    // once. This finite fixture count never proves successful authentication.
    let originals = bound
        .originals
        .checked_mul(2)
        .expect("pair original count overflow");
    let advances = usize::try_from(
        originals
            .checked_add(bound.physical_rows)
            .and_then(|n| n.checked_add(1))
            .expect("pair census allowance overflow"),
    )
    .expect("pair census allowance exceeds loop type");
    if let Some(report) = report.as_mut() {
        report.count_us = started.map(|start| start.elapsed().as_micros());
        report.allowance = Some((originals, bound.physical_rows, advances));
        report.stage = "advance";
    }
    let started = report.as_ref().map(|_| Instant::now());
    for _ in 0..advances {
        if original.progress().complete {
            break;
        }
        let before = original.progress();
        if let Some(report) = report.as_mut() {
            report.attempted_advances += 1;
            report.progress = Some(before.clone());
        }
        let result =
            store.advance_native_provider_admission_current_with_dispatch(&gate, &mut original);
        if let Some(report) = report.as_mut() {
            report.advance_us = started.map(|start| start.elapsed().as_micros());
            if let Ok(progress) = &result {
                report.successful_advances += 1;
                report.progress = Some(progress.clone());
            } else {
                report.stage = "advance-error";
                report.progress = Some(original.progress());
            }
        }
        result.unwrap_or_else(|error| {
            panic!("original fixture provider/admission census refused after {before:?}: {error:?}")
        });
    }
    let progress = original.progress();
    if let Some(report) = report.as_mut() {
        report.advance_us = started.map(|start| start.elapsed().as_micros());
        report.progress = Some(progress.clone());
        report.stage = "completion-check";
    }
    assert!(
        progress.complete && !progress.interrupted,
        "original fixture provider/admission census exhausted {advances} advances: {progress:?}"
    );
    if let Some(report) = report.as_mut() {
        report.stage = "complete";
    }
    progress
}

fn warm_store_for_fixture_inner(
    store: &Store,
    path: &Path,
    key: &[u8; 32],
    mut reports: Option<&mut [Option<FixtureCensusTiming>; 2]>,
) -> Vec<NativeNamespaceCurrentProgress> {
    let gate = store.dispatch_guard().unwrap();
    let mut completed = Vec::with_capacity(2);
    for (index, selection) in [
        NativeNamespaceSelection::ProviderConnections,
        NativeNamespaceSelection::Admission,
    ]
    .into_iter()
    .enumerate()
    {
        let mut report = reports.as_mut().map(|reports| {
            assert!(reports[index].is_none(), "retain original census timing");
            reports[index].insert(FixtureCensusTiming {
                namespace: ["provider", "admission"][index],
                stage: "prepare",
                prepare_us: None,
                count_us: None,
                advance_us: None,
                allowance: None,
                attempted_advances: 0,
                successful_advances: 0,
                progress: None,
            })
        });
        let started = report.as_ref().map(|_| Instant::now());
        let prepared = store.prepare_native_namespace_current_with_dispatch(&gate, selection);
        if let Some(report) = report.as_mut() {
            report.prepare_us = started.map(|start| start.elapsed().as_micros());
            report.stage = "prepare-returned";
        }
        let mut original = prepared.unwrap().unwrap();
        if let Some(report) = report.as_mut() {
            report.stage = "count";
        }
        let started = report.as_ref().map(|_| Instant::now());
        let bound = allowance(path, key);
        if let Some(report) = report.as_mut() {
            report.count_us = started.map(|start| start.elapsed().as_micros());
            report.allowance = Some((bound.originals, bound.physical_rows, bound.advances));
            report.stage = "advance";
        }
        let started = report.as_ref().map(|_| Instant::now());
        for _ in 0..bound.advances {
            if original.progress().complete {
                break;
            }
            let before = original.progress();
            if let Some(report) = report.as_mut() {
                report.attempted_advances += 1;
                report.progress = Some(before.clone());
            }
            let result = store.advance_native_namespace_current_with_dispatch(&gate, &mut original);
            if let Some(report) = report.as_mut() {
                report.advance_us = started.map(|start| start.elapsed().as_micros());
                if let Ok(progress) = &result {
                    report.successful_advances += 1;
                    report.progress = Some(progress.clone());
                } else {
                    report.stage = "advance-error";
                    // Local owner metadata after refusal, not another source
                    // page or currentness read. Preserve its sticky interruption.
                    report.progress = Some(original.progress());
                }
            }
            result.unwrap_or_else(|error| {
                panic!("original fixture namespace census refused after {before:?}: {error:?}")
            });
        }
        let progress = original.progress();
        if let Some(report) = report.as_mut() {
            report.advance_us = started.map(|start| start.elapsed().as_micros());
            report.progress = Some(progress.clone());
            report.stage = "completion-check";
        }
        assert!(
            progress.complete && !progress.interrupted,
            "original fixture namespace census exhausted {bound:?}: {progress:?}"
        );
        if let Some(report) = report.as_mut() {
            report.stage = "complete";
        }
        completed.push(progress);
    }
    completed
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_storage::{CommitInventory, NewEvent, RetainedApplicationLock};
    use serde_json::json;
    use uuid::Uuid;

    const KEY: [u8; 32] = [181; 32];

    fn large_fixture() -> (tempfile::TempDir, RetainedApplicationLock, Store) {
        let directory = crate::provider_fixture::directory();
        let (service, _, lock) =
            crate::provider_fixture::service(directory.path(), &KEY, CoordinatorService::new);
        drop(service);
        let path = directory.path().join("projects.db");
        let writer = Store::open(&path, &KEY).unwrap();
        let project = Uuid::new_v4().to_string();
        // Many small authenticated originals exceed the old page allowance
        // without making each physical-row check decode a huge event batch.
        for revision in 1..=64 {
            writer
                .commit_with_inventory(
                    "fixture.census.allowance.v1",
                    revision - 1,
                    &format!("fixture-census-allowance-{revision}"),
                    &json!({"revision":revision}),
                    &[NewEvent::new(
                        &project,
                        "fixtureCensusEvidence",
                        json!({"revision":revision}),
                    )],
                    &[],
                    &[],
                    &CommitInventory::project(&project, 1),
                )
                .unwrap();
        }
        drop(writer);
        let cold = Store::open(&path, &KEY).unwrap();
        (directory, lock, cold)
    }

    #[test]
    fn fixture_sized_census_completes_beyond_default_thousand_pages() {
        let (directory, _lock, cold) = large_fixture();
        let path = directory.path().join("projects.db");
        let before = allowance(&path, &KEY);
        assert!(before.advances > 1000);
        let completed = warm_store_for_fixture(&cold, &path, &KEY);
        assert_eq!(completed.len(), 2);
        assert!(completed[0].original_records + completed[0].physical_rows > 1000);
        assert!(completed.iter().all(|p| p.complete && !p.interrupted));
        for selection in [
            NativeNamespaceSelection::ProviderConnections,
            NativeNamespaceSelection::Admission,
        ] {
            assert!(cold
                .read_native_namespace_current(selection)
                .unwrap()
                .is_some());
        }
        assert_eq!(allowance(&path, &KEY), before);
    }

    #[test]
    fn allowance_minus_one_is_incomplete_until_the_original_final_advance() {
        let (directory, _lock, cold) = large_fixture();
        let gate = cold.dispatch_guard().unwrap();
        let mut original = cold
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
            )
            .unwrap()
            .unwrap();
        assert!(!original.progress().complete);
        let bound = allowance(&directory.path().join("projects.db"), &KEY);
        assert!(bound.advances > 1000 && bound.physical_rows > 0);
        for _ in 0..bound.advances - 1 {
            let progress = cold
                .advance_native_namespace_current_with_dispatch(&gate, &mut original)
                .unwrap();
            assert!(!progress.complete && !progress.interrupted);
        }
        let before = original.progress();
        assert_eq!(before.original_records, bound.originals);
        assert_eq!(before.physical_rows, bound.physical_rows);
        assert!(matches!(
            cold.read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission
            ),
            Err(codeswitch_storage::Error::RequestClaimArchiveUnavailable)
        ));
        let final_progress = cold
            .advance_native_namespace_current_with_dispatch(&gate, &mut original)
            .unwrap();
        assert!(final_progress.complete && !final_progress.interrupted);
        assert_eq!(final_progress.original_records, before.original_records);
        assert_eq!(final_progress.physical_rows, before.physical_rows);
        assert!(cold
            .read_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
            .unwrap()
            .is_some());
    }

    #[test]
    fn frozen_allowance_cannot_recover_an_original_interrupted_by_a_source_write() {
        let (directory, _lock, cold) = large_fixture();
        let path = directory.path().join("projects.db");
        let mut original = {
            let gate = cold.dispatch_guard().unwrap();
            cold.prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
            )
            .unwrap()
            .unwrap()
        };
        let bound = allowance(&path, &KEY);
        assert!(bound.advances > 1000);
        let writer = Store::open(&path, &KEY).unwrap();
        let project = Uuid::new_v4().to_string();
        let result = writer
            .commit_with_inventory(
                "fixture.census.concurrent.v1",
                0,
                "fixture-census-source-write",
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&project, 0),
            )
            .unwrap();
        assert_eq!(result.revision, 1);
        assert!(!result.duplicate);
        drop(writer);
        let gate = cold.dispatch_guard().unwrap();
        assert!(matches!(
            cold.advance_native_namespace_current_with_dispatch(&gate, &mut original),
            Err(codeswitch_storage::Error::IntegrityFailed)
        ));
        assert!(original.progress().interrupted && !original.progress().complete);
        assert!(cold
            .advance_native_namespace_current_with_dispatch(&gate, &mut original)
            .is_err());
        assert!(matches!(
            cold.read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission
            ),
            Err(codeswitch_storage::Error::RequestClaimArchiveUnavailable)
        ));
    }
}
