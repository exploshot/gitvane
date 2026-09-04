use std::path::{Path, PathBuf};
use std::process;

use git2::{Oid, Repository, Signature};

const COMMIT_FILE: &str = "commit-graph.txt";
const BASE_CONTENT: &str = "base\n";
const HEAD_CONTENT: &str = "head\n";
const OFF_HEAD_CONTENT: &str = "off-head\n";
const TAG_ONLY_CONTENT: &str = "tag-only\n";
const OFF_HEAD_REF: &str = "refs/heads/off-head";
const TAG_ONLY_REF: &str = "refs/tags/tag-only";

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn scratch_repo_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-git-engine-test-commit-graph-{name}-{}", process::id()));
    path
}

fn test_signature() -> Signature<'static> {
    Signature::now("Test Author", "author@example.test").expect("signature must be constructible")
}

fn write_file(repo_path: &Path, content: &str) {
    std::fs::write(repo_path.join(COMMIT_FILE), content).expect("fixture file must be writable");
}

fn stage(repo: &Repository) {
    let mut index = repo.index().expect("index must be readable");
    index.add_path(Path::new(COMMIT_FILE)).expect("path must be stageable");
    index.write().expect("index must be writable");
}

fn commit(
    repo: &Repository,
    update_ref: &str,
    content: &str,
    message: &str,
    parents: &[&git2::Commit<'_>],
) -> Oid {
    write_file(repo.path().parent().expect("repository workdir must exist"), content);
    stage(repo);

    let mut index = repo.index().expect("index must be readable");
    let tree_oid = index.write_tree().expect("tree must be writable from index");
    let tree = repo.find_tree(tree_oid).expect("written tree must be findable");
    let signature = test_signature();
    repo.commit(Some(update_ref), &signature, &signature, message, &tree, parents)
        .expect("commit must succeed")
}

fn build_fixture(name: &str) -> Fixture {
    let path = scratch_repo_path(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("scratch dir must be creatable");
    let repo = Repository::init(&path).expect("repository must be initializable");

    Fixture { path, repo }
}

fn repo_path(fixture: &Fixture) -> &str {
    fixture.path.to_str().expect("scratch path must be valid UTF-8")
}

fn assert_graph_population(
    fixture: &Fixture,
    expected_commits: &[Oid],
) -> Vec<shared_types::CommitNode> {
    let nodes = git_engine::get_commit_graph(repo_path(fixture)).expect("commit graph must load");
    let returned_population = nodes.len();
    let expected_population = expected_commits.len();

    assert_eq!(
        returned_population, expected_population,
        "commit graph must include every distinct fixture commit"
    );

    nodes
}

#[test]
fn get_commit_graph_includes_an_off_head_branch_tip() {
    let fixture = build_fixture("off-head");
    let base_oid = commit(&fixture.repo, "HEAD", BASE_CONTENT, "base", &[]);
    let base = fixture.repo.find_commit(base_oid).expect("base commit must be findable");
    let head_oid = commit(&fixture.repo, "HEAD", HEAD_CONTENT, "head", &[&base]);
    let off_head_oid = commit(&fixture.repo, OFF_HEAD_REF, OFF_HEAD_CONTENT, "off-head", &[&base]);
    let expected_commits = [base_oid, head_oid, off_head_oid];

    let nodes = assert_graph_population(&fixture, &expected_commits);
    let off_head_sha = off_head_oid.to_string();

    assert!(
        nodes.iter().any(|node| node.sha == off_head_sha),
        "commit graph must contain the off-HEAD branch commit"
    );
}

#[test]
fn get_commit_graph_includes_a_tag_only_tip() {
    let fixture = build_fixture("tag-only");
    let base_oid = commit(&fixture.repo, "HEAD", BASE_CONTENT, "base", &[]);
    let base = fixture.repo.find_commit(base_oid).expect("base commit must be findable");
    let head_oid = commit(&fixture.repo, "HEAD", HEAD_CONTENT, "head", &[&base]);
    let head = fixture.repo.find_commit(head_oid).expect("HEAD commit must be findable");
    let tag_only_oid = commit(&fixture.repo, TAG_ONLY_REF, TAG_ONLY_CONTENT, "tag-only", &[&head]);
    let expected_commits = [base_oid, head_oid, tag_only_oid];

    let nodes = assert_graph_population(&fixture, &expected_commits);
    let tag_only_sha = tag_only_oid.to_string();

    assert!(
        nodes.iter().any(|node| node.sha == tag_only_sha),
        "commit graph must contain the tag-only commit"
    );
}
