use crate::engine_format;
use redb::{Database, StorageBackend, TableDefinition};
use shared_errors::Error;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use store::engine::{
    DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, EXPORT_FORMAT, EXPORT_MAGIC, Engine, REPOSITORY_SETTINGS,
    RecordKey, RecordVersion, STACK_PLAN_TITLES, WriteSet, backup_path, stored_engine_format,
};

const NEXT_FORMAT: u32 = ENGINE_FORMAT + 1;
const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const OVERSIZED_EXPORT_FORMAT: u32 = 99;
const RECORD_COUNT: u64 = 3;
const CRASH_CHILD_PATH: &str = "GITVANE_TEST_ENGINE_CRASH_CHILD_PATH";
const CRASH_ACKNOWLEDGED: &str = "engine-crash-child-acknowledged";
const CRASH_VALUE: &str = "acknowledged";

fn engine_file(directory: &tempfile::TempDir) -> PathBuf {
    directory.path().join("engine.redb")
}

fn put(engine: &Engine, key: &RecordKey, value: &str) -> RecordVersion {
    let mut set = WriteSet::new();
    set.put(&STACK_PLAN_TITLES, key, &value.to_owned()).expect("stage");
    engine.submit(set).expect("submit").wait().expect("commit")
}

fn read(engine: &Engine, key: &RecordKey) -> Option<String> {
    engine.snapshot().expect("snapshot").get(&STACK_PLAN_TITLES, key).expect("get").map(|r| r.value)
}

fn backup_files(directory: &tempfile::TempDir) -> usize {
    let backup_extension = backup_path(&engine_file(directory)).extension().map(ToOwned::to_owned);
    assert!(backup_extension.is_some());
    std::fs::read_dir(directory.path())
        .expect("read directory")
        .filter(|entry| {
            entry.as_ref().expect("entry").path().extension() == backup_extension.as_deref()
        })
        .count()
}

#[test]
fn newer_format_is_refused_without_writing() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    engine_format::set_format(&path, NEXT_FORMAT);
    let before = std::fs::read(&path).expect("read file");
    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);
    assert!(matches!(
        refused,
        Err(Error::Migration { version_found: NEXT_FORMAT, version_expected: ENGINE_FORMAT })
    ));
    assert_eq!(std::fs::read(&path).expect("read file"), before);
}

#[test]
fn migration_backs_up_then_advances_the_format() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let key = RecordKey::new().text("kept");
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open");
    put(&engine, &key, "before");
    engine.close().expect("close");
    engine_format::set_format(&path, ENGINE_FORMAT - 1);
    let migrated = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    assert_eq!(read(&migrated, &key).as_deref(), Some("before"));
    migrated.close().expect("close");
    assert_eq!(stored_engine_format(&path).expect("format"), Some(ENGINE_FORMAT));
    let backup = backup_path(&path);
    assert!(backup.exists());
    assert_eq!(stored_engine_format(&backup).expect("backup format"), Some(ENGINE_FORMAT - 1));
    let restored = Engine::open(&backup, DEFAULT_COMMIT_LIMITS).expect("backup migrates");
    assert_eq!(read(&restored, &key).as_deref(), Some("before"));
    restored.close().expect("close");
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("already migrated").close().expect("close");
}

#[test]
fn successive_durable_migrations_keep_exactly_one_backup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    engine_format::set_format(&path, ENGINE_FORMAT - 2);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("first").close().expect("close");
    assert_eq!(backup_files(&directory), 1);
    engine_format::set_format(&path, ENGINE_FORMAT - 1);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("second").close().expect("close");
    assert_eq!(backup_files(&directory), 1);
    assert_eq!(
        stored_engine_format(&backup_path(&path)).expect("backup format"),
        Some(ENGINE_FORMAT - 1)
    );
}

#[test]
fn failed_migration_keeps_the_old_format_and_the_backup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    const LEGACY_FORMAT: u32 = 1;
    engine_format::set_format(&path, LEGACY_FORMAT);
    {
        let database = Database::open(&path).expect("raw open");
        let write = database.begin_write().expect("raw write");
        let key =
            [REPOSITORY_SETTINGS.prefix().bytes, RecordKey::new().text("malformed").as_bytes()]
                .concat();
        let malformed = [0_u64.to_be_bytes().as_slice(), &[1, 0xff]].concat();
        write
            .open_table(RAW_RECORDS)
            .expect("raw table")
            .insert(key.as_slice(), malformed.as_slice())
            .expect("malformed record");
        write.commit().expect("raw commit");
    }
    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);
    assert!(
        matches!(refused, Err(Error::Store { operation: "decode", .. })),
        "{:?}",
        refused.err()
    );
    assert!(backup_path(&path).exists());
    assert_eq!(stored_engine_format(&path).expect("old format"), Some(LEGACY_FORMAT));
    assert_eq!(
        stored_engine_format(&backup_path(&path)).expect("backup format"),
        Some(LEGACY_FORMAT)
    );
}

const FOREIGN_COMMIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
const FOREIGN_COMMITS: u64 = 3;

