use git_engine::SystemIndexLockWait;
use shared_errors::Error;
use std::path::Path;

const FIRST_RETRY_CHECKPOINT: usize = 3;

fn fixture() -> (tempfile::TempDir, git2::Repository) {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    std::fs::write(directory.path().join("file.txt"), "base\n").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("file.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "base", &tree, &[]).unwrap();
    drop(tree);
    std::fs::write(directory.path().join("file.txt"), "changed\n").unwrap();
    (directory, repo)
}
#[test]
fn persistent_index_lock_preserves_foreign_lock_and_index() {
    for unstage in [false, true] {
        let (root, repo) = fixture();
        if unstage {
            git_engine::stage_file(root.path().to_str().unwrap(), "file.txt").unwrap();
        }
        let before = std::fs::read(repo.path().join("index")).unwrap();
        let lock = repo.path().join("index.lock");
        std::fs::write(&lock, "foreign owner").unwrap();
        let mut wait = SystemIndexLockWait;
        let result = if unstage {
            git_engine::unstage_file_with_retry(
                root.path().to_str().unwrap(),
                "file.txt",
                &mut wait,
                || Ok(()),
            )
        } else {
            git_engine::stage_file_with_retry(
                root.path().to_str().unwrap(),
                "file.txt",
                &mut wait,
                || Ok(()),
            )
        };
        assert!(matches!(result, Err(Error::WorktreeLockedByAgent { .. })));
        assert_eq!(std::fs::read(&lock).unwrap(), b"foreign owner");
        assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), before);
    }
}
#[test]
fn retry_reloads_index_and_retains_another_writers_entry() {
    let (root, repo) = fixture();
    let lock = repo.path().join("index.lock");
    std::fs::write(&lock, "owner").unwrap();
    let path = root.path().to_path_buf();
    let (begin_tx, begin_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        begin_rx.recv().unwrap();
        std::fs::remove_file(&lock).unwrap();
        std::fs::write(path.join("other.txt"), "other\n").unwrap();
        let repository = git2::Repository::open(&path).unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(Path::new("other.txt")).unwrap();
        index.write().unwrap();
        done_tx.send(()).unwrap();
    });
    let checkpoints = std::cell::Cell::new(0);
    git_engine::stage_file_with_retry(
        root.path().to_str().unwrap(),
        "file.txt",
        &mut SystemIndexLockWait,
        || {
            let observed = checkpoints.get() + 1;
            checkpoints.set(observed);
            if observed == FIRST_RETRY_CHECKPOINT {
                begin_tx.send(()).unwrap();
                done_rx.recv().unwrap();
            }
            Ok(())
        },
    )
    .unwrap();
    writer.join().unwrap();
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.len(), 2);
    assert!(index.get_path(Path::new("other.txt"), 0).is_some());
    let entry = index.get_path(Path::new("file.txt"), 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"changed\n");
}
