use std::{fs, path::Path, time::Duration};

use git_engine::get_repository_status;
use git2::{Repository, Signature};

const TRACKED_FILE: &str = "tracked.txt";
const CONTENT: &str = "unchanged\n";
const INDEX_PATH: &str = ".git/index";
const REFRESH_MARKER_PATH: &str = ".git/gitvane-status-refresh";
const STAT_DRIFT: Duration = Duration::from_secs(5);
const STATUS_READS: usize = 3;

fn committed_repository(directory: &Path) {
    let repository = Repository::init(directory).unwrap();
    fs::write(directory.join(TRACKED_FILE), CONTENT).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(TRACKED_FILE)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = Signature::now("Status fixture", "status@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
}

#[test]
fn reading_status_never_rewrites_the_index_or_records_a_marker() {
    let directory = tempfile::tempdir().unwrap();
    committed_repository(directory.path());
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
