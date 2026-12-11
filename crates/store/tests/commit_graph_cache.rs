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
fn put_then_get_round_trips_commit_graph() {
    let path = scratch_path("roundtrip");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();

    let nodes = sample_graph();
    let cache_key = store::commit_graph_cache_key("repo-a", &seed_tips());
    let population = nodes.len();
    assert!(population >= 2, "fixture must contain more than one commit, got {population}");

    store::put_commit_graph(&database, &cache_key, &nodes).unwrap();
    let fetched = store::get_commit_graph(&database, &cache_key).unwrap();

    match fetched {
        Some(fetched_nodes) => {
            assert_eq!(fetched_nodes.len(), population);
            for (expected, actual) in nodes.iter().zip(fetched_nodes.iter()) {
                assert_eq!(expected.sha, actual.sha);
                assert_eq!(expected.parents, actual.parents);
                assert_eq!(expected.summary, actual.summary);
            }
        }
        None => panic!("expected a cache hit after put_commit_graph"),
    }

    drop(database);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn agent_stats_cache_round_trips_and_keeps_repositories_separate() {
    use shared_types::agent_runtime::RunKind;
    use shared_types::repository_insights::{AgentTypeRunStats, RepositoryAgentRunStats};

    let database = store::open_in_memory().unwrap();
    let stats = RepositoryAgentRunStats {
        repository_id: "/repository-one".to_owned(),
        by_agent_type: vec![AgentTypeRunStats {
            kind: RunKind::Reviewer,
            run_count: 1,
            completed_count: 1,
            failed_count: 0,
            cancelled_count: 0,
            active_count: 0,
            total_duration_ms: 100,
            measured_duration_count: 1,
            input_tokens: None,
            output_tokens: None,
            cached_input_tokens: None,
            cache_creation_input_tokens: None,
            measured_usage_count: 0,
            cost_micros_usd: None,
            measured_cost_count: 0,
        }],
    };
    let type_population = stats.by_agent_type.len();
    assert!(type_population >= 1);
    store::put_agent_run_stats_cache(&database, &stats).unwrap();
    assert_eq!(
        store::get_agent_run_stats_cache(&database, &stats.repository_id).unwrap(),
        Some(stats)
    );
    assert!(store::get_agent_run_stats_cache(&database, "/repository-two").unwrap().is_none());
}

#[test]
fn get_returns_none_on_cache_miss() {
    let path = scratch_path("miss");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();

    let cache_key = store::commit_graph_cache_key("repo-never-cached", &seed_tips());
    let fetched = store::get_commit_graph(&database, &cache_key).unwrap();
    assert!(fetched.is_none());

    drop(database);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn get_errors_on_corrupt_cache_value() {
    let path = scratch_path("corrupt");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();
    let key = store::commit_graph_cache_key("repo-corrupt", &seed_tips());

    {
        let write_txn = database.begin_write().unwrap();
        {
            let mut table = write_txn.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
            let garbage: &[u8] = b"\x01not-a-valid-bincode-payload";
            table.insert(key.as_slice(), garbage).unwrap();
        }
        write_txn.commit().unwrap();
    }

    let result = store::get_commit_graph(&database, &key);

    match result {
        Err(shared_errors::Error::Store { operation, .. }) => {
            assert_eq!(operation, "decode");
        }
        other => panic!("expected Error::Store decode failure, got {other:?}"),
    }

    drop(database);
    let _ = std::fs::remove_file(&path);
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
