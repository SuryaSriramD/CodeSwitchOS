//! Explicitly synthetic mounted backend, real SQLCipher/plan/context/admission services.
//! This exercises borrowed authority and write fencing, not APFS/provider qualification.
use super::*;
use codeswitch_orchestrator::{managed_workspace::*, workspace_storage::*, Result};
use codeswitch_workspace::{
    capture, Snapshot, SnapshotLimits, VolumeLifecycleState, VolumeOperationOptions,
    VolumeReconciliation, VolumeStatus,
};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Mutex};
use zeroize::Zeroizing;

#[derive(Default)]
struct BackendState {
    key_exists: bool,
    volume: Option<VolumeStatus>,
    mounted: bool,
    held: bool,
    verify_calls: usize,
    pause: Option<ObserverPause>,
}
struct ObserverPause {
    entered: std::sync::mpsc::SyncSender<()>,
    resume: std::sync::mpsc::Receiver<()>,
    completed: Arc<std::sync::atomic::AtomicBool>,
}
#[derive(Clone, Default)]
struct SyntheticBackend(Arc<Mutex<BackendState>>);
impl WorkspaceKeyVault for SyntheticBackend {
    fn volume_key(
        &self,
        service: &str,
        _: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        assert_eq!(service, VOLUME_KEYCHAIN_SERVICE);
        let mut state = self.0.lock().unwrap();
        if create {
            state.key_exists = true;
        }
        if !state.key_exists {
            return Err(KeyVaultFailure::Missing);
        }
        Ok(Zeroizing::new([7; 32]))
    }
}
impl WorkspaceVolumeBackend for SyntheticBackend {
    fn inspect_slot(
        &self,
        _: &Path,
        _: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .volume
            .clone()
            .map_or(VolumeSlot::Vacant, VolumeSlot::Owned))
    }
    fn create(
        &self,
        root: &Path,
        id: Uuid,
        _: u64,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        let mounted = root.join(id.to_string()).join("mounted");
        fs::create_dir_all(&mounted).unwrap();
        fs::set_permissions(&mounted, fs::Permissions::from_mode(0o700)).unwrap();
        let status = VolumeStatus {
            id,
            state: VolumeLifecycleState::Detached,
            pending_operation: None,
            operation_id: None,
            volume_uuid: Some(Uuid::new_v4().to_string()),
        };
        self.0.lock().unwrap().volume = Some(status.clone());
        Ok(status)
    }
    fn reconcile(
        &self,
        _: &Path,
        _: Uuid,
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        Ok(VolumeReconciliation {
            status: self.0.lock().unwrap().volume.clone().unwrap(),
            settled: true,
        })
    }
}
pub(super) struct SyntheticMount {
    backend: SyntheticBackend,
    path: PathBuf,
    uuid: String,
}
impl SyntheticBackend {
    fn hold(&self, root: &Path, id: Uuid) -> Result<SyntheticMount> {
        let mut state = self.0.lock().unwrap();
        if state.held {
            return Err(Error::InvalidState(
                "Synthetic lifecycle handle already held".into(),
            ));
        }
        state.held = true;
        Ok(SyntheticMount {
            backend: self.clone(),
            path: root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap(),
            uuid: state.volume.as_ref().unwrap().volume_uuid.clone().unwrap(),
        })
    }
}
impl WorkspaceMountBackend for SyntheticBackend {
    type Mount = SyntheticMount;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> Result<Self::Mount> {
        {
            let mut state = self.0.lock().unwrap();
            state.mounted = true;
            state.volume.as_mut().unwrap().state = VolumeLifecycleState::Mounted;
        }
        self.hold(root, id)
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        _: &VolumeOperationOptions,
    ) -> Result<Option<Self::Mount>> {
        let mounted = self.0.lock().unwrap().mounted;
        if mounted {
            self.hold(root, id).map(Some)
        } else {
            Ok(None)
        }
    }
}
impl HeldWorkspaceMount for SyntheticMount {
    fn mount_path(&self) -> &Path {
        &self.path
    }
    fn volume_uuid(&self) -> &str {
        &self.uuid
    }
    fn verify(&self, _: &VolumeOperationOptions) -> Result<()> {
        let pause = {
            let mut state = self.backend.0.lock().unwrap();
            state.verify_calls += 1;
            state.pause.take()
        };
        if let Some(pause) = pause {
            pause.entered.send(()).unwrap();
            pause
                .resume
                .recv_timeout(std::time::Duration::from_secs(5))
                .map_err(|_| {
                    Error::InvalidState("Synthetic observer blocked a database mutation".into())
                })?;
            pause
                .completed
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        let state = self.backend.0.lock().unwrap();
        if !state.mounted
            || !state.held
            || state.volume.as_ref().and_then(|v| v.volume_uuid.as_deref())
                != Some(self.uuid.as_str())
        {
            return Err(Error::InvalidState(
                "Synthetic mount was replaced or disappeared".into(),
            ));
        }
        Ok(())
    }
    fn verify_local_identity(&self) -> Result<()> {
        let state = self.backend.0.lock().unwrap();
        if !state.mounted
            || !state.held
            || state.volume.as_ref().and_then(|v| v.volume_uuid.as_deref())
                != Some(self.uuid.as_str())
        {
            return Err(Error::InvalidState(
                "Synthetic mount was replaced or disappeared".into(),
            ));
        }
        Ok(())
    }
}
impl Drop for SyntheticMount {
    fn drop(&mut self) {
        self.backend.0.lock().unwrap().held = false;
    }
}

pub(super) struct ManagedHarness<'a> {
    pub(super) f: &'a Fixture,
    root: PathBuf,
    backend: SyntheticBackend,
    volume_id: Uuid,
    enrollment_revision: u64,
    captured: Snapshot,
    pub(super) binding: WorkspaceBinding,
}
impl<'a> ManagedHarness<'a> {
    pub(super) fn new(f: &'a Fixture) -> Self {
        Self::new_inner(f, false)
    }
    pub(super) fn new_tool_scoped(f: &'a Fixture) -> Self {
        Self::new_inner(f, true)
    }
    fn new_inner(f: &'a Fixture, tool_scope: bool) -> Self {
        fs::set_permissions(f.directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let plan = f.approved();
        let root = f.directory.path().join("synthetic-managed");
        let job = tool_scope.then(|| super::tool_approvals::scope_job(f, &root));
        let binding = WorkspaceBinding {
            workspace_id: job
                .as_ref()
                .map_or_else(Uuid::new_v4, |(job, _)| job.workspace_id),
            project_id: f.project.to_string(),
            assignment_id: Some(plan.approved.unwrap().assignments[0].id.to_string()),
            kind: WorkspaceKind::Worker,
        };
        let backend = SyntheticBackend::default();
        let volume_id = job
            .as_ref()
            .map_or_else(Uuid::new_v4, |(job, _)| job.volume_id);
        let enrollment = WorkspaceStorageService::with_backends(
            &f.store,
            &root,
            backend.clone(),
            backend.clone(),
        )
        .unwrap()
        .execute(
            &f.session,
            &WorkspaceStorageCommand {
                command_id: id(),
                expected_revision: 0,
                actor: Actor::User,
                operation: WorkspaceStorageOperation::Provision {
                    volume_id,
                    size_mib: if tool_scope {
                        codeswitch_orchestrator::workspace_jobs::WORKER_VOLUME_SIZE_MIB
                    } else {
                        256
                    },
                },
            },
            &VolumeOperationOptions::default(),
        )
        .unwrap();
        let source = f.directory.path().join("source");
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("fixture.txt"), "selected synthetic baseline\n").unwrap();
        let captured = job.map_or_else(
            || capture(&source, &["fixture.txt".into()], SnapshotLimits::default()).unwrap(),
            |(_, snapshot)| snapshot,
        );
        Self {
            f,
            root,
            backend,
            volume_id,
            enrollment_revision: enrollment.revision,
            captured,
            binding,
        }
    }
    pub(super) fn volume(&self) -> ManagedVolume<'_, SyntheticMount> {
        self.service()
            .mount(
                &self.f.session,
                &MountCommand {
                    command_id: id(),
                    expected_revision: 0,
                    actor: Actor::User,
                    volume_id: self.volume_id,
                    enrollment_revision: self.enrollment_revision,
                    operation: MountOperation::Unlock,
                },
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .volume
            .unwrap()
    }
    fn service(&self) -> ManagedWorkspaceService<'_, SyntheticBackend, SyntheticBackend> {
        ManagedWorkspaceService::with_backends(
            &self.f.store,
            &self.root,
            self.backend.clone(),
            self.backend.clone(),
        )
        .unwrap()
    }
    pub(super) fn prepare<'m>(
        &self,
        volume: &'m ManagedVolume<'m, SyntheticMount>,
    ) -> PreparedWorkspace<'m, SyntheticMount> {
        volume
            .prepare(
                &self.f.session,
                &PrepareWorkspaceCommand {
                    command_id: id(),
                    expected_revision: 0,
                    actor: Actor::User,
                    binding: self.binding.clone(),
                    operation: PrepareOperation::Create,
                },
                &self.captured,
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .workspace
            .unwrap()
    }
    pub(super) fn run(&self, workspace: &PreparedWorkspace<'_, SyntheticMount>) -> Prepared {
        self.run_inner(workspace, self.binding.workspace_id, None)
    }
    pub(super) fn run_with_launch(
        &self,
        workspace: &PreparedWorkspace<'_, SyntheticMount>,
        command: &codeswitch_runner::RunnerCommand,
        policy: &codeswitch_runner::RunnerPolicy,
    ) -> Prepared {
        self.run_inner(
            workspace,
            self.binding.workspace_id,
            Some((command, policy)),
        )
    }
    fn run_with_context_workspace(
        &self,
        workspace: &PreparedWorkspace<'_, SyntheticMount>,
        workspace_id: Uuid,
    ) -> Prepared {
        self.run_inner(workspace, workspace_id, None)
    }
    fn run_inner(
        &self,
        workspace: &PreparedWorkspace<'_, SyntheticMount>,
        workspace_id: Uuid,
        launch: Option<(
            &codeswitch_runner::RunnerCommand,
            &codeswitch_runner::RunnerPolicy,
        )>,
    ) -> Prepared {
        let f = self.f;
        let profile_id = Uuid::new_v4();
        let path = workspace.root().to_str().unwrap();
        let profile = f.protocol_profile(path);
        let native_profile = NativeExecutionProfile {
            id: profile_id,
            connection: f.connection.clone(),
            role: AdmissionRole::Worker,
            profile_hash: profile.digest(),
            charge_exposure: f.admission().snapshot().unwrap().profiles[&f.worker_profile]
                .charge_exposure,
            expires_at_ms: now() + 600_000,
            credential_precedence_evidence: Uuid::new_v4(),
            containment_evidence: Uuid::new_v4(),
            runtime_profile_evidence: Uuid::new_v4(),
            revoked: false,
        };
        let observation = match launch {
            Some((command, policy)) => {
                NativeProfileObservation::observed_launch(native_profile, &profile, command, policy)
            }
            None => NativeProfileObservation::observed(native_profile, &profile),
        }
        .unwrap();
        f.admission()
            .record_profile(&f.session, &id(), f.revision(), observation)
            .unwrap();
        let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
        policy.revision += 1;
        policy.allowed_profiles.insert(profile_id);
        f.setting(AdmissionSetting::SetProjectPolicy(policy));
        f.worker_in_workspace(
            0,
            path,
            profile_id,
            Some(workspace_id),
            AcknowledgmentCapability::ExactManifest,
        )
    }
    pub(super) fn wrapper<'w>(
        &self,
        workspace: &'w PreparedWorkspace<'_, SyntheticMount>,
    ) -> ManagedWorkerAdmission<'a, 'w> {
        self.f
            .admission()
            .managed_worker(
                workspace
                    .execution_binding(&self.binding, &VolumeOperationOptions::default())
                    .unwrap(),
                VolumeOperationOptions::default(),
            )
            .unwrap()
    }
    pub(super) fn frame(
        &self,
        wrapper: &ManagedWorkerAdmission<'_, '_>,
        prepared: &Prepared,
        request: &AdmitRequest,
    ) -> OutboundFrame {
        let turn = wrapper.prepare_turn(&self.f.session, request).unwrap();
        assert_eq!(turn.input.as_bytes(), prepared.input);
        native_frame(&prepared.protocol_profile, turn.binding, turn.input)
    }
    fn change_revision(
        &self,
        _volume: &ManagedVolume<'_, SyntheticMount>,
        _prepared: &PreparedWorkspace<'_, SyntheticMount>,
        kind: &str,
    ) {
        // Synthetic trusted projection invalidation: real lifecycle calls now reject
        // every unreleased writer. This fixture exercises the admission revision guard.
        let key = match kind {
            "repository" => format!(
                "workspace.managed.repository.v1:{}",
                self.binding.workspace_id
            ),
            "enrollment" => format!("workspace.storage.volume.v1:{}", self.volume_id),
            "mount" => format!("workspace.managed.mount.v1:{}", self.volume_id),
            _ => panic!("Unknown revision fixture"),
        };
        let mut projection = self.f.store.load_projection(&key).unwrap().unwrap();
        projection.value["snapshot"]["revision"] = (projection.revision + 1).into();
        self.f
            .store
            .commit(&key, projection.revision, &id(), &projection.value, &[])
            .unwrap();
    }
}

