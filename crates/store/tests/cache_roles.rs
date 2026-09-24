use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use redb::ReadableTable;
use shared_types::{CommitNode, Signature};

const CHILD_ROOT: &str = "NGG473_CACHE_CHILD_ROOT";
const CHILD_ROLE: &str = "NGG473_CACHE_CHILD_ROLE";
const CHILD_OPERATION: &str = "NGG473_CACHE_CHILD_OPERATION";

const _: () = assert!(
    store::COMMIT_INDEX_MAX_BYTES * store::COMMIT_INDEX_MAX_NAMESPACES
        > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);

#[derive(serde::Serialize, serde::Deserialize)]
struct ColdReceipt {
    nodes: Vec<CommitNode>,
    operation: String,
    table: String,
    detail: String,
}

struct ChildGuard {
    child: Child,
    finished: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn graph() -> Vec<CommitNode> {
    let signature = Signature {
        name: "cache-fixture".to_owned(),
        email: "cache-fixture@example.test".to_owned(),
        timestamp: 1_700_000_000,
        offset_minutes: 0,
    };
    vec![
        CommitNode {
            sha: "cache-a".to_owned(),
            parents: Vec::new(),
            author: signature.clone(),
            committer: signature.clone(),
            summary: "first".to_owned(),
            body: None,
        },
        CommitNode {
            sha: "cache-b".to_owned(),
            parents: vec!["cache-a".to_owned()],
            author: signature.clone(),
            committer: signature,
            summary: "second".to_owned(),
            body: Some("second body".to_owned()),
        },
    ]
}

fn assert_graph_matches(actual: &[CommitNode], expected: &[CommitNode]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert_eq!(actual.sha, expected.sha);
        assert_eq!(actual.parents, expected.parents);
        assert_eq!(actual.author.name, expected.author.name);
        assert_eq!(actual.author.email, expected.author.email);
        assert_eq!(actual.author.timestamp, expected.author.timestamp);
        assert_eq!(actual.author.offset_minutes, expected.author.offset_minutes);
        assert_eq!(actual.committer.name, expected.committer.name);
        assert_eq!(actual.committer.email, expected.committer.email);
        assert_eq!(actual.committer.timestamp, expected.committer.timestamp);
        assert_eq!(actual.committer.offset_minutes, expected.committer.offset_minutes);
        assert_eq!(actual.summary, expected.summary);
        assert_eq!(actual.body, expected.body);
    }
}

fn cache_miss_signature(
    diagnostics: &[std::sync::Arc<shared_errors::Error>],
) -> (&'static str, &str, &str) {
    assert_eq!(diagnostics.len(), 1);
    match diagnostics[0].as_ref() {
        shared_errors::Error::Store { operation, table, detail } => (*operation, table, detail),
        error => panic!("unexpected cache diagnostic: {error:?}"),
    }
}

fn cache_files(root: &std::path::Path) -> Vec<String> {
    let mut files: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("cache-") && name.ends_with(".redb"))
        .collect();
    files.sort();
    files
}

fn legacy_shared_cache(path: &std::path::Path) {
    let database = redb::Database::create(path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 12).unwrap();
    }
    drop(write.open_table(store::COMMIT_GRAPH_CACHE_TABLE).unwrap());
    drop(write.open_table(store::COMMIT_NODE_CACHE_TABLE).unwrap());
    drop(write.open_table(store::CACHE_ENTRY_BYTES_TABLE).unwrap());
    {
        let mut totals = write.open_table(store::CACHE_TOTAL_BYTES_TABLE).unwrap();
        totals.insert(&[][..], 0).unwrap();
    }
    write.commit().unwrap();
    store::put_commit_graph(&database, &store::commit_graph_cache_key("legacy", &[]), &graph())
        .unwrap();
}

fn legacy_shared_cache_with_identity_table(path: &std::path::Path, populated: bool) {
    legacy_shared_cache(path);
    let database = redb::Database::create(path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut meta = write.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, 13).unwrap();
    }
    {
        let mut identity = write.open_table(store::CACHE_IDENTITY_TABLE).unwrap();
        if populated {
            identity.insert("role", "cli").unwrap();
            identity.insert("instance", "00000000000000000000000000000000").unwrap();
        }
    }
    write.commit().unwrap();
}

fn cache_total(database: &store::StoreHandle) -> u64 {
    let read = database.begin_read().unwrap();
    let table = read.open_table(store::CACHE_TOTAL_BYTES_TABLE).unwrap();
    let total = table.get(&[][..]).unwrap().unwrap().value();
    total
}

