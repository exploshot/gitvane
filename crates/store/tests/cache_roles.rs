use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use shared_types::{CommitNode, Signature};

const CHILD_ROOT: &str = "NGG473_CACHE_CHILD_ROOT";
const CHILD_ROLE: &str = "NGG473_CACHE_CHILD_ROLE";
const CHILD_OPERATION: &str = "NGG473_CACHE_CHILD_OPERATION";
const FOREIGN_HEADER_BYTES: usize = 4_096;
const UNRELATED_CACHE_DIRECTORY_ENTRY_COUNT: usize = 4_096;
const MIN_UNRELATED_CACHE_DIRECTORY_ENTRY_COUNT: usize = 1_024;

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
        .arg("cache_roles::cache_roles_are_process_scoped_and_cleanup_retains_live_owner")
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
        .arg("cache_roles::cache_roles_are_process_scoped_and_cleanup_retains_live_owner")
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
    assert!(
        store::get_commit_graph(&gui_database, &store::commit_graph_cache_key("cache-child", &[]))
            .unwrap()
            .is_none()
    );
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
    crate::pr_flow_insights_cache::assert_pr_flow_cache_is_scoped_to_repository_generation_and_revision();
}

#[test]
fn cache_startup_handles_a_wide_directory_incrementally() {
    let root = tempfile::tempdir().unwrap();
    for index in 0..UNRELATED_CACHE_DIRECTORY_ENTRY_COUNT {
        std::fs::write(root.path().join(format!("unrelated-{index}")), b"").unwrap();
    }
    let unrelated_entries = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("unrelated-"))
        .count();
    assert!(unrelated_entries >= MIN_UNRELATED_CACHE_DIRECTORY_ENTRY_COUNT);

    let (_, cleanup) = store::open_cache_store(root.path(), &store::CacheInstance::gui()).unwrap();

    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_active, 0);
    assert_eq!(cleanup.retained_invalid, 0);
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
    assert_eq!(
        store::CACHE_FILE_LOGICAL_BUDGET_BYTES,
        store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
            + store::GLOBAL_CACHE_BUDGET_BYTES as u64
            + store::GRAPH_INSIGHTS_CACHE_BUDGET_BYTES
            + store::CODE_INDEX_AGGREGATE_BUDGET_BYTES
    );
    assert_eq!(
        store::cache_aggregate_logical_budget_bytes(3).unwrap(),
        3 * store::CACHE_FILE_LOGICAL_BUDGET_BYTES
    );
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

#[cfg(unix)]
#[test]
fn cleanup_propagates_inactive_cache_open_permission_error() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let cli = store::CacheInstance::cli().unwrap();
    let (database, _) = store::open_cache_store(root.path(), &cli).unwrap();
    drop(database);
    let files = cache_files(root.path());
    assert_eq!(files.len(), 1);
    let candidate = root.path().join(&files[0]);
    std::fs::set_permissions(&candidate, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(std::fs::OpenOptions::new().read(true).write(true).open(&candidate).is_err());

    let daemon = store::CacheInstance::daemon().unwrap();
    let result = store::open_cache_store(root.path(), &daemon);
    assert!(matches!(result, Err(shared_errors::Error::Store { operation: "open_cache", .. })));
}

#[test]
fn cleanup_does_not_initialize_an_instance_file_before_its_owner() {
    let root = tempfile::tempdir().unwrap();
    let pending_name = format!("cache-cli-{}.redb", "0".repeat(32));
    let pending = root.path().join(&pending_name);
    std::fs::File::create(&pending).unwrap();

    let instance = store::CacheInstance::daemon().unwrap();
    let (database, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert!(matches!(
        cleanup.residues.as_slice(),
        [store::CacheCleanupResidue::Invalid { location }]
            if location == &pending_name
    ));
    assert_eq!(std::fs::metadata(&pending).unwrap().len(), 0);
    assert_eq!(cache_files(root.path()).len(), 2);
    drop(database);
}

#[cfg(unix)]
#[test]
fn cleanup_retains_symlinked_inactive_cache_without_following_its_target() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let cli = store::CacheInstance::cli().unwrap();
    let (database, _) = store::open_cache_store(outside.path(), &cli).unwrap();
    drop(database);
    let target_files = cache_files(outside.path());
    assert_eq!(target_files.len(), 1);
    let target_name = &target_files[0];
    let target = outside.path().join(target_name);
    let target_bytes = std::fs::read(&target).unwrap();
    let link = root.path().join(target_name);
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let planted = cache_files(root.path());
    assert_eq!(planted.len(), 1);
    assert_eq!(&planted[0], target_name);

    let daemon = store::CacheInstance::daemon().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &daemon).unwrap();
    assert_eq!(cleanup.removed_inactive, 0);
    assert_eq!(cleanup.retained_invalid, 1);
    assert_eq!(cleanup.residues.len(), 1);
    assert!(matches!(
        cleanup.residues.as_slice(),
        [store::CacheCleanupResidue::Invalid { location }] if location == target_name
    ));
    assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
    assert_eq!(std::fs::read(&target).unwrap(), target_bytes);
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
fn gui_open_rebuilds_a_cache_the_format_rejects_and_removes_the_retired_state_file() {
    let root = tempfile::tempdir().unwrap();
    let retired = root.path().join(store::STORE_FILE_NAME);
    let cache = root.path().join("cache-gui.redb");
    std::fs::write(&retired, b"retired").unwrap();
    std::fs::write(&cache, vec![0xFF_u8; FOREIGN_HEADER_BYTES]).unwrap();
    let database = store::open_gui_cache_store(root.path()).unwrap();
    assert!(!retired.exists());
    assert!(cache.is_file());
    drop(database);
    assert!(std::fs::read(&cache).unwrap() != vec![0xFF_u8; FOREIGN_HEADER_BYTES]);
    drop(store::open_gui_cache_store(root.path()).unwrap());
}