fn target(f: &Fixture, p: &Prepared, dispatch_id: Uuid) -> ContextDeliveryTarget {
    let record = ContextDeliveryService::new(&f.store)
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap()
        .record;
    ContextDeliveryTarget {
        run_id: p.subject.run_id(),
        action_id: p.subject.action_id(),
        dispatch_id,
        runner_instance: p.runner,
        writer_generation: p.subject.generation(),
        recipient_id: record.package.manifest.binding.recipient_id,
        manifest_hash: record.package.manifest.content_hash,
    }
}
fn observe(
    f: &Fixture,
    p: &Prepared,
    observation: ContextDeliveryObservation,
) -> ContextDeliveryState {
    let context = ContextDeliveryService::new(&f.store);
    let revision = context
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap()
        .record
        .revision;
    context
        .observe(
            &f.session,
            &ObserveContextCommand {
                command_id: id(),
                expected_revision: revision,
                observation,
            },
        )
        .unwrap()
        .record
        .state
}

#[test]
fn managed_admission_claim_and_each_delivery_phase_retain_exact_workspace_authority() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = h.run(&workspace);
    let wrapper = h.wrapper(&workspace);
    let mut request = f.request(&p);
    let frame = h.frame(&wrapper, &p, &request);
    f.acknowledge(&p, &mut request, &frame);
    let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
    assert_eq!(
        receipt.record.managed_workspace.as_ref().unwrap().guards,
        wrapper.workspace().projection_guards()
    );
    assert_eq!(
        receipt.record.managed_workspace.as_ref().unwrap().binding,
        h.binding
    );
    assert_eq!(f.action(&p).state, ExecutionActionState::Dispatched);
    assert_eq!(
        f.admission().snapshot().unwrap().acknowledgments[&request.acknowledgment_id.unwrap()]
            .consumed_by,
        Some(request.dispatch_id)
    );
    let duplicate = wrapper.admit(&f.session, &request, &frame).unwrap();
    assert!(duplicate.duplicate && duplicate.permit.is_none());
    assert!(wrapper
        .claimed_write_guard(&f.session, request.dispatch_id)
        .is_err());
    let mut calls = 0;
    wrapper
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |bytes| {
            calls += 1;
            assert_eq!(bytes, frame.bytes());
            assert_eq!(
                f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
                AdmissionState::Claimed
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(calls, 1);
    drop(
        wrapper
            .claimed_write_guard(&f.session, request.dispatch_id)
            .unwrap(),
    );
    let target = target(&f, &p, request.dispatch_id);
    assert_eq!(
        observe(
            &f,
            &p,
            ContextDeliveryObservation::included(
                &f.session,
                target.clone(),
                std::str::from_utf8(&p.input).unwrap(),
                Uuid::new_v4(),
                1
            )
        ),
        ContextDeliveryState::Included
    );
    drop(
        wrapper
            .claimed_write_guard(&f.session, request.dispatch_id)
            .unwrap(),
    );
    assert_eq!(
        observe(
            &f,
            &p,
            ContextDeliveryObservation::provider_accepted(
                &f.session,
                target.clone(),
                "synthetic-correlated-receipt".into(),
                Uuid::new_v4(),
                2
            )
        ),
        ContextDeliveryState::ProviderAccepted
    );
    drop(
        wrapper
            .claimed_write_guard(&f.session, request.dispatch_id)
            .unwrap(),
    );
    assert_eq!(
        observe(
            &f,
            &p,
            ContextDeliveryObservation::acknowledged_manifest(
                &f.session,
                target,
                Uuid::new_v4(),
                3
            )
        ),
        ContextDeliveryState::Acknowledged
    );
    drop(
        wrapper
            .claimed_write_guard(&f.session, request.dispatch_id)
            .unwrap(),
    );
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
}

#[test]
fn managed_workspace_revision_changes_fence_prepare_admit_claim_and_claimed_writes() {
    for kind in ["repository", "enrollment", "mount"] {
        for phase in ["admit", "claim", "write"] {
            let f = Fixture::new(ChargeExposure::Unknown, 2);
            let h = ManagedHarness::new(&f);
            let volume = h.volume();
            let workspace = h.prepare(&volume);
            let p = h.run(&workspace);
            let wrapper = h.wrapper(&workspace);
            let mut request = f.request(&p);
            let frame = h.frame(&wrapper, &p, &request);
            f.acknowledge(&p, &mut request, &frame);
            let receipt =
                (phase != "admit").then(|| wrapper.admit(&f.session, &request, &frame).unwrap());
            let permit = receipt.and_then(|r| r.permit);
            let permit = if phase == "write" {
                wrapper
                    .submit_once(&f.session, permit.unwrap(), &frame, |_| Ok(()))
                    .unwrap();
                None
            } else {
                permit
            };
            h.change_revision(&volume, &workspace, kind);
            let before = f.admission().snapshot().unwrap();
            assert!(
                wrapper.prepare_turn(&f.session, &request).is_err(),
                "{kind}/{phase}"
            );
            match phase {
                "admit" => {
                    assert!(
                        wrapper.admit(&f.session, &request, &frame).is_err(),
                        "{kind}"
                    );
                    assert_eq!(f.action(&p).state, ExecutionActionState::Prepared);
                    assert_eq!(
                        before.acknowledgments[&request.acknowledgment_id.unwrap()].consumed_by,
                        None
                    );
                    assert!(!before.attempts.contains_key(&request.dispatch_id));
                    assert!(f
                        .store
                        .load_command_projection(ADMISSION, &request.command_id)
                        .unwrap()
                        .is_none());
                }
                "claim" => {
                    assert!(
                        wrapper
                            .submit_once(&f.session, permit.unwrap(), &frame, |_| panic!(
                                "stale workspace must not submit"
                            ))
                            .is_err(),
                        "{kind}"
                    );
                    assert_eq!(
                        before.attempts[&request.dispatch_id].state,
                        AdmissionState::Reserved
                    );
                }
                "write" => assert!(
                    wrapper
                        .claimed_write_guard(&f.session, request.dispatch_id)
                        .is_err(),
                    "{kind}"
                ),
                _ => unreachable!(),
            }
            assert_eq!(
                serde_json::to_value(before).unwrap(),
                serde_json::to_value(f.admission().snapshot().unwrap()).unwrap()
            );
        }
    }
}

#[test]
fn a_path_only_admission_service_cannot_claim_a_managed_permit_or_recreate_its_receipt() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = h.run(&workspace);
    let wrapper = h.wrapper(&workspace);
    let request = f.request(&p);
    let frame = h.frame(&wrapper, &p, &request);
    let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
    assert!(f.admission().admit(&f.session, &request, &frame).is_err());
    assert!(f
        .admission()
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| panic!(
            "plain service has no mount authority"
        ))
        .is_err());
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn delivered_context_does_not_allow_an_unclaimed_managed_turn_to_submit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = h.run(&workspace);
    let wrapper = h.wrapper(&workspace);
    let request = f.request(&p);
    let frame = h.frame(&wrapper, &p, &request);
    let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
    observe(
        &f,
        &p,
        ContextDeliveryObservation::included(
            &f.session,
            target(&f, &p, request.dispatch_id),
            std::str::from_utf8(&p.input).unwrap(),
            Uuid::new_v4(),
            1,
        ),
    );
    assert!(wrapper
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| panic!(
            "not queued at claim"
        ))
        .is_err());
    assert!(wrapper
        .claimed_write_guard(&f.session, request.dispatch_id)
        .is_err());
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
}

