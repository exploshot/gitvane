use super::{
    APP_DATA_DIRECTORY_ENVIRONMENT, DEADLINE, Running, daemon_command, setup, wait_for_run_host,
};
use shared_errors::Error;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use store::{LocalDirectoryPath, RECORD_ID_LENGTH, RecordId, RepositoryRecord};

const CHILD_TEST_NAME: &str = "profile_writers::profile_writer_child";
const CHILD_DATA_DIR_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_DATA_DIR";
const CHILD_INDEX_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_INDEX";
const CHILD_WRITES_ENV: &str = "GITVANE_TEST_PROFILE_WRITER_WRITES";
const REPORT_PREFIX: &str = "profile-writer-report";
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
}

fn record(prefix: &str, index: usize) -> RepositoryRecord {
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

fn parse_report(output: &str) -> ChildReport {
    let line = output
        .lines()
        .find_map(|line| line.strip_prefix(REPORT_PREFIX))
        .expect("child report line");
    let mut fields = line.split_whitespace().map(|field| {
        field.split_once('=').expect("report field").1.parse::<usize>().expect("report number")
    });
    ChildReport {
        committed: fields.next().expect("committed field"),
        busy: fields.next().expect("busy field"),
    }
}

fn spawn_child(data: &Path, child: usize) -> std::process::Child {
    Command::new(std::env::current_exe().expect("test executable"))
        .args([CHILD_TEST_NAME, "--exact", "--nocapture"])
        .env(CHILD_DATA_DIR_ENV, data)
        .env(CHILD_INDEX_ENV, (child * CHILD_INDEX_STRIDE).to_string())
        .env(CHILD_WRITES_ENV, WRITES_PER_CHILD.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("profile writer child")
}

fn p99(samples: &mut [Duration]) -> Duration {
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
    let mut committed = 0_usize;
    let mut busy = 0_usize;
    for write in 0..writes {
        match peer.upsert_repository(record(CHILD_PREFIX, base + write)).await {
            Ok(()) => committed += 1,
            Err(Error::StoreBusy { .. }) => busy += 1,
            Err(other) => panic!("profile write failed: {other:?}"),
        }
    }
    println!("{REPORT_PREFIX} committed={committed} busy={busy}");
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

    let children: Vec<_> = (0..CHILD_COUNT)
        .map(|child| {
            let child = spawn_child(&data, child);
            tokio::task::spawn_blocking(move || child.wait_with_output().expect("child output"))
        })
        .collect();

    let mut gui_latencies = Vec::with_capacity(GUI_WRITES);
    let mut gui_busy = 0_usize;
    for write in 0..GUI_WRITES {
        let started = Instant::now();
        match gui.upsert_repository(record(GUI_PREFIX, GUI_INDEX_BASE + write)).await {
            Ok(()) => {}
            Err(Error::StoreBusy { .. }) => gui_busy += 1,
            Err(other) => panic!("gui write failed: {other:?}"),
        }
        gui_latencies.push(started.elapsed());
        tokio::time::sleep(GUI_WRITE_INTERVAL).await;
    }

    let mut reports = Vec::with_capacity(CHILD_COUNT);
    for child in children {
        let output = tokio::time::timeout(CHILD_DEADLINE, child)
            .await
            .expect("child deadline")
            .expect("child joined");
        assert!(output.status.success(), "profile writer child failed");
        reports.push(parse_report(&String::from_utf8(output.stdout).expect("child stdout")));
    }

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
