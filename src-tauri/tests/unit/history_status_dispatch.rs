use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

const REPO_KEY: &str = "indexed-dispatch-fixture";
const SNAPSHOT: &str = "indexed-dispatch-snapshot";

fn fixture() -> (tempfile::TempDir, String, String, Arc<store::StoreHandle>) {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(&path)
        .args(["init", "-b", "main"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let identity = repository_identity_from_directory(&path).unwrap();
    let identity_text = identity.as_str().to_owned();
    grant_repository_to_scope(identity, &path, GrantSource::UserDialog).unwrap();
    let db = Arc::new(store::open_in_memory().unwrap());
    store::begin_commit_index(&db, REPO_KEY, SNAPSHOT).unwrap();
    let author = shared_types::Signature {
        name: "Indexed fixture".into(),
        email: "indexed@example.test".into(),
        timestamp: 1,
        offset_minutes: 0,
    };
    let node = shared_types::CommitNode {
        sha: "0000000000000000000000000000000000000001".into(),
        parents: vec![],
        author: author.clone(),
        committer: author,
        summary: "retained indexed row".into(),
        body: Some("populated admission fixture".into()),
    };
    let layout = git_engine::layout_commits(std::slice::from_ref(&node), None);
    store::append_indexed_commits(
        &db,
        REPO_KEY,
        SNAPSHOT,
        0,
        std::slice::from_ref(&node),
        &layout,
        &[],
    )
    .unwrap();
    let complete = store::finish_commit_index(&db, REPO_KEY, SNAPSHOT).unwrap();
    assert_eq!(complete.indexed_count, 1);
    assert!(complete.is_complete);
    (root, path.to_str().unwrap().to_owned(), identity_text, db)
}

async fn admission(scheduler: &GitScheduler, path: String) -> HistoryAdmission {
    HistoryAdmission(Arc::new(identity_on(scheduler, path, GitOperationKind::Read).await.unwrap()))
}

fn populated_status(
    db: &store::StoreHandle,
) -> shared_errors::Result<shared_types::HistoryIndexStatus> {
    let status = store::get_commit_index_status(db, REPO_KEY)?.expect("populated index metadata");
    let range = store::get_commit_range(db, REPO_KEY, SNAPSHOT, 0, 1)?;
    assert_eq!(range.nodes.len(), 1);
    assert_eq!(range.nodes[0].summary, "retained indexed row");
    Ok(shared_types::HistoryIndexStatus {
        refs: Vec::new(),
        snapshot: status.snapshot,
        indexed_count: status.indexed_count,
        is_complete: status.is_complete,
        total_count: Some(status.indexed_count),
    })
}

#[tokio::test]
async fn history_status_reuses_admission_and_returns_populated_metadata() {
    let (_root, path, identity, db) = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let admitted = admission(&scheduler, path.clone()).await;
    let expected_path = admitted.runtime_admission().unwrap().repository_key().to_path_buf();
    let result = admitted_history_status_on(&scheduler, admitted, move |owned| {
        assert_eq!(owned.runtime_admission().unwrap().repository_key(), expected_path);
        owned.checkpoint()?;
        populated_status(&db)
    })
    .await;
    remove_repository_grant(&identity).unwrap();
    let result = result.unwrap();
    assert_eq!(result.snapshot, SNAPSHOT);
    assert_eq!(result.indexed_count, 1);
    assert_eq!(result.total_count, Some(1));
    assert!(result.is_complete);
}

#[tokio::test]
async fn history_status_refuses_replaced_grant_before_running_operation() {
    let (_root, path, identity, db) = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let admitted = admission(&scheduler, path.clone()).await;
    assert!(remove_repository_grant(&identity).unwrap());
    let directory = Path::new(&path);
    let replacement = repository_identity_from_directory(directory).unwrap();
    grant_repository_to_scope(replacement, directory, GrantSource::UserDialog).unwrap();
    let called = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&called);
    let result = admitted_history_status_on(&scheduler, admitted, move |_| {
        observed.store(true, Ordering::SeqCst);
        populated_status(&db)
    })
    .await;
    remove_repository_grant(&identity).unwrap();
    assert_eq!(result.unwrap_err().code, crate::error::IpcErrorCode::RepositoryNotInSession);
    assert!(!called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn history_status_refuses_success_after_grant_is_revoked_during_operation() {
    let (_root, path, identity, db) = fixture();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let admitted = admission(&scheduler, path).await;
    let called = Arc::new(AtomicBool::new(false));
    let observed = Arc::clone(&called);
    let result = admitted_history_status_on(&scheduler, admitted, move |_| {
        let status = populated_status(&db)?;
        assert!(remove_repository_grant(&identity)?);
        observed.store(true, Ordering::SeqCst);
        Ok(status)
    })
    .await;
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(result.unwrap_err().code, crate::error::IpcErrorCode::RepositoryNotInSession);
}
