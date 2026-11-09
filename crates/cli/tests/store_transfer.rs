use crate::common;

use serde_json::Value;
use std::path::Path;
use std::process::Output;
use store::engine::{
    DEFAULT_COMMIT_LIMITS, EXPORT_MAGIC, Engine, PROBE_SYNCED, RecordKey, WriteSet,
};

const ENGINE_FILE: &str = "engine.redb";
const EXPORT_FILE: &str = "engine.export";
const NEWER_FILE: &str = "newer.export";
const DATA_DIR_ENV: &str = "GITVANE_DATA_DIR";
const RECORD_KEYS: [&str; 3] = ["alpha", "beta", "gamma"];
const RECORD_VALUE: &str = "value";
const NEWER_EXPORT_FORMAT: u32 = 99;
const HEADER_TAIL_BYTES: usize = 12;

fn gv_store(data_dir: &Path, arguments: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_gv"))
        .env(DATA_DIR_ENV, data_dir)
        .arg("store")
        .args(arguments)
        .arg("--json")
        .output()
        .unwrap()
}

fn reply(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

fn seed(data_dir: &Path) {
    let engine = Engine::open(&data_dir.join(ENGINE_FILE), DEFAULT_COMMIT_LIMITS).unwrap();
    for key in RECORD_KEYS {
        let mut set = WriteSet::new();
        set.put(&PROBE_SYNCED, &RecordKey::new().text(key), &RECORD_VALUE.to_owned()).unwrap();
        engine.submit(set).unwrap().wait().unwrap();
    }
    engine.close().unwrap();
}

fn read_all(data_dir: &Path) -> Vec<Option<String>> {
    let engine = Engine::open(&data_dir.join(ENGINE_FILE), DEFAULT_COMMIT_LIMITS).unwrap();
    let snapshot = engine.snapshot().unwrap();
    let values = RECORD_KEYS
        .iter()
        .map(|key| {
            snapshot
                .get(&PROBE_SYNCED, &RecordKey::new().text(key))
                .unwrap()
                .map(|record| record.value)
        })
        .collect();
    drop(snapshot);
    engine.close().unwrap();
    values
}

#[test]
fn store_export_then_import_restores_every_record_in_a_fresh_data_directory() {
    let source = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let export_file = source.path().join(EXPORT_FILE);
    seed(source.path());
    let exported = gv_store(source.path(), &["export", export_file.to_str().unwrap()]);
    assert_eq!(exported.status.code(), Some(0), "{}", String::from_utf8_lossy(&exported.stdout));
    assert_eq!(reply(&exported)["status"], "success");
    assert!(export_file.metadata().unwrap().len() > EXPORT_MAGIC.len() as u64);
    let imported = gv_store(destination.path(), &["import", export_file.to_str().unwrap()]);
    assert_eq!(imported.status.code(), Some(0), "{}", String::from_utf8_lossy(&imported.stdout));
    let restored = read_all(destination.path());
    assert_eq!(restored.len(), RECORD_KEYS.len());
    assert!(restored.iter().all(|value| value.as_deref() == Some(RECORD_VALUE)));
    assert_eq!(restored, read_all(source.path()));
}

#[test]
fn store_export_refuses_a_data_directory_without_an_engine() {
    let empty = tempfile::tempdir().unwrap();
    let export_file = empty.path().join(EXPORT_FILE);
    let output = gv_store(empty.path(), &["export", export_file.to_str().unwrap()]);
    assert_ne!(output.status.code(), Some(0));
    assert_eq!(reply(&output)["status"], "failure");
    assert!(!export_file.exists());
    assert!(!empty.path().join(ENGINE_FILE).exists());
}

#[test]
fn store_export_refuses_to_overwrite_an_existing_file() {
    let source = tempfile::tempdir().unwrap();
    let export_file = source.path().join(EXPORT_FILE);
    seed(source.path());
    std::fs::write(&export_file, b"keep").unwrap();
    let output = gv_store(source.path(), &["export", export_file.to_str().unwrap()]);
    assert_ne!(output.status.code(), Some(0));
    assert_eq!(reply(&output)["status"], "failure");
    assert_eq!(std::fs::read(&export_file).unwrap(), b"keep");
}

#[test]
fn store_import_refuses_a_newer_export_format_and_leaves_no_engine() {
    let destination = tempfile::tempdir().unwrap();
    let newer = destination.path().join(NEWER_FILE);
    let header =
        [EXPORT_MAGIC.as_slice(), &NEWER_EXPORT_FORMAT.to_be_bytes(), &[0; HEADER_TAIL_BYTES]]
            .concat();
    std::fs::write(&newer, header).unwrap();
    let output = gv_store(destination.path(), &["import", newer.to_str().unwrap()]);
    assert_ne!(output.status.code(), Some(0));
    let failure = reply(&output);
    assert_eq!(failure["status"], "failure");
    assert!(failure["message"].as_str().unwrap().contains(&NEWER_EXPORT_FORMAT.to_string()));
    assert!(!destination.path().join(ENGINE_FILE).exists());
}

#[test]
fn store_import_refuses_an_existing_engine() {
    let source = tempfile::tempdir().unwrap();
    let occupied = tempfile::tempdir().unwrap();
    let export_file = source.path().join(EXPORT_FILE);
    seed(source.path());
    seed(occupied.path());
    assert_eq!(
        gv_store(source.path(), &["export", export_file.to_str().unwrap()]).status.code(),
        Some(0)
    );
    let output = gv_store(occupied.path(), &["import", export_file.to_str().unwrap()]);
    assert_ne!(output.status.code(), Some(0));
    assert_eq!(reply(&output)["status"], "failure");
    assert!(read_all(occupied.path()).iter().all(|value| value.as_deref() == Some(RECORD_VALUE)));
}
