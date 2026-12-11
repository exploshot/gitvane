use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use redb::{Database, ReadableDatabase, StorageBackend, Table, TableDefinition};
use shared_errors::Error;
use store::engine::{
    COMMIT_COUNTER, DEFAULT_COMMIT_LIMITS, ENGINE_FORMAT, EXPORT_FORMAT, EXPORT_MAGIC, Engine,
    FORMAT_VERSION, MAX_RECORD_BYTES, MigrationBackup, MigrationStep, PROBE_SYNCED, RecordKey,
    RecordVersion, WriteSet, backup_path, backup_staging_path,
};

const NEXT_FORMAT: u32 = ENGINE_FORMAT + 1;
const MARKER_KEY: &[u8] = b"migrated";
const MARKER_VALUE: &[u8] = b"yes";
const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
const OVERSIZED_EXPORT_FORMAT: u32 = 99;
const RECORD_COUNT: u64 = 3;
const CRASH_CHILD_PATH: &str = "NGG2343_ENGINE_CRASH_CHILD_PATH";
const CRASH_TEST: &str = "engine_safety::an_acknowledged_write_survives_a_killed_writer";
const CRASH_ACKNOWLEDGED: &str = "engine-crash-child-acknowledged";
const CRASH_VALUE: &str = "acknowledged";
const STALE_BACKUP: &[u8] = b"stale";

fn engine_file(directory: &tempfile::TempDir) -> PathBuf {
    directory.path().join("engine.redb")
}

fn put(engine: &Engine, key: &RecordKey, value: &str) -> RecordVersion {
    let mut set = WriteSet::new();
    set.put(&PROBE_SYNCED, key, &value.to_owned()).expect("stage");
    engine.submit(set).expect("submit").wait().expect("commit")
}

fn read(engine: &Engine, key: &RecordKey) -> Option<String> {
    engine.snapshot().expect("snapshot").get(&PROBE_SYNCED, key).expect("get").map(|r| r.value)
}

fn add_marker(table: &mut Table<'_, &'static [u8], &'static [u8]>) -> Result<(), Error> {
    table.insert(MARKER_KEY, MARKER_VALUE).expect("insert");
    Ok(())
}

fn applied_step(_table: &mut Table<'_, &'static [u8], &'static [u8]>) -> Result<(), Error> {
    Ok(())
}

fn refuse_step(_table: &mut Table<'_, &'static [u8], &'static [u8]>) -> Result<(), Error> {
    Err(Error::Migration { version_found: ENGINE_FORMAT, version_expected: NEXT_FORMAT })
}

fn steps_ending_with(format: u32, last: MigrationStep) -> Vec<MigrationStep> {
    let inert = usize::try_from(format - 2).expect("format fits usize");
    std::iter::repeat_n(applied_step as MigrationStep, inert).chain([last]).collect()
}

fn open_at(path: &Path, format: u32, steps: &[MigrationStep]) -> Result<Engine, Error> {
    Engine::open_at(path, DEFAULT_COMMIT_LIMITS, format, steps, MigrationBackup::Retain)
}

fn open_rebuildable_at(path: &Path, format: u32, steps: &[MigrationStep]) -> Result<Engine, Error> {
    Engine::open_at(path, DEFAULT_COMMIT_LIMITS, format, steps, MigrationBackup::Skip)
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
    open_at(&path, NEXT_FORMAT, &[]).expect("create newer").close().expect("close");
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
    let migrated =
        open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker)).expect("migrate");
    assert_eq!(read(&migrated, &key).as_deref(), Some("before"));
    migrated.close().expect("close");
    let backup = backup_path(&path);
    assert!(backup.exists());
    let restored = Engine::open(&backup, DEFAULT_COMMIT_LIMITS).expect("backup opens at v1");
    assert_eq!(read(&restored, &key).as_deref(), Some("before"));
    restored.close().expect("close");
    open_at(&path, NEXT_FORMAT, &[]).expect("already migrated").close().expect("close");
    let raw = Database::builder().open(&path).expect("raw open");
    let table = raw.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    assert!(table.get(MARKER_KEY).expect("get").is_some());
}