#[test]
fn managed_prepare_requires_exact_project_assignment_workspace_and_physical_writer_scope() {
    for wrong in ["project", "assignment", "workspace", "scope"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let mut h = ManagedHarness::new(&f);
        if wrong == "project" {
            h.binding.project_id = Uuid::new_v4().to_string();
        }
        if wrong == "assignment" {
            h.binding.assignment_id = Some(Uuid::new_v4().to_string());
        }
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = if wrong == "scope" {
            f.worker_in_workspace(
                0,
                "worker-0",
                f.worker_profile,
                Some(h.binding.workspace_id),
                AcknowledgmentCapability::Unavailable,
            )
        } else if wrong == "workspace" {
            h.run_with_context_workspace(&workspace, Uuid::new_v4())
        } else {
            h.run(&workspace)
        };
        let wrapper = h.wrapper(&workspace);
        let request = f.request(&p);
        assert!(
            wrapper.prepare_turn(&f.session, &request).is_err(),
            "{wrong}"
        );
        f.assert_not_admitted(&p, &request);
    }
}

#[test]
fn managed_wrapper_rejects_another_store_or_supervisor_subject() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let other = Store::open(f.path(), &KEY).unwrap();
    assert!(policy_fixture::admission(&other)
        .managed_worker(
            workspace
                .execution_binding(&h.binding, &VolumeOperationOptions::default())
                .unwrap(),
            VolumeOperationOptions::default(),
        )
        .is_err());
    let p = f.supervisor();
    let wrapper = h.wrapper(&workspace);
    assert!(wrapper.prepare_turn(&f.session, &f.request(&p)).is_err());
    let request = f.request(&p);
    let frame = f.frame(&p, &request);
    assert!(wrapper.admit(&f.session, &request, &frame).is_err());
    f.assert_not_admitted(&p, &request);
}

