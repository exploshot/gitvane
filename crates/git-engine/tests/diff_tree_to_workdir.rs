use crate::common;

use std::{path::Path, time::Duration};

use common::{commit_all, scratch_repo_path};
use git2::{Oid, Repository};
use shared_errors::Error;
#[cfg(unix)]
use shared_types::DiffContextRequest;
use shared_types::{DiffFileStats, DiffFileStatus, DiffLineOrigin, DiffTarget};

const TRACKED: &str = "text.txt";
const KEPT: &str = "other.txt";
const STAGED_ONLY: &str = "staged.txt";
const COMMITTED_BODY: &str = "one\ntwo\nthree\n";
const WORKDIR_BODY: &str = "one\ntwo\nfour\n";
const STAGED_BODY: &str = "staged\n";
const COMMITTED_FILES: usize = 2;
const CHANGED_FILES: usize = 2;
#[cfg(unix)]
const COMMITTED_LINES: u32 = 3;
#[cfg(unix)]
const SHARED_PREFIX_LINE: &str = "one\n";
const ABSENT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const MALFORMED_SHA: &str = "not-a-sha";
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
fn clean_worktree_compared_with_its_own_commit_yields_no_deltas() {
    let fixture = Fixture::new("tree-to-workdir-clean");
    assert_eq!(fixture.committed_file_count(), COMMITTED_FILES);
    for relative in [TRACKED, KEPT] {
        assert!(fixture.directory.join(relative).is_file());
    }
    let target = fixture.target();
    let summaries = git_engine::list_diff_files(fixture.path(), &target).unwrap();
    let files = git_engine::get_diff(fixture.path(), &target).unwrap();
    assert!(summaries.is_empty());
    assert!(files.is_empty());
    assert!(matches!(
        git_engine::get_diff_file(fixture.path(), &target, TRACKED),
        Err(Error::Diff { .. })
    ));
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

#[cfg(unix)]
#[test]
fn context_expansion_reads_the_commit_tree_on_the_old_side_and_the_worktree_on_the_new_side() {
    let fixture = Fixture::new("tree-to-workdir-context");
    std::fs::write(fixture.directory.join(TRACKED), WORKDIR_BODY).unwrap();
    let target = fixture.target();
    let files = git_engine::get_diff(fixture.path(), &target).unwrap();
    assert_eq!(files.len(), 1);
    let context = files[0].context.clone().expect("context present for a text comparison");
    assert!(matches!(context.target, DiffTarget::TreeToWorkdir { .. }));
    assert_eq!(context.old_line_count, COMMITTED_LINES);
    assert_eq!(context.new_line_count, COMMITTED_LINES);

    let request = DiffContextRequest { context, old_start: 1, new_start: 1, count: 1 };
    let lines = git_engine::get_diff_context(fixture.path(), &request).unwrap();
    assert_eq!(lines.len(), request.count as usize);
    assert_eq!(lines[0].content, SHARED_PREFIX_LINE);
    assert_eq!(lines[0].origin, DiffLineOrigin::Context);

    std::fs::write(fixture.directory.join(TRACKED), COMMITTED_BODY).unwrap();
    assert!(matches!(
        git_engine::get_diff_context(fixture.path(), &request),
        Err(Error::Diff { .. })
    ));
}

#[test]
fn malformed_absent_and_non_commit_shas_are_refused_on_every_entry_point() {
    let fixture = Fixture::new("tree-to-workdir-refusal");
    std::fs::write(fixture.directory.join(TRACKED), WORKDIR_BODY).unwrap();
    assert_eq!(git_engine::list_diff_files(fixture.path(), &fixture.target()).unwrap().len(), 1);
    let blob = fixture
        .repo
        .find_commit(fixture.head)
        .unwrap()
        .tree()
        .unwrap()
        .get_name(TRACKED)
        .unwrap()
        .id()
        .to_string();
    assert!(fixture.repo.find_commit(Oid::from_str(&blob).unwrap()).is_err());

    let rejected = [MALFORMED_SHA.to_string(), ABSENT_SHA.to_string(), blob];
    let mut refusals = 0;
    for sha in &rejected {
        let target = DiffTarget::TreeToWorkdir { sha: sha.clone() };
        assert!(matches!(
            git_engine::get_diff(fixture.path(), &target),
            Err(Error::Validation { .. }) | Err(Error::Git { .. })
        ));
        assert!(matches!(
            git_engine::list_diff_files(fixture.path(), &target),
            Err(Error::Validation { .. }) | Err(Error::Git { .. })
        ));
        assert!(matches!(
            git_engine::get_diff_file(fixture.path(), &target, TRACKED),
            Err(Error::Validation { .. }) | Err(Error::Git { .. })
        ));
        let paths = vec![TRACKED.to_string()];
        let stats = git_engine::get_diff_file_stats(fixture.path(), &target, &paths).unwrap();
        assert_eq!(stats.len(), paths.len());
        assert!(matches!(stats[0], DiffFileStats::Unavailable { .. }));
        refusals += 1;
    }
    assert_eq!(refusals, rejected.len());
}
