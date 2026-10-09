//! Real Store/resources/thread joins. No fixture grants process settlement.
use super::*;
use crate::native_activity::{self, resources, Family, NativeActivity};
use codeswitch_orchestrator::{Actor, Command as CoreCommand, Operation};
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};

struct Fixture {
    resources: resources::tests::Fixture,
    project: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    scope: Scope,
}
impl Fixture {
    fn new() -> Self {
        let resources = resources::tests::Fixture::new();
        let project = tempfile::tempdir().unwrap();
        let state = resources
            .service
            .execute(CoreCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "IDE original fixture".into(),
                    root_path: project
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .into(),
                },
            })
            .unwrap();
        Self {
            resources,
            project,
            activity: NativeActivity::new(),
            scope: Scope {
                expected_project_id: state.project.unwrap().id.parse().unwrap(),
                expected_project_revision: state.revision,
                working_copy: None,
            },
        }
    }
    fn owner(&self, mode: &str) -> Result<Arc<owner::Owner>, String> {
        let request = ServiceStart {
            scope: self.scope.clone(),
            mode: mode.into(),
        };
        let mut ticket = self.activity.admit(Family::IdeService, Uuid::new_v4())?;
        let resources = ticket.bind_original(
            &self.resources.service,
            &self.resources.session,
            &self.resources.blobs,
            &self.resources.lease,
            resources::Scope::ide_service(&request)?,
        )?;
        native_activity::ide_service::retain(ticket, resources, request)
    }
}
fn until(mut predicate: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(7);
    while !predicate() {
        assert!(Instant::now() < end, "original IDE fixture deadline");
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn reply<T>(mut value: tasks::Reply<T>) -> Result<T, String> {
    let end = Instant::now() + Duration::from_secs(7);
    loop {
        match Pin::new(&mut value).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => return result,
            Poll::Pending => {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
fn joined(owner: &owner::Owner) {
    until(|| {
        owner
            .observe(true)
            .is_ok_and(|v| v.tasks.iter().all(|t| t.joined == Some(true)))
    });
}
struct Running {
    broker: IdeServiceBroker,
    service: Arc<Service>,
}
impl Running {
    fn new(f: &Fixture, owner: &Arc<owner::Owner>) -> Self {
        let broker = IdeServiceBroker::with_activity(&f.activity);
        let view = broker
            .start_original(Arc::clone(owner), tests::resources())
            .unwrap();
        let service = broker.service(view.session_id, &view.binding).unwrap();
        Self { broker, service }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        self.broker.shutdown();
    }
}

#[test]
fn actual_four_service_handles_and_child_are_retained_after_outer_reply_loss() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let broker = Arc::new(IdeServiceBroker::with_activity(&f.activity));
    let running = Arc::clone(&broker);
    let work = Arc::clone(&owner);
    let response = owner
        .tasks
        .spawn(&owner, tasks::Kind::Start, true, move || {
            running.start_original(work, tests::resources())
        })
        .unwrap();
    drop(response);
    until(|| broker.services.lock().unwrap().contains_key(&owner.id));
    let mut observed = None;
    until(|| {
        observed = owner.observe(false).ok();
        observed.is_some()
    });
    let observed = observed.unwrap();
    broker.shutdown();
    joined(&owner);
    assert!(observed.child_retained && observed.spawn_attempted);
    for kind in [
        tasks::Kind::Start,
        tasks::Kind::Evidence,
        tasks::Kind::Stdout,
        tasks::Kind::Stderr,
        tasks::Kind::Cleanup,
    ] {
        assert!(observed
            .tasks
            .iter()
            .any(|t| t.kind == kind && t.attached && t.released));
    }
    assert!(owner.process.lock().unwrap().child.is_some());
    assert!(owner.state.get().is_some());
    assert!(
        f.owner("language").is_err(),
        "fresh UUID replaced original native scope"
    );
}
#[test]
fn stop_after_request_queued_before_input_lock_sends_zero_positive_bytes() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let run = Running::new(&f, &owner);
    let input = run.service.input.lock().unwrap();
    let service = Arc::clone(&run.service);
    let response = owner
        .call(move || service.request(serde_json::json!({"method":"diagnostics"})))
        .unwrap();
    until(|| !run.service.pending.lock().unwrap().is_empty());
    owner.stop.store(true, Ordering::SeqCst);
    drop(input);
    let result = reply(response);
    run.broker.shutdown();
    joined(&owner);
    assert!(result.is_err());
    assert_eq!(owner.writes.load(Ordering::SeqCst), 0);
    assert!(owner.process.lock().unwrap().child.is_some());
}
#[test]
fn collection_closes_positive_input_but_revoked_core_stop_keeps_original_child() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let run = Running::new(&f, &owner);
    let collection = f.activity.collect().unwrap();
    let refused = run
        .service
        .request(serde_json::json!({"method":"diagnostics"}));
    f.resources.service.begin_execution_lifecycle().unwrap();
    owner.stop.store(true, Ordering::SeqCst);
    run.broker.shutdown();
    joined(&owner);
    assert!(refused.is_err());
    assert_eq!(owner.writes.load(Ordering::SeqCst), 0);
    let observed = collection.observe_ide_services().unwrap();
    assert_eq!(observed.owners().count(), 1);
    assert!(observed
        .owners()
        .all(|v| v.child_retained && v.reaped && v.stop));
    collection.revalidate_ide_services(&observed).unwrap();
}
#[test]
fn dropped_broker_retains_original_input_delivery_and_child_without_strong_cycle() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let broker = IdeServiceBroker::with_activity(&f.activity);
    let started = broker
        .start_original(Arc::clone(&owner), tests::resources())
        .unwrap();
    let service = broker
        .service(started.session_id, &started.binding)
        .unwrap();
    let weak = Arc::downgrade(&service);
    let state = Arc::downgrade(&service.state);
    drop(service);
    drop(broker);
    until(|| owner.done.load(Ordering::SeqCst));
    joined(&owner);
    assert!(weak.upgrade().is_none());
    assert!(state.upgrade().is_some());
    assert!(owner.state.get().unwrap().input.lock().unwrap().is_none());
    assert!(owner.process.lock().unwrap().child.is_some());
}
#[test]
fn completed_call_stacks_shed_only_after_actual_join_with_monotonic_original_serial() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let mut last = 0;
    for n in 0..48 {
        let (entered, ready) = mpsc::sync_channel(1);
        let (release, wait) = mpsc::sync_channel(1);
        let response = owner
            .call(move || {
                entered.send(()).unwrap();
                wait.recv().unwrap();
                Ok(n)
            })
            .unwrap();
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let view = owner.observe(false).unwrap();
        let current = view.tasks.last().unwrap();
        assert!(current.serial > last && current.attached && current.released);
        last = current.serial;
        assert_eq!(view.tasks.len(), 1);
        release.send(()).unwrap();
        assert_eq!(reply(response).unwrap(), n);
        until(|| owner.observe(true).is_ok_and(|v| v.tasks.is_empty()));
    }
    assert!(last >= 48);
}
#[test]
fn pending_dropped_reply_keeps_actual_handle_until_original_thread_returns() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let response = owner
        .call(move || {
            entered.send(()).unwrap();
            wait.recv().unwrap();
            Ok(())
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    drop(response);
    let before = owner.observe(true).unwrap();
    release.send(()).unwrap();
    until(|| owner.observe(true).is_ok_and(|v| v.tasks.is_empty()));
    assert_eq!(before.tasks.len(), 1);
    assert!(before.tasks[0].attached && before.tasks[0].joined.is_none());
}
#[test]
fn failed_original_spawn_is_spent_and_cannot_be_replaced_by_new_id() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let resolved = owner.backend.resolve(&f.scope).unwrap();
    owner.prepare_input(&resolved.binding).unwrap();
    assert!(owner
        .spawn_process(&mut Command::new(f.project.path().join("missing-program")))
        .is_err());
    assert!(owner.spawn_process(&mut Command::new("/bin/true")).is_err());
    let v = owner.observe(false).unwrap();
    assert!(v.spawn_attempted && v.uncertain && !v.child_retained);
    assert!(f.owner("language").is_err());
}