fn child_instance() -> store::CacheInstance {
    match std::env::var(CHILD_ROLE).as_deref() {
        Ok("cli") => store::CacheInstance::cli().unwrap(),
        Ok("daemon") => store::CacheInstance::daemon().unwrap(),
        other => panic!("unexpected cache child role: {other:?}"),
    }
}

fn run_child_if_requested() -> bool {
    let Some(root) = std::env::var_os(CHILD_ROOT) else {
        return false;
    };
    let (database, cleanup) =
        store::open_cache_store(std::path::Path::new(&root), &child_instance()).unwrap();
    if std::env::var(CHILD_OPERATION).as_deref() == Ok("cold-warm") {
        let key = store::commit_graph_cache_key("cold-warm", &[]);
        let cold =
            store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
        let (operation, table, detail) = cache_miss_signature(&cold.diagnostics);
        let receipt = ColdReceipt {
            nodes: cold.nodes,
            operation: operation.to_owned(),
            table: table.to_owned(),
            detail: detail.to_owned(),
        };
        println!("cold:{}", serde_json::to_string(&receipt).unwrap());
        return true;
    }
    assert!(cleanup.retained_active <= 1);
    let key = store::commit_graph_cache_key("cache-child", &[]);
    store::put_commit_graph(&database, &key, &graph()).unwrap();
    println!("ready:{}:{}", cleanup.removed_inactive, cleanup.retained_active);
    std::io::stdout().flush().unwrap();
    let mut signal = [0];
    std::io::stdin().read_exact(&mut signal).unwrap();
    true
}

fn run_cold_child(root: &std::path::Path) -> String {
    let output = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("cache_roles_are_process_scoped_and_cleanup_retains_live_owner")
        .arg("--nocapture")
        .env(CHILD_ROOT, root)
        .env(CHILD_ROLE, "daemon")
        .env(CHILD_OPERATION, "cold-warm")
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

fn spawn_child(root: &std::path::Path, role: &str) -> ChildGuard {
    let child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("cache_roles_are_process_scoped_and_cleanup_retains_live_owner")
        .arg("--nocapture")
        .env(CHILD_ROOT, root)
        .env(CHILD_ROLE, role)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    ChildGuard { child, finished: false }
}

fn await_ready(child: &mut ChildGuard) -> String {
    let stdout = child.child.stdout.take().unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let line = line.unwrap();
            if line.starts_with("ready:") && sender.send(line).is_err() {
                return;
            }
        }
    });
    let ready = receiver.recv_timeout(Duration::from_secs(4)).unwrap();
    assert!(ready.starts_with("ready:"), "child did not open cache: {ready}");
    ready
}

