use super::*;

struct Authority(PathBuf);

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
fn reservation_cleanup_classifies_fencing_and_returns_state_errors() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
    let owner = service.open_session("owner").unwrap();
    let worktree = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let lease = service.acquire(&owner, &worktree, "task", Duration::from_secs(20)).unwrap();
    let reservation = Arc::clone(&lease.reservation);
    assert_eq!(service.snapshot().unwrap().len(), 1);
    assert!(matches!(reservation.cleanup(), Ok(ReservationCleanup::Released)));

    let successor =
        service.acquire(&owner, &worktree, "successor", Duration::from_secs(20)).unwrap();
    assert!(matches!(reservation.cleanup(), Ok(ReservationCleanup::Fenced)));
    let snapshot = service.snapshot().unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].lease_id, successor.id());

    let state = Arc::clone(&reservation.core);
    let _poisoned = std::thread::spawn(move || {
        let _state = state.state.lock().unwrap();
        panic!("poison lease state");
    })
    .join();
    assert!(matches!(reservation.cleanup(), Err(LeaseError::StateUnavailable)));
    drop(reservation);
    drop(lease);
    drop(successor);
}

#[test]
fn worker_drop_does_not_recover_poisoned_lease_state() {
    let root = tempfile::tempdir().unwrap();
    let service = LeaseService::new(1, Arc::new(SystemLeaseClock::default())).unwrap();
    let owner = service.open_session("owner").unwrap();
    let worktree = service
        .register_worktree(Arc::new(Authority(root.path().canonicalize().unwrap())))
        .unwrap();
    let lease = service.acquire(&owner, &worktree, "task", Duration::from_secs(20)).unwrap();
    let core = Arc::clone(&lease.reservation.core);
    let poison_core = Arc::clone(&core);
    let _poisoned = std::thread::spawn(move || {
        let _state = poison_core.state.lock().unwrap();
        panic!("poison lease state");
    })
    .join();

    drop(lease);

    let state = core.state.lock().err().map(std::sync::PoisonError::into_inner);
    assert!(state.is_some());
    assert_eq!(
        state.and_then(|state| state.entries.get(&worktree.path).map(|entry| entry.status)),
        Some(LeaseStatus::Active)
    );
}
