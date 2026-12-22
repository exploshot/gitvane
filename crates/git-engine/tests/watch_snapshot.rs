use git_engine::repository_watch_snapshot;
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