#[test]
fn migrating_a_rebuildable_engine_writes_no_backup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open").close().expect("close");
    open_rebuildable_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker))
        .expect("migrate")
        .close()
        .expect("close");
    assert_eq!(backup_files(&directory), 0);
    let raw = Database::builder().open(&path).expect("raw open");
    let table = raw.begin_read().expect("read").open_table(RAW_RECORDS).expect("table");
    assert!(table.get(MARKER_KEY).expect("get").is_some());
}

#[test]
fn successive_durable_migrations_keep_exactly_one_backup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open").close().expect("close");
    open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker))
        .expect("first")
        .close()
        .expect("close");
    assert_eq!(backup_files(&directory), 1);
    open_at(&path, NEXT_FORMAT + 1, &steps_ending_with(NEXT_FORMAT + 1, applied_step))
        .expect("second")
        .close()
        .expect("close");
    assert_eq!(backup_files(&directory), 1);
}

#[test]
fn failed_migration_keeps_the_old_format_and_the_backup() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open").close().expect("close");
    let refused = open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, refuse_step));
    assert!(
        matches!(
            refused,
            Err(Error::Migration { version_found: ENGINE_FORMAT, version_expected: NEXT_FORMAT })
        ),
        "{:?}",
        refused.err()
    );
    assert!(backup_path(&path).exists());
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("still v1").close().expect("close");
}

#[test]
fn two_engines_share_one_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let key = RecordKey::new().text("shared");
    let first = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("first open");
    let second = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("second open");
    put(&second, &key, "from second");
    assert_eq!(read(&first, &key).as_deref(), Some("from second"));
    second.close().expect("close second");
    first.close().expect("close first");
}

const FOREIGN_COMMIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);
const FOREIGN_COMMITS: u64 = 3;
const FOREIGN_BURST: u64 = 200;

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

#[tokio::test]
async fn a_burst_of_foreign_commits_is_published_up_to_the_last_one() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let observer = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("observer open");
    let writer = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("writer open");
    let mut published = observer.subscribe();
    let before = *published.borrow_and_update();
    let mut last = before;
    for index in 0..FOREIGN_BURST {
        last = put(&writer, &RecordKey::new().text(&index.to_string()), "burst");
    }
    assert!(last.get() >= before.get() + FOREIGN_BURST, "{} < {}", last.get(), before.get());
    let reached = tokio::time::timeout(
        FOREIGN_COMMIT_DEADLINE,
        published.wait_for(|counter| *counter >= last),
    )
    .await
    .expect("burst published before the deadline")
    .expect("observer still publishing");
    assert_eq!(*reached, last);
    drop(reached);
    writer.close().expect("close writer");
    observer.close().expect("close observer");
}

#[test]
fn migration_refuses_while_another_handle_is_open() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let holder = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open");
    let peer = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("probe admits a peer");
    peer.close().expect("close peer");
    let refused = open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker));
    assert!(matches!(refused, Err(Error::StoreBusy { .. })), "{:?}", refused.err());
    assert!(!backup_path(&path).exists());
    holder.close().expect("close");
    open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker))
        .expect("migrate once alone")
        .close()
        .expect("close");
}

#[test]
fn initialise_refuses_a_format_the_probe_did_not_see() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    open_at(&path, NEXT_FORMAT, &[]).expect("create newer").close().expect("close");
    let file = OpenOptions::new().read(true).write(true).open(&path).expect("reopen file");
    let backend = redb::backends::FileBackend::new(file).expect("backend");
    let refused = Engine::open_on_backend(backend, DEFAULT_COMMIT_LIMITS);
    assert!(matches!(
        refused,
        Err(Error::Migration { version_found: NEXT_FORMAT, version_expected: ENGINE_FORMAT })
    ));
}

