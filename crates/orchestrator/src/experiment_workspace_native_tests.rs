//! Real fixed filesystem fixtures and injected key/volume boundaries only.
//! No Keychain, hdiutil/diskutil, runtime, provider or model is invoked.
use super::super::tests::{fail_next_after_commit, Fixture};
use super::*;
use std::{
    os::unix::fs::PermissionsExt,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Mutex,
    },
};

#[derive(Default)]
struct Counts {
    key: AtomicUsize,
    create: AtomicUsize,
    attach: AtomicUsize,
    verify: AtomicUsize,
    dropped: AtomicUsize,
}
struct Held(Arc<Counts>);
impl Drop for Held {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}
type Hook = Box<dyn FnOnce() + Send>;
#[derive(Default)]
struct Control {
    counts: Arc<Counts>,
    fail: usize,
    hook_at: usize,
    hook: Option<Hook>,
    late: Option<mpsc::Receiver<()>>,
    late_done: Option<mpsc::Sender<()>>,
    stop_on_pending_poll: Mutex<Option<VolumeCancellation>>,
    panic_poll: AtomicBool,
}
pub(super) struct FakePlatform {
    control: Control,
}
pub(super) struct Enrollment {
    state: Arc<Mutex<ExperimentKeyStatus>>,
    _keepalive: Arc<ApplicationKeepalive>,
    key: Option<Key>,
}
pub(super) struct Key {
    binding: ExperimentKeyBinding,
    _held: Held,
}
pub(super) struct Volume {
    status: VolumeStatus,
    path: PathBuf,
    _held: Held,
}
pub(super) struct Mount {
    volume: Volume,
    path: PathBuf,
}
pub(super) struct FailedVolume {
    _volume: Option<Volume>,
    _held: Held,
}
impl FakePlatform {
    fn hook(&mut self, at: usize) {
        if self.control.hook_at == at {
            if let Some(h) = self.control.hook.take() {
                h();
            }
        }
    }
}
impl Platform for FakePlatform {
    type Enrollment = Enrollment;
    type Key = Key;
    type Volume = Volume;
    type Mount = Mount;
    type FailedVolume = FailedVolume;
    fn begin_key(
        &mut self,
        binding: ExperimentKeyBinding,
        _budget: Duration,
        keepalive: Arc<ApplicationKeepalive>,
    ) -> std::result::Result<Enrollment, ExperimentEffectFailure> {
        self.control.counts.key.fetch_add(1, Ordering::SeqCst);
        self.hook(1);
        let delayed = self.control.late.is_some();
        let state = Arc::new(Mutex::new(ExperimentKeyStatus {
            binding: binding.clone(),
            native_call_started: true,
            worker_finished: !delayed,
            completion: if delayed {
                None
            } else {
                Some(if self.control.fail == 1 {
                    ExperimentKeyCompletion::Collision
                } else {
                    ExperimentKeyCompletion::Added
                })
            },
            abandonment: None,
            key_taken: false,
        }));
        if let Some(release) = self.control.late.take() {
            let state = state.clone();
            let keepalive = keepalive.clone();
            let done = self.control.late_done.take();
            thread::spawn(move || {
                let _held = keepalive;
                release.recv().unwrap();
                let mut state = state.lock().unwrap();
                state.completion = Some(ExperimentKeyCompletion::Added);
                state.worker_finished = true;
                drop(state);
                if let Some(done) = done {
                    done.send(()).unwrap();
                }
            });
        }
        Ok(Enrollment {
            state,
            _keepalive: keepalive,
            key: Some(Key {
                binding,
                _held: Held(self.control.counts.clone()),
            }),
        })
    }
    fn poll_key(&self, owner: &Enrollment) -> ExperimentKeyStatus {
        assert!(
            !self.control.panic_poll.swap(false, Ordering::SeqCst),
            "synthetic pending key poll panic"
        );
        if let Some(stop) = self.control.stop_on_pending_poll.lock().unwrap().take() {
            stop.cancel();
        }
        owner.state.lock().unwrap().clone()
    }
    fn abandon_key(&self, owner: &Enrollment) {
        let mut state = owner.state.lock().unwrap();
        if state.abandonment.is_none() {
            state.abandonment = Some(ExperimentKeyAbandonment::Stopped);
        }
    }
    fn take_key(&self, owner: &mut Enrollment) -> Option<Key> {
        let mut state = owner.state.lock().unwrap();
        if state.abandonment.is_some() || state.key_taken {
            return None;
        }
        state.key_taken = true;
        owner.key.take()
    }
    fn create(
        &mut self,
        root: &ExperimentVolumeRoot,
        id: Uuid,
        size: u64,
        key: &Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Volume, FailedVolume> {
        self.control.counts.create.fetch_add(1, Ordering::SeqCst);
        self.hook(2);
        assert_eq!(key.binding.volume_id(), id);
        assert_eq!(size, 256);
        assert!(options.timeout <= TOTAL_BUDGET);
        let path = root.path().join(id.to_string());
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            path.join("synthetic-image"),
            b"ordinary inert file, not APFS",
        )
        .unwrap();
        let volume = Volume {
            status: VolumeStatus {
                id,
                state: VolumeLifecycleState::Detached,
                pending_operation: None,
                operation_id: None,
                volume_uuid: None,
            },
            path,
            _held: Held(self.control.counts.clone()),
        };
        if self.control.fail == 2 {
            return Err(FailedVolume {
                _volume: Some(volume),
                _held: Held(self.control.counts.clone()),
            });
        }
        Ok(volume)
    }
    fn volume_status(&self, volume: &Volume) -> VolumeStatus {
        volume.status.clone()
    }
    fn attach(
        &mut self,
        mut volume: Volume,
        key: &Key,
        options: &VolumeOperationOptions,
    ) -> std::result::Result<Mount, FailedVolume> {
        self.control.counts.attach.fetch_add(1, Ordering::SeqCst);
        self.hook(3);
        assert_eq!(key.binding.volume_id(), volume.status.id);
        assert!(options.timeout <= TOTAL_BUDGET);
        if self.control.fail == 3 {
            return Err(FailedVolume {
                _volume: Some(volume),
                _held: Held(self.control.counts.clone()),
            });
        }
        let path = volume.path.join("mounted");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        volume.status.state = VolumeLifecycleState::Mounted;
        volume.status.volume_uuid = Some(Uuid::new_v4().to_string());
        Ok(Mount { volume, path })
    }
    fn verify_mount(
        &self,
        _mount: &Mount,
        _options: &VolumeOperationOptions,
    ) -> std::result::Result<(), ExperimentEffectFailure> {
        self.control.counts.verify.fetch_add(1, Ordering::SeqCst);
        if self.control.fail == 4 {
            Err(ExperimentEffectFailure)
        } else {
            Ok(())
        }
    }
    fn mount_status(&self, mount: &Mount) -> VolumeStatus {
        mount.volume.status.clone()
    }
    fn mount_path<'m>(&self, mount: &'m Mount) -> &'m Path {
        &mount.path
    }
}
fn lock_file(f: &Fixture) -> File {
    // Match desktop open_service's explicitly private application directory.
    // The generic journal fixture does not set this native-adapter precondition.
    fs::set_permissions(f.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let path = f.dir.path().join("application.lock");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    lock
}
fn owner<'a>(
    f: &'a Fixture,
    control: Control,
) -> ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>> {
    let permit = f.permit();
    let expected = identity(permit.workspace_reservation());
    let resources = NativeExperimentResources::from_application_owner(
        f.dir.path().canonicalize().unwrap(),
        lock_file(f),
    );
    ExperimentWorkspaceService::new(&f.service.store).begin(
        &f.session,
        permit,
        NativeBackend::new(expected, resources, FakePlatform { control }),
    )
}
fn advance_to_allocation(owner: &mut ExperimentWorkspaceOwner<'_, NativeBackend<FakePlatform>>) {
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::Intent
    );
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::AllocationStarted
    );
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::AllocationObserved
    );
}

