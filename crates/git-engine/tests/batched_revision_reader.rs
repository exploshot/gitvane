use crate::common;

use common::commit_all;
use git2::Repository;
use git_engine::RevisionBlobSource;

const FILE_COUNT: usize = 200;
const MIN_FIXTURE_FILES: usize = 200;
const EXPECTED_TREE_RESOLUTIONS: usize = 2;
const BASE_BODY_PREFIX: &str = "base";
const HEAD_BODY_PREFIX: &str = "head";

fn file_path(index: usize) -> String {
    format!("modules/file-{index:04}.txt")
}

fn revision_body(prefix: &str, index: usize) -> String {
    format!("{prefix}-{index:04}\n")
}

fn commit_revision(
    repo: &Repository,
    directory: &std::path::Path,
    prefix: &str,
    paths: &[String],
    parent: Option<git2::Oid>,
) -> git2::Oid {
    for (index, relative) in paths.iter().enumerate() {
        let full = directory.join(relative);
        let parent_dir = full.parent().expect("fixture parent");
        std::fs::create_dir_all(parent_dir).expect("fixture directory");
        std::fs::write(&full, revision_body(prefix, index)).expect("fixture file");
    }
    let mut index = repo.index().expect("index");
    index.add_all(["*"], git2::IndexAddOption::DEFAULT, None).expect("stage fixture files");
    index.write().expect("write index");
    commit_all(repo, prefix, parent)
}

fn two_revision_fixture() -> (tempfile::TempDir, Vec<String>, String, String) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let paths: Vec<String> = (0..FILE_COUNT).map(file_path).collect();
    assert!(paths.len() >= MIN_FIXTURE_FILES);

    let base_oid = commit_revision(&repo, directory.path(), BASE_BODY_PREFIX, &paths, None);
    let head_oid =
        commit_revision(&repo, directory.path(), HEAD_BODY_PREFIX, &paths, Some(base_oid));

    (directory, paths, base_oid.to_string(), head_oid.to_string())
}

#[test]
fn resolving_two_revisions_once_serves_every_file_read_for_both_sides() {
    let (directory, paths, base_oid, head_oid) = two_revision_fixture();
    let repo_path = directory.path().to_str().expect("UTF-8 path");

    let source = RevisionBlobSource::open(repo_path).expect("open source");
    let base_reader = source.revision(&base_oid).expect("resolve base revision");
    let head_reader = source.revision(&head_oid).expect("resolve head revision");
    assert_eq!(source.tree_resolution_count(), EXPECTED_TREE_RESOLUTIONS);

    for (index, path) in paths.iter().enumerate() {
        let base_text = base_reader.read_blob_text(path).expect("base blob read");
        assert_eq!(base_text, Some(revision_body(BASE_BODY_PREFIX, index)));

        let head_text = head_reader.read_blob_text(path).expect("head blob read");
        assert_eq!(head_text, Some(revision_body(HEAD_BODY_PREFIX, index)));
    }

    assert_eq!(source.tree_resolution_count(), EXPECTED_TREE_RESOLUTIONS);
}

#[test]
fn resolving_the_same_revision_twice_counts_two_tree_resolutions() {
    let (directory, paths, base_oid, _head_oid) = two_revision_fixture();
    let repo_path = directory.path().to_str().expect("UTF-8 path");
    let target = paths.first().expect("at least one fixture file");

    let source = RevisionBlobSource::open(repo_path).expect("open source");
    let first = source.revision(&base_oid).expect("resolve first reader");
    let second = source.revision(&base_oid).expect("resolve second reader");

    assert_eq!(source.tree_resolution_count(), EXPECTED_TREE_RESOLUTIONS);
    assert_eq!(
        first.read_blob_text(target).expect("first reader blob read"),
        second.read_blob_text(target).expect("second reader blob read")
    );
}
