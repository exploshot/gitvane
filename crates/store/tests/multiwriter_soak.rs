#![cfg(unix)]

use redb::{Database, ReadableDatabase, ReadableTable};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "multiwriter_soak/protocol.rs"]
mod protocol;

use protocol::{
    BLIND_TABLE, COUNTER_TABLE, MAX_WORKER_ID, SHARED_COUNTER_KEY, STOP_FILE, ack_path,
    blind_value, database_path, open_multi_writer, worker_counter_key,
};

const WORKER_BINARY: &str = env!("CARGO_BIN_EXE_multiwriter_soak_worker");
const REPORT_PREFIX: &str = "soak-report: ";
const GUI_BATCH: u64 = 16;
const CLI_BATCH: u64 = 1;
const GUI_WORKERS: u32 = 2;
const UNBOUNDED_QUOTA: u64 = u64::MAX;
const FAULT_ACK_TARGET: usize = 10;
const KILLED_VICTIMS: [u32; 2] = [0, GUI_WORKERS];
const FAULT_SURVIVORS: [u32; 2] = [GUI_WORKERS + 1, GUI_WORKERS + 2];
const PROGRESS_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const WORKER_EXIT_TIMEOUT: Duration = Duration::from_secs(120);

struct Worker {
    id: u32,
    child: Child,
}

struct Totals {
    keys: u64,
    acknowledged: u64,
}

fn emit(line: &str) {
    let mut stderr = std::io::stderr();
    stderr.write_all(format!("{REPORT_PREFIX}{line}\n").as_bytes()).unwrap();
}

