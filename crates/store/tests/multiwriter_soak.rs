#![cfg(unix)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use redb::{Database, ReadableDatabase, ReadableTable};
use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};

#[path = "multiwriter_soak/protocol.rs"]
mod protocol;
use protocol::{
    BLIND_TABLE, COUNTER_TABLE, MAX_WORKER_ID, SAMPLE_FIELD_BYTES, SHARED_COUNTER_KEY, STOP_FILE,
    ack_path, blind_value, database_path, open_multi_writer, pause_path, stats_path,
    worker_counter_key,
};

const WORKER_BINARY: &str = env!("CARGO_BIN_EXE_multiwriter_soak_worker");
const REPORT_PREFIX: &str = "soak-report: ";
const GUI_BATCH: u64 = 16;
const CLI_BATCH: u64 = 1;
const GUI_WORKERS: u32 = 2;
const CLI_WORKERS: u32 = 4;
const EXACT_PHASE_QUOTA: u64 = 250;
const UNBOUNDED_QUOTA: u64 = u64::MAX;
const P99_LOCK_WAIT_LIMIT: Duration = Duration::from_millis(250);
const CHAOS_ROUNDS: u32 = 8;
const FAULT_ACK_TARGET: usize = 10;
const KILLED_VICTIMS: [u32; 2] = [0, GUI_WORKERS];
const FAULT_SURVIVORS: [u32; 2] = [GUI_WORKERS + 1, GUI_WORKERS + 2];
const STOPPED_VICTIM: u32 = 0;
static SOAK_SERIAL: Mutex<()> = Mutex::new(());

const WARMUP_KEYS: u64 = 200;
const PROGRESS_KEYS: u64 = 20;
const PROGRESS_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(5);
const STOP_HOLD: Duration = Duration::from_millis(500);
const MAX_JITTER_MS: u64 = 40;
const COMPACTION_TIMEOUT: Duration = Duration::from_secs(60);
const WORKER_EXIT_TIMEOUT: Duration = Duration::from_secs(120);
const RNG_SEED: u64 = 0x2545_F491_4F6C_DD1D;
const PERCENT_SCALE: usize = 100;
const MEDIAN_PERCENT: usize = 50;
const TAIL_PERCENT: usize = 99;

