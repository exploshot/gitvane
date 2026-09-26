pub mod common;

use std::path::PathBuf;
use std::process::Command;

use common::{scratch_repo_path, test_signature};
use git2::{Commit, Repository};
use git_engine::list_branches;
use syn::visit::Visit;

const EXPECTED_GRAPH_WALKS: usize = 1;
const EXPECTED_TRACKED_BRANCHES: usize = 7;
const REMOTE_BRANCH: &str = "origin/main";

struct Fixture {
    path: PathBuf,
    repo: Repository,
}

impl Fixture {
    fn new() -> Self {
        let path = scratch_repo_path("branches-batch");
        std::fs::create_dir_all(&path).expect("test directory must be creatable");
        let repo = Repository::init(&path).expect("repository must initialize");
        Self { path, repo }
    }

    fn commit(&self, message: &str, parents: &[&Commit<'_>]) -> Commit<'_> {
        let tree_id = self
            .repo
            .treebuilder(None)
            .expect("tree builder must open")
            .write()
            .expect("tree must write");
        let tree = self.repo.find_tree(tree_id).expect("tree must exist");
        let signature = test_signature();
        let oid = self
            .repo
            .commit(None, &signature, &signature, message, &tree, parents)
            .expect("commit must write");
        self.repo.find_commit(oid).expect("commit must exist")
    }

    fn tracked_branch(&self, name: &str, commit: &Commit<'_>) {
        let mut branch = self.repo.branch(name, commit, false).expect("branch must be created");
        branch.set_upstream(Some(REMOTE_BRANCH)).expect("upstream must be set");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.path).expect("test directory must be removable");
    }
}

#[test]
fn listing_matches_git_for_shared_and_divergent_upstreams() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", &[]);
    let base = fixture.commit("base", &[&root]);
    let remote = fixture.commit("remote", &[&base]);
    let first = fixture.commit("first", &[&base]);
    let second = fixture.commit("second", &[&first]);
    let merged = fixture.commit("merged", &[&first, &remote]);
    let orphan = fixture.commit("orphan", &[]);

    fixture
        .repo
        .remote("origin", "https://example.test/repository.git")
        .expect("remote must be configured");
    fixture
        .repo
        .reference("refs/remotes/origin/main", remote.id(), false, "test upstream")
        .expect("remote branch must be created");
    fixture.tracked_branch("at-base", &base);
    fixture.tracked_branch("at-upstream", &remote);
    fixture.tracked_branch("first", &first);
    fixture.tracked_branch("second", &second);
    fixture.tracked_branch("shared-tip", &first);
    fixture.tracked_branch("merged", &merged);
    fixture.tracked_branch("orphan", &orphan);
    fixture.repo.branch("untracked", &root, false).expect("untracked branch must be created");

    let path = fixture.path.to_str().expect("test path must be UTF-8");
    let branches = list_branches(path).expect("branches must list");
    let tracked: Vec<_> = branches
        .iter()
        .filter(|branch| branch.upstream.as_deref() == Some(REMOTE_BRANCH))
        .collect();
    assert_eq!(tracked.len(), EXPECTED_TRACKED_BRANCHES);

    for branch in tracked {
        let output = Command::new("git")
            .args(["-C", path, "rev-list", "--left-right", "--count"])
            .arg(format!("{}...refs/remotes/origin/main", branch.full_name))
            .output()
            .expect("stock git must run");
        assert!(output.status.success(), "git rev-list must succeed: {output:?}");
        let stdout = String::from_utf8(output.stdout).expect("git counts must be UTF-8");
        let counts: Vec<u32> = stdout
            .split_whitespace()
            .map(|count| count.parse().expect("git count must be a number"))
            .collect();
        assert_eq!(counts.len(), 2);
        assert_eq!((branch.ahead, branch.behind), (counts[0], counts[1]), "{}", branch.name);
    }
}

#[derive(Default)]
struct WalkCalls {
    revwalk: usize,
    graph_ahead_behind: usize,
}

impl<'ast> Visit<'ast> for WalkCalls {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        match node.method.to_string().as_str() {
            "revwalk" => self.revwalk += 1,
            "graph_ahead_behind" => self.graph_ahead_behind += 1,
            _ => {}
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

#[test]
fn branch_listing_uses_one_shared_graph_walk() {
    let source = syn::parse_file(include_str!("../src/branches.rs"))
        .expect("branch implementation must parse");
    let mut calls = WalkCalls::default();
    calls.visit_file(&source);

    assert_eq!(calls.revwalk, EXPECTED_GRAPH_WALKS);
    assert_eq!(calls.graph_ahead_behind, 0);
}
