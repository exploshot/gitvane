use std::collections::HashMap;

use git_engine::{
    capture_commit_graph_refs, get_commit_graph_from_snapshot,
    get_initial_commit_graph_from_snapshot_with_cache, INITIAL_COMMIT_GRAPH_NODES,
};

#[test]
fn initial_window_is_bounded_all_ref_and_topological_under_clock_skew() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let population = INITIAL_COMMIT_GRAPH_NODES + 40;
    let mut parent = None;
    for index in 0..population {
        let timestamp = if index % 7 == 0 { 20_000 } else { index as i64 };
        let signature =
            git2::Signature::new("fixture", "fixture@example.test", &git2::Time::new(timestamp, 0))
                .unwrap();
        let parents: Vec<_> = parent.iter().map(|id| repo.find_commit(*id).unwrap()).collect();
        let references: Vec<_> = parents.iter().collect();
        parent = Some(
            repo.commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &references,
            )
            .unwrap(),
        );
    }
    let signature =
        git2::Signature::new("fixture", "fixture@example.test", &git2::Time::new(30_000, 0))
            .unwrap();
    let other = repo
        .commit(Some("refs/heads/other"), &signature, &signature, "disconnected ref", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let snapshot = capture_commit_graph_refs(directory.path().to_str().unwrap()).unwrap();
    let full = get_commit_graph_from_snapshot(&snapshot).unwrap();
    assert_eq!(full.len(), population + 1);
    assert!(full.len() > INITIAL_COMMIT_GRAPH_NODES);
    let initial = get_initial_commit_graph_from_snapshot_with_cache(&snapshot, Vec::new()).unwrap();
    assert_eq!(initial.nodes.len(), INITIAL_COMMIT_GRAPH_NODES);
    assert_eq!(initial.new_nodes.len(), initial.nodes.len());
    assert!(initial.nodes.iter().any(|node| node.sha == other.to_string()));
    assert!(initial.nodes.iter().any(|node| node.sha == parent.unwrap().to_string()));
    let positions: HashMap<_, _> =
        initial.nodes.iter().enumerate().map(|(index, node)| (node.sha.as_str(), index)).collect();
    assert_eq!(positions.len(), initial.nodes.len());
    let mut checked_edges = 0;
    for (child_index, node) in initial.nodes.iter().enumerate() {
        for parent in &node.parents {
            if let Some(parent_index) = positions.get(parent.as_str()) {
                assert!(child_index < *parent_index);
                checked_edges += 1;
            }
        }
    }
    assert!(checked_edges > 0);
    let warm = get_initial_commit_graph_from_snapshot_with_cache(&snapshot, full).unwrap();
    assert_eq!(
        serde_json::to_value(&warm.nodes).unwrap(),
        serde_json::to_value(&initial.nodes).unwrap()
    );
    assert!(warm.new_nodes.is_empty());
}
