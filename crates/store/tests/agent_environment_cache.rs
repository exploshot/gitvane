use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::FileExt;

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
    assert!(cache.contains(FIRST_KEY).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(cache.restore_into(FIRST_KEY, &mut restored).unwrap());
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
    let image = root.path().join("agent-environment-cache").join(format!("{FIRST_KEY}.img"));
    File::create(&image).unwrap().write_all(b"abcdef").unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(!cache.restore_into(FIRST_KEY, &mut restored).unwrap());
    assert_eq!(fs::read(&destination).unwrap(), vec![0; 6]);
    fs::write(&image, b"short").unwrap();
    assert!(!cache.restore_into(FIRST_KEY, &mut restored).unwrap());
    assert_eq!(fs::read(&destination).unwrap(), vec![0; 6]);
    assert!(cache.contains("../unsafe").is_err());
    cache.rebuild(FIRST_KEY).unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
}

#[test]
fn missing_published_image_is_a_cache_miss() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    let source = root.path().join("source.img");
    fs::write(&source, b"123456").unwrap();
    cache.publish(FIRST_KEY, &source).unwrap();
    let image = root.path().join("agent-environment-cache").join(format!("{FIRST_KEY}.img"));
    fs::remove_file(image).unwrap();
    assert!(!cache.contains(FIRST_KEY).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(!cache.restore_into(FIRST_KEY, &mut restored).unwrap());
    assert_eq!(fs::read(destination).unwrap(), vec![0; 6]);
}

#[test]
fn restored_source_stays_open_after_cache_eviction() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    let image = root.path().join("source.img");
    fs::write(&image, b"123456").unwrap();
    cache.publish(FIRST_KEY, &image).unwrap();
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    let source = cache.restore_into_with_source(FIRST_KEY, &mut restored).unwrap().unwrap();
    cache.rebuild(FIRST_KEY).unwrap();
    let mut bytes = [0_u8; 6];
    source.read_exact_at(&mut bytes, 0).unwrap();
    assert_eq!(&bytes, b"123456");
    assert_eq!(fs::read(destination).unwrap(), bytes);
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
    assert!(cache.setup_recorded(FIRST_KEY).unwrap());
    assert!(!cache.selected_snapshot_available(&selected).unwrap());
    let destination = root.path().join("destination.img");
    let mut restored = File::create(&destination).unwrap();
    restored.set_len(6).unwrap();
    assert!(cache.restore_selected_into_with_source(&selected, &mut restored).unwrap().is_none());
    assert_eq!(fs::read(destination).unwrap(), vec![0; 6]);
}

#[test]
fn setup_record_tracks_key_and_is_removed_by_rebuild_and_prune() {
    let root = tempfile::tempdir().unwrap();
    let cache = AgentEnvironmentCache::with_budget(root.path(), 10).unwrap();
    assert!(!cache.setup_recorded(FIRST_KEY).unwrap());
    cache.record_setup(FIRST_KEY).unwrap();
    assert!(cache.setup_recorded(FIRST_KEY).unwrap());
    assert_eq!(cache.last_setup_skipped(FIRST_KEY).unwrap(), None);
    cache.record_setup_decision(FIRST_KEY, false).unwrap();
    assert_eq!(cache.last_setup_skipped(FIRST_KEY).unwrap(), Some(false));
    cache.record_setup_decision(FIRST_KEY, true).unwrap();
    assert_eq!(cache.last_setup_skipped(FIRST_KEY).unwrap(), Some(true));
    assert!(!cache.setup_recorded(SECOND_KEY).unwrap());
    cache.rebuild(FIRST_KEY).unwrap();
    assert!(!cache.setup_recorded(FIRST_KEY).unwrap());
    assert_eq!(cache.last_setup_skipped(FIRST_KEY).unwrap(), None);
    cache.record_setup(SECOND_KEY).unwrap();
    cache.record_setup_decision(SECOND_KEY, false).unwrap();
    assert_eq!(cache.prune().unwrap(), 0);
    assert!(!cache.setup_recorded(SECOND_KEY).unwrap());
    assert_eq!(cache.last_setup_skipped(SECOND_KEY).unwrap(), None);
    assert!(cache.record_setup("../unsafe").is_err());
}
