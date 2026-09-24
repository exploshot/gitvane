use std::sync::Arc;

use shared_errors::Error;
use workspace_runtime::history_index::HistoryOwner;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{execute_admitted_read, ReadAuthority, ReadOperation, ReadServices};
use workspace_runtime::repository_scope::{
    repository_identity_from_directory, GrantSource, RepositoryScope,
};

#[tokio::test]
async fn a_remote_grant_keeps_its_original_admission_after_regrant() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(root.path()).unwrap();
    scope
        .grant_repository_identity(identity.clone(), root.path(), GrantSource::UserDialog)
        .unwrap();
    let original = Arc::new(scope.admit(root.path()).unwrap());
    let scheduler = GitScheduler::default();
    let result = execute_admitted_read(
        ReadAuthority::new(scope.clone(), original.clone(), HistoryOwner::in_process()),
        &scheduler,
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        || Ok(()),
    )
    .await
    .unwrap();
    assert!(result.matches(&ReadOperation::Status {}));
    assert!(scope.remove_repository_grant(identity.as_str()).unwrap());
    scope.grant_repository_identity(identity, root.path(), GrantSource::UserDialog).unwrap();
    let refused = execute_admitted_read(
        ReadAuthority::new(scope.clone(), original, HistoryOwner::in_process()),
        &scheduler,
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        || Ok(()),
    )
    .await;
    assert!(matches!(refused, Err(Error::RepositoryNotInSession { .. })));
    let fresh = Arc::new(scope.admit(root.path()).unwrap());
    assert!(execute_admitted_read(
        ReadAuthority::new(scope, fresh, HistoryOwner::in_process()),
        &scheduler,
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        || Ok(())
    )
    .await
    .is_ok());
}

#[tokio::test]
async fn session_checkpoint_refuses_before_reading_a_file() {
    let root = tempfile::tempdir().unwrap();
    git2::Repository::init(root.path()).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(root.path()).unwrap(),
            root.path(),
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(root.path()).unwrap());
    let scheduler = GitScheduler::default();
    let result = execute_admitted_read(
        ReadAuthority::new(scope, admission, HistoryOwner::in_process()),
        &scheduler,
        ReadServices::default(),
        ReadOperation::WorkingFile { path: "absent.txt".into() },
        None,
        || Err(Error::RepositoryNotInSession { path: None }),
    )
    .await;
    assert!(matches!(result, Err(Error::RepositoryNotInSession { .. })));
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
        &GitScheduler::default(),
        ReadServices::default(),
        ReadOperation::Status {},
        None,
        || Ok(()),
    )
    .await;
    assert!(matches!(result, Err(Error::RepositoryNotInSession { .. })));
}

#[tokio::test]
async fn graph_session_checkpoint_refuses_inside_capture_before_page_publication() {
    use shared_types::GraphPageRequest;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("refs/heads/main"), &signature, &signature, "nonempty graph", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(root.path()).unwrap(),
            root.path(),
            GrantSource::UserDialog,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(root.path()).unwrap());
    let pages = Arc::new(Mutex::new(
        git_engine::GraphPageStore::new(git_engine::GraphPageLimits::default()).unwrap(),
    ));
    let services =
        ReadServices { graph_cache: None, graph_pages: Some(pages.clone()), history_index: None };
    let scheduler = GitScheduler::default();
    let operation = ReadOperation::GraphPage {
        request: GraphPageRequest { pinned_sha: None, seed_filter: None, cursor: None, limit: 10 },
    };
    let baseline = execute_admitted_read(
        ReadAuthority::new(scope.clone(), admission.clone(), HistoryOwner::in_process()),
        &scheduler,
        services.clone(),
        operation.clone(),
        None,
        || Ok(()),
    )
    .await
    .unwrap()
    .into_graph_page()
    .unwrap();
    assert_eq!(baseline.nodes.len(), 1, "the capture fixture must contain a real commit");
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    // Refusal must occur during capture, before the worker can acquire the publication lock.
    let (locked, acquired) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let publication = std::thread::spawn(move || {
        let _guard = pages.lock().unwrap();
        locked.send(()).unwrap();
        wait.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    });
    acquired.await.unwrap();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        execute_admitted_read(
            ReadAuthority::new(scope, admission, HistoryOwner::in_process()),
            &scheduler,
            services,
            operation,
            None,
            move || {
                if observed.fetch_add(1, Ordering::SeqCst) == 0 {
                    Ok(())
                } else {
                    Err(Error::RepositoryNotInSession { path: None })
                }
            },
        ),
    )
    .await;
    release.send(()).unwrap();
    publication.join().unwrap();
    assert!(matches!(result.unwrap(), Err(Error::RepositoryNotInSession { .. })));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
