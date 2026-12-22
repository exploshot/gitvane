use shared_types::{
    AppSettings,
    repository_insights::{HistorySizeReport, LargeHistoryBlob, SIZE_INSIGHT_SCHEMA_VERSION},
};
use store::{
    cache_engine_metrics, cache_engine_path, get_app_settings, get_history_size_report,
    open_app_sql_store, open_cache_engine, put_app_settings, put_history_size_report,
};

const CORRUPT_BYTES: usize = 8192;
const CORRUPT_FILL: u8 = 0xA5;

fn report() -> HistorySizeReport {
    HistorySizeReport {
        schema_version: SIZE_INSIGHT_SCHEMA_VERSION,
        snapshot: "snapshot".to_owned(),
        blobs: vec![LargeHistoryBlob {
            path: "large.bin".to_owned(),
            oid: "a".repeat(40),
            size_bytes: 8,
            first_commit: "b".repeat(40),
            last_commit: "c".repeat(40),
            at_head: false,
            retained_at_head: false,
        }],
        estimated_reclaimable_bytes: 8,
    }
}

fn cached(engine: &store::engine::Engine) -> Option<HistorySizeReport> {
    get_history_size_report(engine, "repository", "snapshot").unwrap()
}

fn close_durable(durable: &store::SqlStore) {
    tokio::runtime::Runtime::new().unwrap().block_on(durable.close()).unwrap();
}

#[test]
fn deleting_the_cache_file_keeps_durable_state_and_the_cache_rebuilds() {
    let root = tempfile::tempdir().unwrap();
    let durable = open_app_sql_store(root.path()).unwrap();
    assert!(get_app_settings(&durable).unwrap().is_none());
    put_app_settings(&durable, &AppSettings::default()).unwrap();
    let engine = open_cache_engine(root.path()).unwrap();
    assert!(cached(&engine).is_none());
    put_history_size_report(&engine, "repository", &report()).unwrap();
    assert!(!cached(&engine).unwrap().blobs.is_empty());
    engine.close().unwrap();

    std::fs::remove_file(cache_engine_path(root.path())).unwrap();

    assert_eq!(get_app_settings(&durable).unwrap(), Some(AppSettings::default()));
    let rebuilt = open_cache_engine(root.path()).unwrap();
    assert!(cached(&rebuilt).is_none());
    put_history_size_report(&rebuilt, "repository", &report()).unwrap();
    assert_eq!(cached(&rebuilt), Some(report()));
    close_durable(&durable);
}

#[test]
fn an_opened_cache_engine_publishes_metrics_before_its_first_write() {
    let root = tempfile::tempdir().unwrap();
    let engine = open_cache_engine(root.path()).unwrap();

    assert_eq!(cache_engine_metrics(root.path()).unwrap(), Some(engine.metrics()));
    engine.close().unwrap();
}

#[test]
fn opening_an_engine_removes_only_the_snapshots_of_dead_owners() {
    let root = tempfile::tempdir().unwrap();
    let peers = cache_engine_path(root.path()).with_extension("peers");
    let [dead, held, held_lock] =
        ["dead.json", "held.json", "held.lock"].map(|name| peers.join(name));
    open_cache_engine(root.path()).unwrap().close().unwrap();
    for file in [&dead, &held, &held_lock] {
        std::fs::write(file, "{}").unwrap();
    }
    let lock = std::fs::File::open(&held_lock).unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockShared).unwrap();

    let engine = open_cache_engine(root.path()).unwrap();

    assert_eq!([dead.exists(), held.exists(), held_lock.exists()], [false, true, true]);
    engine.close().unwrap();
}

#[test]
fn a_corrupt_cache_file_is_rebuilt_without_touching_durable_state() {
    let root = tempfile::tempdir().unwrap();
    let durable = open_app_sql_store(root.path()).unwrap();
    put_app_settings(&durable, &AppSettings::default()).unwrap();
    let engine = open_cache_engine(root.path()).unwrap();
    put_history_size_report(&engine, "repository", &report()).unwrap();
    assert!(!cached(&engine).unwrap().blobs.is_empty());
    engine.close().unwrap();

    std::fs::write(cache_engine_path(root.path()), vec![CORRUPT_FILL; CORRUPT_BYTES]).unwrap();

    let rebuilt = open_cache_engine(root.path()).unwrap();
    assert!(cached(&rebuilt).is_none());
    put_history_size_report(&rebuilt, "repository", &report()).unwrap();
    assert_eq!(cached(&rebuilt), Some(report()));
    assert_eq!(get_app_settings(&durable).unwrap(), Some(AppSettings::default()));
    close_durable(&durable);
}