const REDB2_FIXTURE: &[u8] = include_bytes!("fixtures/redb2-cache.redb");
const REDB2_FILE_FORMAT_BYTE_OFFSET: usize = 64;
const REDB2_FILE_FORMAT: u8 = 2;
const OUTDATED_SCHEMA_VERSION: u32 = 24;

fn stored_schema_version(cache: &std::path::Path) -> Option<u32> {
    use redb::ReadableDatabase;
    let database = redb::Database::open(cache).unwrap();
    let read = database.begin_read().unwrap();
    let table = read.open_table(store::META_TABLE).unwrap();
    table.get(store::SCHEMA_VERSION_KEY).unwrap().map(|guard| guard.value())
}

fn set_stored_schema_version(cache: &std::path::Path, version: Option<u32>) {
    let database = redb::Database::open(cache).unwrap();
    let write = database.begin_write().unwrap();
    {
        let mut table = write.open_table(store::META_TABLE).unwrap();
        match version {
            Some(version) => {
                table.insert(store::SCHEMA_VERSION_KEY, version).unwrap();
            }
            None => {
                table.remove(store::SCHEMA_VERSION_KEY).unwrap();
            }
        }
    }
    write.commit().unwrap();
}

#[test]
fn gui_open_rebuilds_a_real_redb2_cache() {
    assert_eq!(REDB2_FIXTURE[REDB2_FILE_FORMAT_BYTE_OFFSET], REDB2_FILE_FORMAT);
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    std::fs::write(&cache, REDB2_FIXTURE).unwrap();
    drop(store::open_gui_cache_store(root.path()).unwrap());
    assert!(std::fs::read(&cache).unwrap() != REDB2_FIXTURE);
    assert_eq!(stored_schema_version(&cache), Some(store::SCHEMA_VERSION));
    drop(store::open_gui_cache_store(root.path()).unwrap());
}

#[test]
fn gui_open_rebuilds_a_cache_stored_with_an_older_schema_version() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    drop(store::open_gui_cache_store(root.path()).unwrap());
    {
        let database = redb::Database::open(&cache).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(store::META_TABLE)
            .unwrap()
            .insert(store::SCHEMA_VERSION_KEY, OUTDATED_SCHEMA_VERSION)
            .unwrap();
        write.commit().unwrap();
    }
    assert_eq!(stored_schema_version(&cache), Some(OUTDATED_SCHEMA_VERSION));
    drop(store::open_gui_cache_store(root.path()).unwrap());
    assert_eq!(stored_schema_version(&cache), Some(store::SCHEMA_VERSION));
}

#[test]
fn gui_open_rebuilds_a_cache_stored_with_a_newer_schema_version() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    drop(store::open_gui_cache_store(root.path()).unwrap());
    set_stored_schema_version(&cache, Some(store::SCHEMA_VERSION + 1));
    assert_eq!(stored_schema_version(&cache), Some(store::SCHEMA_VERSION + 1));
    drop(store::open_gui_cache_store(root.path()).unwrap());
    assert_eq!(stored_schema_version(&cache), Some(store::SCHEMA_VERSION));
}

#[test]
fn gui_open_rebuilds_a_cache_with_tables_and_no_schema_version() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    drop(store::open_gui_cache_store(root.path()).unwrap());
    set_stored_schema_version(&cache, None);
    assert_eq!(stored_schema_version(&cache), None);
    drop(store::open_gui_cache_store(root.path()).unwrap());
    assert_eq!(stored_schema_version(&cache), Some(store::SCHEMA_VERSION));
}

#[cfg(unix)]
#[test]
fn cleanup_removes_inactive_cache_whose_meta_table_has_the_wrong_type() {
    let root = tempfile::tempdir().unwrap();
    let name = format!("cache-cli-{}.redb", "c".repeat(32));
    let wrong_type: redb::MultimapTableDefinition<&str, u32> =
        redb::MultimapTableDefinition::new("meta");
    {
        let database = redb::Database::create(root.path().join(&name)).unwrap();
        let write = database.begin_write().unwrap();
        write.open_multimap_table(wrong_type).unwrap();
        write.commit().unwrap();
    }
    let instance = store::CacheInstance::cli().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive + cleanup.retained_invalid, 1);
}

#[cfg(unix)]
#[test]
fn cleanup_removes_inactive_redb2_caches_of_every_role() {
    let root = tempfile::tempdir().unwrap();
    let names = [
        format!("cache-cli-{}.redb", "a".repeat(32)),
        format!("cache-daemon-{}.redb", "b".repeat(32)),
    ];
    for name in &names {
        std::fs::write(root.path().join(name), REDB2_FIXTURE).unwrap();
    }
    assert_eq!(cache_files(root.path()).len(), names.len());
    let instance = store::CacheInstance::cli().unwrap();
    let (_, cleanup) = store::open_cache_store(root.path(), &instance).unwrap();
    assert_eq!(cleanup.removed_inactive, names.len());
    assert_eq!(cleanup.retained_invalid, 0);
    assert!(cleanup.residues.is_empty());
    for name in &names {
        assert!(!root.path().join(name).exists());
    }
}
