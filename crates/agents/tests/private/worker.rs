use super::*;
use crate::{LeaseResult, SystemLeaseClock, WorktreeAuthority};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;

struct Authority(PathBuf);

#[test]
fn concurrent_stop_and_checkpoint_refusal_preserve_real_completion_failures() {
    let mut observed = 0;
    for (completion, clean) in [
        (Err(WorkerError::Cancelled), true),
        (Err(WorkerError::Lease(crate::LeaseError::Fenced)), true),
        (Err(WorkerError::Lease(crate::LeaseError::AuthorityRefused)), true),
        (
            Err(WorkerError::Operation(shared_errors::Error::Validation {
                reason: "drain failed".to_owned(),
            })),
            false,
        ),
        (Err(WorkerError::JoinFailed), false),
    ] {
        let root = tempfile::tempdir().unwrap();
        let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
        let owner = service.open_session("owner").unwrap();
        let worktree = service
            .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
            .unwrap();
        let lease =
            Arc::new(service.acquire(&owner, &worktree, "task", Duration::from_secs(20)).unwrap());
        assert_eq!(service.snapshot().unwrap().len(), 1);
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&cancel);
        let result = supervise(
            lease,
            &service,
            None,
            cancel,
            WorkerTiming {
                ttl: Duration::from_secs(20),
                heartbeat_interval: Duration::from_millis(5),
            },
            ShutdownPolicy::Bound,
            move |context, guard| {
                stopped.store(true, Ordering::Release);
                thread::Builder::new().spawn(move || {
                    let _guard = guard;
                    assert!(matches!(context.checkpoint(), Err(WorkerError::Cancelled)));
                    completion
                })
            },
        );
        if clean {
            assert!(matches!(result, Err(WorkerError::Cancelled)));
        } else {
            let Err(WorkerError::StoppingFailed { cause, completion }) = result else {
                panic!("real retained completion failure must remain visible");
            };
            assert!(matches!(*cause, WorkerError::Cancelled));
            assert!(matches!(*completion, WorkerError::Operation(_) | WorkerError::JoinFailed));
        }
        assert!(service.snapshot().unwrap().is_empty());
        observed += 1;
    }
    assert_eq!(observed, 5);
}

#[test]
fn early_supervisor_failure_preserves_worker_join_panic() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
    let owner = service.open_session("owner").unwrap();
    let worktree = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let lease =
        Arc::new(service.acquire(&owner, &worktree, "task", Duration::from_secs(20)).unwrap());
    let state = Arc::new(AtomicU8::new(JOB_RUNNING));
    let guard = JobGuard { lease: Arc::clone(&lease), state: Arc::clone(&state) };
    let retained = RetainedJob {
        worker: Some(thread::spawn(move || -> WorkerResult<()> {
            let _guard = guard;
            panic!("worker panic")
        })),
        cancel: Arc::new(AtomicBool::new(false)),
        lease,
        state,
    };
    let result =
        cleanup_retained(Err(WorkerError::Cancelled), Some(retained), ShutdownPolicy::Bound);
    assert!(matches!(
        result,
        Err(WorkerError::StoppingFailed { cause, completion })
            if matches!(*cause, WorkerError::Cancelled)
                && matches!(*completion, WorkerError::JoinFailed)
    ));
}

impl WorktreeAuthority for Authority {
    fn canonical_path(&self) -> &Path {
        &self.0
    }
    fn common_repository_path(&self) -> &Path {
        &self.0
    }
    fn validate(&self) -> LeaseResult<()> {
        Ok(())
    }
    fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
        if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
            Ok(())
        } else {
            Err(agents::LeaseError::AuthorityRefused)
        }
    }
}

#[test]
fn startup_cancellation_and_actual_factory_failure_release_without_starting_effects() {
    let mut outcomes = Vec::new();
    for cancelled in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
        let owner = service.open_session("owner").unwrap();
        let worktree = service
            .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
            .unwrap();
        let lease =
            Arc::new(service.acquire(&owner, &worktree, "task", Duration::from_secs(20)).unwrap());
        assert_eq!(service.snapshot().unwrap().len(), 1);
        let invoked = AtomicUsize::new(0);
        let result = supervise(
            lease,
            &service,
            None,
            Arc::new(AtomicBool::new(cancelled)),
            WorkerTiming {
                ttl: Duration::from_secs(20),
                heartbeat_interval: Duration::from_millis(5),
            },
            ShutdownPolicy::Bound,
            |_, _guard| {
                invoked.fetch_add(1, Ordering::SeqCst);
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected thread factory refusal",
                ))
            },
        );
        if cancelled {
            assert!(matches!(result, Err(WorkerError::Cancelled)));
            assert_eq!(invoked.load(Ordering::SeqCst), 0);
        } else {
            assert!(
                matches!(result, Err(WorkerError::Spawn(ref source)) if source.kind() == std::io::ErrorKind::PermissionDenied)
            );
            assert_eq!(invoked.load(Ordering::SeqCst), 1);
        }
        outcomes.push(service.snapshot().unwrap().is_empty());
    }
    assert_eq!(outcomes, vec![true, true]);
}

#[tokio::test]
async fn supervisor_authority_panic_retains_job_and_lease_until_observed_join() {
    use std::sync::mpsc;
    const WAIT: Duration = Duration::from_secs(5);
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
        fn validate_directory(&self, directory: &std::fs::File) -> agents::LeaseResult<()> {
            if directory.metadata().map_err(|_| agents::LeaseError::AuthorityRefused)?.is_dir() {
                Ok(())
            } else {
                Err(agents::LeaseError::AuthorityRefused)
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
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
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
            ShutdownPolicy::Bound,
            move |context, guard| {
                thread::Builder::new().spawn(move || {
                    let _guard = guard;
                    drop(context);
                    entered.send(()).unwrap();
                    released.recv_timeout(WAIT).unwrap();
                    finished.send(()).unwrap();
                    Ok(())
                })
            },
        );
        drop(session);
        let _observed = sender.send(result);
    });
    started.recv_timeout(WAIT).unwrap();
    authority.panic.store(true, Ordering::Release);
    panicking.recv_timeout(WAIT).unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(20), worker.wait()).await.is_err(),
        "supervisor panic must not publish terminal observation before job join"
    );
    assert!(
        retained.upgrade().is_some(),
        "actual job dropped its context; guard must retain lease"
    );
    assert!(matches!(completed.try_recv(), Err(mpsc::TryRecvError::Empty)));
    release.send(()).unwrap();
    completed.recv_timeout(WAIT).unwrap();
    assert!(matches!(
        tokio::time::timeout(WAIT, worker.wait()).await.unwrap(),
        Err(WorkerError::JoinFailed)
    ));
    assert!(supervisor.join().is_ok());
    assert!(retained.upgrade().is_none(), "lease must discharge after actual job join");
}
