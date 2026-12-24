use crate::multiplan_fixture::release_snapshot;
use shared_errors::Error;
use shared_types::multiplan::*;
use store::{SqlStore, load_multiplan, open_app_sql_store};
use workspace_runtime::multiplan_actions::{list, mark_read, next};

fn fixture() -> (tempfile::TempDir, SqlStore, MultiplanSnapshot) {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = release_snapshot(&store, Vec::new());
    (directory, store, snapshot)
}

#[tokio::test]
async fn multiplan_list_filters_repository_and_next_keeps_unavailable_rows() {
    let (_directory, store, snapshot) = fixture();
    let all = list(&store, None).await.expect("list");
    assert_eq!(all.len(), 1);
    assert_eq!(list(&store, Some("repository")).await.expect("scope").len(), all.len());
    assert!(list(&store, Some("other")).await.expect("other scope").is_empty());
    let ranked = next(&store, &snapshot.multiplan.id, None, 5).await.expect("next");
    assert_eq!(ranked.len(), snapshot.prs.len());
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].bucket, MultiplanBucket::Waiting);
    assert!(next(&store, &snapshot.multiplan.id, None, 0).await.is_err());
    assert!(next(&store, &snapshot.multiplan.id, None, 6).await.is_err());
}

#[tokio::test]
async fn read_marks_require_exact_revision_and_hash_and_survive_missing_repository() {
    let (_directory, store, snapshot) = fixture();
    let id = &snapshot.multiplan.id;
    let hash = &snapshot.prs[0].content_hash;
    assert!(matches!(
        mark_read(&store, id, "pr", 1, hash, 3).await,
        Err(Error::MultiplanRevisionStale { .. })
    ));
    assert!(matches!(
        mark_read(&store, id, "pr", 2, "stale", 3).await,
        Err(Error::MultiplanRevisionStale { .. })
    ));
    let read = mark_read(&store, id, "pr", 2, hash, 3).await.expect("read missing repository");
    assert_eq!(read.snapshot.read_marks.len(), 1);
    assert_eq!(read.snapshot.read_marks[0].read_content_hash, *hash);
    assert_eq!(read.unavailable_repositories.len(), 1);
    assert_eq!(read.snapshot.multiplan.revision, 3);
    let loaded = load_multiplan(&store, id).expect("load").expect("snapshot");
    assert_eq!(loaded.read_marks.len(), 1);
    assert!(loaded.approvals.is_empty());
    assert_eq!(loaded.multiplan.revision, 3);
}
