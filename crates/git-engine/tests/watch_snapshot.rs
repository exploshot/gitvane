use git_engine::{repository_watch_snapshot, RepositoryWatchSnapshotReader};
use std::fs;

type TestResult = Result<(), Box<dyn std::error::Error>>;
#[test]
fn metadata_snapshot_tracks_head_refs_and_deletions_without_history_traversal() -> TestResult {
    let directory = tempfile::tempdir()?;
    let repo = git2::Repository::init(directory.path())?;
    let path = directory.path().to_str().ok_or("non-UTF8 fixture path")?;
    let initial = repository_watch_snapshot(path)?;
    assert!(initial.head_oid.is_none());
    fs::write(directory.path().join("file.txt"), "one\n")?;
    let mut index = repo.index()?;
    index.add_path(std::path::Path::new("file.txt"))?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
    repo.reference("refs/heads/extra", oid, false, "fixture")?;
    let changed = repository_watch_snapshot(path)?;
    assert_eq!(changed.head_oid, Some(oid.to_string()));
    assert!(changed.refs.len() >= 2);
    assert_eq!(changed.refs.get("refs/heads/extra"), Some(&oid.to_string()));
    repo.find_reference("refs/heads/extra")?.delete()?;
    let removed = repository_watch_snapshot(path)?;
    assert!(!removed.refs.contains_key("refs/heads/extra"));
    assert!(!removed.truncated);
    Ok(())
}

#[test]
fn targeted_snapshot_tracks_changed_ref_and_preserves_other_refs() -> TestResult {
    let directory = tempfile::tempdir()?;
    let repo = git2::Repository::init(directory.path())?;
    let path = directory.path().to_str().ok_or("non-UTF8 fixture path")?;
    let reader = RepositoryWatchSnapshotReader::open(path)?;
    let initial = reader.snapshot()?;
    let tree = repo.find_tree(repo.treebuilder(None)?.write()?)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])?;
    let head = repo.head()?.name()?.to_owned();
    let changed = reader.snapshot_after_changes(&initial, Some(std::slice::from_ref(&head)))?;
    assert_eq!(changed.head_oid, Some(oid.to_string()));
    assert_eq!(changed.refs.get(&head), Some(&oid.to_string()));
    repo.reference("refs/heads/extra", oid, false, "fixture")?;
    let extra = "refs/heads/extra".to_owned();
    let added = reader.snapshot_after_changes(&changed, Some(std::slice::from_ref(&extra)))?;
    assert_eq!(added.refs.len(), 2);
    repo.find_reference(&extra)?.delete()?;
    let removed = reader.snapshot_after_changes(&added, Some(std::slice::from_ref(&extra)))?;
    assert_eq!(removed.refs.get(&extra), None);
    let full = reader.snapshot()?;
    assert_eq!(removed.refs, full.refs);
    repo.reference("refs/tags/packed", oid, false, "fixture")?;
    let packed_path = repo.path().join("packed-refs");
    fs::write(
        &packed_path,
        format!("# pack-refs with: peeled fully-peeled sorted \n{oid} refs/tags/packed\n"),
    )?;
    fs::remove_file(repo.path().join("refs/tags/packed"))?;
    assert!(packed_path.is_file());
    assert!(!removed.refs.contains_key("refs/tags/packed"));
    let rescanned = reader.snapshot_after_changes(&removed, None)?;
    assert_eq!(rescanned.refs.get("refs/tags/packed"), Some(&oid.to_string()));
    assert_eq!(rescanned.refs, reader.snapshot()?.refs);
    Ok(())
}
