use crate::common;

use std::path::Path;

use common::{commit_all, scratch_repo_path, write_file};
use git2::{Oid, Repository};
use git_engine::{get_diff, get_diff_context};
use shared_errors::Error;
use shared_types::{DiffContextRequest, DiffFile, DiffTarget};

const NESTED_DIRECTORY: &str = "nested/deep";
const EXISTING_FILE: &str = "nested/deep/existing.txt";
const ADDED_DIRECTORY: &str = "fresh/branch";
const ADDED_FILE: &str = "fresh/branch/added.txt";
const LINE_COUNT: usize = 40;
const CHANGED_LINE: usize = 20;
const CONTEXT_START: u32 = 1;
const CONTEXT_COUNT: u32 = 5;
const MISSING_REASON: &str = "Diff source is no longer available. Reload the comparison.";
const EXPECTED_DELTA_COUNT: usize = 1;
const EXPECTED_FILE_POPULATION: usize = 2;
const LOOSE_OBJECT_DIRECTORY_PREFIX_LENGTH: usize = 2;

struct Fixture {
    directory: std::path::PathBuf,
    base: Oid,
    head: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

fn text(changed: bool) -> String {
    (1..=LINE_COUNT)
        .map(|line| {
            if changed && line == CHANGED_LINE {
                format!("line {line} changed\n")
            } else {
                format!("line {line}\n")
            }
        })
        .collect()
}

fn stage(repo: &Repository, relative: &str) {
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(relative)).unwrap();
    index.write().unwrap();
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = scratch_repo_path(name);
        std::fs::create_dir_all(directory.join(NESTED_DIRECTORY)).unwrap();
        let repo = Repository::init(&directory).unwrap();
        write_file(&directory, EXISTING_FILE, &text(false));
        stage(&repo, EXISTING_FILE);
        let base = commit_all(&repo, "base", None);

        write_file(&directory, EXISTING_FILE, &text(true));
        stage(&repo, EXISTING_FILE);
        std::fs::create_dir_all(directory.join(ADDED_DIRECTORY)).unwrap();
        write_file(&directory, ADDED_FILE, &text(false));
        stage(&repo, ADDED_FILE);
        let head = commit_all(&repo, "modify nested and add a new subtree", Some(base));
        drop(repo);
        Self { directory, base, head }
    }

    fn path(&self) -> &str {
        self.directory.to_str().unwrap()
    }

    fn target(&self) -> DiffTarget {
        DiffTarget::TreeToTree { old_sha: self.base.to_string(), new_sha: self.head.to_string() }
    }
}

fn delta<'a>(files: &'a [DiffFile], path: &str) -> &'a DiffFile {
    let matched: Vec<&DiffFile> =
        files.iter().filter(|file| file.new_path.as_deref() == Some(path)).collect();
    assert_eq!(matched.len(), EXPECTED_DELTA_COUNT, "expected exactly one delta for {path}");
    matched[0]
}

#[test]
fn a_nested_path_present_in_both_trees_resolves_context_through_the_subtree_walk() {
    let fixture = Fixture::new("context-nested-walk");
    let files = get_diff(fixture.path(), &fixture.target()).unwrap();
    assert_eq!(files.len(), EXPECTED_FILE_POPULATION);

    let file = delta(&files, EXISTING_FILE);
    assert_eq!(file.context_unavailable_reason, None);
    let context = file.context.clone().unwrap();
    assert_eq!(context.old_line_count, LINE_COUNT as u32);
    assert_eq!(context.new_line_count, LINE_COUNT as u32);

    let lines = get_diff_context(
        fixture.path(),
        &DiffContextRequest {
            context,
            old_start: CONTEXT_START,
            new_start: CONTEXT_START,
            count: CONTEXT_COUNT,
        },
    )
    .unwrap();

    assert_eq!(lines.len(), CONTEXT_COUNT as usize);
    assert_eq!(lines[0].content, "line 1\n");
}

#[test]
fn an_added_subtree_has_an_empty_old_side_and_absent_requested_paths_are_unavailable() {
    let fixture = Fixture::new("context-missing-subtree");
    let files = get_diff(fixture.path(), &fixture.target()).unwrap();
    assert_eq!(files.len(), EXPECTED_FILE_POPULATION);

    let file = delta(&files, ADDED_FILE);

    let mut context = file.context.clone().unwrap();
    assert_eq!(file.context_unavailable_reason, None);
    assert_eq!(context.old_path_bytes, None);
    assert_eq!(context.old_line_count, 0);
    assert_eq!(context.new_line_count, LINE_COUNT as u32);

    context.old_path_bytes = Some(ADDED_FILE.as_bytes().to_vec());
    let error = get_diff_context(
        fixture.path(),
        &DiffContextRequest {
            context,
            old_start: CONTEXT_START,
            new_start: CONTEXT_START,
            count: CONTEXT_COUNT,
        },
    )
    .unwrap_err();
    assert!(matches!(error, Error::Diff { detail } if detail == MISSING_REASON));
}

#[test]
fn an_existing_subtree_missing_from_the_object_database_returns_a_typed_git_error() {
    let fixture = Fixture::new("context-deleted-subtree-object");
    let files = get_diff(fixture.path(), &fixture.target()).unwrap();
    assert_eq!(files.len(), EXPECTED_FILE_POPULATION);
    let context = delta(&files, EXISTING_FILE).context.clone().unwrap();
    let subtree_object_path = {
        let repo = Repository::open(&fixture.directory).unwrap();
        let commit = repo.find_commit(fixture.base).unwrap();
        let tree = commit.tree().unwrap();
        let subtree_entry = tree.get_path(Path::new(NESTED_DIRECTORY)).unwrap();
        let subtree_oid = subtree_entry.id();
        assert_eq!(repo.find_tree(subtree_oid).unwrap().len(), EXPECTED_DELTA_COUNT);
        let object_name = subtree_oid.to_string();
        let (directory, filename) = object_name.split_at(LOOSE_OBJECT_DIRECTORY_PREFIX_LENGTH);
        repo.path().join("objects").join(directory).join(filename)
    };
    assert!(subtree_object_path.is_file());
    std::fs::remove_file(&subtree_object_path).unwrap();
    assert!(!subtree_object_path.exists());

    let error = get_diff_context(
        fixture.path(),
        &DiffContextRequest {
            context,
            old_start: CONTEXT_START,
            new_start: CONTEXT_START,
            count: CONTEXT_COUNT,
        },
    )
    .unwrap_err();

    assert!(matches!(error, Error::Git { operation: "context_tree_path", .. }));
}
