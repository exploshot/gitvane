use shared_types::{CommitNode, Signature};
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

#[test]
fn put_then_get_round_trips_commit_graph() {
    let path = scratch_path("roundtrip");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();

    let nodes = sample_graph();
    let population = nodes.len();
    assert!(population >= 2, "fixture must contain more than one commit, got {population}");

    store::put_commit_graph(&database, "repo-a", &nodes).unwrap();
    let fetched = store::get_commit_graph(&database, "repo-a").unwrap();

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
fn get_returns_none_on_cache_miss() {
    let path = scratch_path("miss");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();

    let fetched = store::get_commit_graph(&database, "repo-never-cached").unwrap();
    assert!(fetched.is_none());

    drop(database);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn get_errors_on_corrupt_cache_value() {
    let path = scratch_path("corrupt");
    let _ = std::fs::remove_file(&path);
    let database = store::open_or_create(&path).unwrap();

    {
        let write_txn = database.begin_write().unwrap();
        {
            let mut table = write_txn.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
            let key = store::commit_graph_snapshot_key("repo-corrupt");
            let garbage: &[u8] = b"\x01not-a-valid-bincode-payload";
            table.insert(key.as_slice(), garbage).unwrap();
        }
        write_txn.commit().unwrap();
    }

    let result = store::get_commit_graph(&database, "repo-corrupt");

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
fn snapshot_key_never_collides_with_per_commit_key() {
    let snapshot_key = store::commit_graph_snapshot_key("repo-a");
    let per_commit_key = store::commit_graph_cache_key("repo-a", "deadbeef");
    assert_ne!(snapshot_key, per_commit_key);
}