#[test]
fn open_removes_a_partial_backup_staging_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open").close().expect("close");
    let staging = backup_staging_path(&path);
    std::fs::write(&staging, STALE_BACKUP).expect("leave partial staging file");
    assert!(staging.exists());
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("reopen").close().expect("close");
    assert!(!staging.exists());
    std::fs::write(&staging, STALE_BACKUP).expect("leave partial staging file");
    open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker))
        .expect("migrate")
        .close()
        .expect("close");
    assert!(!staging.exists());
    assert!(backup_path(&path).exists());
}

#[test]
fn backup_names_are_unique_per_database_file() {
    let directory = tempfile::tempdir().expect("tempdir");
    let names = ["engine.redb", "engine.db"].map(|name| directory.path().join(name));
    let backups = names.map(|name| backup_path(&name));
    assert_eq!(backups.len(), 2);
    assert_ne!(backups[0], backups[1]);
}

#[test]
fn engine_keyspaces_are_refused_by_write_sets() {
    let key = RecordKey::new();
    let mut set = WriteSet::new();
    let refusals = [
        set.put(&FORMAT_VERSION, &key, &NEXT_FORMAT),
        set.put_if(&FORMAT_VERSION, &key, RecordVersion::ABSENT, &NEXT_FORMAT),
        set.delete(&FORMAT_VERSION, &key),
        set.delete_if(&COMMIT_COUNTER, &key, RecordVersion::ABSENT),
        set.put(&COMMIT_COUNTER, &key, &()),
    ];
    assert_eq!(refusals.len(), 5);
    for refusal in refusals {
        assert!(matches!(refusal, Err(Error::StoreReservedKeyspace { .. })), "{refusal:?}");
    }
}

#[test]
fn records_over_the_export_limit_are_refused_when_staged() {
    let oversized = "x".repeat(MAX_RECORD_BYTES);
    let mut set = WriteSet::new();
    let refused = set.put(&PROBE_SYNCED, &RecordKey::new().text("huge"), &oversized);
    assert!(matches!(refused, Err(Error::Store { .. })), "{refused:?}");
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

#[test]
fn local_filesystem_is_accepted() {
    let directory = tempfile::tempdir().expect("tempdir");
    Engine::open(&engine_file(&directory), DEFAULT_COMMIT_LIMITS)
        .expect("open")
        .close()
        .expect("close");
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
    set.put(&PROBE_SYNCED, &RecordKey::new().text("doomed"), &"lost".to_owned()).expect("stage");
    let outcome = engine.submit(set).expect("submit").wait();
    assert!(matches!(outcome, Err(Error::Store { .. })), "{outcome:?}");
    fail_writes.store(false, Ordering::SeqCst);
    fail_syncs.store(false, Ordering::SeqCst);
    let record = engine
        .snapshot()
        .expect("snapshot")
        .get(&PROBE_SYNCED, &acknowledged)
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
fn dropping_an_engine_releases_the_file_for_an_immediate_reopen() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    let engine = open_at(&path, ENGINE_FORMAT, &[]).expect("create");
    put(&engine, &RecordKey::new(), "kept");
    drop(engine);
    let reopened = open_at(&path, ENGINE_FORMAT, &[]).expect("reopen right after drop");
    assert_eq!(read(&reopened, &RecordKey::new()).as_deref(), Some("kept"));
    reopened.close().expect("close");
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
    let mut child = Command::new(std::env::current_exe().expect("test executable"))
        .args(["--exact", CRASH_TEST, "--nocapture"])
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

#[test]
fn a_backup_replace_leaves_an_open_stale_backup_intact() {
    let directory = tempfile::tempdir().expect("tempdir");
    let path = engine_file(&directory);
    Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open").close().expect("close");
    let backup = backup_path(&path);
    std::fs::write(&backup, STALE_BACKUP).expect("stale backup");
    let stale = File::open(&backup).expect("hold stale backup");
    open_at(&path, NEXT_FORMAT, &steps_ending_with(NEXT_FORMAT, add_marker))
        .expect("migrate")
        .close()
        .expect("close");
    assert_eq!(std::io::read_to_string(&stale).expect("read stale").as_bytes(), STALE_BACKUP);
    Engine::open(&backup, DEFAULT_COMMIT_LIMITS).expect("backup opens").close().expect("close");
}