#[test]
fn collection_between_actual_handle_install_and_latch_release_refuses_callback() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let called = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = Arc::clone(&called);
    let mut collection = None;
    let result = owner.tasks.spawn_with_handoff(
        &owner,
        tasks::Kind::Start,
        true,
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            Ok(())
        },
        || {
            collection = Some(f.activity.collect().unwrap());
        },
    );
    assert!(result.is_err());
    joined(&owner);
    let view = owner.observe(false).unwrap();
    assert_eq!(called.load(Ordering::SeqCst), 0);
    assert_eq!(view.tasks.len(), 1);
    assert!(
        view.tasks[0].attached && !view.tasks[0].released && view.tasks[0].joined == Some(true)
    );
    assert!(collection.unwrap().observe_ide_services().is_ok());
}
#[test]
fn actual_spawn_keeps_collection_gate_through_pre_exec_and_retains_stop_race_child() {
    use std::os::unix::net::UnixStream;
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let resolved = owner.backend.resolve(&f.scope).unwrap();
    owner.prepare_input(&resolved.binding).unwrap();
    let (mut parent, child) = UnixStream::pair().unwrap();
    parent
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let fd = child.as_raw_fd();
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "read value"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let byte = [1u8];
            let mut reply = [0u8];
            let mut poll = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            if libc::write(fd, byte.as_ptr().cast(), 1) != 1
                || libc::poll(&mut poll, 1, 3000) != 1
                || libc::read(fd, reply.as_mut_ptr().cast(), 1) != 1
            {
                return Err(std::io::Error::from_raw_os_error(libc::EIO));
            }
            Ok(())
        });
    }
    let launching = Arc::clone(&owner);
    let spawn = std::thread::spawn(move || launching.spawn_process(&mut command));
    let mut entered = [0u8];
    parent.read_exact(&mut entered).unwrap();
    let activity = Arc::clone(&f.activity);
    let (sent, received) = mpsc::sync_channel(1);
    let collecting = std::thread::spawn(move || {
        sent.send(activity.collect()).unwrap();
    });
    let early = received.recv_timeout(Duration::from_millis(50));
    owner.stop.store(true, Ordering::SeqCst);
    parent.write_all(&[1]).unwrap();
    let result = spawn.join().unwrap();
    let was_blocked = early.is_err();
    let collection = match early {
        Ok(result) => result.unwrap(),
        Err(_) => received
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .unwrap(),
    };
    collecting.join().unwrap();
    let _ = owner.cleanup();
    assert!(
        was_blocked,
        "collection passed a launch whose original Child was not yet retained"
    );
    assert!(result.is_ok());
    assert!(owner.process.lock().unwrap().child.is_some());
    assert!(owner.process.lock().unwrap().reaped);
    assert!(collection.observe_ide_services().is_ok());
    drop(child);
}
#[test]
fn poisoned_writer_slot_refuses_before_native_reservation() {
    let f = Fixture::new();
    let owner = f.owner("tools").unwrap();
    let poisoning = Arc::clone(&owner);
    assert!(std::thread::spawn(move || {
        let _held = poisoning.writer.lock().unwrap();
        panic!("fixture poison before reservation");
    })
    .join()
    .is_err());
    assert!(owner.reserve_writer(&f.scope).is_err());
    // A real independent writer remains possible: the refused slot caused no reservation.
    let writer = owner.backend.reserve(&f.scope).unwrap();
    owner.backend.finish(&writer, true).unwrap();
    assert!(!owner.process.lock().unwrap().attempted);
}
#[test]
fn actual_pre_exec_error_keeps_original_writer_but_pre_attempt_refusal_can_complete() {
    let f = Fixture::new();
    let owner = f.owner("tools").unwrap();
    owner.reserve_writer(&f.scope).unwrap();
    let resolved = owner.backend.resolve(&f.scope).unwrap();
    owner.prepare_input(&resolved.binding).unwrap();
    let marker = std::fs::File::create(f.project.path().join("pre-exec-marker")).unwrap();
    let fd = marker.as_raw_fd();
    let mut command = Command::new("/bin/true");
    unsafe {
        command.pre_exec(move || {
            let byte = [1u8];
            libc::write(fd, byte.as_ptr().cast(), 1);
            Err(std::io::Error::from_raw_os_error(libc::EIO))
        });
    }
    assert!(owner.spawn_process(&mut command).is_err());
    owner.finish_before_attempt().unwrap();
    assert_eq!(marker.metadata().unwrap().len(), 1);
    assert!(owner.process.lock().unwrap().attempted);
    assert!(owner.writer.lock().unwrap().is_some());
    assert!(owner
        .backend
        .service
        .reserve_direct_chat_writer(
            &owner.backend.session,
            f.scope.expected_project_id,
            f.scope.expected_project_revision,
            Uuid::new_v4()
        )
        .is_err());

    let other = Fixture::new();
    let unattempted = other.owner("tools").unwrap();
    unattempted.reserve_writer(&other.scope).unwrap();
    unattempted.stop.store(true, Ordering::SeqCst);
    assert!(unattempted
        .spawn_process(&mut Command::new("/bin/true"))
        .is_err());
    assert!(!unattempted.process.lock().unwrap().attempted);
    unattempted.finish_before_attempt().unwrap();
    let writer = unattempted
        .backend
        .service
        .reserve_direct_chat_writer(
            &unattempted.backend.session,
            other.scope.expected_project_id,
            other.scope.expected_project_revision,
            Uuid::new_v4(),
        )
        .unwrap();
    unattempted.backend.finish(&writer, true).unwrap();
}

