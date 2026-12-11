use crate::guarded_mutation_execution::execute_mutation;
use shared_types::{
    DestructiveOperation, HistoryEdit, ResetMode, ResetRequest, RevertRequest, TagCreateRequest,
};
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
fn fixture() -> (tempfile::TempDir, std::path::PathBuf, Arc<RepositoryScope>, GitScheduler) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("repo");
    let repo = git2::Repository::init(&path).unwrap();
    std::fs::write(path.join("file.txt"), "original\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let oid = index.write_tree().unwrap();
    let tree = repo.find_tree(oid).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    (root, path, scope, GitScheduler::new(Default::default()).unwrap())
}

#[tokio::test]
async fn gui_revert_conflict_restores_clean_checkout() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    drop(config);
    let mut previous = repo.head().unwrap().peel_to_commit().unwrap().id();
    let mut reverted = previous;
    for (content, message) in [("second\n", "second"), ("third\n", "third")] {
        std::fs::write(path.join("file.txt"), content).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("file.txt")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repo.find_commit(previous).unwrap();
        let signature = repo.signature().unwrap();
        previous =
            repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &[&parent]).unwrap();
        if message == "second" {
            reverted = previous;
        }
    }

    let result = execute_mutation(
        scope,
        &scheduler,
        path.clone(),
        MutationOperation::RevertCommit {
            request: RevertRequest {
                commit_oid: reverted.to_string(),
                mainline_parent_index: Some(1),
            },
        },
        None,
    )
    .await;

    assert!(matches!(result, Err(shared_errors::Error::RevertConflict { .. })));
    assert_eq!(repo.state(), git2::RepositoryState::Clean);
    assert_eq!(repo.head().unwrap().target(), Some(previous));
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.has_conflicts());
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "third\n");
}

#[tokio::test]
async fn tag_history_and_preview_keep_engine_validation_and_effects() {
    let (_root, path, scope, scheduler) = fixture();
    let repo = git2::Repository::open(&path).unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("user.name", "Fixture").unwrap();
    config.set_str("user.email", "fixture@example.test").unwrap();
    let initial = repo.head().unwrap().peel_to_commit().unwrap().id().to_string();
    std::fs::write(path.join("file.txt"), "second\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let parent = repo.head().unwrap().peel_to_commit().unwrap();
    let signature = repo.signature().unwrap();
    let second = repo
        .commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent])
        .unwrap()
        .to_string();
    let identity = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::CommitIdentity {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_get_commit_identity()
    .unwrap();
    assert!(identity.is_some());
    let preview = execute_read(
        scope.clone(),
        &scheduler,
        ReadServices::default(),
        path.clone(),
        ReadOperation::DestructivePreview {
            operation: DestructiveOperation::ResetHard {
                branch_name: "main".into(),
                target_oid: initial.clone(),
            },
        },
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .await
    .unwrap()
    .into_preview_destructive_operation()
    .unwrap();
    assert_eq!(preview.discarded_commits.len(), 1);
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id().to_string(), second);
    let tag = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::CreateTag {
            request: TagCreateRequest {
                tag_name: "v1".into(),
                target_oid: second.clone(),
                annotation: None,
                sign: false,
            },
        },
        None,
    )
    .await
    .unwrap()
    .into_create_tag()
    .unwrap();
    assert_eq!(tag.target_oid, second);
    assert_eq!(
        repo.find_reference("refs/tags/v1").unwrap().peel_to_commit().unwrap().id().to_string(),
        second
    );
    execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::HistoryEdit {
            edit: HistoryEdit::Reword { commit_oid: second.clone(), message: "reworded".into() },
        },
        None,
    )
    .await
    .unwrap()
    .into_apply_history_edit()
    .unwrap();
    let rewritten = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(rewritten.summary().unwrap(), Some("reworded"));
    let refused = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::RevertCommit {
            request: RevertRequest {
                commit_oid: rewritten.id().to_string(),
                mainline_parent_index: Some(0),
            },
        },
        None,
    )
    .await;
    assert!(matches!(
        refused,
        Err(shared_errors::Error::RevertMainlineInvalid { mainline_parent_index: 0, .. })
    ));
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id(), rewritten.id());
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "second\n");
    execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::RevertCommit {
            request: RevertRequest {
                commit_oid: rewritten.id().to_string(),
                mainline_parent_index: Some(1),
            },
        },
        None,
    )
    .await
    .unwrap()
    .into_revert_commit()
    .unwrap();
    assert_eq!(std::fs::read_to_string(path.join("file.txt")).unwrap(), "original\n");
    let before = repo.head().unwrap().peel_to_commit().unwrap().id();
    let refused = execute_mutation(
        scope.clone(),
        &scheduler,
        path.clone(),
        MutationOperation::ResetBranch {
            request: ResetRequest {
                branch_name: "not-current".into(),
                target_oid: initial.clone(),
                target_expression: None,
                mode: ResetMode::Hard,
                expected_oid: None,
            },
        },
        None,
    )
    .await;
    assert!(matches!(refused, Err(shared_errors::Error::ResetRefused { .. })));
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id(), before);
    let reset = execute_mutation(
        scope,
        &scheduler,
        path,
        MutationOperation::ResetBranch {
            request: ResetRequest {
                branch_name: "main".into(),
                target_oid: initial.clone(),
                target_expression: None,
                mode: ResetMode::Hard,
                expected_oid: None,
            },
        },
        None,
    )
    .await
    .unwrap()
    .into_reset_branch()
    .unwrap();
    assert_eq!(reset.commit_oid, initial);
    assert_eq!(repo.head().unwrap().peel_to_commit().unwrap().id().to_string(), initial);
}
