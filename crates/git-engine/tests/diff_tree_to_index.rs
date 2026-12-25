use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git2::Repository;
use shared_types::{DiffFileStats, DiffFileStatus, DiffLineOrigin, DiffTarget};
use test_support::stage;

const TRACKED: &str = "text.txt";
const STAGED_ONLY: &str = "staged.txt";
const ROOT_BODY: &str = "one\n";
const OLD_COMMIT_BODY: &str = "one\ntwo\n";
const STAGED_BODY: &str = "one\ntwo\nthree\n";
const STAGED_ONLY_BODY: &str = "staged\n";

#[test]
fn amend_target_combines_the_old_commit_and_the_staged_change_in_one_diff() {
    let directory = scratch_repo_path("tree-to-index-amend");
    std::fs::create_dir_all(&directory).unwrap();
    let repo = Repository::init(&directory).unwrap();
    write_file(&directory, TRACKED, ROOT_BODY);
    stage(&repo, TRACKED);
    let root = commit_all(&repo, "root", None);
    write_file(&directory, TRACKED, OLD_COMMIT_BODY);
    stage(&repo, TRACKED);
    let old_commit = commit_all(&repo, "amend target", Some(root));

    write_file(&directory, TRACKED, STAGED_BODY);
    write_file(&directory, STAGED_ONLY, STAGED_ONLY_BODY);
    stage(&repo, TRACKED);
    stage(&repo, STAGED_ONLY);

    let path = directory.to_str().unwrap();
    let target = DiffTarget::TreeToIndex { old_sha: root.to_string() };

    let files = git_engine::get_diff(path, &target).unwrap();
    assert_eq!(files.len(), 2);
    let tracked = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(TRACKED))
        .expect("the combined change to the tracked file is present");
    assert_eq!(tracked.status, DiffFileStatus::Modified);
    let lines: Vec<_> = tracked.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert!(
        lines
            .iter()
            .any(|line| line.origin == DiffLineOrigin::Context && line.content.trim() == "one")
    );
    assert_eq!(
        lines.iter().filter(|line| line.origin == DiffLineOrigin::Addition).count(),
        2,
        "both the committed and the staged line must appear in the same hunk list"
    );
    let staged_only = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some(STAGED_ONLY))
        .expect("a file staged only on top of the amended commit is present");
    assert_eq!(staged_only.status, DiffFileStatus::Added);

    let paths = vec![TRACKED.to_string(), STAGED_ONLY.to_string()];
    let stats = git_engine::get_diff_file_stats(path, &target, &paths).unwrap();
    assert_eq!(stats.len(), paths.len());
    assert!(matches!(
        stats[0],
        DiffFileStats::Ready { additions: 2, deletions: 0, binary: false, .. }
    ));

    let against_old_commit_only = git_engine::get_diff(
        path,
        &DiffTarget::TreeToTree { old_sha: root.to_string(), new_sha: old_commit.to_string() },
    )
    .unwrap();
    assert_eq!(
        against_old_commit_only.len(),
        1,
        "the tree-to-tree comparison alone must miss the staged-only file"
    );
}