struct Worker {
    id: u32,
    child: Child,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

struct Totals {
    keys: u64,
    acknowledged: u64,
}

fn emit(line: &str) {
    let mut stderr = std::io::stderr();
    stderr.write_all(format!("{REPORT_PREFIX}{line}\n").as_bytes()).unwrap();
}

fn spawn_worker(directory: &Path, id: u32, batch: u64, quota: u64) -> Worker {
    assert!(id < MAX_WORKER_ID);
    let child = Command::new(WORKER_BINARY)
        .arg(directory)
        .arg(id.to_string())
        .arg(batch.to_string())
        .arg(quota.to_string())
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

fn shared_counter(database: &Database) -> u64 {
    let read = database.begin_read().unwrap();
    let table = read.open_table(COUNTER_TABLE).unwrap();
    table.get(SHARED_COUNTER_KEY).unwrap().unwrap().value()
}

fn wait_for_shared_at_least(database: &Database, target: u64) {
    let deadline = Instant::now() + PROGRESS_TIMEOUT;
    while shared_counter(database) < target {
        assert!(Instant::now() < deadline, "no commit progress toward {target}");
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn signal(worker: &Worker, signal: Signal) {
    let pid = Pid::from_raw(i32::try_from(worker.child.id()).unwrap()).unwrap();
    kill_process(pid, signal).unwrap();
}

fn stop_between_commits(directory: &Path, worker: &Worker) {
    fs::write(pause_path(directory, worker.id), b"").unwrap();
    let pid = Pid::from_raw(i32::try_from(worker.child.id()).unwrap()).unwrap();
    let (_, status) = waitpid(Some(pid), WaitOptions::UNTRACED).unwrap().unwrap();
    assert!(status.stopped(), "worker {} did not stop: {status:?}", worker.id);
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

fn verify(database: &Database, directory: &Path, ids: &[u32], exact: Option<u64>) -> Totals {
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
        if let Some(quota) = exact {
            assert_eq!(present, quota * batch_for(*id), "worker {id} lost updates");
        }
        acknowledged += last;
    }
    assert!(acknowledged > 0, "no acknowledged writes were recorded");
    Totals { keys, acknowledged }
}

fn percentile(sorted: &[u64], percent: usize) -> Duration {
    let rank = (sorted.len() * percent).div_ceil(PERCENT_SCALE).saturating_sub(1);
    Duration::from_nanos(sorted[rank])
}

fn latency_samples(directory: &Path, ids: &[u32]) -> (Vec<u64>, Vec<u64>) {
    let mut waits = Vec::new();
    let mut durables = Vec::new();
    for id in ids {
        let bytes = fs::read(stats_path(directory, *id)).unwrap();
        for sample in bytes.chunks_exact(SAMPLE_FIELD_BYTES * 2) {
            let (wait, durable) = sample.split_at(SAMPLE_FIELD_BYTES);
            waits.push(u64::from_le_bytes(wait.try_into().unwrap()));
            durables.push(u64::from_le_bytes(durable.try_into().unwrap()));
        }
    }
    waits.sort_unstable();
    durables.sort_unstable();
    (waits, durables)
}

fn exact_phase() {
    let directory = tempfile::tempdir().unwrap();
    let database = create_database(directory.path());
    let ids: Vec<u32> = (0..GUI_WORKERS + CLI_WORKERS).collect();
    let workers: Vec<Worker> = ids
        .iter()
        .map(|id| spawn_worker(directory.path(), *id, batch_for(*id), EXACT_PHASE_QUOTA))
        .collect();
    assert_eq!(workers.len(), ids.len());
    for mut worker in workers {
        wait_for_exit(&mut worker, "exact_phase");
    }
    let totals = verify(&database, directory.path(), &ids, Some(EXACT_PHASE_QUOTA));
    let (waits, durables) = latency_samples(directory.path(), &ids);
    assert_eq!(
        waits.len() as u64,
        EXACT_PHASE_QUOTA * ids.len() as u64,
        "every commit must leave a latency sample"
    );
    let wait_p99 = percentile(&waits, TAIL_PERCENT);
    emit(&format!(
        "exact keys={} acknowledged={} lock_wait_p50={:?} lock_wait_p99={:?} durable_p50={:?} durable_p99={:?} limit={:?}",
        totals.keys,
        totals.acknowledged,
        percentile(&waits, MEDIAN_PERCENT),
        wait_p99,
        percentile(&durables, MEDIAN_PERCENT),
        percentile(&durables, TAIL_PERCENT),
        P99_LOCK_WAIT_LIMIT,
    ));
    assert!(wait_p99 <= P99_LOCK_WAIT_LIMIT, "lock wait p99 {wait_p99:?} over limit");
}

fn chaos_phase() {
    let directory = tempfile::tempdir().unwrap();
    let database = create_database(directory.path());
    let mut rng = Rng(RNG_SEED);
    let mut next_id = GUI_WORKERS + CLI_WORKERS;
    let mut all_ids: Vec<u32> = (0..next_id).collect();
    let mut workers: Vec<Worker> = all_ids
        .iter()
        .map(|id| spawn_worker(directory.path(), *id, batch_for(*id), UNBOUNDED_QUOTA))
        .collect();
    wait_for_shared_at_least(&database, WARMUP_KEYS);
    let mut kills = 0u32;
    let mut stops = 0u32;
    for round in 0..CHAOS_ROUNDS {
        std::thread::sleep(Duration::from_millis(rng.next() % MAX_JITTER_MS));
        let victim = usize::try_from(rng.next()).unwrap() % workers.len();
        let before = shared_counter(&database);
        if round % 2 == 0 {
            let mut dead = workers.swap_remove(victim);
            dead.child.kill().unwrap();
            dead.child.wait().unwrap();
            kills += 1;
            wait_for_shared_at_least(&database, before + PROGRESS_KEYS);
            let id = next_id;
            next_id += 1;
            all_ids.push(id);
            workers.push(spawn_worker(directory.path(), id, batch_for(id), UNBOUNDED_QUOTA));
        } else {
            stop_between_commits(directory.path(), &workers[victim]);
            stops += 1;
            let stopped_at = shared_counter(&database);
            std::thread::sleep(STOP_HOLD);
            let during = shared_counter(&database) - stopped_at;
            signal(&workers[victim], Signal::CONT);
            emit(&format!("stop round={round} survivors_progress_keys_during_stop={during}"));
            if during == 0 {
                let stalled = workers[victim].id;
                finish_workers(directory.path(), workers, "chaos_phase");
                panic!(
                    "round {round}: survivors made no progress for {STOP_HOLD:?} while worker {stalled} was stopped"
                );
            }
            wait_for_shared_at_least(&database, shared_counter(&database) + PROGRESS_KEYS);
        }
    }
    finish_workers(directory.path(), workers, "chaos_phase");
    drop(database);
    let reopened = open_multi_writer(&database_path(directory.path())).unwrap();
    let totals = verify(&reopened, directory.path(), &all_ids, None);
    assert!(kills > 0 && stops > 0);
    emit(&format!(
        "chaos kills={kills} stops={stops} keys={} acknowledged={}",
        totals.keys, totals.acknowledged
    ));
}

fn compact_within_timeout(database: Database) -> (Database, String) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut database = database;
        let outcome = format!("{:?}", database.compact());
        sender.send((database, outcome)).unwrap();
    });
    receiver.recv_timeout(COMPACTION_TIMEOUT).expect("compaction did not finish")
}

fn compaction_phase() {
    let directory = tempfile::tempdir().unwrap();
    let database = create_database(directory.path());
    let id = GUI_WORKERS;
    let worker = spawn_worker(directory.path(), id, CLI_BATCH, UNBOUNDED_QUOTA);
    wait_for_shared_at_least(&database, WARMUP_KEYS);
    let (database, with_peer) = compact_within_timeout(database);
    emit(&format!("compaction_with_live_peer outcome={with_peer}"));
    wait_for_shared_at_least(&database, shared_counter(&database) + PROGRESS_KEYS);
    finish_workers(directory.path(), vec![worker], "compaction_phase");
    let (database, alone) = compact_within_timeout(database);
    emit(&format!("compaction_alone outcome={alone}"));
    verify(&database, directory.path(), &[id], None);
}

fn serialize() -> MutexGuard<'static, ()> {
    SOAK_SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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
    ids.iter().map(|id| spawn_worker(directory, *id, batch_for(*id), UNBOUNDED_QUOTA)).collect()
}