fn finish_child(child: &mut ChildGuard) {
    child.child.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = child.child.try_wait().unwrap() {
            assert!(status.success());
            child.finished = true;
            return;
        }
        assert!(std::time::Instant::now() < deadline, "child did not exit");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn cache_roles_are_process_scoped_and_cleanup_retains_live_owner() {
    if run_child_if_requested() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let gui = store::CacheInstance::gui();
    assert_eq!(store::CacheInstance::cli().unwrap(), store::CacheInstance::cli().unwrap());
    assert_eq!(store::CacheInstance::daemon().unwrap(), store::CacheInstance::daemon().unwrap());
    let (gui_database, gui_cleanup) = store::open_cache_store(root.path(), &gui).unwrap();
    assert_eq!(gui_cleanup.removed_inactive, 0);
    assert_eq!(gui_cleanup.retained_active, 0);

    let mut daemon = spawn_child(root.path(), "daemon");
    let ready = await_ready(&mut daemon);
    assert_eq!(ready, "ready:0:0");
    let files = cache_files(root.path());
    assert_eq!(files.len(), 2, "two live roles must own distinct cache files");
    assert!(files.iter().all(|name| name != store::STORE_FILE_NAME));
    assert!(store::get_commit_graph(
        &gui_database,
        &store::commit_graph_cache_key("cache-child", &[])
    )
    .unwrap()
    .is_none());
    finish_child(&mut daemon);

    let first = store::CacheInstance::cli().unwrap();
    let (first_database, first_cleanup) = store::open_cache_store(root.path(), &first).unwrap();
    assert_eq!(first_cleanup.removed_inactive, 1);
    let mut second = spawn_child(root.path(), "cli");
    let ready = await_ready(&mut second);
    assert_eq!(ready, "ready:0:1");
    let files = cache_files(root.path());
    let cli_files = files.iter().filter(|name| name.starts_with("cache-cli-")).count();
    assert_eq!(cli_files, 2, "same-role live instances require independent files");
    finish_child(&mut second);
    drop(first_database);
}

#[test]
fn cold_rebuild_matches_warm_graph_and_removes_closed_instance() {
    let root = tempfile::tempdir().unwrap();
    let first = store::CacheInstance::cli().unwrap();
    let (database, _) = store::open_cache_store(root.path(), &first).unwrap();
    let key = store::commit_graph_cache_key("cold-warm", &[]);
    let expected = graph();
    let warm = store::get_or_compute_commit_graph_report(&database, &key, || Ok(expected.clone()))
        .unwrap();
    assert_graph_matches(&warm.nodes, &expected);
    assert_eq!(warm.diagnostics.len(), 1, "cold reconstruction must report the cache miss");
    drop(database);

    let (database, reuse_cleanup) = store::open_cache_store(root.path(), &first).unwrap();
    assert_eq!(reuse_cleanup.removed_inactive, 0);
    let reused = store::get_commit_graph(&database, &key).unwrap().unwrap();
    assert_graph_matches(&reused, &expected);
    drop(database);

    let second = store::CacheInstance::daemon().unwrap();
    let (database, cleanup) = store::open_cache_store(root.path(), &second).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_active, 0);
    let cold = store::get_or_compute_commit_graph_report(&database, &key, || Ok(expected.clone()))
        .unwrap();
    assert_graph_matches(&cold.nodes, &expected);
    assert_eq!(cold.diagnostics.len(), 1, "a distinct cache file must reconstruct cold state");
    assert_eq!(store::CACHE_RETENTION_POLICY, "drop-inactive");
    assert_eq!(store::CACHE_FILE_LOGICAL_BUDGET_BYTES, 1536 * 1024 * 1024 + 64 * 1024 * 1024);
    assert_eq!(
        store::cache_aggregate_logical_budget_bytes(3).unwrap(),
        3 * store::CACHE_FILE_LOGICAL_BUDGET_BYTES
    );
}

#[test]
fn shared_role_cache_is_discarded_and_new_instance_starts_with_its_own_budget() {
    let root = tempfile::tempdir().unwrap();
    let legacy_path = root.path().join("cache-cli.redb");
    legacy_shared_cache(&legacy_path);
    assert!(legacy_path.is_file());

    let instance = store::CacheInstance::cli().unwrap();
    let (database, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_active, 0);
    assert_eq!(cleanup.retained_invalid, 0);
    assert!(!legacy_path.exists());
    assert_eq!(cache_total(&database), 0);
    let key = store::commit_graph_cache_key("legacy", &[]);
    assert!(store::get_commit_graph(&database, &key).unwrap().is_none());
    store::put_commit_graph(&database, &key, &graph()).unwrap();
    assert!(cache_total(&database) > 0);
    let files = cache_files(root.path());
    assert_eq!(files.len(), 1);
    assert!(files[0].starts_with("cache-cli-"));
    assert_eq!(
        store::cache_aggregate_logical_budget_bytes(files.len() as u64).unwrap(),
        store::CACHE_FILE_LOGICAL_BUDGET_BYTES
    );
}

#[test]
fn shared_role_cache_is_retained_while_locked_then_removed_after_close() {
    let root = tempfile::tempdir().unwrap();
    let legacy_path = root.path().join("cache-daemon.redb");
    legacy_shared_cache(&legacy_path);
    let live = redb::Database::create(&legacy_path).unwrap();

    let instance = store::CacheInstance::cli().unwrap();
    let (database, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_active, 1);
    assert!(legacy_path.is_file());
    drop(database);
    drop(live);

    let (database, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_active, 0);
    assert!(!legacy_path.exists());
    drop(database);
}

#[test]
fn shared_role_cache_with_foreign_layout_is_retained() {
    let root = tempfile::tempdir().unwrap();
    let legacy_path = root.path().join("cache-cli.redb");
    let database = store::open_or_create(&legacy_path).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::META_TABLE).unwrap();
        table.insert(store::SCHEMA_VERSION_KEY, 12).unwrap();
    }
    write.commit().unwrap();
    drop(database);

    let instance = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(legacy_path.is_file());
}

#[test]
fn shared_role_cache_with_empty_schema_13_identity_is_discarded() {
    let root = tempfile::tempdir().unwrap();
    let legacy_path = root.path().join("cache-cli.redb");
    legacy_shared_cache_with_identity_table(&legacy_path, false);

    let instance = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_invalid, 0);
    assert!(!legacy_path.exists());
}

