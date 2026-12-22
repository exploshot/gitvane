use std::path::Path;
use std::process::Command;

use shared_errors::Error;
use shared_types::{LocalCheckDefinition, LocalRepositoryIdentity, MAX_LOCAL_CHECK_ARGUMENTS};
use store::{JobSequenceLedger, SqlStore, durable_engine_path, open_peer_sql_store};

const CHILD_ROOT: &str = "NGG3915_CHILD_ROOT";
const LEDGER_FILE: &str = "job-sequences/sequences.redb";
const TEST_NAME: &str = "durable_engine_reopen::engine_reopens_after_a_disk_full_write_failure";
const FSIZE_SLACK_BYTES: u64 = 4096;
const HEALED_FSIZE_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
const OVERSIZED_ARGUMENT_COUNT: usize = 64;
const OVERSIZED_ARGUMENT_BYTES: usize = 4096;
const MAX_OVERSIZED_ATTEMPTS: usize = 20;
const MAX_LEDGER_ATTEMPTS: usize = 2048;
const LEDGER_WARMUP_ATTEMPTS: usize = 8;

fn definition(name: &str, argument_count: usize, argument_bytes: usize) -> LocalCheckDefinition {
    LocalCheckDefinition {
        name: name.to_owned(),
        program: "check".to_owned(),
        args: vec!["x".repeat(argument_bytes); argument_count],
        timeout_secs: 30,
    }
}

fn ignore_fsize_signal() {
    let previous = unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    assert_ne!(previous, libc::SIG_ERR, "install SIGXFSZ handler");
}

fn set_fsize_limit(bytes: u64) {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &mut limit) }, 0, "getrlimit");
    limit.rlim_cur = bytes;
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limit) }, 0, "setrlimit");
}

fn write_until_failure(runtime: &tokio::runtime::Runtime, store: &SqlStore) -> usize {
    for attempt in 0..MAX_OVERSIZED_ATTEMPTS {
        let identity = LocalRepositoryIdentity::new(format!("repo-oversized-{attempt}"));
        let definition =
            definition("oversized", OVERSIZED_ARGUMENT_COUNT, OVERSIZED_ARGUMENT_BYTES);
        match runtime.block_on(store.put_local_check_definition(identity, definition)) {
            Ok(()) => continue,
            Err(Error::Store { .. }) => return attempt,
            Err(other) => {
                panic!("expected a store I/O failure under the fsize limit, got {other:?}")
            }
        }
    }
    MAX_OVERSIZED_ATTEMPTS
}

fn assert_validation_error_keeps_the_engine_open(
    runtime: &tokio::runtime::Runtime,
    store: &SqlStore,
) {
    let over_limit = definition("over-limit", MAX_LOCAL_CHECK_ARGUMENTS + 1, 1);
    let over_limit_identity = LocalRepositoryIdentity::new("repo-over-limit");
    match runtime.block_on(store.put_local_check_definition(over_limit_identity, over_limit)) {
        Err(Error::Validation { .. }) => {}
        other => {
            panic!("expected a validation error for an over-limit argument count, got {other:?}")
        }
    }
    let healthy_identity = LocalRepositoryIdentity::new("repo-healthy-after-validation");
    let healthy_definition = definition("healthy", 1, 8);
    runtime
        .block_on(
            store.put_local_check_definition(healthy_identity.clone(), healthy_definition.clone()),
        )
        .expect("a validation error must not discard the engine under the fsize limit");
    let read_back = runtime
        .block_on(store.list_local_check_definitions(healthy_identity))
        .expect("read through the same engine after a validation error");
    assert_eq!(read_back, vec![healthy_definition]);
}

fn child_main(root: &Path) {
    ignore_fsize_signal();
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let store = open_peer_sql_store(root).expect("open store");
    let engine_file_size = std::fs::metadata(durable_engine_path(root))
        .expect("engine file metadata before the limit")
        .len();
    set_fsize_limit(engine_file_size + FSIZE_SLACK_BYTES);
    assert_validation_error_keeps_the_engine_open(&runtime, &store);

    let failed_at = write_until_failure(&runtime, &store);
    assert!(failed_at < MAX_OVERSIZED_ATTEMPTS, "expected a write to fail under the fsize limit");

    set_fsize_limit(HEALED_FSIZE_LIMIT_BYTES);
    let healed_identity = LocalRepositoryIdentity::new("repo-healed");
    let healed_definition = definition("healed", 1, 8);
    runtime
        .block_on(
            store.put_local_check_definition(healed_identity.clone(), healed_definition.clone()),
        )
        .expect("write through the same handle after the engine heals");
    let read_back = runtime
        .block_on(store.list_local_check_definitions(healed_identity.clone()))
        .expect("read through the same handle after the engine heals");
    assert_eq!(read_back, vec![healed_definition.clone()]);

    runtime.block_on(store.close()).expect("close store");
    let reopened = open_peer_sql_store(root).expect("reopen store");
    let persisted = runtime
        .block_on(reopened.list_local_check_definitions(healed_identity))
        .expect("read after a fresh process-level reopen");
    assert_eq!(persisted, vec![healed_definition]);

    let mut ledger = JobSequenceLedger::open(root).expect("open job sequence ledger");
    for warmup in 0..LEDGER_WARMUP_ATTEMPTS {
        let sequence = ledger.reserve_next(0).expect("warmup reserve_next");
        ledger.accept(&format!("job-key-warmup-{warmup}"), sequence).expect("warmup accept");
    }
    let ledger_file_size = std::fs::metadata(root.join(LEDGER_FILE))
        .expect("ledger file metadata before the limit")
        .len();
    set_fsize_limit(ledger_file_size + FSIZE_SLACK_BYTES);
    let mut ledger_failed = false;
    for attempt in 0..MAX_LEDGER_ATTEMPTS {
        let sequence = match ledger.reserve_next(0) {
            Ok(sequence) => sequence,
            Err(Error::Store { .. }) => {
                ledger_failed = true;
                break;
            }
            Err(other) => {
                panic!("expected a store I/O failure under the fsize limit, got {other:?}")
            }
        };
        match ledger.accept(&format!("job-key-{attempt}"), sequence) {
            Ok(_) => {}
            Err(Error::Store { .. }) => {
                ledger_failed = true;
                break;
            }
            Err(other) => {
                panic!("expected a store I/O failure under the fsize limit, got {other:?}")
            }
        }
    }
    assert!(ledger_failed, "expected a job ledger write to fail under the fsize limit");

    set_fsize_limit(HEALED_FSIZE_LIMIT_BYTES);
    let healed_sequence =
        ledger.reserve_next(0).expect("reserve through the same handle after heal");
    assert!(
        ledger
            .accept("job-key-healed", healed_sequence)
            .expect("accept through the same handle after heal")
    );
    assert_eq!(
        ledger.last_sequence("job-key-healed").expect("read through the same handle after heal"),
        Some(healed_sequence)
    );
}

#[test]
fn engine_reopens_after_a_disk_full_write_failure() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        child_main(Path::new(&root));
        return;
    }
    let root = tempfile::tempdir().expect("tempdir");
    let status = Command::new(std::env::current_exe().expect("test executable"))
        .arg(TEST_NAME)
        .arg("--exact")
        .arg("--nocapture")
        .env(CHILD_ROOT, root.path())
        .status()
        .expect("spawn child");
    assert!(status.success(), "child process should heal after the simulated disk-full write");
}
