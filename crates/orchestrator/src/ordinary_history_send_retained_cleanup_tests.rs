//! Genuine encrypted Store/native writer/run/Fresh plus one disposable process.
//! The existing parent fixture's synthetic qualifier does not qualify a provider.
use super::*;

#[test]
fn successful_negative_cleanup_keeps_original_after_account_or_core_revocation() {
    for revoke in 0..3 {
        let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
        f.ready();
        let startup = f.owner.startup.as_ref().unwrap();
        let identity = startup.process.as_ref().unwrap().identity();
        let pid = startup.process.as_ref().unwrap().process_id();
        let revision = f.owner.journal_revision;
        match revoke {
            0 => {}
            1 => f.disconnect(),
            2 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            _ => unreachable!(),
        }
        f.owner.control.request_stop();
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        let startup = f.owner.startup.as_ref().unwrap();
        let original = startup.process.as_ref().unwrap();
        assert!(identity.same_original(&original.identity()));
        assert_eq!(original.process_id(), pid);
        assert!(startup.shutdown_attempted);
        let outcome = startup.shutdown.as_ref().unwrap().as_ref().unwrap();
        assert!(outcome.cancelled && !outcome.timed_out);
        let original_result = std::ptr::from_ref(outcome);
        let chunks = startup.shutdown_chunks.len();
        // Lost outer ACK can only observe that retained result. In particular a
        // second call cannot signal an already-reaped numeric group or redrain.
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        let startup = f.owner.startup.as_ref().unwrap();
        assert_eq!(
            std::ptr::from_ref(startup.shutdown.as_ref().unwrap().as_ref().unwrap()),
            original_result
        );
        assert_eq!(startup.shutdown_chunks.len(), chunks);
        assert_eq!(f.owner.journal_revision, revision);
        assert!(identity.same_original(&startup.process.as_ref().unwrap().identity()));
        assert!(f.owner.fresh.is_some() && f.owner.writer.is_some() && f.owner.run.is_some());
        assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
        if revoke != 2 {
            f.assert_held();
        }
    }
}

#[test]
fn actual_external_reaping_error_stays_inside_same_send_and_duplicate_stop_is_one_shot() {
    let mut f = Fixture::new(ChargeExposure::SubscriptionOnly, "none");
    assert_eq!(f.advance().unwrap(), OrdinaryStartupProgress::Metadata);
    let process = f.owner.startup.as_ref().unwrap().process.as_ref().unwrap();
    let identity = process.identity();
    // Test-only fault: the ID is read from this actual, still-retained original
    // solely to simulate a foreign reaper. It never creates execution authority.
    let pid = process.process_id() as i32;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let mut status = 0;
        let result = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if result == pid {
            break;
        }
        if result == -1 {
            assert_eq!(
                std::io::Error::last_os_error().kind(),
                std::io::ErrorKind::Interrupted
            );
        } else {
            assert_eq!(result, 0);
        }
        assert!(Instant::now() < end, "fixture original did not exit");
        thread::yield_now();
    }
    f.disconnect();
    f.service.begin_execution_lifecycle().unwrap();
    f.owner.control.request_stop();
    let revision = f.owner.journal_revision;
    for _ in 0..2 {
        f.service
            .stop_ordinary_history_startup(&mut f.owner)
            .unwrap();
        let startup = f.owner.startup.as_ref().unwrap();
        assert!(startup.shutdown_attempted);
        assert_eq!(startup.progress, OrdinaryStartupProgress::RecoveryRequired);
        let original = startup.process.as_ref().unwrap();
        assert!(identity.same_original(&original.identity()));
        assert_eq!(original.process_id() as i32, pid);
        assert_eq!(
            startup
                .shutdown
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(startup.shutdown_chunks.is_empty());
        assert_eq!(f.owner.journal_revision, revision);
        assert!(f.owner.fresh.is_some() && f.owner.writer.is_some() && f.owner.run.is_some());
    }
    assert!(f.advance().is_err() && f.admit().is_err() && f.write().is_err());
    assert!(AdmissionService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .attempts
        .is_empty());
}
