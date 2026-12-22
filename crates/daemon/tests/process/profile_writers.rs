#[path = "../../../store/tests/support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use super::{
    APP_DATA_DIRECTORY_ENVIRONMENT, DEADLINE, Running, daemon_command, setup, wait_for_run_host,
};
use shared_errors::Error;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use store::{LocalDirectoryPath, RECORD_ID_LENGTH, RecordId, RepositoryRecord};

const CHILD_TEST_NAME: &str = "profile_writers::profile_writer_child";
const CHILD_DATA_DIR_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_DATA_DIR";
const CHILD_INDEX_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_INDEX";
const CHILD_WRITES_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_WRITES";
const REPORT_PREFIX: &str = "profile-writer-report";
pub(super) const READY_MARKER: &str = "self-exec-child-ready";
const START_SIGNAL: &str = "start";
const COMMITTED_FIELD: &str = "committed";
const BUSY_FIELD: &str = "busy";
const FIRST_WRITE_FIELD: &str = "first_write_micros";
const LAST_WRITE_FIELD: &str = "last_write_micros";
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const CHILD_PREFIX: &str = "child";
const GUI_PREFIX: &str = "gui";
const CHILD_COUNT: usize = 4;
const WRITES_PER_CHILD: usize = 25;
const GUI_WRITES: usize = 50;
const GUI_WRITE_INTERVAL: Duration = Duration::from_millis(10);
const GUI_WRITE_P99_BOUND: Duration = Duration::from_secs(2);
const CHILD_DEADLINE: Duration = Duration::from_secs(120);
const CHILD_INDEX_STRIDE: usize = 0x1000;
const GUI_INDEX_BASE: usize = 0x10_0000;
const P99_PERCENT: usize = 99;
const PERCENT: usize = 100;
const DATA_DIRECTORY: &str = "app-data";
const READY_LINE: &str = "GitVane daemon ready";
const LAST_OPENED_AT: i64 = 1_757_000_000;

struct ChildReport {
    committed: usize,
    busy: usize,
    first_write_micros: u128,
    last_write_micros: u128,
}

pub(super) struct Writer {
    process: Child,
    start: Option<ChildStdin>,
    ready: Receiver<()>,
    output: Option<JoinHandle<String>>,
}

pub(super) struct Writers(pub(super) Vec<Writer>);

impl Writers {
    fn terminate(&mut self) {
        for writer in &mut self.0 {
            let _ = writer.process.kill();
            let _ = writer.process.wait();
        }
    }

    fn fail(&mut self, reason: &str) -> ! {
        self.terminate();
        panic!("{reason}");
    }
}

impl Drop for Writers {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub(super) fn now_micros() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).expect("clock after epoch").as_micros()
}

pub(super) fn record(prefix: &str, index: usize) -> RepositoryRecord {
    RepositoryRecord {
        id: RecordId::parse(&format!("{index:0width$x}", width = RECORD_ID_LENGTH))
            .expect("record id"),
        canonical_git_dir: LocalDirectoryPath::parse(&format!(
            "/profile-writers/{prefix}/{index}/.git"
        ))
        .expect("git dir"),
        display_name: format!("{prefix}-{index}"),
        last_opened_at: LAST_OPENED_AT,
        pinned_rank: None,
    }
}

fn report_field(fields: &[(&str, &str)], name: &str) -> String {
    fields
        .iter()
        .find(|(key, _)| *key == name)
        .map(|(_, value)| (*value).to_owned())
        .expect("report field present")
}

fn parse_report(output: &str) -> ChildReport {
    let start = output.find(REPORT_PREFIX).expect("child report marker");
    let line = output[start + REPORT_PREFIX.len()..].lines().next().expect("child report line");
    let fields: Vec<(&str, &str)> =
        line.split_whitespace().filter_map(|field| field.split_once('=')).collect();
    ChildReport {
        committed: report_field(&fields, COMMITTED_FIELD).parse().expect("committed number"),
        busy: report_field(&fields, BUSY_FIELD).parse().expect("busy number"),
        first_write_micros: report_field(&fields, FIRST_WRITE_FIELD)
            .parse()
            .expect("first write number"),
        last_write_micros: report_field(&fields, LAST_WRITE_FIELD)
            .parse()
            .expect("last write number"),
    }
}

