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

#[test]
fn the_watch_token_changes_when_a_nested_branch_moves() -> TestResult {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().ok_or("non-UTF8 fixture path")?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    let first = test_support::commit_path(&repo, "file.txt", "one\n", "first", &signature);
    let second = test_support::commit_path(&repo, "file.txt", "two\n", "second", &signature);
    repo.reference("refs/heads/topic/nested", first, false, "fixture")?;
    let nested = std::fs::File::open(repo.path().join("refs/heads/topic"))?;
    nested.set_modified(std::time::UNIX_EPOCH)?;
    let before = git_engine::get_watch_token(path)?;
    assert_eq!(git_engine::get_watch_token(path)?, before);
    repo.reference("refs/heads/topic/nested", second, true, "fixture")?;
    assert_ne!(git_engine::get_watch_token(path)?, before);
    Ok(())
}
