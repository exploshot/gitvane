use std::fs::{self, File};
use std::io::{Read, Write};
use store::AgentEnvironmentCache;

const FIRST_KEY: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND_KEY: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn snapshot_cache_restores_verified_bytes_and_evicts_to_budget() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    let first = root.path().join("first.img");
    let second = root.path().join("second.img");
    fs::write(&first, b"123456").unwrap();
    fs::write(&second, b"abcdef").unwrap();
    cache.publish(FIRST_KEY, &first).unwrap();
    cache.record_setup(FIRST_KEY).unwrap();
    let selected = cache.select_setup_snapshot(FIRST_KEY).unwrap().unwrap();
    assert!(cache.contains(FIRST_KEY).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(cache.restore_selected_into_with_source(&selected, &mut restored).unwrap().is_some());
    let mut bytes = Vec::new();
    File::open(&destination).unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, b"123456");
    cache.publish(SECOND_KEY, &second).unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
    assert!(cache.contains(SECOND_KEY).unwrap());
    let status = cache.status().unwrap();
    assert_eq!(status.entries, 1);
    assert_eq!(status.bytes, 6);
    assert_eq!(cache.prune().unwrap(), 1);
    assert_eq!(cache.status().unwrap().entries, 0);
}

#[test]
fn snapshot_cache_misses_corrupt_image_and_rejects_unsafe_key() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    let source = root.path().join("source.img");
    fs::write(&source, b"123456").unwrap();
    cache.publish(FIRST_KEY, &source).unwrap();
    cache.record_setup(FIRST_KEY).unwrap();
    let selected = cache.select_setup_snapshot(FIRST_KEY).unwrap().unwrap();
    let image = root.path().join("agent-environment-cache").join(format!("{FIRST_KEY}.img"));
    File::create(&image).unwrap().write_all(b"abcdef").unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(!cache.restore_selected_into_with_source(&selected, &mut restored).unwrap().is_some());
    assert_eq!(fs::read(&destination).unwrap(), vec![0; 6]);
    fs::write(&image, b"short").unwrap();
    assert!(!cache.restore_selected_into_with_source(&selected, &mut restored).unwrap().is_some());
    assert_eq!(fs::read(&destination).unwrap(), vec![0; 6]);
    assert!(cache.contains("../unsafe").is_err());
    cache.rebuild(FIRST_KEY).unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
}

#[test]
fn selected_setup_image_rejects_republished_record_and_image() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    let image = root.path().join("source.img");
    fs::write(&image, b"123456").unwrap();
    cache.publish(FIRST_KEY, &image).unwrap();
    cache.record_setup(FIRST_KEY).unwrap();
    let selected = cache.select_setup_snapshot(FIRST_KEY).unwrap().unwrap();
    fs::write(&image, b"abcdef").unwrap();
    cache.publish(FIRST_KEY, &image).unwrap();
    assert!(cache.contains(FIRST_KEY).unwrap());
    assert!(cache.select_setup_snapshot(FIRST_KEY).unwrap().is_some());
    assert!(!cache.selected_snapshot_available(&selected).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(cache.restore_selected_into_with_source(&selected, &mut restored).unwrap().is_none());
    assert_eq!(fs::read(destination).unwrap(), vec![0; 6]);
}