#[test]
fn claimed_managed_writes_recheck_current_plan_account_profile_policy_capacity_and_core() {
    for change in [
        "plan",
        "connection",
        "profile",
        "policy",
        "accountCapacity",
        "core",
    ] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = h.run(&workspace);
        let wrapper = h.wrapper(&workspace);
        let request = f.request(&p);
        let frame = h.frame(&wrapper, &p, &request);
        let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
        wrapper
            .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| Ok(()))
            .unwrap();
        match change {
            "plan" => {
                f.plan(PlanOperation::Stop);
            }
            "connection" => f.disconnect(),
            "profile" => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: p.profile_id,
                });
            }
            "policy" => {
                let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                policy.revision += 1;
                f.setting(AdmissionSetting::SetProjectPolicy(policy));
            }
            "accountCapacity" => {
                let second = f.supervisor();
                let second_request = f.request(&second);
                let second_frame = f.frame(&second, &second_request);
                f.admission()
                    .admit(&f.session, &second_request, &second_frame)
                    .unwrap();
                f.setting(AdmissionSetting::SetAccountLimit(AccountAttemptLimit {
                    connection_id: f.connection.id,
                    max_active_attempts: 1,
                    max_total_attempts: 20,
                }));
            }
            "core" => {
                let service = ExecutionAuthority::new(&f.store);
                service
                    .begin_core(&id(), service.snapshot().unwrap().revision)
                    .unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            wrapper
                .claimed_write_guard(&f.session, request.dispatch_id)
                .is_err(),
            "{change}"
        );
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
    }
}