#[test]
fn durable_intents_precede_fixed_key_create_attach_and_fixture_effects() {
    let f = Fixture::new();
    let counts = Arc::new(Counts::default());
    let mut owner = owner(
        &f,
        Control {
            counts: counts.clone(),
            ..Default::default()
        },
    );
    assert_eq!(counts.key.load(Ordering::SeqCst), 0);
    owner.advance().unwrap();
    owner.advance().unwrap();
    assert_eq!(counts.key.load(Ordering::SeqCst), 0);
    owner.advance().unwrap();
    assert_eq!(counts.key.load(Ordering::SeqCst), 1);
    assert_eq!(counts.create.load(Ordering::SeqCst), 1);
    assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
    owner.advance().unwrap();
    assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::PreparedEvidence
    );
    let fixture = owner.backend.fixture.as_ref().unwrap();
    fixture.verify_pristine().unwrap();
    let path = fixture.root().to_owned();
    assert_eq!(
        owner.backend.facts().fixture_manifest_digest,
        Some(BoundaryCanariesV1::fixed().manifest().manifest_digest)
    );
    assert!(!owner.backend.facts().execution_available);
    assert!(owner.backend.facts().host_available_bytes.is_some());
    let projection = serde_json::to_string(owner.record().unwrap()).unwrap();
    assert!(!projection.contains(&f.dir.path().to_string_lossy().to_string()));
    for _ in 0..2 {
        owner.advance().unwrap();
    }
    assert_eq!(counts.attach.load(Ordering::SeqCst), 1);
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    drop(owner);
    assert!(counts.dropped.load(Ordering::SeqCst) >= 2);
    assert!(path.join("repository/allowed.txt").is_file());
}