#[test]
fn queued_input_rechecks_core_and_project_deletion_before_any_positive_byte() {
    for change in ["core", "deleting", "deleted", "copy"] {
        let f = Fixture::new();
        let owner = f.owner("language").unwrap();
        let run = Running::new(&f, &owner);
        let input = run.service.input.lock().unwrap();
        let service = Arc::clone(&run.service);
        let response = owner
            .call(move || service.request(serde_json::json!({"method":"diagnostics"})))
            .unwrap();
        until(|| !run.service.pending.lock().unwrap().is_empty());
        match change {
            "core" => {
                f.resources.service.begin_execution_lifecycle().unwrap();
            }
            "copy" => {
                std::fs::write(f.project.path().join(".git"), b"gitdir: changed-original\n")
                    .unwrap();
            }
            state => {
                let runtime = f.resources.runtime();
                let path = runtime
                    .lock()
                    .unwrap()
                    .application_directory
                    .join("state.db");
                let store = codeswitch_storage::Store::open(path, &[71; 32]).unwrap();
                store.commit_with_inventory(
                    &format!("project.lifecycle.v1.{}", f.scope.expected_project_id), 0, &Uuid::new_v4().to_string(),
                    &serde_json::json!({"schema_version":1,"project_id":f.scope.expected_project_id,"generation":1,"state":state}),
                    &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.scope.expected_project_id.to_string(), 0),
                ).unwrap();
            }
        }
        drop(input);
        let result = reply(response);
        // Exact negative control requires neither the new Core nor a readable copy.
        let stopped = run
            .broker
            .stop_original(ServiceStop {
                session_id: owner.id,
                binding: run.service.binding.clone(),
            })
            .unwrap();
        run.broker.shutdown();
        joined(&owner);
        assert!(result.is_err(), "{change}");
        assert_eq!(owner.writes.load(Ordering::SeqCst), 0, "{change}");
        assert_eq!(stopped.phase, "stopping");
        assert!(owner.process.lock().unwrap().child.is_some());
    }
}