#[test]
fn managed_claimed_writes_reject_replaced_directory_missing_mount_and_shared_cancellation() {
    for change in ["directory", "mount", "cancellation"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let p = h.run(&workspace);
        let options = VolumeOperationOptions::default();
        let cancellation = options.cancellation.clone();
        let wrapper = f
            .admission()
            .managed_worker(
                workspace.execution_binding(&h.binding, &options).unwrap(),
                options,
            )
            .unwrap();
        let request = f.request(&p);
        let frame = h.frame(&wrapper, &p, &request);
        let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
        wrapper
            .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| Ok(()))
            .unwrap();
        // Editing content is expected; authority is identity, not pristine bytes.
        fs::write(
            workspace.root().join("fixture.txt"),
            "actual in-progress edit\n",
        )
        .unwrap();
        drop(
            wrapper
                .claimed_write_guard(&f.session, request.dispatch_id)
                .unwrap(),
        );
        match change {
            "directory" => {
                fs::rename(workspace.root(), workspace.root().with_extension("old")).unwrap();
                fs::create_dir(workspace.root()).unwrap();
            }
            "mount" => {
                h.backend.0.lock().unwrap().mounted = false;
            }
            "cancellation" => cancellation.cancel(),
            _ => unreachable!(),
        }
        assert!(
            wrapper
                .claimed_write_guard(&f.session, request.dispatch_id)
                .is_err(),
            "{change}"
        );
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
    }
}

