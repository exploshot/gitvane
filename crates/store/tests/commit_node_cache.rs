use std::collections::BTreeMap;

use redb::{Database, ReadableTable, ReadableTableMetadata};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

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
fn repeated_node_and_snapshot_writes_do_not_inflate_accounting() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let nodes: Vec<_> = (0..10).map(node).collect();
    assert!(nodes.len() > 1);
    let snapshot = store::commit_graph_cache_key("repository", &[]);
    for _ in 0..3 {
        store::put_cached_commit_nodes(&database, "repository", &nodes).unwrap();
        store::put_commit_graph(&database, &snapshot, &nodes).unwrap();
        assert_eq!(assert_accounting(&database), nodes.len() + 1);
    }
    let mut smaller = nodes.clone();
    smaller.truncate(1);
    store::put_commit_graph(&database, &snapshot, &smaller).unwrap();
    assert_eq!(assert_accounting(&database), nodes.len() + 1);
}

#[test]
fn node_retention_enforces_shared_repository_and_global_budgets() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let repository_count =
        store::GLOBAL_CACHE_BUDGET_BYTES / store::REPOSITORY_CACHE_BUDGET_BYTES + 2;
    let mut attempted_bytes = 0;
    for repository in 0..repository_count {
        let repository = format!("repository-{repository}");
        for number in 0..4 {
            let mut node = node(number);
            node.body = Some("x".repeat(store::REPOSITORY_CACHE_BUDGET_BYTES / 3));
            attempted_bytes += node.body.as_ref().unwrap().len();
            store::put_cached_commit_nodes(&database, &repository, &[node.clone()]).unwrap();
            assert_eq!(
                store::get_cached_commit_nodes(&database, &repository, &[node.sha.clone()])
                    .unwrap()
                    .len(),
                1
            );
            assert_accounting(&database);
        }
        let snapshot = store::commit_graph_cache_key(&repository, &[]);
        store::put_commit_graph(&database, &snapshot, &[node(10)]).unwrap();
        assert_accounting(&database);
    }
    assert!(attempted_bytes > store::GLOBAL_CACHE_BUDGET_BYTES);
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

#[test]
fn corrupt_node_encoding_and_identity_are_visible_errors() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let original = node(1);
    store::put_cached_commit_nodes(&database, "repository", std::slice::from_ref(&original))
        .unwrap();
    let transaction = database.begin_read().unwrap();
    let table = transaction.open_table(store::COMMIT_NODE_CACHE_TABLE).unwrap();
    assert_eq!(table.len().unwrap(), 1);
    let key = table.iter().unwrap().next().unwrap().unwrap().0.value().to_vec();
    drop(table);
    drop(transaction);
    let mut wrong_identity = vec![1];
    wrong_identity.extend(bincode::serialize(&node(2)).unwrap());
    for (payload, operation) in [
        (vec![255, 1], "decode"),
        (vec![1, 1], "decode"),
        (wrong_identity, "node_identity_mismatch"),
    ] {
        let transaction = database.begin_write().unwrap();
        transaction
            .open_table(store::COMMIT_NODE_CACHE_TABLE)
            .unwrap()
            .insert(key.as_slice(), payload.as_slice())
            .unwrap();
        transaction.commit().unwrap();
        let result = store::get_cached_commit_nodes(
            &database,
            "repository",
            std::slice::from_ref(&original.sha),
        );
        assert!(
            matches!(result, Err(Error::Store { operation: actual, .. }) if actual == operation)
        );
    }
}

#[test]
fn version_four_migration_preserves_all_durable_rows_and_resets_only_cache() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("state.redb");
    let database = Database::create(&path).unwrap();
    let transaction = database.begin_write().unwrap();
    {
        let mut meta = transaction.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 4).unwrap();
        for definition in [
            store::APP_SETTINGS_TABLE,
            store::WORKSPACE_SESSION_TABLE,
            store::WORKTREE_VIEW_STATE_TABLE,
        ] {
            let mut table = transaction.open_table(definition).unwrap();
            table.insert("retained", b"durable bytes".as_slice()).unwrap();
            assert_eq!(table.len().unwrap(), 1);
        }
        let mut cache = transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
        cache.insert(b"legacy".as_slice(), b"cache".as_slice()).unwrap();
        assert_eq!(cache.len().unwrap(), 1);
    }
    transaction.commit().unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let transaction = database.begin_read().unwrap();
    let expected_tables = store::durable_table_registry();
    assert!(expected_tables.len() >= 4);
    assert_eq!(transaction.list_tables().unwrap().count(), expected_tables.len());
    assert_eq!(transaction.open_table(store::PROVIDER_PROFILES_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(
        transaction.open_table(store::AUTHORIZED_REPOSITORY_TABLE).unwrap().len().unwrap(),
        0
    );
    for definition in [
        store::APP_SETTINGS_TABLE,
        store::WORKSPACE_SESSION_TABLE,
        store::WORKTREE_VIEW_STATE_TABLE,
    ] {
        let table = transaction.open_table(definition).unwrap();
        assert_eq!(table.len().unwrap(), 1);
        assert_eq!(table.get("retained").unwrap().unwrap().value(), b"durable bytes");
    }
    assert_eq!(transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(transaction.open_table(store::COMMIT_NODE_CACHE_TABLE).unwrap().len().unwrap(), 0);
    assert_eq!(
        transaction
            .open_table(store::META_TABLE)
            .unwrap()
            .get(store::SCHEMA_VERSION_KEY)
            .unwrap()
            .unwrap()
            .value(),
        store::SCHEMA_VERSION
    );
    drop(transaction);
    store::put_cached_commit_nodes(&database, "repository", &[node(1)]).unwrap();
    assert_eq!(assert_accounting(&database), 1);
}