#[test]
fn shared_role_cache_with_populated_identity_is_retained() {
    let root = tempfile::tempdir().unwrap();
    let legacy_path = root.path().join("cache-cli.redb");
    legacy_shared_cache_with_identity_table(&legacy_path, true);

    let instance = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(legacy_path.is_file());
}

#[test]
fn interrupted_shared_role_claim_is_removed_on_next_open() {
    let root = tempfile::tempdir().unwrap();
    let legacy_name = "cache-daemon.redb";
    let legacy_path = root.path().join(legacy_name);
    legacy_shared_cache(&legacy_path);
    let quarantine = root.path().join("cache-quarantine-legacy");
    std::fs::create_dir(&quarantine).unwrap();
    std::fs::rename(&legacy_path, quarantine.join(legacy_name)).unwrap();

    let instance = store::CacheInstance::cli().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_invalid, 0);
    assert!(!quarantine.exists());
}

#[cfg(unix)]
#[test]
fn shared_role_symlink_is_retained_as_invalid_without_following_it() {
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let foreign_path = foreign.path().join("foreign.redb");
    legacy_shared_cache(&foreign_path);
    let before = std::fs::read(&foreign_path).unwrap();
    let link = root.path().join("cache-cli.redb");
    std::os::unix::fs::symlink(&foreign_path, &link).unwrap();

    let instance = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(foreign_path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn shared_role_hardlink_to_foreign_profile_is_retained() {
    let root = tempfile::tempdir().unwrap();
    let foreign = tempfile::tempdir().unwrap();
    let foreign_path = foreign.path().join("foreign.redb");
    legacy_shared_cache(&foreign_path);
    let before = std::fs::read(&foreign_path).unwrap();
    let link = root.path().join("cache-cli.redb");
    std::fs::hard_link(&foreign_path, &link).unwrap();

    let instance = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(link.is_file());
    assert_eq!(std::fs::read(foreign_path).unwrap(), before);
}

#[test]
fn a_second_process_rebuilds_the_same_graph_with_the_full_warm_result() {
    let root = tempfile::tempdir().unwrap();
    let instance = store::CacheInstance::cli().unwrap();
    let (database, _) = store::open_cache_store(root.path(), &instance).unwrap();
    let key = store::commit_graph_cache_key("cold-warm", &[]);
    let warm = store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
    assert_graph_matches(&warm.nodes, &graph());
    assert_eq!(warm.diagnostics.len(), 1, "the first process rebuilds its cold cache");
    let warm_hit =
        store::get_or_compute_commit_graph_report(&database, &key, || Ok(graph())).unwrap();
    assert_graph_matches(&warm_hit.nodes, &warm.nodes);
    assert!(warm_hit.diagnostics.is_empty(), "a warm cache must not rebuild");

    let child = run_cold_child(root.path());
    let child =
        child.lines().find_map(|line| line.strip_prefix("cold:")).expect("cold child output");
    let child: ColdReceipt = serde_json::from_str(child).expect("cold receipt");
    assert_graph_matches(&child.nodes, &warm_hit.nodes);
    let (operation, table, detail) = cache_miss_signature(&warm.diagnostics);
    assert_eq!(child.operation, operation);
    assert_eq!(child.table, table);
    assert_eq!(child.detail, detail);
}

#[test]
fn cleanup_quarantines_foreign_cache_candidate_without_blocking_startup() {
    let root = tempfile::tempdir().unwrap();
    let foreign_name = format!("cache-cli-{}.redb", "0".repeat(32));
    let foreign = root.path().join(&foreign_name);
    std::fs::write(&foreign, b"foreign cache bytes").unwrap();

    let instance = store::CacheInstance::cli().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_active, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(matches!(
        cleanup.residues.as_slice(),
        [store::CacheCleanupResidue::Invalid { location }]
            if location == &foreign_name
    ));
    assert_eq!(std::fs::read(foreign).unwrap(), b"foreign cache bytes");
}

#[test]
fn cleanup_removes_closed_cache_left_in_quarantine_after_an_interrupted_claim() {
    let root = tempfile::tempdir().unwrap();
    let first = store::CacheInstance::cli().unwrap();
    let (database, _) = store::open_cache_store(root.path(), &first).unwrap();
    drop(database);
    let source = cache_files(root.path()).into_iter().next().unwrap();
    let quarantine = root.path().join("cache-quarantine-interrupted");
    std::fs::create_dir(&quarantine).unwrap();
    std::fs::rename(root.path().join(&source), quarantine.join(&source)).unwrap();

    let second = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &second).unwrap();
    assert_eq!(cleanup.removed_inactive, 1);
    assert_eq!(cleanup.retained_active, 0);
    assert_eq!(cleanup.retained_invalid, 0);
    assert!(!quarantine.exists());
}

#[test]
fn gui_adoption_recovers_same_inode_and_keeps_foreign_destination_created_before_publication() {
    let source_only = tempfile::tempdir().unwrap();
    let source = source_only.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(source_only.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &source).unwrap();
    drop(store::open_or_create(&source).unwrap());
    let database = store::open_gui_cache_store(source_only.path(), &sql).unwrap();
    assert!(!source.exists());
    assert!(source_only.path().join("cache-gui.redb").is_file());
    assert_eq!(store::store_identity(&database, &sql).unwrap().file_name, "cache-gui.redb");
    drop(database);

    let recovered = tempfile::tempdir().unwrap();
    let source = recovered.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(recovered.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &source).unwrap();
    drop(store::open_or_create(&source).unwrap());
    std::fs::hard_link(&source, recovered.path().join("cache-gui.redb")).unwrap();
    let database = store::open_gui_cache_store(recovered.path(), &sql).unwrap();
    assert!(!source.exists());
    assert!(recovered.path().join("cache-gui.redb").is_file());
    drop(database);
    drop(store::open_gui_cache_store(recovered.path(), &sql).unwrap());

    let missing = tempfile::tempdir().unwrap();
    let missing_source = missing.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(missing.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &missing_source).unwrap();
    assert!(store::open_gui_cache_store(missing.path(), &sql).is_err());

    let foreign = tempfile::tempdir().unwrap();
    let foreign_source = foreign.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(foreign.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &foreign_source).unwrap();
    drop(store::open_or_create(&foreign_source).unwrap());
    let foreign_destination = foreign.path().join("cache-gui.redb");
    drop(store::open_or_create(&foreign_destination).unwrap());
    let before = std::fs::read(&foreign_destination).unwrap();
    assert!(store::open_gui_cache_store(foreign.path(), &sql).is_err());
    assert!(foreign_source.exists());
    assert_eq!(std::fs::read(foreign_destination).unwrap(), before);

    let wrong_marker = tempfile::tempdir().unwrap();
    let source = wrong_marker.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(wrong_marker.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &wrong_marker.path().join("other.redb")).unwrap();
    drop(store::open_or_create(&source).unwrap());
    assert!(store::open_gui_cache_store(wrong_marker.path(), &sql).is_err());
    assert!(source.exists());
}

#[test]
fn gui_first_launch_and_marker_crash_seams_are_explicit() {
    let fresh = tempfile::tempdir().unwrap();
    let source = fresh.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(fresh.path()).unwrap();
    let database = store::open_gui_cache_store(fresh.path(), &sql).unwrap();
    assert!(!source.exists());
    assert!(store::has_valid_legacy_durable_completion(&sql, &source).unwrap());
    assert_eq!(store::store_identity(&database, &sql).unwrap().file_name, "cache-gui.redb");
    drop(database);
    drop(store::open_gui_cache_store(fresh.path(), &sql).unwrap());

    let incomplete = tempfile::tempdir().unwrap();
    let source = incomplete.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(incomplete.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &source).unwrap();
    drop(store::open_or_create(&incomplete.path().join("cache-gui.redb")).unwrap());
    let error = store::open_gui_cache_store(incomplete.path(), &sql).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Store { operation: "cache_identity", .. }));
    assert!(!source.exists());
    assert!(store::has_valid_legacy_durable_completion(&sql, &source).unwrap());
}

#[cfg(unix)]
#[test]
fn gui_adoption_rejects_symlinked_candidates() {
    let root = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let source = root.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &source).unwrap();
    std::os::unix::fs::symlink(target.path(), &source).unwrap();
    assert!(store::open_gui_cache_store(root.path(), &sql).is_err());

    let root = tempfile::tempdir().unwrap();
    let source = root.path().join(store::STORE_FILE_NAME);
    let sql = store::open_app_sql_store(root.path()).unwrap();
    store::initialize_fresh_durable_state(&sql, &source).unwrap();
    drop(store::open_or_create(&source).unwrap());
    std::os::unix::fs::symlink(target.path(), root.path().join("cache-gui.redb")).unwrap();
    assert!(store::open_gui_cache_store(root.path(), &sql).is_err());
    assert!(source.exists());
}
