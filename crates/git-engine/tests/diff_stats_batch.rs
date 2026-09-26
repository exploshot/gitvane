use crate::common;

use std::cell::Cell;
use std::path::Path;

use common::commit_all;
use git2::Repository;
use shared_types::{DiffFileStats, DiffTarget};

const FIRST: &str = "first.txt";
const SECOND: &str = "second.txt";
const ORIGINAL: &str = "before\n";
const UPDATED: &str = "after\n";
const INDEX_UPDATE_CHECKPOINT: usize = 4;

#[test]
fn batch_uses_one_staged_diff_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for path in [FIRST, SECOND] {
        std::fs::write(directory.path().join(path), ORIGINAL).expect("original file");
    }
    let mut index = repo.index().expect("index");
    for path in [FIRST, SECOND] {
        index.add_path(Path::new(path)).expect("stage original file");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    for path in [FIRST, SECOND] {
        std::fs::write(directory.path().join(path), UPDATED).expect("updated file");
    }
    let mut index = repo.index().expect("index");
    for path in [FIRST, SECOND] {
        index.add_path(Path::new(path)).expect("stage updated file");
    }
    index.write().expect("write index");

    let checkpoints = Cell::new(0usize);
    let stats = git_engine::get_diff_file_stats_with_checkpoint(
        directory.path().to_str().expect("UTF-8 path"),
        &DiffTarget::IndexToHead,
        &[FIRST.to_string(), SECOND.to_string()],
        false,
        &|| {
            let next = checkpoints.get() + 1;
            checkpoints.set(next);
            if next == INDEX_UPDATE_CHECKPOINT {
                std::fs::write(directory.path().join(SECOND), ORIGINAL)
                    .expect("restore second workdir file");
                let mut index = repo.index().expect("index");
                index.add_path(Path::new(SECOND)).expect("restore second index entry");
                index.write().expect("write restored index");
            }
            Ok(())
        },
    )
    .expect("batch stats");

    assert_eq!(stats.len(), 2);
    for (stat, expected_path) in stats.iter().zip([FIRST, SECOND]) {
        assert!(
            matches!(stat, DiffFileStats::Ready { path, additions: 1, deletions: 1, .. } if path == expected_path)
        );
    }
}
