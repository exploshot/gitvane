use std::path::{Path, PathBuf};
use std::process;

use git2::{Oid, Repository, Signature};
use shared_types::{DiffFile, DiffFileStatus, DiffLineOrigin};

const EXPECTED_FILE_COUNT: usize = 2;
const EXPECTED_HUNK_COUNT: usize = 2;
const EXPECTED_LINE_COUNT: usize = 3;
const EXPECTED_ADDITION_COUNT: usize = 2;

struct Fixture {
    path: PathBuf,
    repo: Repository,
    unselected_entry: String,
    initial_commit: Oid,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(std::fs::read(self.path.join("sentinel.txt")).unwrap(), b"sentinel\xff");
        assert_eq!(sentinel_entry(&self.repo), self.unselected_entry);
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-diff-{name}-{}", process::id()));
    path
}

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(repo_path: &Path, relative: &str, content: &str) {
    std::fs::write(repo_path.join(relative), content).expect("fixture file must be writable");
}

fn stage(repo: &Repository, relative: &str) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(relative)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit_all(repo: &Repository, message: &str, parent: Option<Oid>) -> Oid {
    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();

    let parent_commits: Vec<_> = parent
        .into_iter()
        .map(|oid| repo.find_commit(oid).expect("parent commit must be findable"))
        .collect();
    let parent_refs: Vec<&git2::Commit> = parent_commits.iter().collect();

    repo.commit(Some("HEAD"), &signature, &signature, message, &tree, &parent_refs)
        .expect("commit must succeed")
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    std::fs::write(path.join("sentinel.txt"), b"sentinel\xff").unwrap();
    stage(&repo, "sentinel.txt");
    write_file(&path, "a.txt", "hello\n");
    stage(&repo, "a.txt");
    let initial_commit = commit_all(&repo, "initial commit", None);

    Fixture { unselected_entry: sentinel_entry(&repo), path, repo, initial_commit }
}

fn assert_expected_shape(files: &[DiffFile]) {
    let file_count = files.len();
    assert!(file_count >= 1, "expected at least one changed file, got {file_count}");
    assert_eq!(file_count, EXPECTED_FILE_COUNT, "unexpected changed file count");

    let hunk_count: usize = files.iter().map(|file| file.hunks.len()).sum();
    assert!(hunk_count >= 1, "expected at least one hunk, got {hunk_count}");
    assert_eq!(hunk_count, EXPECTED_HUNK_COUNT, "unexpected hunk count");

    let line_count: usize =
        files.iter().flat_map(|file| file.hunks.iter()).map(|hunk| hunk.lines.len()).sum();
    assert!(line_count >= 1, "expected at least one diff line, got {line_count}");
    assert_eq!(line_count, EXPECTED_LINE_COUNT, "unexpected diff line count");
}

#[test]
fn diff_workdir_to_index_reports_unstaged_changes() {
    let fixture = build_fixture("workdir-vs-index");

    write_file(&fixture.path, "a.txt", "hello world\n");
    write_file(&fixture.path, "b.txt", "new file\n");

    let repo_path = fixture.path.to_str().expect("scratch path must be valid utf8");
    let files = git_engine::diff_workdir_to_index(repo_path).expect("diff must parse");

    assert_expected_shape(&files);

    let a_file = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some("a.txt"))
        .expect("a.txt must appear in the diff");
    assert_eq!(a_file.status, DiffFileStatus::Modified);

    let b_file = files
        .iter()
        .find(|file| file.new_path.as_deref() == Some("b.txt"))
        .expect("b.txt must appear in the diff");
    assert_eq!(b_file.status, DiffFileStatus::Added);
}

#[test]
fn diff_index_to_head_reports_staged_changes() {
    let fixture = build_fixture("index-vs-head");

    write_file(&fixture.path, "a.txt", "hello world\n");
    write_file(&fixture.path, "b.txt", "new file\n");
    stage(&fixture.repo, "a.txt");
    stage(&fixture.repo, "b.txt");

    let repo_path = fixture.path.to_str().expect("scratch path must be valid utf8");
    let files = git_engine::diff_index_to_head(repo_path).expect("diff must parse");

    assert_expected_shape(&files);
}

#[test]
fn diff_tree_to_tree_reports_commit_to_commit_changes() {
    let fixture = build_fixture("tree-to-tree");

    write_file(&fixture.path, "a.txt", "hello world\n");
    write_file(&fixture.path, "b.txt", "new file\n");
    stage(&fixture.repo, "a.txt");
    stage(&fixture.repo, "b.txt");
    let second_commit = commit_all(&fixture.repo, "second commit", Some(fixture.initial_commit));

    let repo_path = fixture.path.to_str().expect("scratch path must be valid utf8");
    let files = git_engine::diff_tree_to_tree(
        repo_path,
        &fixture.initial_commit.to_string(),
        &second_commit.to_string(),
    )
    .expect("diff must parse");

    assert_expected_shape(&files);

    let addition_count: usize = files
        .iter()
        .flat_map(|file| file.hunks.iter())
        .flat_map(|hunk| hunk.lines.iter())
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .count();
    assert!(addition_count >= 1, "expected at least one addition line, got {addition_count}");
    assert_eq!(addition_count, EXPECTED_ADDITION_COUNT, "unexpected addition line count");
}

#[test]
fn diff_tree_to_tree_rejects_malformed_commit_oid() {
    let fixture = build_fixture("malformed-commit-oid");
    let repo_path = fixture.path.to_str().expect("scratch path must be valid utf8");
    let err = git_engine::diff_tree_to_tree(
        repo_path,
        "main^{tree}",
        &fixture.initial_commit.to_string(),
    )
    .expect_err("revspec-like commit identifier must be rejected");
    assert!(matches!(err, shared_errors::Error::Validation { .. }));
}

fn sentinel_entry(repo: &Repository) -> String {
    let index = repo.index().unwrap();
    assert!(index.len() >= 2, "selected and unselected index population");
    let entry = index.get_path(Path::new("sentinel.txt"), 0).unwrap();
    assert_eq!(repo.find_blob(entry.id).unwrap().content(), b"sentinel\xff");
    format!(
        "{:?}",
        (
            entry.path,
            entry.id,
            entry.mode,
            entry.flags,
            entry.flags_extended,
            (entry.ctime.seconds(), entry.ctime.nanoseconds()),
            (entry.mtime.seconds(), entry.mtime.nanoseconds()),
            (entry.dev, entry.ino, entry.uid, entry.gid, entry.file_size),
        )
    )
}

#[test]
fn diff_exposes_exact_non_utf8_line_bytes() {
    let fixture = build_fixture("raw-line-bytes");
    std::fs::write(fixture.path.join("a.txt"), b"changed\xff\r\n").unwrap();
    let files = git_engine::diff_workdir_to_index(fixture.path.to_str().unwrap()).unwrap();
    assert_eq!(files.len(), 1);
    let lines: Vec<_> = files[0].hunks.iter().flat_map(|hunk| &hunk.lines).collect();
    assert!(!lines.is_empty(), "diff line population");
    let additions: Vec<_> =
        lines.iter().filter(|line| line.origin == DiffLineOrigin::Addition).collect();
    assert_eq!(additions.len(), 1);
    assert_eq!(additions[0].raw_content, b"changed\xff\r\n");
    assert_eq!(std::fs::read(fixture.path.join("a.txt")).unwrap(), b"changed\xff\r\n");
}
