use shared_types::{CommitNode, Signature};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};

const CHILD_ROOT: &str = "NGG473_CACHE_CHILD_ROOT";
const CHILD_ROLE: &str = "NGG473_CACHE_CHILD_ROLE";
const _: () = assert!(
    store::COMMIT_INDEX_MAX_BYTES * store::COMMIT_INDEX_MAX_NAMESPACES
        > store::COMMIT_INDEX_AGGREGATE_BUDGET_BYTES
);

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
    assert!(cleanup.retained_active <= 1);
    let key = store::commit_graph_cache_key("cache-child", &[]);
    store::put_commit_graph(&database, &key, &graph()).unwrap();
    println!("\nready:{}:{}", cleanup.removed_inactive, cleanup.retained_active);
    std::io::stdout().flush().unwrap();
    let mut signal = [0];
    std::io::stdin().read_exact(&mut signal).unwrap();
    true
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
    let ready = receiver.recv().unwrap();
    assert!(ready.starts_with("ready:"), "child did not open cache: {ready}");
    ready
}

fn finish_child(child: &mut ChildGuard) {
    child.child.stdin.as_mut().unwrap().write_all(&[1]).unwrap();
    assert!(child.child.wait().unwrap().success());
    child.finished = true;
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

fn reopens_without_repair(cache: &std::path::Path) -> bool {
    let killed = cache.with_extension("killed");
    std::fs::copy(cache, &killed).unwrap();
    match redb::Database::builder().set_repair_callback(redb::RepairSession::abort).open(&killed) {
        Ok(_) => true,
        Err(redb::DatabaseError::RepairAborted) => false,
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn a_settled_gui_cache_opens_without_a_repair_after_the_process_exits_with_it_open() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache-gui.redb");
    let database = store::open_gui_cache_store(root.path()).unwrap();
    assert!(!reopens_without_repair(&cache));
    store::settle_cache_store(root.path(), &store::CacheInstance::gui(), &database).unwrap();
    assert!(reopens_without_repair(&cache));
}
