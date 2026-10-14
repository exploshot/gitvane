use ngg::error::IpcErrorCode;
use ngg::ipc::dispatch::{
    GitOperationKind, GrantSource, grant_repository_to_scope, remove_repository_grant,
    repository_identity_from_directory, run_git_operation, run_repository_identity_operation,
};
use std::sync::mpsc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(10);
const REPO_KEY: &str = "indexed-dispatch-fixture";
const SNAPSHOT: &str = "indexed-dispatch-snapshot";
const HELD_HEAVY_READ_COUNT: usize = 2;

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

#[tokio::test]
async fn indexed_wrapper_admission_and_populated_reads_bypass_held_heavy_workers() {
    let (_root, path, identity, db) = fixture();
    let mut held = Vec::new();
    let mut releases = Vec::new();
    let mut started = Vec::new();
    for _ in 0..HELD_HEAVY_READ_COUNT {
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let (release, wait) = mpsc::channel();
        held.push(tokio::spawn(async move {
            run_git_operation(GitOperationKind::HeavyRead, move || {
                entered.send(()).unwrap();
                wait.recv_timeout(DEADLINE * 3).unwrap();
                Ok(())
            })
            .await
        }));
        releases.push(release);
        started.push(waiting);
    }
    assert_eq!(started.len(), HELD_HEAVY_READ_COUNT);
    let entered = tokio::time::timeout(DEADLINE, async {
        for waiting in started {
            waiting.await.unwrap();
        }
    })
    .await;
    let range_db = Arc::clone(&db);
    let progress_db = Arc::clone(&db);
    let reads = tokio::time::timeout(DEADLINE, async {
        let range = run_repository_identity_operation(
            path.clone(),
            GitOperationKind::IndexedRead,
            move |_| store::get_commit_range(&range_db, REPO_KEY, SNAPSHOT, 0, 1),
        );
        let progress = run_repository_identity_operation(
            path.clone(),
            GitOperationKind::IndexedRead,
            move |_| store::get_commit_index_status(&progress_db, REPO_KEY),
        );
        tokio::join!(range, progress)
    })
    .await;
    assert_eq!(releases.len(), HELD_HEAVY_READ_COUNT);
    for release in releases {
        let _ = release.send(());
    }
    for worker in held {
        worker.await.unwrap().unwrap();
    }
    remove_repository_grant(&identity).unwrap();
    entered.expect("heavy permits must be held before indexed reads");
    let (range, progress) = reads.expect("indexed admission must not await heavy read permits");
    let range = range.unwrap();
    assert_eq!(range.nodes.len(), 1);
    assert_eq!(range.nodes[0].summary, "retained indexed row");
    assert_eq!(range.snapshot, SNAPSHOT);
    let progress = progress.unwrap().expect("populated progress");
    assert_eq!(progress.indexed_count, 1);
    assert!(progress.is_complete);
}

#[tokio::test]
async fn indexed_wrapper_refuses_revoked_repository_before_executing() {
    let (_root, path, identity, _db) = fixture();
    assert_eq!(
        run_repository_identity_operation(path.clone(), GitOperationKind::IndexedRead, |_| Ok(
            23_u32
        ),)
        .await
        .unwrap(),
        23
    );
    assert!(remove_repository_grant(&identity).unwrap());
    let called = Arc::new(AtomicBool::new(false));
    let executed = Arc::clone(&called);
    let result =
        run_repository_identity_operation(path, GitOperationKind::IndexedRead, move |_| {
            executed.store(true, Ordering::SeqCst);
            Ok(23_u32)
        })
        .await;
    assert_eq!(result.unwrap_err().code, IpcErrorCode::RepositoryNotInSession);
    assert!(!called.load(Ordering::SeqCst));
}
