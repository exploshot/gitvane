use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rustix::fs::{FlockOperation, flock};
use shared_types::{AppSettings, GeneralSettings, RepositorySettings};
use store::engine::{
    APP_SETTINGS, DEFAULT_COMMIT_LIMITS, Engine, REPOSITORY_SETTINGS, RecordKey, WriteSet,
};
use store::{
    APP_SETTINGS_CURRENT_KEY, DURABLE_RECORD_ENCODING_VERSION, SETTINGS_FILE_NAME,
    durable_engine_path, get_app_settings, open_app_sql_store, open_peer_sql_store,
    put_app_settings, put_raw_durable_blob_for_test, update_app_settings,
};

const CHILD_ROOT: &str = "NGG2419_CHILD_ROOT";
const CHILD_VALUE: &str = "NGG2419_CHILD_VALUE";
const LOCK_FILE_NAME: &str = "settings.toml.lock";
const STAGING_SUFFIX: &str = ".staging";
const READY_LINE: &str = "ready";
const DONE_LINE: &str = "done";
const REPORT_PREFIX: &str = "report:";
const OPENER_COUNT: usize = 4;
const WRITER_COUNT: usize = 2;
const REPOSITORY_COUNT: usize = 3;
const WRITER_ITERATIONS: usize = 40;
const WAIT: Duration = Duration::from_secs(30);
const BLOCKED_PROBE: Duration = Duration::from_millis(400);
const BLOCKED_TEST: &str = "settings_file_processes::a_held_lock_blocks_a_writing_process";
const WRITERS_TEST: &str =
    "settings_file_processes::two_processes_writing_concurrently_leave_a_valid_file";
const KEYS_TEST: &str =
    "settings_file_processes::two_processes_setting_different_keys_both_persist";
const RESTORE_ROLE: &str = "restore";
const OPENERS_TEST: &str = "settings_file_processes::concurrent_openers_migrate_exactly_once";

struct ChildGuard {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl ChildGuard {
    fn spawn(test: &str, root: &Path, value: &str) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .arg(test)
            .arg("--exact")
            .arg("--nocapture")
            .env(CHILD_ROOT, root)
            .env(CHILD_VALUE, value)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn child");
        let stdout = child.stdout.take().expect("child stdout");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        Self { child, lines }
    }

    fn line_with_prefix(&self, prefix: &str) -> String {
        loop {
            let line = self.lines.recv_timeout(WAIT).expect("child line before deadline");
            if line.starts_with(prefix) {
                return line;
            }
        }
    }

    fn release(&mut self) {
        self.child.stdin.as_mut().expect("child stdin").write_all(&[1]).expect("signal child");
    }

    fn finish(mut self) {
        assert!(self.child.wait().expect("wait").success());
    }
}

fn announce(line: &str) {
    println!("{line}");
    std::io::stdout().flush().expect("flush");
}

fn wait_for_release() {
    let mut signal = [0];
    std::io::stdin().read_exact(&mut signal).expect("release signal");
}

fn settings_with(restore: bool) -> AppSettings {
    AppSettings {
        general: GeneralSettings { restore_session_on_launch: restore },
        ..AppSettings::default()
    }
}

fn close(store: &store::SqlStore) {
    tokio::runtime::Runtime::new().expect("runtime").block_on(store.close()).expect("close");
}

fn seed_legacy_app_settings(root: &Path) {
    let store = open_app_sql_store(root).expect("seed store");
    let mut payload = vec![DURABLE_RECORD_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(&settings_with(true)).expect("encode settings"));
    put_raw_durable_blob_for_test(
        &store,
        &APP_SETTINGS,
        &RecordKey::new().text(APP_SETTINGS_CURRENT_KEY),
        APP_SETTINGS_CURRENT_KEY,
        &payload,
    )
    .expect("seed legacy settings");
    close(&store);
}

fn seed_repository_records(root: &Path, repositories: &Path) -> usize {
    let engine =
        Engine::open(&durable_engine_path(root), DEFAULT_COMMIT_LIMITS).expect("open engine");
    let mut writes = WriteSet::new();
    let commons: Vec<PathBuf> = (0..REPOSITORY_COUNT)
        .map(|index| repositories.join(format!("repo{index}")).join(".git"))
        .collect();
    for common in &commons {
        std::fs::create_dir_all(common.join("objects")).expect("objects");
        std::fs::write(common.join("HEAD"), "ref: refs/heads/main\n").expect("head");
        let identity = common.to_str().expect("utf-8 path");
        let settings =
            RepositorySettings { structural_merge_enabled: Some(true), ..Default::default() };
        writes
            .put(&REPOSITORY_SETTINGS, &RecordKey::new().text(identity), &settings)
            .expect("stage record");
    }
    engine.submit(writes).expect("submit").wait().expect("commit");
    engine.close().expect("close engine");
    commons.len()
}

#[test]
fn a_held_lock_blocks_a_writing_process() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let store = open_peer_sql_store(Path::new(&root)).expect("child open");
        announce(READY_LINE);
        wait_for_release();
        put_app_settings(&store, &settings_with(true)).expect("child write");
        announce(DONE_LINE);
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    put_app_settings(&store, &settings_with(false)).expect("seed file");
    let mut child = ChildGuard::spawn(BLOCKED_TEST, root.path(), "");
    child.line_with_prefix(READY_LINE);
    let held = std::fs::File::open(root.path().join(LOCK_FILE_NAME)).expect("lock file exists");
    flock(&held, FlockOperation::LockExclusive).expect("hold lock");
    child.release();
    assert!(child.lines.recv_timeout(BLOCKED_PROBE).is_err());
    assert_eq!(get_app_settings(&store).expect("read"), Some(settings_with(false)));
    flock(&held, FlockOperation::Unlock).expect("release lock");
    child.line_with_prefix(DONE_LINE);
    assert_eq!(get_app_settings(&store).expect("read"), Some(settings_with(true)));
    child.finish();
}

