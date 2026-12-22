use shared_types::{CommitNode, Signature};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;

fn scratch_path(name: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    path.push(format!("ngg-store-test-commit-graph-{name}-{}.redb", std::process::id()));
    path
}

fn signature(name: &str) -> Signature {
    Signature {
        name: name.to_string(),
        email: format!("{name}@example.test"),
        timestamp: 1_700_000_000,
        offset_minutes: 0,
    }
}

fn commit_node(sha: &str, parents: Vec<String>) -> CommitNode {
    CommitNode {
        sha: sha.to_string(),
        parents,
        author: signature("author"),
        committer: signature("committer"),
        summary: format!("summary {sha}"),
        body: None,
    }
}

fn sample_graph() -> Vec<CommitNode> {
    vec![
        commit_node("c1", vec![]),
        commit_node("c2", vec!["c1".to_string()]),
        commit_node("c3", vec!["c2".to_string()]),
    ]
}

fn seed_tips() -> [(&'static str, &'static str); 2] {
    [("HEAD", "c3"), ("refs/remotes/origin/main", "c2")]
}

#[test]
fn cache_key_tracks_every_seed_tip_and_is_stable() {
    let seed_tips = seed_tips();
    let seed_tip_population = seed_tips.len();
    let stable_key = store::commit_graph_cache_key("repo-a", &seed_tips);
    let reordered_key = store::commit_graph_cache_key("repo-a", &[seed_tips[1], seed_tips[0]]);
    assert_eq!(stable_key, reordered_key);

    let mut key_set = HashSet::new();
    assert!(key_set.insert(stable_key));
    for tip_index in 0..seed_tip_population {
        let mut changed_seed_tips = seed_tips;
        changed_seed_tips[tip_index].1 = "changed-target";
        let changed_key = store::commit_graph_cache_key("repo-a", &changed_seed_tips);
        assert!(key_set.insert(changed_key));
    }

    let expected_key_population = seed_tip_population + 1;
    let actual_key_population = key_set.len();
    assert_eq!(actual_key_population, expected_key_population);
}

#[test]
fn cache_miss_writes_through_then_hits() {
    let path = scratch_path("write-through");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();
    let nodes = sample_graph();
    let node_population = nodes.len();
    assert!(
        node_population >= 2,
        "fixture must contain more than one commit, got {node_population}"
    );
    let cache_key = store::commit_graph_cache_key("repo-a", &seed_tips());
    let compute_calls = Cell::new(0);

    let first = store::get_or_compute_commit_graph(&database, &cache_key, || {
        compute_calls.set(compute_calls.get() + 1);
        Ok(nodes.clone())
    })
    .unwrap();
    let second = store::get_or_compute_commit_graph(&database, &cache_key, || {
        compute_calls.set(compute_calls.get() + 1);
        Ok(nodes.clone())
    })
    .unwrap();

    let expected_compute_call_count = 1;
    let actual_compute_call_count = compute_calls.get();
    assert_eq!(actual_compute_call_count, expected_compute_call_count);
    assert_eq!(first.len(), node_population);
    assert_eq!(second.len(), node_population);

    drop(database);
    let _ = std::fs::remove_file(&path);
}