#[test]
fn actual_positive_slice_holds_store_fence_and_stop_still_signals_independently() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let run = Running::new(&f, &owner);
    let service = Arc::clone(&f.resources.service);
    let (entered, ready) = mpsc::sync_channel(1);
    let (finished, observed) = mpsc::sync_channel(1);
    let mut handle = None;
    // The actual callback represents exactly one nonblocking write; the local
    // test pauses it only to observe the dispatch fence and negative control.
    let outcome = owner.write_input(b"\n", |_| {
        handle = Some(std::thread::spawn(move || {
            entered.send(()).unwrap();
            let result = service.begin_execution_lifecycle();
            finished.send(result.is_ok()).unwrap();
        }));
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(observed.recv_timeout(Duration::from_millis(50)).is_err());
        let stopped = run
            .broker
            .stop_original(ServiceStop {
                session_id: owner.id,
                binding: run.service.binding.clone(),
            })
            .unwrap();
        assert_eq!(stopped.phase, "stopping");
        assert!(owner.stop.load(Ordering::SeqCst));
        Ok(0)
    });
    assert!(outcome.is_ok());
    assert!(observed.recv_timeout(Duration::from_secs(3)).unwrap());
    handle.unwrap().join().unwrap();
    run.broker.shutdown();
    joined(&owner);
}