#[test]
fn two_processes_writing_concurrently_leave_a_valid_file() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let restore = std::env::var(CHILD_VALUE).expect("value") == "true";
        let store = open_peer_sql_store(Path::new(&root)).expect("child open");
        announce(READY_LINE);
        wait_for_release();
        for _ in 0..WRITER_ITERATIONS {
            put_app_settings(&store, &settings_with(restore)).expect("child write");
        }
        announce(DONE_LINE);
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    let mut children: Vec<ChildGuard> = ["true", "false"]
        .iter()
        .map(|value| ChildGuard::spawn(WRITERS_TEST, root.path(), value))
        .collect();
    assert_eq!(children.len(), WRITER_COUNT);
    for child in &children {
        child.line_with_prefix(READY_LINE);
    }
    for child in &mut children {
        child.release();
    }
    for child in &children {
        child.line_with_prefix(DONE_LINE);
    }
    let settled = get_app_settings(&store).expect("read").expect("file present");
    assert!(settled == settings_with(true) || settled == settings_with(false));
    let leftovers: Vec<_> = std::fs::read_dir(root.path())
        .expect("read dir")
        .map(|entry| entry.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(STAGING_SUFFIX))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    for child in children {
        child.finish();
    }
}

#[test]
fn concurrent_openers_migrate_exactly_once() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        announce(READY_LINE);
        wait_for_release();
        let store = open_peer_sql_store(Path::new(&root)).expect("child open");
        let report = store.settings_migration_report();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        announce(&format!(
            "{REPORT_PREFIX}{},{}",
            u8::from(report.app_settings_migrated),
            report.repositories_migrated
        ));
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let repositories = tempfile::tempdir().expect("repositories");
    seed_legacy_app_settings(root.path());
    let seeded_repositories = seed_repository_records(root.path(), repositories.path());
    assert_eq!(seeded_repositories, REPOSITORY_COUNT);

    let mut children: Vec<ChildGuard> =
        (0..OPENER_COUNT).map(|_| ChildGuard::spawn(OPENERS_TEST, root.path(), "")).collect();
    for child in &children {
        child.line_with_prefix(READY_LINE);
    }
    for child in &mut children {
        child.release();
    }
    let reports: Vec<(usize, usize)> = children
        .iter()
        .map(|child| {
            let line = child.line_with_prefix(REPORT_PREFIX);
            let (app, repos) = line[REPORT_PREFIX.len()..].split_once(',').expect("report shape");
            (app.parse().expect("app count"), repos.parse().expect("repo count"))
        })
        .collect();
    assert_eq!(reports.len(), OPENER_COUNT);
    assert_eq!(reports.iter().map(|(app, _)| app).sum::<usize>(), 1);
    assert_eq!(reports.iter().map(|(_, repos)| repos).sum::<usize>(), seeded_repositories);
    for child in children {
        child.finish();
    }
    let store = open_app_sql_store(root.path()).expect("final open");
    assert_eq!(get_app_settings(&store).expect("read"), Some(settings_with(true)));
    assert!(root.path().join(SETTINGS_FILE_NAME).is_file());
}

#[test]
fn two_processes_setting_different_keys_both_persist() {
    let raised_font_size = AppSettings::default().appearance.font_size_px + 1;
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let restore = std::env::var(CHILD_VALUE).expect("value") == RESTORE_ROLE;
        let store = open_peer_sql_store(Path::new(&root)).expect("child open");
        announce(READY_LINE);
        wait_for_release();
        for _ in 0..WRITER_ITERATIONS {
            update_app_settings(&store, |saved| {
                let mut settings = match saved {
                    store::SavedSettings::Present(settings) => settings,
                    store::SavedSettings::Absent => AppSettings::default(),
                };
                if restore {
                    settings.general.restore_session_on_launch = true;
                } else {
                    settings.appearance.font_size_px = raised_font_size;
                }
                Ok(settings)
            })
            .expect("child update");
        }
        announce(DONE_LINE);
        return;
    }
    let root = tempfile::tempdir().expect("root");
    let store = open_app_sql_store(root.path()).expect("open");
    put_app_settings(&store, &AppSettings::default()).expect("seed file");
    let mut children: Vec<ChildGuard> = [RESTORE_ROLE, "font"]
        .iter()
        .map(|value| ChildGuard::spawn(KEYS_TEST, root.path(), value))
        .collect();
    assert_eq!(children.len(), WRITER_COUNT);
    for child in &children {
        child.line_with_prefix(READY_LINE);
    }
    for child in &mut children {
        child.release();
    }
    for child in &children {
        child.line_with_prefix(DONE_LINE);
    }
    let settled = get_app_settings(&store).expect("read").expect("file present");
    assert!(settled.general.restore_session_on_launch);
    assert_eq!(settled.appearance.font_size_px, raised_font_size);
    assert!(!AppSettings::default().general.restore_session_on_launch);
    for child in children {
        child.finish();
    }
}
