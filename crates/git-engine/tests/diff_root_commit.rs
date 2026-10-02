use crate::common;

use common::{commit_all, test_signature, write_file};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffContextRequest, DiffFileStats, DiffFileStatus, DiffLineOrigin, DiffTarget};

fn stage(repo: &Repository) {
    let mut index = repo.index().unwrap();
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).unwrap();
    index.write().unwrap();
}

fn root_fixture() -> (tempfile::TempDir, Repository, Oid) {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    write_file(directory.path(), "text.txt", "one\ntwo\nthree");
    write_file(directory.path(), "empty.txt", "");
    std::fs::write(directory.path().join("binary.dat"), b"\0binary\xff").unwrap();
    stage(&repo);
    let root = commit_all(&repo, "root", None);
    (directory, repo, root)
}

#[test]
fn root_text_binary_and_empty_files_are_additions_with_no_parent_or_unchanged_context() {
    let (directory, repo, root) = root_fixture();
    assert_eq!(repo.find_commit(root).unwrap().parent_count(), 0);
    let path = directory.path().to_str().unwrap();
    let target = DiffTarget::EmptyTreeToTree { new_sha: root.to_string() };
    let files = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(files.len(), repo.find_commit(root).unwrap().tree().unwrap().len());
    assert_eq!(files.len(), 3);
    assert!(files.iter().all(|file| file.status == DiffFileStatus::Added));
    let paths: Vec<_> = files.iter().map(|file| file.new_path.clone().unwrap()).collect();
    let counts = git_engine::get_diff_file_stats(path, &target, &paths).unwrap();
    assert_eq!(counts.len(), paths.len());
    assert!(matches!(
        counts[0],
        DiffFileStats::Ready { additions: 0, deletions: 0, binary: true, .. }
    ));
    assert!(matches!(
        counts[1],
        DiffFileStats::Ready { additions: 0, deletions: 0, binary: false, .. }
    ));
    assert!(matches!(
        counts[2],
        DiffFileStats::Ready { additions: 3, deletions: 0, binary: false, .. }
    ));
    let text = git_engine::get_diff_file(path, &target, "text.txt").unwrap();
    assert_eq!(text.hunks.len(), 1);
    assert!(text.hunks[0].selection.is_none());
    let lines: Vec<_> = text.hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().all(|line| line.origin == DiffLineOrigin::Addition));
    let context = text.context.unwrap();
    assert_eq!(context.old_line_count, 0);
    assert_eq!(context.new_line_count, 3);
    assert!(context.old_path_bytes.is_none());
    assert!(matches!(context.target, DiffTarget::EmptyTreeToTree { .. }));
    assert!(matches!(
        git_engine::get_diff_context(
            path,
            &DiffContextRequest { context, old_start: 1, new_start: 1, count: 1 }
        ),
        Err(Error::Diff { .. })
    ));
    let binary = git_engine::get_diff_file(path, &target, "binary.dat").unwrap();
    assert!(binary.binary);
    assert!(binary.hunks.is_empty());
    assert!(binary.context_unavailable_reason.is_some());
    assert_eq!(git_engine::get_diff(path, &target).unwrap().len(), files.len());
    assert!(matches!(
        git_engine::get_diff_file(path, &target, "missing.txt"),
        Err(Error::Diff { .. })
    ));
}

#[test]
fn diff_targets_require_canonical_full_commit_oids() {
    let (directory, _, root) = root_fixture();
    let full = root.to_string();
    let short = full[..8].to_owned();
    let target = DiffTarget::TreeToTree { old_sha: short, new_sha: full };
    let path = directory.path().to_str().unwrap();
    assert!(matches!(git_engine::get_diff(path, &target), Err(Error::Validation { .. })));
    assert!(matches!(
        git_engine::get_diff_file_stats(path, &target, &[]),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn root_metadata_and_count_batches_stay_small_when_combined_bodies_exceed_ipc_budget() {
    const FILE_COUNT: usize = 96;
    const BODY_BYTES: usize = 384 * 1024;
    const RESULT_BUDGET: usize = 32 * 1024 * 1024;
    const METADATA_BUDGET: usize = 64 * 1024;
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let body = "a".repeat(BODY_BYTES);
    assert!(FILE_COUNT * body.len() > RESULT_BUDGET);
    for index in 0..FILE_COUNT {
        write_file(directory.path(), &format!("file-{index:03}.txt"), &body);
    }
    stage(&repo);
    let root = commit_all(&repo, "large root", None);
    let target = DiffTarget::EmptyTreeToTree { new_sha: root.to_string() };
    let path = directory.path().to_str().unwrap();
    let files = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(files.len(), FILE_COUNT);
    assert!(serde_json::to_vec(&files).unwrap().len() < METADATA_BUDGET);
    let paths: Vec<_> = files.iter().map(|file| file.new_path.clone().unwrap()).collect();
    let mut counted = 0;
    for batch in paths.chunks(32) {
        let counts = git_engine::get_diff_file_stats(path, &target, batch).unwrap();
        assert_eq!(counts.len(), batch.len());
        assert!(serde_json::to_vec(&counts).unwrap().len() < METADATA_BUDGET);
        for count in counts {
            assert!(matches!(
                count,
                DiffFileStats::Ready { additions: 1, deletions: 0, binary: false, .. }
            ));
            counted += 1;
        }
    }
    assert_eq!(counted, files.len());
    let detail = git_engine::get_diff_file(path, &target, &paths[0]).unwrap();
    assert_eq!(detail.hunks.len(), 1);
    assert_eq!(detail.hunks[0].lines.len(), 1);
    assert_eq!(detail.hunks[0].lines[0].raw_content.len(), BODY_BYTES);
    assert!(serde_json::to_vec(&detail).unwrap().len() < RESULT_BUDGET);
}

#[test]
fn ordinary_and_merge_first_parent_comparisons_keep_their_existing_behavior() {
    let (directory, repo, root) = root_fixture();
    write_file(directory.path(), "text.txt", "next\n");
    stage(&repo);
    let next = commit_all(&repo, "next", Some(root));
    let path = directory.path().to_str().unwrap();
    let target = DiffTarget::TreeToTree { old_sha: root.to_string(), new_sha: next.to_string() };
    let files = git_engine::list_diff_files(path, &target).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].status, DiffFileStatus::Modified);
    let counts = git_engine::get_diff_file_stats(path, &target, &["text.txt".into()]).unwrap();
    assert_eq!(counts.len(), files.len());
    assert!(matches!(counts[0], DiffFileStats::Ready { additions: 1, deletions: 3, .. }));
    let root_commit = repo.find_commit(root).unwrap();
    let next_commit = repo.find_commit(next).unwrap();
    let signature = test_signature();
    let other = repo
        .commit(
            None,
            &signature,
            &signature,
            "other",
            &root_commit.tree().unwrap(),
            &[&root_commit],
        )
        .unwrap();
    let other_commit = repo.find_commit(other).unwrap();
    let merge = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "merge",
            &next_commit.tree().unwrap(),
            &[&next_commit, &other_commit],
        )
        .unwrap();
    assert_eq!(repo.find_commit(merge).unwrap().parent_count(), 2);
    let first = DiffTarget::TreeToTree { old_sha: next.to_string(), new_sha: merge.to_string() };
    assert!(git_engine::list_diff_files(path, &first).unwrap().is_empty());
    let second = DiffTarget::TreeToTree { old_sha: other.to_string(), new_sha: merge.to_string() };
    assert_eq!(git_engine::list_diff_files(path, &second).unwrap().len(), files.len());
}
