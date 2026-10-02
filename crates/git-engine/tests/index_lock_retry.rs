use git_engine::{IndexLockWait, SystemIndexLockWait};
use shared_errors::Error;
use std::path::Path;

const CONCURRENT_JITTER_WORKERS: usize = 8;
const JITTER_SAMPLES_PER_WORKER: usize = 64;
const FULL_JITTER_CEILING_MILLIS: u64 = 300;
const LOW_JITTER_QUARTILE: u64 = FULL_JITTER_CEILING_MILLIS / 4;
const HIGH_JITTER_QUARTILE: u64 = FULL_JITTER_CEILING_MILLIS * 3 / 4;

#[test]
fn concurrent_retry_waits_sample_both_ends_of_the_full_jitter_window() {
    let handles = (0..CONCURRENT_JITTER_WORKERS)
        .map(|_| {
            std::thread::spawn(|| {
                let mut source = SystemIndexLockWait;
                (0..JITTER_SAMPLES_PER_WORKER)
                    .map(|_| source.jitter_millis(FULL_JITTER_CEILING_MILLIS).unwrap())
                    .collect::<Vec<_>>()
            })
        })
        .collect::<Vec<_>>();
    let waits = handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect::<Vec<_>>();
    assert_eq!(waits.len(), CONCURRENT_JITTER_WORKERS * JITTER_SAMPLES_PER_WORKER);
    assert!(waits.len() >= 2);
    assert!(waits.iter().all(|delay| *delay <= FULL_JITTER_CEILING_MILLIS));
    assert!(waits.iter().any(|delay| *delay <= LOW_JITTER_QUARTILE));
    assert!(waits.iter().any(|delay| *delay >= HIGH_JITTER_QUARTILE));
}

#[derive(Default)]
struct Wait {
    ceilings: Vec<u64>,
    waits: Vec<u64>,
    after_wait: Option<Box<dyn FnMut()>>,
    cancel: bool,
}
impl IndexLockWait for Wait {
    fn jitter_millis(&mut self, ceiling: u64) -> Result<u64, Error> {
        self.ceilings.push(ceiling);
        Ok(ceiling)
    }
    fn wait(
        &mut self,
        millis: u64,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.waits.push(millis);
        checkpoint()?;
        if self.cancel {
            return Err(Error::Validation { reason: "cancelled fixture".into() });
        }
        if let Some(action) = self.after_wait.as_mut() {
            action();
        }
        Ok(())
    }
}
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
fn persistent_index_lock_has_three_waits_four_attempts_and_remains_untouched() {
    for unstage in [false, true] {
        let (root, repo) = fixture();
        if unstage {
            git_engine::stage_file(root.path().to_str().unwrap(), "file.txt").unwrap();
        }
        let before = std::fs::read(repo.path().join("index")).unwrap();
        let lock = repo.path().join("index.lock");
        std::fs::write(&lock, "foreign owner").unwrap();
        let mut wait = Wait::default();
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
        assert_eq!(wait.ceilings, [25, 50, 100]);
        assert_eq!(wait.waits, wait.ceilings);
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
    let mut wait = Wait {
        after_wait: Some(Box::new(move || {
            std::fs::remove_file(&lock).unwrap();
            std::fs::write(path.join("other.txt"), "other\n").unwrap();
            let repository = git2::Repository::open(&path).unwrap();
            let mut index = repository.index().unwrap();
            index.add_path(Path::new("other.txt")).unwrap();
            index.write().unwrap();
        })),
        ..Wait::default()
    };
    git_engine::stage_file_with_retry(root.path().to_str().unwrap(), "file.txt", &mut wait, || {
        Ok(())
    })
    .unwrap();
    assert_eq!(wait.waits, [25]);
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.len(), 2);
    assert!(index.get_path(Path::new("other.txt"), 0).is_some());
    let entry = index.get_path(Path::new("file.txt"), 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"changed\n");
}
#[test]
fn non_lock_refusal_and_cancelled_wait_never_retry_or_publish() {
    let (root, repo) = fixture();
    let mut wait = Wait::default();
    assert!(
        git_engine::stage_file_with_retry(
            root.path().to_str().unwrap(),
            "../outside",
            &mut wait,
            || Ok(())
        )
        .is_err()
    );
    assert!(wait.waits.is_empty());
    let before = std::fs::read(repo.path().join("index")).unwrap();
    std::fs::write(repo.path().join("index.lock"), "owner").unwrap();
    wait.cancel = true;
    let result = git_engine::stage_file_with_retry(
        root.path().to_str().unwrap(),
        "file.txt",
        &mut wait,
        || Ok(()),
    );
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "cancelled fixture"));
    assert_eq!(wait.waits, [25]);
    assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), before);
}
#[test]
fn randomized_wait_spans_full_jitter_range_and_status_is_populated() {
    let mut source = SystemIndexLockWait;
    let mut values = std::collections::BTreeSet::new();
    for _ in 0..256 {
        let delay = source.jitter_millis(25).unwrap();
        assert!(delay <= 25);
        values.insert(delay);
    }
    assert!(values.len() > 1);
    assert!(values.iter().any(|value| *value < 12));
    assert!(values.iter().any(|value| *value > 12));
    let (root, _repo) = fixture();
    let mut wait = Wait::default();
    let status = git_engine::get_repository_status_with_retry(
        root.path().to_str().unwrap(),
        &mut wait,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(status.entries.len(), 1);
    assert!(wait.waits.is_empty());
}

#[test]
fn cancellation_after_recomputation_refuses_the_index_write() {
    for unstage in [false, true] {
        let (root, repo) = fixture();
        if unstage {
            git_engine::stage_file(root.path().to_str().unwrap(), "file.txt").unwrap();
        }
        let before = std::fs::read(repo.path().join("index")).unwrap();
        let checkpoints = std::cell::Cell::new(0);
        let checkpoint = || {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 1 {
                Ok(())
            } else {
                Err(Error::Validation { reason: "lease broken before publication".into() })
            }
        };
        let mut wait = Wait::default();
        let result = if unstage {
            git_engine::unstage_file_with_retry(
                root.path().to_str().unwrap(),
                "file.txt",
                &mut wait,
                checkpoint,
            )
        } else {
            git_engine::stage_file_with_retry(
                root.path().to_str().unwrap(),
                "file.txt",
                &mut wait,
                checkpoint,
            )
        };
        assert!(
            matches!(result, Err(Error::Validation { reason }) if reason == "lease broken before publication")
        );
        assert_eq!(checkpoints.get(), 2);
        assert!(wait.waits.is_empty());
        assert_eq!(std::fs::read(repo.path().join("index")).unwrap(), before);
    }
}