#[test]
fn public_native_owner_can_stop_before_any_native_boundary() {
    let f = Fixture::new();
    let resources = NativeExperimentResources::from_application_owner(
        f.dir.path().canonicalize().unwrap(),
        lock_file(&f),
    );
    let mut owner = ExperimentWorkspaceService::new(&f.service.store).begin_native(
        &f.session,
        f.permit(),
        resources,
    );
    owner.request_stop();
    owner.advance().unwrap();
    assert_eq!(
        owner.advance().unwrap().record.phase,
        ExperimentWorkspacePhase::StoppedBeforeEffects
    );
    assert!(owner.facts().key.is_none());
    assert!(!f
        .dir
        .path()
        .join("qualification-experiment-volumes")
        .exists());
}

#[test]
fn lost_allocation_ack_retains_original_key_root_volume_and_never_repeats_effect() {
    let f = Fixture::new();
    let counts = Arc::new(Counts::default());
    let mut owner = owner(
        &f,
        Control {
            counts: counts.clone(),
            ..Default::default()
        },
    );
    owner.advance().unwrap();
    owner.advance().unwrap();
    fail_next_after_commit();
    assert!(matches!(owner.advance(), Err(Error::Persistence(_))));
    assert!(owner.persistence_pending());
    assert!(
        owner.backend.key.is_some()
            && owner.backend.volume.is_some()
            && owner.backend.root.is_some()
    );
    assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
    owner.advance().unwrap();
    assert_eq!(counts.key.load(Ordering::SeqCst), 1);
    assert_eq!(counts.create.load(Ordering::SeqCst), 1);
    owner.advance().unwrap();
    fail_next_after_commit();
    assert!(owner.advance().is_err());
    assert!(owner.backend.mount.is_some() && owner.backend.fixture.is_some());
    owner.advance().unwrap();
    assert_eq!(counts.attach.load(Ordering::SeqCst), 1);
    owner
        .backend
        .fixture
        .as_ref()
        .unwrap()
        .verify_pristine()
        .unwrap();
}