fn spawn_writer(data: &Path, child: usize) -> Writer {
    let index = (child * CHILD_INDEX_STRIDE).to_string();
    let writes = WRITES_PER_CHILD.to_string();
    spawn_child(
        CHILD_TEST_NAME,
        &[
            (CHILD_DATA_DIR_ENV, data.as_os_str()),
            (CHILD_INDEX_ENV, OsStr::new(&index)),
            (CHILD_WRITES_ENV, OsStr::new(&writes)),
        ],
    )
}

pub(super) fn spawn_child(test_name: &str, environment: &[(&str, &OsStr)]) -> Writer {
    let mut process = Command::new(std::env::current_exe().expect("test executable"))
        .args([test_name, "--exact", "--nocapture"])
        .envs(environment.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("self-exec child");
    let stdout = process.stdout.take().expect("child stdout");
    let start = process.stdin.take();
    let (announce, ready) = channel();
    let output = std::thread::spawn(move || {
        let mut collected = String::new();
        let mut announced = false;
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if !announced && line.contains(READY_MARKER) {
                announced = true;
                let _ = announce.send(());
            }
            collected.push_str(&line);
            collected.push('\n');
        }
        collected
    });
    Writer { process, start, ready, output: Some(output) }
}

pub(super) fn wait_until_ready(writers: &mut Writers, deadline: Instant) {
    for index in 0..writers.0.len() {
        loop {
            match writers.0[index].ready.try_recv() {
                Ok(()) => break,
                Err(TryRecvError::Disconnected) => {
                    writers.fail("self-exec child exited before ready")
                }
                Err(TryRecvError::Empty) if Instant::now() >= deadline => {
                    writers.fail("self-exec child never became ready")
                }
                Err(TryRecvError::Empty) => std::thread::sleep(POLL_INTERVAL),
            }
        }
    }
}

pub(super) fn release_writers(writers: &mut Writers) {
    for writer in &mut writers.0 {
        let mut start = writer.start.take().expect("child start pipe");
        writeln!(start, "{START_SIGNAL}").expect("start signal");
        start.flush().expect("start flush");
    }
}

fn collect_reports(writers: &mut Writers, deadline: Instant) -> Vec<ChildReport> {
    collect_outputs(writers, deadline).iter().map(String::as_str).map(parse_report).collect()
}

pub(super) fn collect_outputs(writers: &mut Writers, deadline: Instant) -> Vec<String> {
    let mut outputs = Vec::with_capacity(writers.0.len());
    for index in 0..writers.0.len() {
        loop {
            match writers.0[index].process.try_wait().expect("child status") {
                Some(status) => {
                    assert!(status.success(), "self-exec child failed");
                    break;
                }
                None if Instant::now() >= deadline => {
                    writers.fail("self-exec child exceeded its deadline")
                }
                None => std::thread::sleep(POLL_INTERVAL),
            }
        }
        let output = writers.0[index].output.take().expect("child output thread");
        outputs.push(output.join().expect("child output joined"));
    }
    outputs
}

pub(super) fn p99(samples: &mut [Duration]) -> Duration {
    samples.sort();
    let rank = (samples.len() * P99_PERCENT).div_ceil(PERCENT);
    samples[rank - 1]
}

