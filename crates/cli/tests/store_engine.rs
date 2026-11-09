use crate::common;

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use store::engine::{Engine, PROBE_INDEXED_SOURCE, PROBE_SYNCED, RecordKey, WriteSet};

const PROBE_RECORDS: u32 = 3;
const METRIC_WRITES: u32 = 20;
const PUBLISHED_WRITES_FLOOR: u64 = 8;

fn gv_store(data_dir: &Path, arguments: &[&str]) -> (i32, Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--json")
        .args(arguments)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_dir)
        .output()
        .unwrap();
    (output.status.code().unwrap(), serde_json::from_slice(&output.stdout).unwrap())
}

fn put_probe_records(engine: &Engine, count: u32) {
    for index in 0..count {
        let mut set = WriteSet::new();
        set.put(&PROBE_SYNCED, &RecordKey::new().u32(index), &format!("value-{index}")).unwrap();
        engine.submit(set).unwrap().wait().unwrap();
    }
}

fn seeded_directory() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    let engine = store::open_cache_engine(directory.path()).unwrap();
    put_probe_records(&engine, PROBE_RECORDS);
    engine.close().unwrap();
    directory
}

#[test]
fn inspect_lists_keyspaces_with_counts_and_decoded_samples() {
    let directory = seeded_directory();
    let (code, reply) =
        gv_store(directory.path(), &["store", "inspect", "--keyspace", "engine.probe_synced"]);
    assert_eq!(code, 0, "{reply}");
    assert_eq!(reply["command"], "store.inspect");
    let keyspaces = reply["result"]["keyspaces"].as_array().unwrap();
    assert_eq!(keyspaces.len(), 1);
    assert_eq!(keyspaces[0]["records"], PROBE_RECORDS);
    let samples = keyspaces[0]["samples"].as_array().unwrap();
    assert_eq!(samples.len(), PROBE_RECORDS as usize);
    assert!(samples[0]["value"].as_str().unwrap().contains("value-0"));
}

#[test]
fn inspect_refuses_an_unknown_keyspace_and_a_missing_engine_file() {
    let directory = seeded_directory();
    let (code, _) = gv_store(directory.path(), &["store", "inspect", "--keyspace", "no.such"]);
    assert_ne!(code, 0);
    let empty = tempfile::tempdir().unwrap();
    let (code, _) = gv_store(empty.path(), &["store", "inspect"]);
    assert_ne!(code, 0);
}

#[test]
fn verify_reports_a_source_record_missing_its_index_entry() {
    let directory = seeded_directory();
    let (code, clean) = gv_store(directory.path(), &["store", "verify"]);
    assert_eq!(code, 0, "{clean}");
    assert!(clean["result"]["findings"].as_array().unwrap().is_empty());
    let engine = store::open_cache_engine(directory.path()).unwrap();
    let mut set = WriteSet::new();
    set.put(&PROBE_INDEXED_SOURCE, &RecordKey::new().u32(1), &"orphan".to_owned()).unwrap();
    engine.submit(set).unwrap().wait().unwrap();
    engine.close().unwrap();
    let (code, broken) = gv_store(directory.path(), &["store", "verify"]);
    assert_eq!(code, 0, "{broken}");
    let findings = broken["result"]["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1, "{broken}");
    assert_eq!(findings[0]["kind"], "missingIndexEntry");
    assert_eq!(findings[0]["index"], "engine.probe_index");
}

#[test]
fn compact_is_refused_while_a_peer_holds_the_engine_open() {
    let directory = seeded_directory();
    let peer = store::open_cache_engine(directory.path()).unwrap();
    let (code, refused) = gv_store(directory.path(), &["store", "compact"]);
    assert_ne!(code, 0, "{refused}");
    assert_eq!(refused["status"], "failure");
    peer.close().unwrap();
    let (code, compacted) = gv_store(directory.path(), &["store", "compact"]);
    assert_eq!(code, 0, "{compacted}");
    let before = compacted["result"]["fileBytesBefore"].as_u64().unwrap();
    assert!(before > 0);
    assert!(compacted["result"]["fileBytesAfter"].as_u64().unwrap() <= before);
}

#[test]
fn status_reports_engine_metrics_published_by_a_live_peer() {
    let fixture = common::repository();
    let directory = tempfile::tempdir().unwrap();
    let engine = store::open_cache_engine(directory.path()).unwrap();
    put_probe_records(&engine, METRIC_WRITES);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .args(["--json", "status"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, directory.path())
        .output()
        .unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success", "{reply}");
    let metrics = &reply["result"]["engineMetrics"];
    assert!(metrics["writesCommitted"].as_u64().unwrap() >= PUBLISHED_WRITES_FLOOR, "{reply}");
    assert!(metrics["enqueueToDurable"]["samples"].as_u64().unwrap() >= PUBLISHED_WRITES_FLOOR);
    engine.close().unwrap();
}