#[test]
fn killed_writers_lose_no_acknowledged_commit_and_survivors_continue() {
    let _serial = serialize();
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
    let totals = verify(&reopened, directory.path(), &ids, None);
    emit(&format!("kill9 keys={} acknowledged={}", totals.keys, totals.acknowledged));
}

#[test]
fn stopped_writer_does_not_block_or_corrupt_peers() {
    let _serial = serialize();
    let directory = tempfile::tempdir().unwrap();
    let database = create_database(directory.path());
    let mut ids = vec![STOPPED_VICTIM];
    ids.extend(FAULT_SURVIVORS);
    let workers = spawn_unbounded(directory.path(), &ids);
    assert_eq!(workers.len(), ids.len());
    wait_for_commits(directory.path(), STOPPED_VICTIM, FAULT_ACK_TARGET);
    let victim = workers.iter().find(|worker| worker.id == STOPPED_VICTIM).unwrap();
    signal(victim, Signal::STOP);
    let before = survivor_commits(directory.path(), &FAULT_SURVIVORS);
    wait_for_survivor_commits(directory.path(), &FAULT_SURVIVORS, before + FAULT_ACK_TARGET);
    let stopped_at = acknowledged_commits(directory.path(), STOPPED_VICTIM);
    signal(victim, Signal::CONT);
    wait_for_commits(directory.path(), STOPPED_VICTIM, stopped_at + FAULT_ACK_TARGET);
    finish_workers(directory.path(), workers, "stopped_writer");
    drop(database);
    let reopened = open_multi_writer(&database_path(directory.path())).unwrap();
    let totals = verify(&reopened, directory.path(), &ids, None);
    emit(&format!("sigstop keys={} acknowledged={}", totals.keys, totals.acknowledged));
}

#[test]
fn multiwriter_soak() {
    let _serial = serialize();
    exact_phase();
    chaos_phase();
    compaction_phase();
}
