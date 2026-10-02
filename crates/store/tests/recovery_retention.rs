use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use redb::{Database, ReadableTable, ReadableTableMetadata, StorageBackend, TableDefinition};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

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
fn cache_schema_rejects_values_without_a_byte_index() {
    for table in [store::COMMIT_GRAPH_CACHE_TABLE, store::COMMIT_NODE_CACHE_TABLE] {
        for missing_total in [false, true] {
            let directory = FixtureDirectory::new();
            let path = directory.path().join("state.redb");
            let database = store::open_or_create(&path).unwrap();
            let transaction = database.begin_write().unwrap();
            transaction
                .open_table(table)
                .unwrap()
                .insert(b"legacy".as_slice(), b"payload".as_slice())
                .unwrap();
            assert_eq!(
                transaction.open_table(store::CACHE_ENTRY_BYTES_TABLE).unwrap().len().unwrap(),
                0
            );
            assert_eq!(
                transaction.open_table(store::CACHE_TOTAL_BYTES_TABLE).unwrap().len().unwrap(),
                1
            );
            if missing_total {
                transaction
                    .open_table(store::CACHE_TOTAL_BYTES_TABLE)
                    .unwrap()
                    .remove(b"".as_slice())
                    .unwrap();
            }
            transaction.commit().unwrap();
            drop(database);
            assert!(matches!(
                store::open_or_create(&path),
                Err(Error::Store { operation: "retention_index_missing", .. })
            ));
        }
    }
}

fn operations(read: &store::CommitGraphRead) -> Vec<&str> {
    assert!(!read.nodes.is_empty());
    assert!(!read.diagnostics.is_empty());
    read.diagnostics
        .iter()
        .map(|error| match error.as_ref() {
            Error::Store { operation, .. } => *operation,
            other => panic!("unexpected diagnostic {other:?}"),
        })
        .collect()
}

fn corrupt_value_recovers(bytes: &[u8]) {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let key = store::commit_graph_cache_key("repository", &[]);
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
        table.insert(key.as_slice(), bytes).unwrap();
        assert_eq!(table.len().unwrap(), 1);
    }
    transaction.commit().unwrap();
    let recovered =
        store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
    assert!(operations(&recovered).contains(&"decode"));
    let cached = store::get_commit_graph(&database, &key).unwrap().unwrap();
    assert_eq!(cached.len(), recovered.nodes.len());
}

#[test]
fn corrupt_entry_reconstructs_with_typed_diagnostic() {
    corrupt_value_recovers(b"\x01invalid");
}

#[test]
fn wrong_version_entry_reconstructs_with_typed_diagnostic() {
    corrupt_value_recovers(b"\xffinvalid");
}

#[test]
fn interrupted_write_reconstructs_with_cache_absence_diagnostic() {
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let database = store::open_or_create(&path).unwrap();
    let key = store::commit_graph_cache_key("repository", &[]);
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
        table.insert(key.as_slice(), b"uncommitted".as_slice()).unwrap();
        assert_eq!(table.len().unwrap(), 1);
    }
    transaction.abort().unwrap();
    drop(database);
    let database = store::open_or_create(&path).unwrap();
    let read = store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
    assert!(operations(&read).contains(&"reconstruct_cache_miss"));
}

#[derive(Debug)]
struct FailingBackend {
    inner: redb::backends::InMemoryBackend,
    fail: Arc<AtomicBool>,
    kind: io::ErrorKind,
    failures: Arc<AtomicUsize>,
}

impl FailingBackend {
    fn check_write(&self) -> io::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            self.failures.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::new(self.kind, "injected storage failure"))
        } else {
            Ok(())
        }
    }
}

impl StorageBackend for FailingBackend {
    fn len(&self) -> io::Result<u64> {
        self.inner.len()
    }

    fn read(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        self.inner.read(offset, len)
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        self.check_write()?;
        self.inner.set_len(len)
    }

    fn sync_data(&self, eventual: bool) -> io::Result<()> {
        self.check_write()?;
        self.inner.sync_data(eventual)
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        self.check_write()?;
        self.inner.write(offset, data)
    }
}

fn write_failure_recovers(kind: io::ErrorKind) {
    let fail = Arc::new(AtomicBool::new(false));
    let failures = Arc::new(AtomicUsize::new(0));
    let database = Database::builder()
        .create_with_backend(FailingBackend {
            inner: redb::backends::InMemoryBackend::new(),
            fail: fail.clone(),
            kind,
            failures: failures.clone(),
        })
        .unwrap();
    let transaction = database.begin_write().unwrap();
    transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
    transaction.open_table(store::CACHE_ENTRY_BYTES_TABLE).unwrap();
    transaction
        .open_table(store::CACHE_TOTAL_BYTES_TABLE)
        .unwrap()
        .insert(b"".as_slice(), 0)
        .unwrap();
    transaction.commit().unwrap();
    fail.store(true, Ordering::SeqCst);
    let key = store::commit_graph_cache_key("repository", &[]);
    let read = store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
    assert!(failures.load(Ordering::SeqCst) > 0);
    assert!(operations(&read).iter().any(|operation| *operation != "reconstruct_cache_miss"));
    assert_eq!(read.nodes[0].sha, "abc");
    fail.store(false, Ordering::SeqCst);
}

