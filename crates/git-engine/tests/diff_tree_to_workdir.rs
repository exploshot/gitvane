use crate::common;

use std::{path::Path, time::Duration};

use common::{commit_all, scratch_repo_path};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffFileStatus, DiffLineOrigin, DiffTarget};

const TRACKED: &str = "text.txt";
const KEPT: &str = "other.txt";
const STAGED_ONLY: &str = "staged.txt";
const COMMITTED_BODY: &str = "one\ntwo\nthree\n";
const WORKDIR_BODY: &str = "one\ntwo\nfour\n";
const STAGED_BODY: &str = "staged\n";
const COMMITTED_FILES: usize = 2;
const CHANGED_FILES: usize = 2;
const STAT_DRIFT: Duration = Duration::from_secs(5);
const INDEX_FILE: &str = "index";

struct Fixture {
    directory: std::path::PathBuf,
    repo: Repository,
    head: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(&directory).unwrap();
        let repo = Repository::init(&directory).unwrap();
        std::fs::write(directory.join(TRACKED), COMMITTED_BODY).unwrap();
        std::fs::write(directory.join(KEPT), COMMITTED_BODY).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new(TRACKED)).unwrap();
        index.add_path(Path::new(KEPT)).unwrap();
        index.write().unwrap();
        let head = commit_all(&repo, "root", None);
        Self { directory, repo, head }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }

    fn target(&self) -> DiffTarget {
        DiffTarget::TreeToWorkdir { sha: self.head.to_string() }
    }

    fn committed_file_count(&self) -> usize {
        self.repo.find_commit(self.head).unwrap().tree().unwrap().len()
    }

    fn stage(&self, relative: &str) {
        let mut index = self.repo.index().unwrap();
        index.add_path(Path::new(relative)).unwrap();
        index.write().unwrap();
    }
}

#[test]
fn reading_workdir_diffs_preserves_index_bytes_and_mtime() {
    let fixture = Fixture::new("workdir-diff-read-only");
    assert_eq!(fixture.committed_file_count(), COMMITTED_FILES);
    let tracked =
        std::fs::File::options().write(true).open(fixture.directory.join(TRACKED)).unwrap();
    let index_path = fixture.repo.path().join(INDEX_FILE);
    let before = std::fs::read(&index_path).unwrap();
    let modified = std::fs::metadata(&index_path).unwrap().modified().unwrap();
    for target in [DiffTarget::WorkdirToIndex, fixture.target()] {
        tracked.set_modified(tracked.metadata().unwrap().modified().unwrap() + STAT_DRIFT).unwrap();
        assert!(matches!(
            git_engine::get_diff_file(fixture.path(), &target, TRACKED),
            Err(Error::Diff { .. })
        ));
        assert_eq!(std::fs::read(&index_path).unwrap(), before);
        assert_eq!(std::fs::metadata(&index_path).unwrap().modified().unwrap(), modified);
    }
}

#[test]
fn unstaged_edit_and_staged_addition_both_appear_against_the_commit_tree() {
    let fixture = Fixture::new("tree-to-workdir-modified");
    std::fs::write(fixture.directory.join(TRACKED), WORKDIR_BODY).unwrap();
    std::fs::write(fixture.directory.join(STAGED_ONLY), STAGED_BODY).unwrap();
    fixture.stage(STAGED_ONLY);
    assert_eq!(fixture.committed_file_count(), COMMITTED_FILES);
    let target = fixture.target();

    let summaries = git_engine::list_diff_files(fixture.path(), &target).unwrap();
    assert_eq!(summaries.len(), CHANGED_FILES);
    let modified = summaries
        .iter()
        .find(|summary| summary.new_path.as_deref() == Some(TRACKED))
        .expect("edited file present in comparison");
    assert_eq!(modified.status, DiffFileStatus::Modified);
    let added = summaries
        .iter()
        .find(|summary| summary.new_path.as_deref() == Some(STAGED_ONLY))
        .expect("staged-only file present in comparison");
    assert_eq!(added.status, DiffFileStatus::Added);

    let paths = vec![TRACKED.to_string(), STAGED_ONLY.to_string()];
    let stats = git_engine::get_diff_file_stats(fixture.path(), &target, &paths).unwrap();
    assert_eq!(stats.len(), paths.len());
    assert!(matches!(
        stats[0],
        DiffFileStats::Ready { additions: 1, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(
        stats[1],
        DiffFileStats::Ready { additions: 1, deletions: 0, binary: false, .. }
    ));

    let files = git_engine::get_diff(fixture.path(), &target).unwrap();
    assert_eq!(files.len(), summaries.len());
    let detail = git_engine::get_diff_file(fixture.path(), &target, TRACKED).unwrap();
    assert!(!detail.hunks.is_empty());
    let lines: Vec<_> = detail.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert!(lines.iter().any(|line| line.origin == DiffLineOrigin::Deletion));
    assert!(lines.iter().any(|line| line.origin == DiffLineOrigin::Addition));
}