#[test]
fn failed_native_boundaries_retain_partial_resources_without_next_effect_or_retry() {
    for stage in 1..=4 {
        let f = Fixture::new();
        let counts = Arc::new(Counts::default());
        let mut owner = owner(
            &f,
            Control {
                counts: counts.clone(),
                fail: stage,
                ..Default::default()
            },
        );
        owner.advance().unwrap();
        owner.advance().unwrap();
        owner.advance().unwrap();
        if stage >= 3 {
            owner.advance().unwrap();
            owner.advance().unwrap();
        }
        assert_eq!(
            owner.record().unwrap().record.phase,
            ExperimentWorkspacePhase::ReconciliationRequired
        );
        assert!(owner.backend.root.is_some() && owner.backend.enrollment.is_some());
        if stage == 2 || stage == 3 {
            assert!(owner.backend.volume_failure.is_some());
        }
        if stage == 4 {
            assert!(owner.backend.mount.is_some());
        }
        if stage == 1 {
            assert_eq!(counts.create.load(Ordering::SeqCst), 0);
        } else {
            assert_eq!(counts.dropped.load(Ordering::SeqCst), 0);
        }
        let before = (
            counts.key.load(Ordering::SeqCst),
            counts.create.load(Ordering::SeqCst),
            counts.attach.load(Ordering::SeqCst),
        );
        owner.advance().unwrap();
        assert_eq!(
            before,
            (
                counts.key.load(Ordering::SeqCst),
                counts.create.load(Ordering::SeqCst),
                counts.attach.load(Ordering::SeqCst)
            )
        );
    }
}

#[test]
fn shared_stop_after_key_or_create_disarms_later_stages() {
    for at in [1, 2] {
        let f = Fixture::new();
        let counts = Arc::new(Counts::default());
        let mut owner = owner(
            &f,
            Control {
                counts: counts.clone(),
                hook_at: at,
                ..Default::default()
            },
        );
        let stop = owner.stop_token();
        owner.backend.platform.control.hook = Some(Box::new(move || stop.cancel()));
        owner.advance().unwrap();
        owner.advance().unwrap();
        owner.advance().unwrap();
        assert_eq!(
            owner.record().unwrap().record.phase,
            ExperimentWorkspacePhase::ReconciliationRequired
        );
        assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
        if at == 1 {
            assert_eq!(counts.create.load(Ordering::SeqCst), 0);
        } else {
            assert!(owner.backend.volume.is_some());
        }
    }
}

#[test]
fn total_budget_carries_across_journal_turns_without_reset_or_retry() {
    let f = Fixture::new();
    let counts = Arc::new(Counts::default());
    let mut owner = owner(
        &f,
        Control {
            counts: counts.clone(),
            ..Default::default()
        },
    );
    advance_to_allocation(&mut owner);
    owner.backend.budget.as_mut().unwrap().deadline = Instant::now() - Duration::from_millis(1);
    owner.advance().unwrap();
    owner.advance().unwrap();
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
    assert!(owner.backend.volume.is_some());
}

#[test]
fn changed_core_after_allocation_keeps_resources_and_cannot_prepare() {
    let f = Fixture::new();
    let counts = Arc::new(Counts::default());
    let mut owner = owner(
        &f,
        Control {
            counts: counts.clone(),
            ..Default::default()
        },
    );
    advance_to_allocation(&mut owner);
    f.service.begin_execution_lifecycle().unwrap();
    assert!(owner.advance().is_err());
    assert!(owner.backend.volume.is_some());
    assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
    assert!(matches!(f.service.qualification_experiments().reserve(&f.service.begin_execution_lifecycle().unwrap(),&f.command,&f.candidate,&crate::native_qualification_experiment::SyntheticExperimentFixture::boundary_canaries_v1()).unwrap(),crate::native_qualification_experiment::ExperimentReservation::Existing(_)));
}

#[test]
fn preexisting_root_and_foreign_lock_fd_fail_before_key_enrollment() {
    for foreign in [false, true] {
        let f = Fixture::new();
        let counts = Arc::new(Counts::default());
        let mut owner = owner(
            &f,
            Control {
                counts: counts.clone(),
                ..Default::default()
            },
        );
        if foreign {
            let path = f.dir.path().join("other.lock");
            fs::write(&path, b"").unwrap();
            owner.backend.resources.application_lock =
                Arc::new(ApplicationKeepalive::Legacy(File::open(path).unwrap()));
        } else {
            fs::create_dir(f.dir.path().join("qualification-experiment-volumes")).unwrap();
        }
        owner.advance().unwrap();
        owner.advance().unwrap();
        owner.advance().unwrap();
        assert_eq!(
            owner.record().unwrap().record.phase,
            ExperimentWorkspacePhase::ReconciliationRequired
        );
        assert_eq!(counts.key.load(Ordering::SeqCst), 0);
        if !foreign {
            assert!(owner.backend.root_failure.is_some());
        }
    }
}