#[tokio::test]
async fn a_commit_from_another_handle_advances_the_subscribed_counter() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let observer = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("observer open");
    let writer = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("writer open");
    let mut published = observer.subscribe();
    let before = *published.borrow_and_update();
    for index in 0..FOREIGN_COMMITS {
        put(&writer, &RecordKey::new().text(&index.to_string()), "foreign");
    }
    let target = before.get() + FOREIGN_COMMITS;
    let reached = tokio::time::timeout(
        FOREIGN_COMMIT_DEADLINE,
        published.wait_for(|counter| counter.get() >= target),
    )
    .await
    .expect("counter advanced before the deadline")
    .expect("observer still publishing");
    assert!(reached.get() >= target, "{} < {target}", reached.get());
    assert_eq!(observer.snapshot().expect("snapshot").commit_counter().expect("counter"), *reached);
    drop(reached);
    writer.close().expect("close writer");
    observer.close().expect("close observer");
}

#[test]
fn migration_refuses_while_another_handle_is_open() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    engine_format::set_format(&path, ENGINE_FORMAT - 1);
    let holder = Database::builder()
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter)
        .open(&path)
        .expect("raw holder");
    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS);
    assert!(matches!(refused, Err(Error::StoreBusy { .. })), "{:?}", refused.err());
    assert!(!backup_path(&path).exists());
    holder.close().expect("close");
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate once alone").close().expect("close");
}

#[test]
fn an_older_program_holding_the_data_is_named_instead_of_busy() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    engine_format::set_format(&path, ENGINE_FORMAT - 1);
    let _held = Database::builder()
        .set_concurrency_mode(redb::ConcurrencyMode::MultiWriter)
        .open(&path)
        .expect("raw holder");
    let mut older = std::process::Command::new("sleep").arg("60").spawn().expect("older program");
    let peers = path.with_extension("peers");
    std::fs::create_dir(&peers).expect("peers");
    let record = peers.join(format!("{}.json", older.id()));
    std::fs::write(&record, b"{}").expect("record");
    let lock = File::create(record.with_extension("lock")).expect("lock file");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).expect("lock");
    let refused = Engine::open(&path, DEFAULT_COMMIT_LIMITS).err().expect("refused").to_string();
    drop(lock);
    let gone = Engine::open(&path, DEFAULT_COMMIT_LIMITS).err().expect("still held");
    older.kill().expect("kill");
    older.wait().expect("wait");
    assert!(refused.contains("another version of GitVane"), "{refused}");
    assert!(refused.contains(&format!("sleep (process {})", older.id())), "{refused}");
    assert!(matches!(gone, Error::StoreBusy { .. }), "{gone}");
}

#[test]
fn export_then_import_round_trips_every_record() {
    let directory = tempfile::tempdir().expect("tempdir");
    let source = Engine::open(&engine_file(&directory), DEFAULT_COMMIT_LIMITS).expect("open");
    let keys: Vec<_> = (0..RECORD_COUNT).map(|index| RecordKey::new().u64(index)).collect();
    for key in &keys {
        put(&source, key, "value");
    }
    let dump = directory.path().join("dump.gvstore");
    source.export(&dump).expect("export");
    let occupied = directory.path().join("occupied");
    std::fs::write(&occupied, b"keep").expect("write");
    assert!(source.export(&occupied).is_err());
    assert_eq!(std::fs::read(&occupied).expect("read"), b"keep");
    let imported_path = directory.path().join("imported.redb");
    Engine::import(&dump, &imported_path).expect("import");
    assert!(Engine::import(&dump, &imported_path).is_err());
    let imported = Engine::open(&imported_path, DEFAULT_COMMIT_LIMITS).expect("open imported");
    assert!(keys.iter().all(|key| read(&imported, key).as_deref() == Some("value")));
    assert_eq!(
        imported.snapshot().expect("snapshot").commit_counter().expect("counter"),
        source.snapshot().expect("snapshot").commit_counter().expect("counter"),
    );
}

#[test]
fn import_rejects_foreign_and_newer_exports() {
    let directory = tempfile::tempdir().expect("tempdir");
    let foreign = directory.path().join("foreign");
    std::fs::write(&foreign, b"not an export at all").expect("write");
    let destination = directory.path().join("never.redb");
    assert!(matches!(Engine::import(&foreign, &destination), Err(Error::Store { .. })));
    let newer = directory.path().join("newer");
    let header =
        [EXPORT_MAGIC.as_slice(), &OVERSIZED_EXPORT_FORMAT.to_be_bytes(), &[0; 12]].concat();
    std::fs::write(&newer, header).expect("write");
    assert!(matches!(
        Engine::import(&newer, &destination),
        Err(Error::Migration {
            version_found: OVERSIZED_EXPORT_FORMAT,
            version_expected: EXPORT_FORMAT
        })
    ));
    assert!(!destination.exists());
}

