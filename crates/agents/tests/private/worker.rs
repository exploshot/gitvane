use super::*;
use crate::{LeaseClock, LeaseResult, WorktreeAuthority};
use std::path::{Path, PathBuf};

#[tokio::test]
async fn supervisor_authority_panic_retains_job_and_lease_until_observed_join() {
    use std::sync::mpsc;
    struct PanickingAuthority {
        path: PathBuf,
        panic: AtomicBool,
        entered_panic: mpsc::Sender<()>,
    }
    impl WorktreeAuthority for PanickingAuthority {
        fn canonical_path(&self) -> &Path {
            &self.path
        }
        fn common_repository_path(&self) -> &Path {
            &self.path
        }
        fn validate(&self) -> LeaseResult<()> {
            if self.panic.load(Ordering::Acquire) {
                self.entered_panic.send(()).unwrap();
                panic!("controlled authority panic");
            }
            Ok(())
        }
        fn validate_directory(&self, directory: &std::fs::File) -> crate::LeaseResult<()> {
            if directory.metadata().map_err(|_| crate::LeaseError::AuthorityRefused)?.is_dir() {
                Ok(())
            } else {
                Err(crate::LeaseError::AuthorityRefused)
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let (entered_panic, panicking) = mpsc::channel();
    let authority = Arc::new(PanickingAuthority {
        path: root.path().canonicalize().unwrap(),
        panic: AtomicBool::new(false),
        entered_panic,
    });
    struct Clock;
    impl LeaseClock for Clock {
        fn now(&self) -> LeaseResult<Duration> {
            Ok(Duration::ZERO)
        }
    }
    let service = LeaseService::new(1, Arc::new(Clock)).unwrap();
    let session = service.open_session("owner").unwrap();
    let worktree = service.register_worktree(authority.clone()).unwrap();
    let lease =
        Arc::new(service.acquire(&session, &worktree, "task", Duration::from_secs(20)).unwrap());
    assert_eq!(service.snapshot().unwrap().len(), 1);
    let retained = Arc::downgrade(&lease);
    let id = lease.id();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let (sender, receiver) = oneshot::channel();
    let worker = OwnedWorker { id, cancel, completion: Mutex::new(Some(receiver)) };
    let (entered, started) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let (finished, completed) = mpsc::channel();
    let supervisor = thread::spawn(move || {
        let result = supervise(
            lease,
            &service,
            None,
            worker_cancel,
            WorkerTiming {
                ttl: Duration::from_secs(20),
                heartbeat_interval: Duration::from_millis(5),
            },
            ShutdownPolicy::ProcessDrain,
            move |context, guard| {
                thread::Builder::new().spawn(move || {
                    let _guard = guard;
                    drop(context);
                    entered.send(()).unwrap();
                    released.recv().unwrap();
                    finished.send(()).unwrap();
                    Ok(())
                })
            },
        );
        drop(session);
        let _observed = sender.send(result);
    });
    started.recv().unwrap();
    authority.panic.store(true, Ordering::Release);
    panicking.recv().unwrap();
    {
        let mut completion = worker.completion.lock().await;
        assert!(matches!(
            completion.as_mut().unwrap().try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
    }
    assert!(
        retained.upgrade().is_some(),
        "actual job dropped its context; guard must retain lease"
    );
    assert!(matches!(completed.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release.send(()).unwrap();
    completed.recv().unwrap();
    assert!(matches!(worker.wait().await, Err(WorkerError::JoinFailed)));
    assert!(supervisor.join().is_ok());
    assert!(retained.upgrade().is_none(), "lease must discharge after actual job join");
}
