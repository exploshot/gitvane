use crate::guarded_mutation_execution::execute_mutation;
use crate::guarded_mutation_execution::granted_fixture as fixture;
use shared_errors::Error;
use shared_types::{WorktreeLockRequest, WorktreeRemoveWithBranchRequest};
use std::sync::Arc;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{
    ReadOperation, ReadServices, execute_read, grant_read_worktree_states,
};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
#[tokio::test]
async fn gui_worktree_creation_uses_a_sibling_and_keeps_main_status_clean() {
    let (root, path, scope, scheduler) = fixture();
    let created = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::AddWorktree {
            name: "qa-wt".into(),
            worktree_path: "qa-wt".into(),
            branch_name: "qa-branch".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await
    .unwrap()
    .into_add_worktree()
    .unwrap();
    let expected = root.path().canonicalize().unwrap().join("qa-wt");
    assert_eq!(created.worktree.path, expected.to_str().unwrap());
    assert!(expected.join(".git").is_file());
    let repo = git2::Repository::open(&path).unwrap();
    assert!(!repo.index().unwrap().is_empty());
    let status = git_engine::get_repository_status(path.to_str().unwrap()).unwrap();
    assert!(status.entries.is_empty());

    let traversal = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::AddWorktree {
            name: "escape".into(),
            worktree_path: "../escape".into(),
            branch_name: "escape".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await;
    assert!(matches!(traversal, Err(Error::Worktree { .. })));
    assert!(!root.path().join("escape").exists());

    let inside = execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::AddWorktree {
            name: "inside".into(),
            worktree_path: path.join("inside").to_str().unwrap().into(),
            branch_name: "inside".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await;
    assert!(matches!(inside, Err(Error::Worktree { .. })));
    assert!(!path.join("inside").exists());
}

#[tokio::test]
async fn gui_worktree_creation_rejects_target_inside_external_linked_checkout() {
    let (root, path, scope, scheduler) = fixture();
    let linked = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::AddWorktree {
            name: "external-linked".into(),
            worktree_path: "external-linked".into(),
            branch_name: "external-linked".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await
    .unwrap()
    .into_add_worktree()
    .unwrap();
    let linked_path = std::path::PathBuf::from(&linked.worktree.path);
    assert_eq!(linked_path, root.path().canonicalize().unwrap().join("external-linked"));
    scope.admit(&linked_path).unwrap();
    let nested_path = linked_path.join("nested");
    let rejected = execute_mutation(
        scope,
        &scheduler,
        linked_path.clone(),
        MutationOperation::AddWorktree {
            name: "nested".into(),
            worktree_path: nested_path.to_str().unwrap().into(),
            branch_name: "nested".into(),
            placement: git_engine::WorktreePlacement::OutsideRepository,
        },
        None,
    )
    .await;
    assert!(matches!(rejected, Err(Error::Worktree { .. })));
    assert!(!nested_path.exists());
    let status = git_engine::get_repository_status(linked_path.to_str().unwrap()).unwrap();
    assert!(!git2::Repository::open(&linked_path).unwrap().index().unwrap().is_empty());
    assert!(status.entries.is_empty());
}

#[tokio::test]
async fn worktree_handlers_keep_lock_and_independent_grant_boundaries() {
    let (_root, path, scope, scheduler) = fixture();
    macro_rules! mutate {
        ($op:expr) => {
            execute_mutation(scope.clone(), &scheduler, path.clone(), $op, None).await
        };
    }
    macro_rules! read {
        ($op:expr) => {
            execute_read(
                scope.clone(),
                &scheduler,
                ReadServices::default(),
                path.clone(),
                $op,
                None,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .await
        };
    }
    let created = mutate!(MutationOperation::AddWorktree {
        name: "linked".into(),
        worktree_path: "linked".into(),
        branch_name: "topic".into(),
        placement: git_engine::WorktreePlacement::ContainedInRepository,
    })
    .unwrap()
    .into_add_worktree()
    .unwrap();
    assert_eq!(created.worktree.branch_name.as_deref(), Some("topic"));
    assert!(std::path::Path::new(&created.worktree.path).join(".git").is_file());
    scope.admit(std::path::Path::new(&created.worktree.path)).unwrap();
    let listed = read!(ReadOperation::Worktrees {}).unwrap().into_list_worktrees().unwrap();
    assert_eq!(listed.len(), 2);
    let state =
        read!(ReadOperation::WorktreeState { worktree_path: created.worktree.path.clone() })
            .unwrap()
            .into_get_worktree_state()
            .unwrap();
    assert!(!state.worktree.is_current);
    mutate!(MutationOperation::WorktreeLock {
        request: WorktreeLockRequest {
            worktree_path: created.worktree.path.clone(),
            locked: true,
            reason: Some("keep".into())
        }
    })
    .unwrap();
    let refused = mutate!(MutationOperation::RemoveWorktree {
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        worktree_path: created.worktree.path.clone(),
        force: 0
    });
    assert!(matches!(refused, Err(Error::WorktreeRemoveLocked { .. })));
    assert!(std::path::Path::new(&created.worktree.path).exists());
    mutate!(MutationOperation::WorktreeLock {
        request: WorktreeLockRequest {
            worktree_path: created.worktree.path.clone(),
            locked: false,
            reason: None
        }
    })
    .unwrap();
    mutate!(MutationOperation::RemoveWorktree {
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        worktree_path: created.worktree.path.clone(),
        force: 0
    })
    .unwrap();
    assert!(!std::path::Path::new(&created.worktree.path).exists());
    let second = mutate!(MutationOperation::AddWorktree {
        name: "second".into(),
        worktree_path: "second".into(),
        branch_name: "second".into(),
        placement: git_engine::WorktreePlacement::ContainedInRepository,
    })
    .unwrap()
    .into_add_worktree()
    .unwrap();
    mutate!(MutationOperation::RemoveWorktreeWithBranch {
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
        request: WorktreeRemoveWithBranchRequest {
            worktree_path: second.worktree.path.clone(),
            branch_name: "second".into()
        },
        force: 0
    })
    .unwrap();
    assert!(!std::path::Path::new(&second.worktree.path).exists());
    assert!(
        git2::Repository::open(&path)
            .unwrap()
            .find_branch("second", git2::BranchType::Local)
            .is_err()
    );
    let stale = mutate!(MutationOperation::AddWorktree {
        name: "stale".into(),
        worktree_path: "stale".into(),
        branch_name: "stale".into(),
        placement: git_engine::WorktreePlacement::ContainedInRepository,
    })
    .unwrap()
    .into_add_worktree()
    .unwrap();
    std::fs::remove_dir_all(&stale.worktree.path).unwrap();
    let pruned = mutate!(MutationOperation::PruneWorktrees { abandon_cleanup: None })
        .unwrap()
        .into_prune_worktrees()
        .unwrap();
    assert_eq!(pruned.pruned_registrations.len(), 1);
    assert_eq!(pruned.pruned_registrations[0].path, stale.worktree.path);
    assert!(pruned.unrecovered_staged_paths.is_empty());
}

#[test]
fn batch_worktree_grant_keeps_healthy_rows_when_one_checkout_disappears() {
    let (_root, main, scope, _scheduler) = fixture();
    let repository = git2::Repository::open(&main).unwrap();
    let parent = main.parent().unwrap();
    let missing = parent.join("batch-missing");
    let healthy = parent.join("batch-healthy");
    repository.worktree("batch-missing", &missing, None).unwrap();
    repository.worktree("batch-healthy", &healthy, None).unwrap();
    let paths = [missing.to_str().unwrap().to_owned(), healthy.to_str().unwrap().to_owned()];
    let mut states = git_engine::get_worktree_states_with_hook(
        main.to_str().unwrap(),
        &paths,
        |_| Ok(()),
        &git_engine::get_repository_status_with_checkpoint,
        &|| Ok(()),
    )
    .unwrap();
    let populated = states.iter().filter(|read| read.state.is_some()).count();
    assert_eq!(populated, paths.len());
    let common = git_engine::repository_identity(main.to_str().unwrap()).unwrap();
    std::fs::rename(missing.join(".git"), missing.join(".git-unavailable")).unwrap();

    grant_read_worktree_states(&scope, &main, &common, &mut states).unwrap();

    assert_eq!(states.len(), paths.len());
    let unavailable = states.iter().find(|read| read.path == paths[0]).unwrap();
    assert!(unavailable.state.is_none());
    assert!(unavailable.error.is_some());
    let available = states.iter().find(|read| read.path == paths[1]).unwrap();
    assert!(available.state.is_some());
    assert!(available.error.is_none());
    let identity = repository_identity_from_directory(&healthy).unwrap();
    assert!(scope.lookup(&identity).unwrap().is_some());
    assert!(scope.admit(&main).is_ok());
}

const LINKED_OUTSIDE_COUNT: usize = 3;

#[tokio::test]
async fn linked_worktrees_outside_the_repository_tree_admit_or_fail_by_typed_cause() {
    use std::os::unix::fs::PermissionsExt;
    let (root, path, scope, _scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let mut outcomes = Vec::new();
    for name in ["readable", "missing", "denied"] {
        let linked = root.path().join(format!("elsewhere-{name}"));
        repository.worktree(name, &linked, None).unwrap();
        outcomes.push((name, linked.canonicalize().unwrap()));
    }
    assert!(outcomes.len() >= LINKED_OUTSIDE_COUNT);
    for (name, linked) in &outcomes {
        match *name {
            "readable" => {
                assert!(scope.admit(linked).is_ok());
            }
            "missing" => {
                std::fs::remove_dir_all(linked).unwrap();
                let error = scope.admit(linked).err().unwrap();
                assert!(matches!(
                    error,
                    Error::RepositoryPathUnavailable { .. } | Error::RepositoryNotFound { .. }
                ));
            }
            _ => {
                std::fs::set_permissions(linked, std::fs::Permissions::from_mode(0o000)).unwrap();
                let readable = std::fs::read_dir(linked).is_ok();
                let outcome = scope.admit(linked);
                std::fs::set_permissions(linked, std::fs::Permissions::from_mode(0o755)).unwrap();
                if !readable {
                    assert!(matches!(
                        outcome.err().unwrap(),
                        Error::RepositoryPathUnavailable { .. }
                            | Error::PreviewSourceUnavailable {
                                reason:
                                    shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
                                ..
                            }
                    ));
                }
            }
        }
    }
}

const OPENED_LINKED_SIBLING_COUNT: usize = 4;

#[tokio::test]
async fn status_reads_of_every_registered_worktree_admit_when_the_opened_repository_is_linked() {
    let (root, path, _fixture_scope, scheduler) = fixture();
    let repository = git2::Repository::open(&path).unwrap();
    let opened = root.path().join("opened");
    repository.worktree("opened", &opened, None).unwrap();
    let opened = opened.canonicalize().unwrap();
    let mut targets = vec![path.canonicalize().unwrap()];
    for index in 0..OPENED_LINKED_SIBLING_COUNT {
        let name = format!("sibling-{index}");
        let sibling = root.path().join(&name);
        repository.worktree(&name, &sibling, None).unwrap();
        targets.push(sibling.canonicalize().unwrap());
    }
    assert!(targets.len() > OPENED_LINKED_SIBLING_COUNT);
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&opened).unwrap(),
            &opened,
            GrantSource::RestoredGrant,
        )
        .unwrap();
    let mut admitted = 0;
    for target in targets {
        execute_read(
            scope.clone(),
            &scheduler,
            ReadServices::default(),
            target,
            ReadOperation::Status {},
            None,
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )
        .await
        .unwrap();
        admitted += 1;
    }
    assert_eq!(admitted, OPENED_LINKED_SIBLING_COUNT + 1);
}
