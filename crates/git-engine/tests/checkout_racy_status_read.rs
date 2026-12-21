use std::{fs, path::Path, time::SystemTime};

use git_engine::{GitEnvironmentPolicy, checkout_commit};
use git2::{IndexTime, Repository, Signature};
use shared_errors::Error;

const TRACKED_FILE: &str = "tracked.txt";
const CONTENT: &str = "unchanged\n";
const INDEX_PATH: &str = ".git/index";
const STAGED_FILE: &str = "staged.txt";
const STAGED_CONTENT: &str = "staged change\n";

fn racily_clean_repository(directory: &Path) -> (git2::Oid, SystemTime) {
    let repository = Repository::init(directory).unwrap();
    fs::write(directory.join(TRACKED_FILE), CONTENT).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Racy fixture", "racy@example.test").unwrap();
    let target_oid =
        repository.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
    fs::write(directory.join(STAGED_FILE), CONTENT).unwrap();
    index.add_path(Path::new(STAGED_FILE)).unwrap();
    index.write().unwrap();
    let head_tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let parent = repository.find_commit(target_oid).unwrap();
    let head_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "second file", &head_tree, &[&parent])
        .unwrap();
    assert_ne!(head_oid, target_oid);
    fs::write(directory.join(STAGED_FILE), STAGED_CONTENT).unwrap();
    index.add_path(Path::new(STAGED_FILE)).unwrap();
    index.write().unwrap();

    let racy_instant = SystemTime::now();
    let racy_duration = racy_instant.duration_since(SystemTime::UNIX_EPOCH).unwrap();
    let racy_time = IndexTime::new(racy_duration.as_secs() as i32, racy_duration.subsec_nanos());
    fs::File::options()
        .write(true)
        .open(directory.join(TRACKED_FILE))
        .unwrap()
        .set_modified(racy_instant)
        .unwrap();
    let mut index = repository.index().unwrap();
    let mut entry = index.get_path(Path::new(TRACKED_FILE), 0).unwrap();
    entry.mtime = racy_time;
    entry.ctime = racy_time;
    index.add(&entry).unwrap();
    index.write().unwrap();
    let index_path = directory.join(INDEX_PATH);
    fs::File::options().write(true).open(&index_path).unwrap().set_modified(racy_instant).unwrap();
    (target_oid, racy_instant)
}

#[test]
fn refused_checkout_leaves_a_racily_clean_index_untouched() {
    let directory = tempfile::tempdir().unwrap();
    let (target_oid, racy_instant) = racily_clean_repository(directory.path());
    let index_path = directory.path().join(INDEX_PATH);
    let bytes_before = fs::read(&index_path).unwrap();
    let mtime_before = fs::metadata(&index_path).unwrap().modified().unwrap();
    assert_eq!(mtime_before, racy_instant);

    let error = checkout_commit(
        directory.path().to_str().unwrap(),
        &target_oid.to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Git { operation: "checkout_refused", detail }
            if detail == "checkout requires a clean worktree"
    ));

    assert_eq!(fs::read(&index_path).unwrap(), bytes_before);
    assert_eq!(fs::metadata(&index_path).unwrap().modified().unwrap(), mtime_before);
}