#[test]
fn dangling_symlink_is_resolved_and_refused() {
    let directory = tempfile::tempdir().expect("tempdir");
    let link = engine_file(&directory);
    std::os::unix::fs::symlink(directory.path().join("missing").join("x.redb"), &link)
        .expect("symlink");
    let refused = Engine::open(&link, DEFAULT_COMMIT_LIMITS);
    assert!(
        matches!(refused, Err(Error::Store { operation: "resolve", .. })),
        "{:?}",
        refused.err()
    );
    assert!(!directory.path().join("missing").exists());
}

#[derive(Debug)]
struct FaultyBackend {
    inner: redb::backends::InMemoryBackend,
    kind: io::ErrorKind,
    fail_writes: Arc<AtomicBool>,
    fail_syncs: Arc<AtomicBool>,
}

fn injected(flag: &AtomicBool, kind: io::ErrorKind) -> io::Result<()> {
    if flag.load(Ordering::SeqCst) { Err(io::Error::new(kind, "injected")) } else { Ok(()) }
}

impl StorageBackend for FaultyBackend {
    fn len(&self) -> io::Result<u64> {
        self.inner.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        self.inner.read(offset, out)
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        injected(&self.fail_writes, self.kind)?;
        self.inner.set_len(len)
    }

    fn sync_data(&self) -> io::Result<()> {
        injected(&self.fail_syncs, self.kind)?;
        self.inner.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        injected(&self.fail_writes, self.kind)?;
        self.inner.write(offset, data)
    }
}

fn fault_keeps_acknowledged_writes(kind: io::ErrorKind, writes: bool, syncs: bool) {
    let fail_writes = Arc::new(AtomicBool::new(false));
    let fail_syncs = Arc::new(AtomicBool::new(false));
    let engine = Engine::open_on_backend(
        FaultyBackend {
            inner: redb::backends::InMemoryBackend::new(),
            kind,
            fail_writes: Arc::clone(&fail_writes),
            fail_syncs: Arc::clone(&fail_syncs),
        },
        DEFAULT_COMMIT_LIMITS,
    )
    .expect("open on backend");
    let acknowledged = RecordKey::new().text("acknowledged");
    let version = put(&engine, &acknowledged, "safe");
    fail_writes.store(writes, Ordering::SeqCst);
    fail_syncs.store(syncs, Ordering::SeqCst);
    let mut set = WriteSet::new();
    set.put(&STACK_PLAN_TITLES, &RecordKey::new().text("doomed"), &"lost".to_owned())
        .expect("stage");
    let outcome = engine.submit(set).expect("submit").wait();
    assert!(matches!(outcome, Err(Error::Store { .. })), "{outcome:?}");
    fail_writes.store(false, Ordering::SeqCst);
    fail_syncs.store(false, Ordering::SeqCst);
    let record = engine
        .snapshot()
        .expect("snapshot")
        .get(&STACK_PLAN_TITLES, &acknowledged)
        .expect("get")
        .expect("acknowledged write survives");
    assert_eq!((record.version, record.value.as_str()), (version, "safe"));
}

#[test]
fn disk_full_surfaces_a_typed_error_and_keeps_acknowledged_writes() {
    fault_keeps_acknowledged_writes(io::ErrorKind::StorageFull, true, false);
}

#[test]
fn failed_sync_surfaces_a_typed_error_and_keeps_acknowledged_writes() {
    fault_keeps_acknowledged_writes(io::ErrorKind::Other, false, true);
}

#[test]
fn read_only_filesystem_surfaces_a_typed_error_and_keeps_acknowledged_writes() {
    fault_keeps_acknowledged_writes(io::ErrorKind::ReadOnlyFilesystem, true, false);
}

#[test]
fn an_acknowledged_write_survives_a_killed_writer() {
    let key = RecordKey::new().text("crash");
    if let Some(path) = std::env::var_os(CRASH_CHILD_PATH) {
        let engine = Engine::open(Path::new(&path), DEFAULT_COMMIT_LIMITS).expect("child open");
        put(&engine, &key, CRASH_VALUE);
        println!("{CRASH_ACKNOWLEDGED}");
        io::stdout().flush().expect("flush");
        io::stdin().read_exact(&mut [0_u8]).expect("killed before release");
        return;
    }
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let mut child = test_support::test_process(&test_support::this_test())
        .arg("--nocapture")
        .env(CRASH_CHILD_PATH, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn writer");
    let output = BufReader::new(child.stdout.take().expect("writer stdout"));
    let acknowledged = output
        .lines()
        .map(|line| line.expect("writer line"))
        .any(|line| line.contains(CRASH_ACKNOWLEDGED));
    assert!(acknowledged, "writer never acknowledged its write");
    child.kill().expect("kill writer");
    assert!(!child.wait().expect("reap writer").success());
    let reopened = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("reopen after a crash");
    assert_eq!(read(&reopened, &key).as_deref(), Some(CRASH_VALUE));
    reopened.close().expect("close");
}

#[test]
fn an_empty_file_left_by_an_interrupted_create_is_initialised() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    File::create(&path).expect("empty file");
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open empty file");
    put(&engine, &RecordKey::new(), "kept");
    engine.close().expect("close");
    let reopened = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("reopen");
    assert_eq!(read(&reopened, &RecordKey::new()).as_deref(), Some("kept"));
    reopened.close().expect("close");
}