fn spawn_worker(directory: &Path, id: u32) -> Worker {
    assert!(id < MAX_WORKER_ID);
    let child = Command::new(WORKER_BINARY)
        .arg(directory)
        .arg(id.to_string())
        .arg(batch_for(id).to_string())
        .arg(UNBOUNDED_QUOTA.to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Worker { id, child }
}

fn batch_for(id: u32) -> u64 {
    if id < GUI_WORKERS { GUI_BATCH } else { CLI_BATCH }
}

fn create_database(directory: &Path) -> Database {
    let database = open_multi_writer(&database_path(directory)).unwrap();
    let transaction = database.begin_write().unwrap();
    transaction.open_table(BLIND_TABLE).unwrap();
    {
        let mut counters = transaction.open_table(COUNTER_TABLE).unwrap();
        counters.insert(SHARED_COUNTER_KEY, 0).unwrap();
        for id in 0..MAX_WORKER_ID {
            counters.insert(worker_counter_key(id).as_str(), 0).unwrap();
        }
    }
    transaction.commit().unwrap();
    database
}

fn wait_for_exit(worker: &mut Worker, phase: &str) {
    let deadline = Instant::now() + WORKER_EXIT_TIMEOUT;
    loop {
        if let Some(status) = worker.child.try_wait().unwrap() {
            assert!(status.success(), "{phase}: worker {} exited with {status}", worker.id);
            return;
        }
        if Instant::now() >= deadline {
            worker.child.kill().unwrap();
            worker.child.wait().unwrap();
            panic!("{phase}: worker {} did not exit within {WORKER_EXIT_TIMEOUT:?}", worker.id);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn finish_workers(directory: &Path, workers: Vec<Worker>, phase: &str) {
    fs::write(directory.join(STOP_FILE), b"").unwrap();
    for mut worker in workers {
        wait_for_exit(&mut worker, phase);
    }
    fs::remove_file(directory.join(STOP_FILE)).unwrap();
}

fn read_acknowledgements(directory: &Path, id: u32) -> Vec<u64> {
    match fs::read(ack_path(directory, id)) {
        Ok(bytes) => bytes
            .chunks_exact(size_of::<u64>())
            .map(|chunk| u64::from_le_bytes(chunk.try_into().unwrap()))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("{error}"),
    }
}

fn verify(database: &Database, directory: &Path, ids: &[u32]) -> Totals {
    let read = database.begin_read().unwrap();
    let blind = read.open_table(BLIND_TABLE).unwrap();
    let counters = read.open_table(COUNTER_TABLE).unwrap();
    let mut per_worker: BTreeMap<u32, u64> = BTreeMap::new();
    for entry in blind.iter().unwrap() {
        let (key, value) = entry.unwrap();
        let (id, sequence) = key.value();
        assert_eq!(value.value(), blind_value(id, sequence), "corrupt value for {id}/{sequence}");
        let count = per_worker.entry(id).or_insert(0);
        assert_eq!(*count, sequence, "gap in worker {id} before sequence {sequence}");
        *count += 1;
    }
    let keys: u64 = per_worker.values().sum();
    assert!(keys > 0, "soak wrote nothing");
    assert_eq!(counters.get(SHARED_COUNTER_KEY).unwrap().unwrap().value(), keys);
    let mut acknowledged = 0;
    for id in ids {
        let present = per_worker.get(id).copied().unwrap_or(0);
        let counter = counters.get(worker_counter_key(*id).as_str()).unwrap().unwrap().value();
        assert_eq!(counter, present, "worker {id} counter disagrees with its keys");
        let last = read_acknowledgements(directory, *id).last().copied().unwrap_or(0);
        assert!(present >= last, "worker {id} lost acknowledged writes: {present} < {last}");
        acknowledged += last;
    }
    assert!(acknowledged > 0, "no acknowledged writes were recorded");
    Totals { keys, acknowledged }
}

fn acknowledged_commits(directory: &Path, id: u32) -> usize {
    read_acknowledgements(directory, id).len()
}

fn wait_for_commits(directory: &Path, id: u32, target: usize) {
    let deadline = Instant::now() + PROGRESS_TIMEOUT;
    while acknowledged_commits(directory, id) < target {
        assert!(Instant::now() < deadline, "worker {id} stalled before {target} commits");
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn survivor_commits(directory: &Path, ids: &[u32]) -> usize {
    ids.iter().map(|id| acknowledged_commits(directory, *id)).sum()
}

fn wait_for_survivor_commits(directory: &Path, ids: &[u32], target: usize) {
    let deadline = Instant::now() + PROGRESS_TIMEOUT;
    while survivor_commits(directory, ids) < target {
        assert!(Instant::now() < deadline, "survivors stalled before {target} commits");
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn spawn_unbounded(directory: &Path, ids: &[u32]) -> Vec<Worker> {
    ids.iter().map(|id| spawn_worker(directory, *id)).collect()
}

#[test]
fn killed_writers_lose_no_acknowledged_commit_and_survivors_continue() {
    let directory = tempfile::tempdir().unwrap();
    let database = create_database(directory.path());
    let mut ids: Vec<u32> = KILLED_VICTIMS.to_vec();
    ids.extend(FAULT_SURVIVORS);
    let mut workers = spawn_unbounded(directory.path(), &ids);
    assert_eq!(workers.len(), KILLED_VICTIMS.len() + FAULT_SURVIVORS.len());
    for victim in KILLED_VICTIMS {
        wait_for_commits(directory.path(), victim, FAULT_ACK_TARGET);
        let position = workers.iter().position(|worker| worker.id == victim).unwrap();
        let mut dead = workers.swap_remove(position);
        dead.child.kill().unwrap();
        dead.child.wait().unwrap();
        let acknowledged = acknowledged_commits(directory.path(), victim);
        assert!(acknowledged >= FAULT_ACK_TARGET);
        let before = survivor_commits(directory.path(), &FAULT_SURVIVORS);
        wait_for_survivor_commits(directory.path(), &FAULT_SURVIVORS, before + FAULT_ACK_TARGET);
        assert_eq!(acknowledged_commits(directory.path(), victim), acknowledged);
    }
    assert_eq!(workers.len(), FAULT_SURVIVORS.len());
    finish_workers(directory.path(), workers, "killed_writers");
    drop(database);
    let reopened = open_multi_writer(&database_path(directory.path())).unwrap();
    let totals = verify(&reopened, directory.path(), &ids);
    emit(&format!("kill9 keys={} acknowledged={}", totals.keys, totals.acknowledged));
}
