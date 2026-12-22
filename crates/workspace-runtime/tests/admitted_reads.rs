#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use shared_errors::Error;
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadAuthority, ReadOperation, ReadServices, execute_admitted_read};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

async fn replaced_git_file_is_refused(checkout: &Path) {
    let root = tempfile::tempdir().unwrap();
    let unrelated = root.path().join("unrelated");
    let unrelated_repository = git2::Repository::init(&unrelated).unwrap();
    let mut config = unrelated_repository.config().unwrap();
    config.set_str("core.worktree", checkout.to_str().unwrap()).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(checkout).unwrap(),
            checkout,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(checkout).unwrap());
    let swapped = Arc::new(AtomicBool::new(false));
    let changed = Arc::clone(&swapped);
    let git_file = checkout.join(".git");
    let target = unrelated.join(".git");
    let expected_common = target.clone();
    let result = execute_admitted_read(
        ReadAuthority::new(scope, admission, HistoryOwner::in_process()),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        move || {
            if !changed.swap(true, Ordering::SeqCst) {
                std::fs::write(&git_file, format!("gitdir: {}\n", target.display())).unwrap();
                assert!(
                    git_engine::get_repository_status(git_file.parent().unwrap().to_str().unwrap())
                        .is_ok()
                );
            }
            Ok(())
        },
    )
    .await;
    assert!(swapped.load(Ordering::SeqCst));
    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "common directory", path })
            if path == expected_common
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn main_checkout_git_directory_replaced_at_same_path_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let checkout = root.path().join("checkout");
    git2::Repository::init(&checkout).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&checkout).unwrap(),
            &checkout,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&checkout).unwrap());
    let gitdir = checkout.join(".git");
    let admitted = std::fs::metadata(&gitdir).unwrap();
    let swapped = Arc::new(AtomicBool::new(false));
    let changed = Arc::clone(&swapped);
    let checkpoint_gitdir = gitdir.clone();
    let checkpoint_root = root.path().to_path_buf();
    let result = execute_admitted_read(
        ReadAuthority::new(scope.clone(), admission.clone(), HistoryOwner::in_process()),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        move || {
            if !changed.swap(true, Ordering::SeqCst) {
                std::fs::rename(&checkpoint_gitdir, checkpoint_root.join("old.git")).unwrap();
                let replacement = checkpoint_root.join("replacement");
                git2::Repository::init(&replacement).unwrap();
                std::fs::rename(replacement.join(".git"), &checkpoint_gitdir).unwrap();
            }
            Ok(())
        },
    )
    .await;
    let replacement = std::fs::metadata(&gitdir).unwrap();
    assert!(swapped.load(Ordering::SeqCst));
    assert_ne!((admitted.dev(), admitted.ino()), (replacement.dev(), replacement.ino()));
    assert_eq!(admission.gitdir(), gitdir.canonicalize().unwrap());
    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "common directory", path })
            if path == gitdir
    ));
    assert!(matches!(
        scope.validate_repository_admission(&admission),
        Err(Error::RepositoryPathUnavailable { .. })
    ));
    let checkout = checkout.to_str().unwrap();
    let direct =
        git_engine::with_repository_binding(admission.canonical(), admission.metadata(), || {
            git_engine::get_repository_status(checkout)
        });
    assert!(matches!(
        direct,
        Err(Error::RepositoryMetadataChanged { role: "common directory", path })
            if path == gitdir
    ));
}

#[tokio::test]
async fn linked_worktree_git_file_replaced_after_validation_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    let linked = root.path().join("linked");
    let repository = git2::Repository::init(&main).unwrap();
    let tree_id = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repository.worktree("linked", &linked, None).unwrap();
    replaced_git_file_is_refused(&linked).await;
}

#[tokio::test]
async fn linked_worktree_git_file_replaced_with_same_common_directory_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let main = root.path().join("main");
    let first = root.path().join("first");
    let second = root.path().join("second");
    let repository = git2::Repository::init(&main).unwrap();
    let tree_id = repository.treebuilder(None).unwrap().write().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repository.worktree("first", &first, None).unwrap();
    repository.worktree("second", &second, None).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&first).unwrap(),
            &first,
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&first).unwrap());
    let second_gitdir = git2::Repository::open(&second).unwrap().path().to_path_buf();
    assert_eq!(admission.common(), git2::Repository::open(&second).unwrap().commondir());
    let swapped = Arc::new(AtomicBool::new(false));
    let changed = Arc::clone(&swapped);
    let git_file = first.join(".git");
    std::fs::write(second_gitdir.join("gitdir"), format!("{}\n", git_file.display())).unwrap();
    let swapped_gitdir = second_gitdir.clone();
    let result = execute_admitted_read(
        ReadAuthority::new(scope, admission, HistoryOwner::in_process()),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        move || {
            if !changed.swap(true, Ordering::SeqCst) {
                std::fs::write(&git_file, format!("gitdir: {}\n", swapped_gitdir.display()))
                    .unwrap();
                assert!(
                    git_engine::get_repository_status(git_file.parent().unwrap().to_str().unwrap())
                        .is_ok()
                );
            }
            Ok(())
        },
    )
    .await;
    assert!(swapped.load(Ordering::SeqCst));
    assert!(matches!(
        result,
        Err(Error::RepositoryMetadataChanged { role: "Git directory", path })
            if path == second_gitdir
    ));
}

#[tokio::test]
async fn admission_from_another_runtime_cannot_authorize_a_read() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let first = Arc::new(RepositoryScope::default());
    let second = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(root.path()).unwrap();
    for scope in [&first, &second] {
        scope
            .grant_repository_identity(identity.clone(), root.path(), GrantSource::UserDialog)
            .unwrap();
    }
    let admission = Arc::new(first.admit(root.path()).unwrap());
    let result = execute_admitted_read(
        ReadAuthority::new(second, admission, HistoryOwner::in_process()),
        &GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        || Ok(()),
    )
    .await;
    assert!(matches!(result, Err(Error::RepositoryNotInSession { .. })));
}
