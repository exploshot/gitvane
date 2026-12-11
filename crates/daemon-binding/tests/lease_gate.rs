#![cfg(unix)]
use agents::{LeaseError, LeaseService, SystemLeaseClock};
use shared_errors::Error;
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    MutationAdmission, MutationOperation, execute_guarded_mutation,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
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
    git_engine::add_worktree(
        path.to_str().unwrap(),
        "agent",
        "agent-worktree",
        "agent",
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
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
    let leases = Arc::new(LeaseService::new(2, Arc::new(SystemLeaseClock)).unwrap());
    let gate = Arc::new(LeaseMutationAdmission::new(scope.clone(), leases.clone()));
    let worktree = gate.admit_worktree(Arc::new(scope.admit(&target).unwrap())).unwrap();
    let owner = leases.open_session("worker").unwrap();
    let worker = leases.acquire(&owner, &worktree, "task", Duration::from_secs(60)).unwrap();
    let permit = worker.begin_mutation().unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    for broken in [false, true] {
        if broken {
            leases.break_lease(worker.id()).unwrap();
        }
        let error = execute_guarded_mutation(
            scope.clone(),
            &scheduler,
            path.clone(),
            MutationOperation::RemoveWorktree {
                worktree_path: target.to_str().unwrap().into(),
                force: 0,
            },
            None,
            gate.clone(),
            workspace_runtime::mutations::GuardedMutationSettings {
                environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
            },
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
        MutationOperation::RemoveWorktree {
            worktree_path: target.to_str().unwrap().into(),
            force: 0,
        },
        None,
        gate.clone(),
        workspace_runtime::mutations::GuardedMutationSettings {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            data_dir: workspace_runtime::app_data::app_data_dir().unwrap(),
        },
    )
    .await
    .unwrap();
    assert!(!target.exists());
    let main = gate.admit_worktree(Arc::new(scope.admit(&path).unwrap())).unwrap();
    let guard = gate.acquire(Arc::new(scope.admit(&path).unwrap())).unwrap();
    assert!(matches!(
        leases.acquire(&owner, &main, "blocked", Duration::from_secs(60)),
        Err(LeaseError::Occupied)
    ));
    drop(guard);
    let live = leases.acquire(&owner, &main, "allowed", Duration::from_secs(60)).unwrap();
    assert!(live.checkpoint().is_ok());
}