#[tokio::test]
async fn profile_writer_child() {
    let Some(data) = std::env::var_os(CHILD_DATA_DIR_ENV) else {
        return;
    };
    let base: usize = std::env::var(CHILD_INDEX_ENV).expect("index").parse().expect("index number");
    let writes: usize =
        std::env::var(CHILD_WRITES_ENV).expect("writes").parse().expect("writes number");
    let peer = store::open_peer_sql_store(Path::new(&data)).expect("peer store");
    println!("{READY_MARKER}");
    std::io::stdout().flush().expect("ready flush");
    let mut signal = String::new();
    std::io::stdin().read_line(&mut signal).expect("start signal");
    let mut committed = 0_usize;
    let mut busy = 0_usize;
    let first_write_micros = now_micros();
    for write in 0..writes {
        match peer.seed_repository(record(CHILD_PREFIX, base + write)).await {
            Ok(()) => committed += 1,
            Err(Error::StoreBusy { .. }) => busy += 1,
            Err(other) => panic!("profile write failed: {other:?}"),
        }
    }
    let last_write_micros = now_micros();
    println!(
        "{REPORT_PREFIX} {COMMITTED_FIELD}={committed} {BUSY_FIELD}={busy} {FIRST_WRITE_FIELD}={first_write_micros} {LAST_WRITE_FIELD}={last_write_micros}"
    );
}

#[tokio::test]
async fn child_processes_commit_every_profile_write_beside_the_daemon_without_busy() {
    let root = setup();
    let data = root.path().join(DATA_DIRECTORY);
    let gui = store::open_app_sql_store(&data).expect("gui store");
    let mut daemon = Running(
        daemon_command(root.path(), None)
            .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
            .spawn()
            .expect("daemon process"),
    );
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.expect("ready timeout").expect("ready").trim(),
        READY_LINE
    );
    wait_for_run_host(root.path()).await;

    let deadline = Instant::now() + CHILD_DEADLINE;
    let mut writers = Writers((0..CHILD_COUNT).map(|child| spawn_writer(&data, child)).collect());
    wait_until_ready(&mut writers, deadline);

    let mut gui_latencies = Vec::with_capacity(GUI_WRITES);
    let mut gui_starts = Vec::with_capacity(GUI_WRITES);
    let mut gui_busy = 0_usize;
    release_writers(&mut writers);
    for write in 0..GUI_WRITES {
        let started = Instant::now();
        gui_starts.push(now_micros());
        match gui.seed_repository(record(GUI_PREFIX, GUI_INDEX_BASE + write)).await {
            Ok(()) => {}
            Err(Error::StoreBusy { .. }) => gui_busy += 1,
            Err(other) => panic!("gui write failed: {other:?}"),
        }
        gui_latencies.push(started.elapsed());
        tokio::time::sleep(GUI_WRITE_INTERVAL).await;
    }

    let reports = collect_reports(&mut writers, deadline);

    let first_child_write =
        reports.iter().map(|report| report.first_write_micros).min().expect("child reports");
    let last_child_write =
        reports.iter().map(|report| report.last_write_micros).max().expect("child reports");
    let overlapping_gui_writes = gui_starts
        .iter()
        .filter(|started| (first_child_write..=last_child_write).contains(started))
        .count();
    assert!(overlapping_gui_writes > 0, "gui writes never overlapped the child writes");
    assert!(overlapping_gui_writes <= gui_starts.len());

    let committed: usize = reports.iter().map(|report| report.committed).sum();
    let busy: usize = reports.iter().map(|report| report.busy).sum();
    let expected = reports.len() * WRITES_PER_CHILD;
    assert!(committed > 0, "no child wrote");
    assert_eq!(reports.len(), CHILD_COUNT);
    assert_eq!(committed, expected);
    assert_eq!(busy, 0);
    assert_eq!(gui_busy, 0);

    let rows = gui.list_repositories().await.expect("repositories listed");
    let child_rows = rows.iter().filter(|row| row.display_name.starts_with(CHILD_PREFIX)).count();
    let gui_rows = rows.iter().filter(|row| row.display_name.starts_with(GUI_PREFIX)).count();
    assert_eq!(child_rows, committed);
    assert_eq!(gui_rows, gui_latencies.len());
    assert_eq!(rows.len(), child_rows + gui_rows);

    assert!(!gui_latencies.is_empty());
    let slowest_percentile = p99(&mut gui_latencies);
    assert!(
        slowest_percentile <= GUI_WRITE_P99_BOUND,
        "gui write p99 {slowest_percentile:?} exceeds {GUI_WRITE_P99_BOUND:?}"
    );
}
