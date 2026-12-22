use std::collections::HashMap;

use git2::{Oid, Repository, Signature, Time};
use shared_types::CommitNode;
use tempfile::TempDir;

const AUTHOR_NAME: &str = "Window Fixture";
const AUTHOR_EMAIL: &str = "window@example.test";
const REFERENCE_LOG_MESSAGE: &str = "commit graph window fixture";
const MAIN_REF: &str = "refs/heads/main";
const MERGE_LEFT_REF: &str = "refs/heads/merge-left";
const MERGE_RIGHT_REF: &str = "refs/heads/merge-right";
const MERGE_PARENT_COUNT: usize = 2;
const BRANCH_GLOB: &str = "refs/heads/*";
const EXPECTED_COMMIT_GRAPH_NODE_CAP: usize = 5_000;
const ROOT_TIMESTAMP: i64 = 100;
const SHARED_PARENT_TIMESTAMP: i64 = 500;
const NEWEST_CHILD_TIMESTAMP: i64 = 900;
const OLDER_CHILD_TIMESTAMP: i64 = 200;
const CHAIN_TIMESTAMP_STEP: i64 = 60;

struct Fixture {
    repo: Repository,
    directory: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("temporary directory");
        let repo = Repository::init(directory.path()).expect("repository");
        Self { repo, directory }
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().expect("UTF-8 path")
    }

    fn commit(&self, message: &str, timestamp: i64, parents: &[Oid]) -> Oid {
        let time = Time::new(timestamp, 0);
        let signature = Signature::new(AUTHOR_NAME, AUTHOR_EMAIL, &time).expect("signature");
        let tree_oid = self.repo.treebuilder(None).expect("tree builder").write().expect("tree");
        let tree = self.repo.find_tree(tree_oid).expect("tree object");
        let parent_commits: Vec<_> =
            parents.iter().map(|oid| self.repo.find_commit(*oid).expect("parent commit")).collect();
        let parent_refs: Vec<_> = parent_commits.iter().collect();
        self.repo
            .commit(None, &signature, &signature, message, &tree, &parent_refs)
            .expect("commit")
    }

    fn reference(&self, name: &str, oid: Oid) {
        self.repo.reference(name, oid, true, REFERENCE_LOG_MESSAGE).expect("reference");
    }

    fn reachable_commit_population(&self) -> usize {
        let mut revwalk = self.repo.revwalk().expect("revwalk");
        revwalk.push_glob(BRANCH_GLOB).expect("branch glob");
        revwalk.count()
    }
}

fn index_by_sha(nodes: &[CommitNode]) -> HashMap<&str, usize> {
    nodes.iter().enumerate().map(|(index, node)| (node.sha.as_str(), index)).collect()
}

fn window_index(indices: &HashMap<&str, usize>, oid: Oid) -> Option<usize> {
    indices.get(oid.to_string().as_str()).copied()
}

fn assert_children_precede_parents(nodes: &[CommitNode], indices: &HashMap<&str, usize>) -> usize {
    let mut checked_edges = 0usize;
    for (child_index, node) in nodes.iter().enumerate() {
        for parent_sha in &node.parents {
            let Some(parent_index) = indices.get(parent_sha.as_str()).copied() else { continue };
            checked_edges += 1;
            assert!(
                child_index < parent_index,
                "commit {} at row {child_index} must precede parent at row {parent_index}",
                node.sha
            );
        }
    }
    checked_edges
}

#[test]
fn commit_graph_orders_a_skewed_merge_before_both_parents_at_the_window_boundary() {
    let fixture = Fixture::new();
    let root = fixture.commit("merge root", ROOT_TIMESTAMP, &[]);
    let left = fixture.commit("left branch", SHARED_PARENT_TIMESTAMP, &[root]);
    let right =
        fixture.commit("right branch", SHARED_PARENT_TIMESTAMP + CHAIN_TIMESTAMP_STEP, &[root]);
    let merge = fixture.commit("two-parent merge", OLDER_CHILD_TIMESTAMP, &[left, right]);
    assert_eq!(
        fixture.repo.find_commit(merge).expect("merge commit").parent_count(),
        MERGE_PARENT_COUNT
    );
    let descendant_count = EXPECTED_COMMIT_GRAPH_NODE_CAP - MERGE_PARENT_COUNT - 1;
    let mut tip = merge;
    for step in 0..descendant_count {
        let timestamp = NEWEST_CHILD_TIMESTAMP + (step as i64) * CHAIN_TIMESTAMP_STEP;
        tip = fixture.commit(&format!("merge descendant {step}"), timestamp, &[tip]);
    }
    fixture.reference(MAIN_REF, tip);
    fixture.reference(MERGE_LEFT_REF, left);
    fixture.reference(MERGE_RIGHT_REF, right);

    let fixture_population = fixture.reachable_commit_population();
    assert_eq!(fixture_population, EXPECTED_COMMIT_GRAPH_NODE_CAP + 1);
    let nodes = git_engine::get_commit_graph(fixture.path()).expect("commit graph");
    assert_eq!(nodes.len(), EXPECTED_COMMIT_GRAPH_NODE_CAP);
    assert!(fixture_population > nodes.len());
    let indices = index_by_sha(&nodes);
    assert_eq!(
        window_index(&indices, root),
        None,
        "the shared ancestor must fall outside the window"
    );
    let merge_index = window_index(&indices, merge).expect("merge in window");
    assert_eq!(
        merge_index, descendant_count,
        "the merge must occupy the last child row before the two boundary parents"
    );
    let merge_node = &nodes[merge_index];
    assert_eq!(merge_node.parents, [left.to_string(), right.to_string()]);
    for parent in [left, right] {
        let parent_index = window_index(&indices, parent).expect("both merge parents in window");
        assert!(merge_index < parent_index, "merge must precede each of its actual parents");
        assert!(
            nodes[parent_index].committer.timestamp > merge_node.committer.timestamp,
            "both parent edges must exercise committer clock skew"
        );
    }
    assert_eq!(
        assert_children_precede_parents(&nodes, &indices),
        descendant_count + MERGE_PARENT_COUNT
    );
}
