use std::collections::HashMap;

use git2::{Oid, Repository, Signature, Time};
use shared_types::CommitNode;
use tempfile::TempDir;

const AUTHOR_NAME: &str = "Window Fixture";
const AUTHOR_EMAIL: &str = "window@example.test";
const REFERENCE_LOG_MESSAGE: &str = "commit graph window fixture";
const MAIN_REF: &str = "refs/heads/main";
const OLDER_CHILD_REF: &str = "refs/heads/older-child";
const MERGE_LEFT_REF: &str = "refs/heads/merge-left";
const MERGE_RIGHT_REF: &str = "refs/heads/merge-right";
const MERGE_PARENT_COUNT: usize = 2;
const BRANCH_GLOB: &str = "refs/heads/*";
const EXPECTED_COMMIT_GRAPH_NODE_CAP: usize = 5_000;
const CAP_FIXTURE_SURPLUS: usize = 25;
const ROOT_TIMESTAMP: i64 = 100;
const SHARED_PARENT_TIMESTAMP: i64 = 500;
const NEWEST_CHILD_TIMESTAMP: i64 = 900;
const OLDER_CHILD_TIMESTAMP: i64 = 200;
const CHAIN_TIMESTAMP_STEP: i64 = 60;
const NEWEST_WINDOW_INDEX: usize = 0;
const MINIMUM_SKEWED_EDGES: usize = 1;
const MINIMUM_IN_WINDOW_EDGES: usize = 1;
const MULTI_TIP_BRANCH_COUNT: usize = 6;
const MULTI_TIP_CHAIN_LENGTH: usize = 900;
const MULTI_TIP_TIMESTAMP_STRIDE: i64 = MULTI_TIP_BRANCH_COUNT as i64;
const MULTI_TIP_MINIMUM_PER_BRANCH: usize = 800;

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
fn commit_graph_orders_children_before_parents_under_committer_clock_skew() {
    let fixture = Fixture::new();
    let root = fixture.commit("root", ROOT_TIMESTAMP, &[]);
    let shared_parent = fixture.commit("shared parent", SHARED_PARENT_TIMESTAMP, &[root]);
    let newest_child = fixture.commit("newest child", NEWEST_CHILD_TIMESTAMP, &[shared_parent]);
    let older_child = fixture.commit("older child", OLDER_CHILD_TIMESTAMP, &[shared_parent]);
    fixture.reference(MAIN_REF, newest_child);
    fixture.reference(OLDER_CHILD_REF, older_child);

    let fixture_population = fixture.reachable_commit_population();
    let nodes = git_engine::get_commit_graph(fixture.path()).expect("commit graph");
    let graph_population = nodes.len();
    assert_eq!(
        graph_population, fixture_population,
        "the window must cover every reachable fixture commit"
    );

    let indices = index_by_sha(&nodes);
    let mut skewed_edges = 0usize;
    for node in &nodes {
        for parent_sha in &node.parents {
            let Some(parent_index) = indices.get(parent_sha.as_str()).copied() else { continue };
            let parent = nodes.get(parent_index).expect("in-window parent");
            if parent.committer.timestamp > node.committer.timestamp {
                skewed_edges += 1;
            }
        }
    }
    assert!(
        skewed_edges >= MINIMUM_SKEWED_EDGES,
        "fixture must carry committer clock skew, counted {skewed_edges} skewed edges"
    );

    let checked_edges = assert_children_precede_parents(&nodes, &indices);
    assert_eq!(
        checked_edges,
        graph_population - 1,
        "every fixture commit except the root must have an in-window parent edge"
    );
    assert!(
        checked_edges >= MINIMUM_IN_WINDOW_EDGES,
        "expected in-window parent edges, checked {checked_edges}"
    );

    let newest_index = window_index(&indices, newest_child).expect("newest child in window");
    let older_index = window_index(&indices, older_child).expect("older child in window");
    let shared_index = window_index(&indices, shared_parent).expect("shared parent in window");
    let root_index = window_index(&indices, root).expect("root in window");
    assert_eq!(
        newest_index, NEWEST_WINDOW_INDEX,
        "the newest tip must lead the window under the time tie-break"
    );
    assert!(older_index < shared_index, "the older child must precede its newer parent");
    assert!(shared_index < root_index, "the shared parent must precede the root");
}