#[test]
fn claimed_write_guard_blocks_separate_store_revocation_until_the_bounded_write_finishes() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let p = h.run(&workspace);
    let wrapper = h.wrapper(&workspace);
    let request = f.request(&p);
    let frame = h.frame(&wrapper, &p, &request);
    let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
    wrapper
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| Ok(()))
        .unwrap();
    let other = Store::open(f.path(), &KEY).unwrap();
    let session = f.session.clone();
    let team_id = f.team;
    let revision = f.approved().revision;
    let (start, started) = std::sync::mpsc::channel();
    let (attempting, attempted) = std::sync::mpsc::channel();
    let (finished, finish) = std::sync::mpsc::channel();
    let revoker = std::thread::spawn(move || {
        started.recv().unwrap();
        attempting.send(()).unwrap();
        finished
            .send(PlanRegistry::new(&other).execute(
                &session,
                &PlanCommand {
                    command_id: id(),
                    expected_revision: revision,
                    team_id,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            ))
            .unwrap();
    });
    let guard = wrapper
        .claimed_write_guard(&f.session, request.dispatch_id)
        .unwrap();
    start.send(()).unwrap();
    attempted
        .recv_timeout(std::time::Duration::from_secs(1))
        .unwrap();
    assert!(matches!(
        finish.recv_timeout(std::time::Duration::from_millis(75)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    // Actual native integration holds this guard through RunnerClient.write_input.
    drop(guard);
    assert_eq!(
        finish
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap()
            .unwrap()
            .snapshot
            .status,
        TeamPlanStatus::Stopped
    );
    revoker.join().unwrap();
    assert!(wrapper
        .claimed_write_guard(&f.session, request.dispatch_id)
        .is_err());
}

#[test]
fn native_preflight_allows_database_progress_and_rechecks_revocation_before_claim_or_write() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    for phase in ["claim", "write"] {
        for revoke in [false, true] {
            let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
            let h = ManagedHarness::new(&f);
            let volume = h.volume();
            let workspace = h.prepare(&volume);
            let p = h.run(&workspace);
            let wrapper = h.wrapper(&workspace);
            let request = f.request(&p);
            let frame = h.frame(&wrapper, &p, &request);
            let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
            let permit = if phase == "write" {
                wrapper
                    .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| Ok(()))
                    .unwrap();
                None
            } else {
                receipt.permit
            };
            let (entered_tx, entered_rx) = mpsc::sync_channel(1);
            let (resume_tx, resume_rx) = mpsc::sync_channel(1);
            let observed_progress = Arc::new(AtomicBool::new(false));
            let before = h.backend.0.lock().unwrap().verify_calls;
            h.backend.0.lock().unwrap().pause = Some(ObserverPause {
                entered: entered_tx,
                resume: resume_rx,
                completed: observed_progress.clone(),
            });
            // The actual app producer retains this Store. A second connection
            // has a distinct current proof and is covered separately below.
            let other = &f.store;
            let session = f.session.clone();
            let profile_id = p.profile_id;
            let mut actual_writes = 0;
            let outcome = std::thread::scope(|threads| {
                let mutation = threads.spawn(move || {
                    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                    // This commit must finish while native observation is paused.
                    commit_preflight_progress(other, "preflight.unrelated");
                    if revoke {
                        let service = policy_fixture::admission(other);
                        service
                            .update_setting(
                                &session,
                                &id(),
                                service.snapshot().unwrap().revision,
                                &Actor::User,
                                AdmissionSetting::RevokeProfile { profile_id },
                            )
                            .unwrap();
                    }
                    resume_tx.send(()).unwrap();
                });
                let result = if phase == "claim" {
                    wrapper.submit_once(&f.session, permit.unwrap(), &frame, |bytes| {
                        assert_eq!(bytes, frame.bytes());
                        actual_writes += 1;
                        Ok(())
                    })
                } else {
                    wrapper
                        .claimed_write_guard(&f.session, request.dispatch_id)
                        .map(|guard| {
                            // A real transport retains this same guard through its bounded write.
                            actual_writes += 1;
                            drop(guard);
                        })
                };
                mutation.join().unwrap();
                result
            });
            assert!(
                observed_progress.load(Ordering::SeqCst),
                "{phase}/{revoke}: mutation waited for native observer"
            );
            assert_eq!(
                h.backend.0.lock().unwrap().verify_calls,
                before + 1,
                "only one native preflight; final checks must be helper-free"
            );
            assert_eq!(outcome.is_ok(), !revoke, "{phase}/{revoke}");
            assert_eq!(actual_writes, usize::from(!revoke));
            assert!(f
                .store
                .load_projection("preflight.unrelated")
                .unwrap()
                .is_some());
            let state = f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state;
            assert_eq!(
                state,
                if phase == "claim" && revoke {
                    AdmissionState::Reserved
                } else {
                    AdmissionState::Claimed
                }
            );
        }
    }
}

fn commit_preflight_progress(store: &Store, key: &str) {
    let attribution = codeswitch_storage::InventoryAttribution {
        ownership: codeswitch_storage::InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    store
        .commit_with_inventory(
            key,
            0,
            &id(),
            &serde_json::json!({"revision":1}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory {
                primary: attribution.clone(),
                command: attribution,
                companions: Default::default(),
                events: vec![],
            },
        )
        .unwrap();
}

#[test]
fn independent_store_progress_cannot_reuse_a_prepared_stores_current_proof_or_transport_permit() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let prepared = h.run(&workspace);
    let wrapper = h.wrapper(&workspace);
    let request = f.request(&prepared);
    let frame = h.frame(&wrapper, &prepared, &request);
    let receipt = wrapper.admit(&f.session, &request, &frame).unwrap();
    let other = Store::open(f.path(), &KEY).unwrap();
    commit_preflight_progress(&other, "preflight.independent");
    let mut writes = 0;
    assert!(wrapper
        .submit_once(&f.session, receipt.permit.unwrap(), &frame, |_| {
            writes += 1;
            Ok(())
        })
        .is_err());
    assert_eq!(writes, 0);
    assert!(
        f.admission().snapshot().is_err(),
        "the foreign commit cannot supply this Store's current proof"
    );
    // This is a real bounded read on the original Store, not a replay of the
    // already consumed permit. The reservation remains the original one.
    provider_fixture::warm_store(&f.store);
    let history = f.admission().snapshot().unwrap();
    assert_eq!(history.attempts.len(), 1);
    assert_eq!(
        history.attempts[&request.dispatch_id].state,
        AdmissionState::Reserved
    );
    let duplicate = wrapper.admit(&f.session, &request, &frame).unwrap();
    assert!(duplicate.duplicate && duplicate.permit.is_none());
    assert_eq!(writes, 0);
}