#[test]
fn late_key_completion_retains_actual_app_lock_after_stopped_owner_is_dropped() {
    let f = Fixture::new();
    let (release, wait) = mpsc::channel();
    let (done_tx, done) = mpsc::channel();
    let mut owner = owner(
        &f,
        Control {
            late: Some(wait),
            late_done: Some(done_tx),
            ..Default::default()
        },
    );
    *owner
        .backend
        .platform
        .control
        .stop_on_pending_poll
        .lock()
        .unwrap() = Some(owner.stop_token());
    owner.advance().unwrap();
    owner.advance().unwrap();
    owner.advance().unwrap();
    let status = owner.backend.enrollment.as_ref().unwrap().state.clone();
    // Stop arrives inside a pending poll, after the loop's leading guard and
    // before its wait budget check; the centralized failure path must disarm.
    assert!(status.lock().unwrap().abandonment.is_some());
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    drop(owner);
    let contender = OpenOptions::new()
        .read(true)
        .write(true)
        .open(f.dir.path().join("application.lock"))
        .unwrap();
    assert_ne!(
        unsafe { libc::flock(contender.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    release.send(()).unwrap();
    done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        status.lock().unwrap().completion,
        Some(ExperimentKeyCompletion::Added)
    );
    assert!(status.lock().unwrap().abandonment.is_some());
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if unsafe { libc::flock(contender.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}

#[test]
fn parent_or_application_lock_substitution_fences_preparation_after_allocation() {
    let f = Fixture::new();
    let counts = Arc::new(Counts::default());
    let mut owner = owner(
        &f,
        Control {
            counts: counts.clone(),
            ..Default::default()
        },
    );
    advance_to_allocation(&mut owner);
    let path = f.dir.path().join("application.lock");
    fs::rename(&path, f.dir.path().join("original.lock")).unwrap();
    fs::write(&path, b"").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    owner.advance().unwrap();
    owner.advance().unwrap();
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    assert!(owner.backend.volume.is_some());
    assert_eq!(counts.attach.load(Ordering::SeqCst), 0);
}

#[test]
fn caught_adapter_panic_disarms_original_enrollment_without_consuming_key() {
    let f = Fixture::new();
    let mut owner = owner(
        &f,
        Control {
            panic_poll: AtomicBool::new(true),
            ..Default::default()
        },
    );
    owner.advance().unwrap();
    owner.advance().unwrap();
    owner.advance().unwrap();
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    let enrollment = owner.backend.enrollment.as_ref().unwrap();
    let status = enrollment.state.lock().unwrap();
    assert!(status.abandonment.is_some());
    assert!(!status.key_taken);
    assert!(owner.backend.key.is_none());
    assert!(owner.backend.facts.failed);
}

#[test]
fn one_deadline_bridge_cancels_the_same_token_used_by_filesystem_controls() {
    let stop = VolumeCancellation::default();
    let cloned = stop.clone();
    let _budget = Budget::for_duration(&stop, Duration::from_millis(20)).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while !cloned.is_cancelled() {
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(1));
    }
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let directory = File::open(&path).unwrap();
    assert!(ExperimentVolumeRoot::create_from_held_parent(&path, &directory, &cloned).is_err());
    assert_eq!(fs::read_dir(path).unwrap().count(), 0);
}

#[test]
fn completed_deadline_bridge_does_not_cancel_a_later_ownership_phase() {
    let stop = VolumeCancellation::default();
    let mut budget = Budget::for_duration(&stop, Duration::from_secs(30)).unwrap();
    let worker = budget._worker.take().unwrap();
    budget.finish();
    // Joining is test-only: termination proves there can be no later cancel.
    worker.join().unwrap();
    assert!(!stop.is_cancelled());
}

// Narrow test-only reuse: real fixed filesystem preparation with the existing
// injected key/volume platform. Production never exposes this backend.
pub(super) fn prepared_for_configuration(
    f: &Fixture,
    use_v2: bool,
) -> ExperimentWorkspaceOwner<'_, NativeBackend<FakePlatform>> {
    let permit = if use_v2 {
        let root = f.dir.path().canonicalize().unwrap();
        let files = codeswitch_providers::qualification::measure_launch_files(
            &root.join("runtime"),
            &root.join("helper"),
        )
        .unwrap();
        let candidate=crate::codex_qualification_candidate::sidecar_v2::Codex01534SidecarQualificationRecipe::fixed().measure_candidate(files).unwrap();
        match f.service.qualification_experiments().reserve(&f.session,&f.command,candidate.candidate(),&crate::native_qualification_experiment::SyntheticExperimentFixture::boundary_canaries_v1()).unwrap(){crate::native_qualification_experiment::ExperimentReservation::Fresh{permit,..}=>permit,_=>panic!("fresh V2 fixture")}
    } else {
        f.permit()
    };
    let expected = identity(permit.workspace_reservation());
    let resources = NativeExperimentResources::from_application_owner(
        f.dir.path().canonicalize().unwrap(),
        lock_file(f),
    );
    let mut owner = ExperimentWorkspaceService::new(&f.service.store).begin(
        &f.session,
        permit,
        NativeBackend::new(
            expected,
            resources,
            FakePlatform {
                control: Control::default(),
            },
        ),
    );
    for _ in 0..5 {
        owner.advance().unwrap();
    }
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::PreparedEvidence
    );
    owner
}
pub(super) fn native_counts(platform: &FakePlatform) -> impl Fn() -> (usize, usize, usize, usize) {
    let counts = platform.control.counts.clone();
    move || {
        (
            counts.key.load(Ordering::SeqCst),
            counts.create.load(Ordering::SeqCst),
            counts.attach.load(Ordering::SeqCst),
            counts.dropped.load(Ordering::SeqCst),
        )
    }
}

#[test]
fn retained_application_lease_validates_exact_root_and_keeps_ownership_without_raw_aliases() {
    let f = Fixture::new();
    fs::set_permissions(f.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let root = f.dir.path().canonicalize().unwrap();
    let custody = codeswitch_storage::RetainedApplicationLock::acquire(&root).unwrap();
    let resources = NativeExperimentResources::from_retained_application_owner(
        root.clone(),
        custody.lease().unwrap(),
        None,
    );
    let permit = f.permit();
    let mut backend = NativeBackend::new(
        identity(permit.workspace_reservation()),
        resources,
        FakePlatform {
            control: Control::default(),
        },
    );
    backend.application_directory = Some(open_directory_descriptor(&root).unwrap());
    backend.verify_application().unwrap();
    drop(custody);
    assert!(matches!(
        codeswitch_storage::RetainedApplicationLock::acquire(&root),
        Err(codeswitch_storage::BackupError::Busy)
    ));
    backend.verify_application().unwrap();
    drop(backend);
    let _new_original = codeswitch_storage::RetainedApplicationLock::acquire(&root).unwrap();
}

#[test]
fn retained_application_lease_from_another_root_fails_before_native_effects() {
    let f = Fixture::new();
    let foreign = tempfile::tempdir().unwrap();
    fs::set_permissions(f.dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(foreign.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let custody = codeswitch_storage::RetainedApplicationLock::acquire(foreign.path()).unwrap();
    let root = f.dir.path().canonicalize().unwrap();
    let resources = NativeExperimentResources::from_retained_application_owner(
        root.clone(),
        custody.lease().unwrap(),
        None,
    );
    let permit = f.permit();
    let control = Control::default();
    let counts = control.counts.clone();
    let mut backend = NativeBackend::new(
        identity(permit.workspace_reservation()),
        resources,
        FakePlatform { control },
    );
    backend.application_directory = Some(open_directory_descriptor(&root).unwrap());
    assert!(backend.verify_application().is_err());
    assert_eq!(counts.key.load(Ordering::SeqCst), 0);
}
