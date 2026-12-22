use redb::ReadableDatabase;
use redb::{Database, ReadableTable, ReadableTableMetadata};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};
use std::collections::BTreeMap;

fn node(number: usize) -> CommitNode {
    let signature = Signature {
        name: "author".into(),
        email: "author@example.test".into(),
        timestamp: 17,
        offset_minutes: 60,
    };
    CommitNode {
        sha: format!("{number:040x}"),
        parents: vec![format!("{:040x}", number + 1)],
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {number}"),
        body: Some("body".into()),
    }
}

fn assert_accounting(database: &Database) -> usize {
    let transaction = database.begin_read().unwrap();
    let index = transaction.open_table(store::CACHE_ENTRY_BYTES_TABLE).unwrap();
    let totals = transaction.open_table(store::CACHE_TOTAL_BYTES_TABLE).unwrap();
    let mut expected = BTreeMap::<Vec<u8>, u64>::new();
    let mut global = 0;
    let mut population = 0;
    for entry in index.iter().unwrap() {
        let (key, value) = entry.unwrap();
        let key = key.value();
        let definition = match key[32] {
            0 => store::COMMIT_GRAPH_CACHE_TABLE,
            1 => store::COMMIT_NODE_CACHE_TABLE,
            other => panic!("unknown cache kind {other}"),
        };
        let values = transaction.open_table(definition).unwrap();
        let payload = values.get(&key[33..]).unwrap().unwrap();
        let bytes = key[33..].len() + payload.value().len() + key.len() + size_of::<u64>();
        assert_eq!(value.value(), bytes as u64);
        *expected.entry(key[..32].to_vec()).or_default() += value.value();
        global += value.value();
        population += 1;
    }
    assert!(population > 0);
    assert!(!expected.is_empty());
    assert!(global <= store::GLOBAL_CACHE_BUDGET_BYTES as u64);
    assert_eq!(totals.get(b"".as_slice()).unwrap().unwrap().value(), global);
    assert_eq!(totals.len().unwrap(), expected.len() as u64 + 1);
    for (repository, bytes) in expected {
        assert!(bytes <= store::REPOSITORY_CACHE_BUDGET_BYTES as u64);
        assert_eq!(totals.get(repository.as_slice()).unwrap().unwrap().value(), bytes);
    }
    population
}

#[test]
fn immutable_nodes_survive_ref_changes_and_reopening_without_cross_repository_hits() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.redb");
    let nodes: Vec<_> = (0..3).map(node).collect();
    assert!(nodes.len() > 1);
    {
        let database = store::open_or_create(&path).unwrap();
        store::put_cached_commit_nodes(&database, "repository", &nodes).unwrap();
        let snapshot = store::commit_graph_cache_key("repository", &[("refs/heads/topic", "old")]);
        store::put_commit_graph(&database, &snapshot, &nodes).unwrap();
        assert_eq!(assert_accounting(&database), nodes.len() + 1);
    }
    let database = store::open_or_create(&path).unwrap();
    let moved = store::commit_graph_cache_key("repository", &[("refs/heads/topic", "new")]);
    assert!(store::get_commit_graph(&database, &moved).unwrap().is_none());
    let cached_repository =
        store::get_repository_cached_commit_nodes(&database, "repository").unwrap();
    assert_eq!(cached_repository.len(), nodes.len());
    assert!(store::get_repository_cached_commit_nodes(&database, "other").unwrap().is_empty());
    let requested = vec![nodes[2].sha.clone(), node(99).sha, nodes[0].sha.clone()];
    let cached = store::get_cached_commit_nodes(&database, "repository", &requested).unwrap();
    assert_eq!(cached.len(), 2);
    assert_eq!(cached[0].sha, nodes[2].sha);
    assert_eq!(cached[1].sha, nodes[0].sha);
    assert_eq!(cached[0].parents, nodes[2].parents);
    assert_eq!(cached[0].body, nodes[2].body);
    assert!(store::get_cached_commit_nodes(&database, "other", &requested).unwrap().is_empty());
}

#[test]
fn conflicting_metadata_aborts_the_entire_node_batch() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let original = node(1);
    store::put_cached_commit_nodes(&database, "repository", std::slice::from_ref(&original))
        .unwrap();
    let mut conflict = original.clone();
    conflict.summary = "different".into();
    let incoming = node(2);
    assert!(matches!(
        store::put_cached_commit_nodes(&database, "repository", &[incoming.clone(), conflict]),
        Err(Error::Store { operation: "node_identity_conflict", .. })
    ));
    let cached = store::get_cached_commit_nodes(
        &database,
        "repository",
        &[incoming.sha, original.sha.clone()],
    )
    .unwrap();
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].summary, original.summary);
    assert_eq!(assert_accounting(&database), 1);
}