#[test]
fn stop_signals_original_while_start_map_activity_and_child_are_locked() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let run = Running::new(&f, &owner);
    let registry = run.broker.services.lock().unwrap();
    owner
        .fence(false, || {
            let process = owner.process.lock().unwrap();
            let stopped = run.broker.stop_original(ServiceStop {
                session_id: owner.id,
                binding: run.service.binding.clone(),
            })?;
            assert!(owner.stop.load(Ordering::SeqCst));
            assert_eq!(stopped.phase, "stopping");
            drop(process);
            Ok(())
        })
        .unwrap();
    drop(registry);
    run.broker.shutdown();
    joined(&owner);
}

#[test]
fn poisoned_negative_registry_preserves_exact_stop_and_shutdown_closes_late_registration() {
    let f = Fixture::new();
    let owner = f.owner("language").unwrap();
    let run = Running::new(&f, &owner);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = run.broker.controls.lock().unwrap();
        panic!("poison original negative registry");
    }));
    let mut foreign = run.service.binding.clone();
    foreign.project_id = Uuid::new_v4();
    assert!(run
        .broker
        .stop_original(ServiceStop {
            session_id: owner.id,
            binding: foreign
        })
        .is_err());
    assert!(!owner.stop.load(Ordering::SeqCst));
    assert_eq!(
        run.broker
            .stop_original(ServiceStop {
                session_id: owner.id,
                binding: run.service.binding.clone()
            })
            .unwrap()
            .phase,
        "stopping"
    );
    run.broker.shutdown();
    joined(&owner);
    let late = f.owner("tools").unwrap();
    assert!(run.broker.retain_control(&late).is_err());
    let clean = IdeServiceBroker::with_activity(&f.activity);
    clean.shutdown();
    assert!(
        clean.retain_control(&late).is_err(),
        "shutdown allowed late original registration"
    );
    assert!(!late.process.lock().unwrap().attempted);
}

#[test]
fn original_start_queued_after_preparation_refuses_core_deletion_and_stop_before_spawn() {
    for change in ["core", "deleting", "stop"] {
        let f = Fixture::new();
        let owner = f.owner("language").unwrap();
        let resolved = owner.backend.resolve(&f.scope).unwrap();
        owner.prepare_input(&resolved.binding).unwrap();
        let marker = std::fs::File::create(f.project.path().join("start-attempt")).unwrap();
        let fd = marker.as_raw_fd();
        let mut command = Command::new("/bin/true");
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let byte = [1u8];
                if libc::write(fd, byte.as_ptr().cast(), 1) != 1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        // Queue before the exact writer/Store gate after successful preparation.
        let writer = owner.writer.lock().unwrap();
        let launching = Arc::clone(&owner);
        let (entered, ready) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            entered.send(()).unwrap();
            launching.spawn_process(&mut command)
        });
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        match change {
            "core" => {
                f.resources.service.begin_execution_lifecycle().unwrap();
            }
            "stop" => owner.stop.store(true, Ordering::SeqCst),
            state => {
                let runtime = f.resources.runtime();
                let path = runtime
                    .lock()
                    .unwrap()
                    .application_directory
                    .join("state.db");
                let store = codeswitch_storage::Store::open(path, &[71; 32]).unwrap();
                store.commit_with_inventory(
                    &format!("project.lifecycle.v1.{}", f.scope.expected_project_id), 0, &Uuid::new_v4().to_string(),
                    &serde_json::json!({"schema_version":1,"project_id":f.scope.expected_project_id,"generation":1,"state":state}),
                    &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.scope.expected_project_id.to_string(), 0),
                ).unwrap();
            }
        }
        drop(writer);
        let result = thread.join().unwrap();
        assert!(result.is_err(), "{change}");
        assert_eq!(marker.metadata().unwrap().len(), 0, "{change}");
        let process = owner.process.lock().unwrap();
        assert!(!process.attempted && process.child.is_none(), "{change}");
    }
}
