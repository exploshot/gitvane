pub mod common;

use common::{commit_all, write_file};
use git2::Repository;
use shared_errors::Error;
use shared_types::{DiffFileStats, DiffFileStatus, DiffTarget};

const CHANGED_FILE_COUNT: usize = 851;
const FILE_BODY_BYTES: usize = 48 * 1024;
const RESULT_BUDGET_BYTES: usize = 32 * 1024 * 1024;
const FILE_LIST_BUDGET_BYTES: usize = 256 * 1024;

#[test]
fn large_changed_set_lists_metadata_and_loads_one_untracked_body() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    std::fs::create_dir(directory.path().join("vendor")).expect("vendor directory");
    let body = "a".repeat(FILE_BODY_BYTES);
    for index in 0..CHANGED_FILE_COUNT {
        write_file(directory.path(), &format!("vendor/file-{index:04}.txt"), &body);
    }
    assert!(body.len() * CHANGED_FILE_COUNT > RESULT_BUDGET_BYTES);
    let path = directory.path().to_str().expect("UTF-8 path");
    let target = DiffTarget::WorkdirToIndex;
    let files = git_engine::list_diff_files(path, &target).expect("metadata list");
    assert_eq!(files.len(), CHANGED_FILE_COUNT);
    let payload = serde_json::to_vec(&files).expect("serialized metadata");
    assert!(payload.len() < FILE_LIST_BUDGET_BYTES);
    let paths: Vec<String> =
        files.iter().map(|file| file.new_path.clone().expect("untracked path")).collect();
    let mut counted = 0;
    for batch in paths.chunks(32) {
        let counts = git_engine::get_diff_file_stats(path, &target, batch).expect("count batch");
        assert_eq!(counts.len(), batch.len());
        assert!(serde_json::to_vec(&counts).expect("count payload").len() < FILE_LIST_BUDGET_BYTES);
        for count in counts {
            assert!(matches!(
                count,
                DiffFileStats::Ready { additions: 1, deletions: 0, binary: false, .. }
            ));
            counted += 1;
        }
    }
    assert_eq!(counted, CHANGED_FILE_COUNT);
    let first = files.first().expect("nonempty file list");
    assert_eq!(first.status, DiffFileStatus::Added);
    let selected = first.new_path.as_deref().expect("untracked path");
    let detail = git_engine::get_diff_file(path, &target, selected).expect("selected body");
    assert_eq!(detail.new_path.as_deref(), Some(selected));
    assert!(!detail.binary);
    assert_eq!(detail.hunks.len(), 1);
    assert!(detail.hunks[0].selection.is_some());
    assert_eq!(detail.hunks[0].lines[0].raw_content.len(), FILE_BODY_BYTES);
    assert!(serde_json::to_vec(&detail).expect("serialized body").len() < RESULT_BUDGET_BYTES);
    assert!(matches!(git_engine::get_diff_file(path, &target, "vendor"), Err(Error::Diff { .. })));
    assert!(matches!(
        git_engine::get_diff_file(path, &target, "missing.txt"),
        Err(Error::Diff { .. })
    ));
    assert_eq!(repo.index().expect("unchanged index").len(), 0);
}

#[test]
fn lazy_staged_and_historical_files_preserve_binary_deletion_and_context() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    write_file(directory.path(), "deleted.txt", "original\n");
    write_file(directory.path(), "text.txt", "before\n");
    let mut initial_index = repo.index().expect("initial index");
    initial_index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage initial files");
    initial_index.write().expect("write initial index");
    let initial = commit_all(&repo, "initial", None);
    std::fs::remove_file(directory.path().join("deleted.txt")).expect("remove tracked file");
    write_file(directory.path(), "text.txt", "after\n");
    std::fs::write(directory.path().join("binary.dat"), b"\0binary\xff").expect("binary file");
    let mut index = repo.index().expect("index");
    index.remove_path(std::path::Path::new("deleted.txt")).expect("stage deletion");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage changes");
    index.write().expect("write index");
    let path = directory.path().to_str().expect("UTF-8 path");
    let staged = git_engine::list_diff_files(path, &DiffTarget::IndexToHead).expect("staged list");
    assert_eq!(staged.len(), 3);
    let counts = git_engine::get_diff_file_stats(
        path,
        &DiffTarget::IndexToHead,
        &["binary.dat".into(), "deleted.txt".into(), "text.txt".into(), "missing.txt".into()],
    )
    .expect("mixed count batch");
    assert_eq!(counts.len(), 4);
    assert!(matches!(
        counts[0],
        DiffFileStats::Ready { additions: 0, deletions: 0, binary: true, .. }
    ));
    assert!(matches!(
        counts[1],
        DiffFileStats::Ready { additions: 0, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(
        counts[2],
        DiffFileStats::Ready { additions: 1, deletions: 1, binary: false, .. }
    ));
    assert!(matches!(counts[3], DiffFileStats::Unavailable { .. }));
    let binary = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "binary.dat")
        .expect("binary body");
    assert!(binary.binary);
    assert!(binary.hunks.is_empty());
    let deleted = git_engine::get_diff_file(path, &DiffTarget::IndexToHead, "deleted.txt")
        .expect("deleted body");
    assert_eq!(deleted.status, DiffFileStatus::Deleted);
    assert!(!deleted.hunks.is_empty());
    let next = commit_all(&repo, "next", Some(initial));
    let historical =
        DiffTarget::TreeToTree { old_sha: initial.to_string(), new_sha: next.to_string() };
    assert_eq!(git_engine::list_diff_files(path, &historical).expect("historical list").len(), 3);
    let text = git_engine::get_diff_file(path, &historical, "text.txt").expect("historical body");
    assert_eq!(text.new_path.as_deref(), Some("text.txt"));
    assert!(text.context.is_some());
    assert!(!text.hunks.is_empty());
    assert!(text.hunks.iter().all(|hunk| hunk.selection.is_none()));
}

#[test]
fn count_batches_reject_empty_duplicate_and_oversized_requests() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let _repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("UTF-8 path");
    let batches = [
        Vec::new(),
        vec!["same.txt".into(), "same.txt".into()],
        (0..33).map(|index| format!("file-{index}.txt")).collect(),
    ];
    assert_eq!(batches.len(), 3);
    for batch in batches {
        assert!(matches!(
            git_engine::get_diff_file_stats(path, &DiffTarget::WorkdirToIndex, &batch),
            Err(Error::Validation { .. })
        ));
    }
}
