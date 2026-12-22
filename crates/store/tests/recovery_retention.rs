use redb::{Database, ReadableDatabase, ReadableTableMetadata, TableDefinition};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};
use std::sync::atomic::{AtomicUsize, Ordering};

struct FixtureDirectory(std::path::PathBuf);

impl FixtureDirectory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let timestamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ngg-55-{}-{timestamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn graph() -> Vec<CommitNode> {
    let signature = Signature {
        name: "fixture".into(),
        email: "fixture@example.test".into(),
        timestamp: 1,
        offset_minutes: 0,
    };
    vec![CommitNode {
        sha: "abc".into(),
        parents: vec![],
        author: signature.clone(),
        committer: signature,
        summary: "fixture".into(),
        body: None,
    }]
}

#[test]
fn missing_schema_never_defaults_mixed_durable_state() {
    const DURABLE: TableDefinition<&str, &str> = TableDefinition::new("durable_fixture");
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let database = Database::create(&path).unwrap();
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(DURABLE).unwrap();
        table.insert("draft", "irreplaceable").unwrap();
        assert_eq!(table.len().unwrap(), 1);
    }
    transaction.commit().unwrap();
    drop(database);
    assert!(matches!(
        store::open_or_create(&path),
        Err(Error::Store { operation: "missing_schema_version", .. })
    ));
    let database = Database::open(&path).unwrap();
    let transaction = database.begin_read().unwrap();
    let durable = transaction.open_table(DURABLE).unwrap();
    assert_eq!(durable.get("draft").unwrap().unwrap().value(), "irreplaceable");
}

#[test]
fn retention_evicts_in_byte_key_order_and_preserves_incoming_snapshot() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let mut nodes = graph();
    nodes[0].body = Some("x".repeat(store::REPOSITORY_CACHE_BUDGET_BYTES / 3));
    let mut keys: Vec<_> = (0..3)
        .map(|tip| store::commit_graph_cache_key("repository", &[("HEAD", &tip.to_string())]))
        .collect();
    keys.sort();
    assert_eq!(keys.len(), 3);
    for key in &keys[..2] {
        store::put_commit_graph(&database, key, &nodes).unwrap();
    }
    let transaction = database.begin_read().unwrap();
    assert_eq!(transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap().len().unwrap(), 2);
    drop(transaction);
    store::put_commit_graph(&database, &keys[2], &nodes).unwrap();
    assert!(store::get_commit_graph(&database, &keys[0]).unwrap().is_none());
    for key in &keys[1..] {
        assert!(store::get_commit_graph(&database, key).unwrap().is_some());
    }
}
