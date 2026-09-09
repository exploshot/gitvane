#![cfg(unix)]
use agents::{LeaseError, LeaseService, SystemLeaseClock};
use shared_errors::Error;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    execute_guarded_mutation, MutationAdmission, MutationOperation,
};
use workspace_runtime::repository_scope::{
    repository_identity_from_directory, GrantSource, RepositoryScope,
};

#[tokio::test]
async fn leased_worktree_delete_waits_for_broken_worker_and_effect_permit_to_drain() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("file.txt"), "fixture\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let path = root.path().canonicalize().unwrap();
    let target = path.join("agent-worktree");
    git_engine::add_worktree(path.to_str().unwrap(), "agent", "agent-worktree", "agent").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    for enrolled in [&path, &target] {
        scope
            .grant_repository_identity(
                repository_identity_from_directory(enrolled).unwrap(),
                enrolled,
                GrantSource::UserDialog,
            )
            .unwrap();
    }
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock::default())).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
    let worktree = gate.register(Arc::new(scope.admit(&target).unwrap())).unwrap();
    let owner = leases.open_session("worker").unwrap();
    let worker = leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let scheduler = GitScheduler::default();
    for broken in [false, true] {
        if broken {
            leases.break_lease(worker.id()).unwrap();
        }
        let error = execute_guarded_mutation(
            scope.clone(),
            &scheduler,
            path.clone(),
            MutationOperation::RemoveWorktree { worktree_path: target.to_str().unwrap().into() },
            None,
            gate.clone(),
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, Error::WorktreeOccupiedByAgent { owner, task_id, .. } if owner == "worker" && task_id == "task")
        );
        assert!(target.join("file.txt").is_file());
    }
    drop(worker);
    assert!(gate.acquire(Arc::new(scope.admit(&path).unwrap())).is_err());
    drop(permit);
    execute_guarded_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::RemoveWorktree { worktree_path: target.to_str().unwrap().into() },
        None,
        gate.clone(),
    )
    .await
    .unwrap();
    assert!(!target.exists());
    let main = gate.register(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    assert!(matches!(
        leases.acquire(&owner, &main, "blocked", Duration::from_secs(60)),
        Err(LeaseError::Occupied)
    ));
    drop(guard);
    let live = leases.acquire(&owner, &main, "allowed", Duration::from_secs(60)).unwrap();
    assert!(live.checkpoint().is_ok());
}

#[tokio::test]
async fn pinned_scope_and_grant_generation_refuse_before_staging_and_after_revocation() {
    use workspace_runtime::mutations::execute_admitted_guarded_mutation;
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("file.txt"), "unchanged fixture\n").unwrap();
    let path = root.path().canonicalize().unwrap();
    let identity = repository_identity_from_directory(&path).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let foreign = RepositoryScope::default();
    for authority in [scope.as_ref(), &foreign] {
        authority
            .grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog)
            .unwrap();
        assert_eq!(
            authority.granted_repository_identities().unwrap(),
            vec![identity.as_str().to_owned()]
        );
    }
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock::default())).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
    assert!(matches!(
        gate.register(Arc::new(foreign.admit(&path).unwrap())),
        Err(Error::RepositoryNotInSession { .. })
    ));
    let admission = Arc::new(scope.admit(&path).unwrap());
    let guard = gate.acquire(admission.clone()).unwrap();
    guard.checkpoint().unwrap();
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    assert!(matches!(guard.checkpoint(), Err(Error::RepositoryNotInSession { path: None })));
    let scheduler = GitScheduler::default();
    let mut refused = Vec::new();
    for regranted in [false, true] {
        if regranted {
            scope
                .grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog)
                .unwrap();
        }
        let result = execute_admitted_guarded_mutation(
            scope.clone(),
            &scheduler,
            admission.clone(),
            MutationOperation::StageFile { path: "file.txt".into() },
            None,
            gate.clone(),
            || Ok(()),
        )
        .await;
        refused.push(result.unwrap_err());
        let mut index = repo.index().unwrap();
        index.read(true).unwrap();
        assert_eq!(index.len(), 0);
        assert_eq!(std::fs::read(path.join("file.txt")).unwrap(), b"unchanged fixture\n");
    }
    assert_eq!(refused.len(), 2);
    assert!(refused.into_iter().all(|error| matches!(error, Error::RepositoryNotInSession { .. })));
    drop(guard);
    let worktree = gate.register(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let owner = leases.open_session("worker").unwrap();
    let worker = leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    worker.checkpoint().unwrap();
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    assert!(matches!(worker.checkpoint(), Err(LeaseError::AuthorityRefused)));
    drop(worker);
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    execute_admitted_guarded_mutation(
        scope.clone(),
        &scheduler,
        Arc::new(scope.admit(&path).unwrap()),
        MutationOperation::StageFile { path: "file.txt".into() },
        None,
        gate,
        || Ok(()),
    )
    .await
    .unwrap();
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.len(), 1);
    assert_eq!(index.get(0).unwrap().path, b"file.txt");
}
