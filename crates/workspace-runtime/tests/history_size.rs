use shared_types::repository_insights::{
    HistorySizeOutcome, HistorySizeUnavailable, SIZE_INSIGHT_LIMIT,
};
use std::path::Path;
use workspace_runtime::history_size::audit;
use workspace_runtime::reads::{ReadOperation, ReadResult};

fn add(repo: &git2::Repository, path: &str, bytes: &[u8]) {
    let file = repo.workdir().unwrap().join(path);
    std::fs::write(&file, bytes).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn remove(repo: &git2::Repository, path: &str) {
    std::fs::remove_file(repo.workdir().unwrap().join(path)).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new(path)).unwrap();
    index.write().unwrap();
}

fn commit(repo: &git2::Repository, message: &str) -> git2::Oid {
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let tree_oid = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let parent = repo.head().ok().map(|head| head.peel_to_commit().unwrap());
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap()
}

fn ready(outcome: HistorySizeOutcome) -> shared_types::repository_insights::HistorySizeReport {
    match outcome {
        HistorySizeOutcome::Ready(report) => report,
        HistorySizeOutcome::Unavailable { reason } => panic!("unexpected unavailable: {reason:?}"),
    }
}

#[test]
fn known_blob_sizes_rank_with_first_last_and_head_membership() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "small.bin", b"abc");
    add(&repo, "large.bin", b"12345678");
    let first = commit(&repo, "first");
    add(&repo, "old.bin", b"123456");
    commit(&repo, "second");
    remove(&repo, "old.bin");
    add(&repo, "big.bin", b"123456789012");
    let last = commit(&repo, "third");

    let outcome = audit(directory.path().to_str().unwrap(), None, &|| Ok(())).unwrap();
    let report = ready(outcome);
    let head = repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(head.len() > 0);
    assert!(report.blobs.len() >= head.len());
    assert_eq!(
        report.blobs.iter().map(|blob| blob.path.as_str()).collect::<Vec<_>>(),
        ["big.bin", "large.bin", "old.bin", "small.bin"]
    );
    assert_eq!(report.blobs.iter().map(|blob| blob.size_bytes).collect::<Vec<_>>(), [12, 8, 6, 3]);
    assert_eq!(report.blobs[1].first_commit, first.to_string());
    assert_eq!(report.blobs[1].last_commit, last.to_string());
    assert!(report.blobs[1].at_head);
    assert!(!report.blobs[2].at_head);
    assert_eq!(report.estimated_reclaimable_bytes, 29);
}

#[test]
fn cache_snapshot_changes_when_history_gains_a_larger_blob() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "first.bin", b"1234");
    commit(&repo, "first");
    let cache = store::open_in_memory().unwrap();
    let path = directory.path().to_str().unwrap();
    let before = ready(audit(path, Some(&cache), &|| Ok(())).unwrap());
    add(&repo, "second.bin", b"12345678");
    commit(&repo, "second");
    let after = ready(audit(path, Some(&cache), &|| Ok(())).unwrap());
    assert!(
        after.blobs.len() >= repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap().len()
    );
    assert_ne!(after.snapshot, before.snapshot);
    assert_eq!(after.blobs[0].path, "second.bin");
}

#[test]
fn ranking_keeps_only_the_largest_bounded_set() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    for index in 0..=SIZE_INSIGHT_LIMIT {
        add(&repo, &format!("file-{index:02}.bin"), &vec![b'x'; index + 1]);
    }
    commit(&repo, "many blobs");
    let report = ready(audit(directory.path().to_str().unwrap(), None, &|| Ok(())).unwrap());
    let head = repo.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
    assert!(head.len() > SIZE_INSIGHT_LIMIT);
    assert_eq!(report.blobs.len(), SIZE_INSIGHT_LIMIT);
    assert_eq!(report.blobs[0].size_bytes, (SIZE_INSIGHT_LIMIT + 1) as u64);
}

#[test]
fn unborn_head_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    git2::Repository::init(directory.path()).unwrap();
    let outcome = audit(directory.path().to_str().unwrap(), None, &|| Ok(())).unwrap();
    assert_eq!(outcome, HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Head });
}

#[test]
fn unrepresentable_history_path_is_typed_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    add(&repo, "line\nbreak.bin", b"value");
    commit(&repo, "path with newline");
    let outcome = audit(directory.path().to_str().unwrap(), None, &|| Ok(())).unwrap();
    assert_eq!(outcome, HistorySizeOutcome::Unavailable { reason: HistorySizeUnavailable::Path });
}

#[test]
fn untrusted_history_size_paths_cannot_escape_the_repository() {
    let report = shared_types::repository_insights::HistorySizeReport {
        schema_version: 1,
        snapshot: "a".repeat(64),
        blobs: vec![shared_types::repository_insights::LargeHistoryBlob {
            path: "../escape".to_owned(),
            oid: "b".repeat(40),
            size_bytes: 8,
            first_commit: "c".repeat(40),
            last_commit: "d".repeat(40),
            at_head: false,
        }],
        estimated_reclaimable_bytes: 8,
    };
    assert!(!report.blobs.is_empty());
    let result = ReadResult::HistorySize(HistorySizeOutcome::Ready(report));
    assert!(result.validate_indexed_history(&ReadOperation::HistorySize {}).is_err());
}