#[test]
fn commit_graph_caps_the_window_at_the_newest_commits() {
    let fixture = Fixture::new();
    let chain_length = EXPECTED_COMMIT_GRAPH_NODE_CAP + CAP_FIXTURE_SURPLUS;
    let mut previous: Option<Oid> = None;
    let mut root: Option<Oid> = None;
    for step in 0..chain_length {
        let parents: Vec<Oid> = previous.into_iter().collect();
        let timestamp = ROOT_TIMESTAMP + (step as i64) * CHAIN_TIMESTAMP_STEP;
        let oid = fixture.commit(&format!("chain {step}"), timestamp, &parents);
        root = root.or(Some(oid));
        previous = Some(oid);
    }
    let tip = previous.expect("chain tip");
    let root = root.expect("chain root");
    fixture.reference(MAIN_REF, tip);

    let fixture_population = fixture.reachable_commit_population();
    let nodes = git_engine::get_commit_graph(fixture.path()).expect("commit graph");
    let graph_population = nodes.len();
    assert!(
        fixture_population > graph_population,
        "fixture must exceed the window, fixture {fixture_population} window {graph_population}"
    );
    assert_eq!(
        graph_population, EXPECTED_COMMIT_GRAPH_NODE_CAP,
        "the window must stop at the node cap"
    );

    let indices = index_by_sha(&nodes);
    assert_eq!(
        window_index(&indices, tip),
        Some(NEWEST_WINDOW_INDEX),
        "the newest commit must lead the window"
    );
    assert_eq!(
        window_index(&indices, root),
        None,
        "the oldest commit must fall outside the window"
    );

    let checked_edges = assert_children_precede_parents(&nodes, &indices);
    assert_eq!(
        checked_edges,
        graph_population - 1,
        "a linear window must expose one in-window parent edge per commit below the tip"
    );
}

#[test]
fn commit_graph_window_spans_every_divergent_branch_by_recency() {
    let fixture = Fixture::new();
    let mut tips = Vec::with_capacity(MULTI_TIP_BRANCH_COUNT);
    for branch in 0..MULTI_TIP_BRANCH_COUNT {
        let mut previous: Option<Oid> = None;
        let mut tip = None;
        for step in 0..MULTI_TIP_CHAIN_LENGTH {
            let parents: Vec<Oid> = previous.into_iter().collect();
            let timestamp =
                ROOT_TIMESTAMP + (step as i64) * MULTI_TIP_TIMESTAMP_STRIDE + branch as i64;
            let oid = fixture.commit(&format!("branch {branch} step {step}"), timestamp, &parents);
            previous = Some(oid);
            tip = Some(oid);
        }
        let tip = tip.expect("branch tip");
        fixture.reference(&format!("refs/heads/branch-{branch}"), tip);
        tips.push(tip);
    }

    let expected_total = MULTI_TIP_BRANCH_COUNT * MULTI_TIP_CHAIN_LENGTH;
    let fixture_population = fixture.reachable_commit_population();
    assert_eq!(fixture_population, expected_total, "fixture must contain every seeded commit");
    assert!(
        fixture_population > EXPECTED_COMMIT_GRAPH_NODE_CAP,
        "fixture must exceed the window cap, population {fixture_population}"
    );

    let nodes = git_engine::get_commit_graph(fixture.path()).expect("commit graph");
    assert_eq!(
        nodes.len(),
        EXPECTED_COMMIT_GRAPH_NODE_CAP,
        "the window must stop at the node cap regardless of branch count"
    );

    let indices = index_by_sha(&nodes);
    for (branch, tip) in tips.iter().enumerate() {
        assert!(
            window_index(&indices, *tip).is_some(),
            "branch {branch}'s own newest commit must survive the window"
        );
    }

    let mut per_branch_counts = [0usize; MULTI_TIP_BRANCH_COUNT];
    for node in &nodes {
        let branch = (node.committer.timestamp - ROOT_TIMESTAMP)
            .rem_euclid(MULTI_TIP_TIMESTAMP_STRIDE) as usize;
        per_branch_counts[branch] += 1;
    }
    for (branch, count) in per_branch_counts.iter().enumerate() {
        assert!(
            *count >= MULTI_TIP_MINIMUM_PER_BRANCH,
            "branch {branch} contributed only {count} of {MULTI_TIP_CHAIN_LENGTH} commits to \
             the window; a cross-branch recency merge must not let tip push order starve a \
             branch (NGG-167)"
        );
    }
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
