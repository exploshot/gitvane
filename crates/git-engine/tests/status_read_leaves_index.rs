use std::{fs, path::Path, time::Duration};

use git_engine::{get_refreshing_repository_status, get_repository_status};
use git2::{Repository, Signature};

const TRACKED_FILE: &str = "tracked.txt";
const CONTENT: &str = "unchanged\n";
const INDEX_PATH: &str = ".git/index";
const REFRESH_MARKER_PATH: &str = ".git/gitvane-status-refresh";
const STAT_DRIFT: Duration = Duration::from_secs(5);
const SETTLED: Duration = Duration::from_millis(3_100);
const LOCK_PATH: &str = ".git/index.lock";
const AGENT_BASELINE_PATH: &str = ".git/gitvane-microvm-stage-index";
const STATUS_READS: usize = 3;
const SLOW_FILTER_NAME: &str = "slow";
const SLOW_CLEAN_COMMAND: &str = "sleep 0.3; cat";
const SLOW_SMUDGE_COMMAND: &str = "cat";
const ATTRIBUTES_FILE: &str = ".gitattributes";
const ATTRIBUTES: &str = "*.txt filter=slow\n";

fn committed_repository(directory: &Path) {
    let repository = Repository::init(directory).unwrap();
    let signature = Signature::now("Status fixture", "status@example.test").unwrap();
    test_support::commit_path(&repository, TRACKED_FILE, CONTENT, "seed", &signature);
}

#[test]
fn reading_status_never_rewrites_the_index_or_records_a_marker() {
    let directory = tempfile::tempdir().unwrap();
    committed_repository(directory.path());
    let repository = Repository::open(directory.path()).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str(&format!("filter.{SLOW_FILTER_NAME}.clean"), SLOW_CLEAN_COMMAND).unwrap();
    config.set_str(&format!("filter.{SLOW_FILTER_NAME}.smudge"), SLOW_SMUDGE_COMMAND).unwrap();
    fs::write(directory.path().join(ATTRIBUTES_FILE), ATTRIBUTES).unwrap();
    let tracked = directory.path().join(TRACKED_FILE);
    let file = fs::File::options().write(true).open(&tracked).unwrap();
    file.set_modified(file.metadata().unwrap().modified().unwrap() + STAT_DRIFT).unwrap();
    let index_path = directory.path().join(INDEX_PATH);
    let before = fs::read(&index_path).unwrap();
    for _ in 0..STATUS_READS {
        get_repository_status(directory.path().to_str().unwrap()).unwrap();
    }
    assert_eq!(fs::read(&index_path).unwrap(), before);
    assert!(!directory.path().join(REFRESH_MARKER_PATH).exists());
}

#[test]
fn a_requested_status_writes_the_refreshed_times_when_the_index_is_free() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    committed_repository(root);
    let file = fs::File::options().write(true).open(root.join(TRACKED_FILE)).unwrap();
    file.set_modified(file.metadata().unwrap().modified().unwrap() - STAT_DRIFT).unwrap();
    std::thread::sleep(SETTLED);
    let index = root.join(INDEX_PATH);
    let lock = root.join(LOCK_PATH);
    let read = || get_refreshing_repository_status(root.to_str().unwrap(), &|| Ok(())).unwrap();
    let before = fs::read(&index).unwrap();

    fs::write(&lock, "").unwrap();
    assert!(read().entries.is_empty());
    assert_eq!(fs::read(&index).unwrap(), before);
    fs::remove_file(&lock).unwrap();

    fs::write(root.join(AGENT_BASELINE_PATH), "").unwrap();
    assert!(read().entries.is_empty());
    assert_eq!(fs::read(&index).unwrap(), before, "a staged agent run compares this index");
    fs::remove_file(root.join(AGENT_BASELINE_PATH)).unwrap();

    assert!(read().entries.is_empty());
    let refreshed = fs::read(&index).unwrap();
    assert_ne!(refreshed, before);
    assert!(!lock.exists());
    test_support::git(root, &["diff-files", "--quiet"]);

    assert!(read().entries.is_empty());
    assert_eq!(fs::read(&index).unwrap(), refreshed);

    fs::write(root.join(TRACKED_FILE), "an edit\n").unwrap();
    assert_eq!(read().entries.len(), 1);
}