#[test]
fn read_only_error_degrades_to_reconstructed_graph() {
    write_failure_recovers(io::ErrorKind::PermissionDenied);
}

#[test]
fn disk_full_error_degrades_to_reconstructed_graph() {
    write_failure_recovers(io::ErrorKind::StorageFull);
}

#[test]
fn concurrent_misses_coalesce() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let key = store::commit_graph_cache_key("repository", &[]);
    let workers = std::thread::available_parallelism().unwrap().get().clamp(4, 16);
    let barrier = Barrier::new(workers);
    let calls = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    store::get_or_compute_commit_graph_report(&database, &key, || {
                        calls.fetch_add(1, Ordering::SeqCst);
                        Ok(graph())
                    })
                    .unwrap()
                })
            })
            .collect();
        assert_eq!(handles.len(), workers);
        for handle in handles {
            assert_eq!(handle.join().unwrap().nodes.len(), graph().len());
        }
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn retention_holds_budgets_across_repeated_ref_changes() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let mut nodes = graph();
    nodes[0].body = Some("x".repeat(store::REPOSITORY_CACHE_BUDGET_BYTES / 3));
    let repositories = 2 * store::GLOBAL_CACHE_BUDGET_BYTES / store::REPOSITORY_CACHE_BUDGET_BYTES;
    let rounds = 4;
    let mut inserted = BTreeMap::new();
    let mut attempted_bytes = 0;
    for round in 0..rounds {
        for repository in 0..repositories {
            let repository = format!("repository-{repository}");
            let tip = round.to_string();
            let key = store::commit_graph_cache_key(&repository, &[("HEAD", &tip)]);
            store::put_commit_graph(&database, &key, &nodes).unwrap();
            attempted_bytes += key.len() + bincode::serialize(&nodes).unwrap().len() + 1;
            inserted.insert(key.clone(), repository);
            let transaction = database.begin_read().unwrap();
            let table = transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
            assert!(table.len().unwrap() > 0);
            assert!(table.get(key.as_slice()).unwrap().is_some());
            let mut totals = BTreeMap::<String, usize>::new();
            for entry in table.iter().unwrap() {
                let (key, value) = entry.unwrap();
                let repository = inserted.get(key.value()).unwrap();
                *totals.entry(repository.clone()).or_default() +=
                    key.value().len() + value.value().len();
            }
            assert!(!totals.is_empty());
            assert!(totals.values().sum::<usize>() <= store::GLOBAL_CACHE_BUDGET_BYTES);
            assert!(totals.values().all(|bytes| *bytes <= store::REPOSITORY_CACHE_BUDGET_BYTES));
        }
    }
    assert_eq!(inserted.len(), repositories * rounds);
    assert!(attempted_bytes > store::GLOBAL_CACHE_BUDGET_BYTES);
}

#[test]
fn migration_preserves_durable_tables_while_discarding_cache() {
    const DURABLE: TableDefinition<&str, &str> = TableDefinition::new("durable_fixture");
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let database = Database::create(&path).unwrap();
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(DURABLE).unwrap();
        table.insert("draft", "irreplaceable").unwrap();
        assert_eq!(table.len().unwrap(), 1);
        let mut meta = transaction.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 1).unwrap();
        let mut cache = transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap();
        cache.insert(b"legacy".as_slice(), b"cache".as_slice()).unwrap();
        assert_eq!(cache.len().unwrap(), 1);
    }
    transaction.commit().unwrap();
    drop(database);
    let durable = store::open_for_durable_migration(&path).unwrap();
    let sql = store::open_app_sql_store(directory.path()).unwrap();
    store::migrate_legacy_durable_state(&durable, &sql, &path).unwrap();
    drop(sql);
    drop(durable);

    let database = store::open_or_create(&path).unwrap();
    let transaction = database.begin_read().unwrap();
    let durable = transaction.open_table(DURABLE).unwrap();
    assert_eq!(durable.len().unwrap(), 1);
    assert_eq!(durable.get("draft").unwrap().unwrap().value(), "irreplaceable");
    assert_eq!(transaction.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap().len().unwrap(), 0);
}

#[test]
fn reconstruction_failure_is_never_graph_success() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let key = store::commit_graph_cache_key("repository", &[]);
    let calls = AtomicUsize::new(0);
    let result = store::get_or_compute_commit_graph_report(&database, &key, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Err(Error::Git { operation: "fixture", detail: "invalid graph".into() })
    });
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(matches!(result, Err(Error::Git { .. })));
    assert!(store::get_commit_graph(&database, &key).unwrap().is_none());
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
