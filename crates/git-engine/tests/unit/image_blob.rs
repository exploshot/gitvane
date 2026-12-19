use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use git2::{Oid, Repository};
use shared_types::ImageBlobRead;

use super::{
    MAX_IMAGE_SNAPSHOT_BYTES, MAX_IMAGE_SNAPSHOT_ENTRIES, MAX_IMAGE_SNAPSHOT_LOCATORS,
    SNAPSHOT_DIR_PREFIX, SNAPSHOT_FILE_PREFIX, SNAPSHOT_OWNER_LOCK_FILE, SnapshotBatch,
    SnapshotDirectory, SnapshotRead, SnapshotStore, read_image_blob_in, repository_key,
};

const SNAPSHOT_POPULATION_FLOOR: usize = 2;
const EXTRA_IMAGE_COUNT: usize = 1;
const SMALL_IMAGE_BYTES: usize = 64;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const CONCURRENT_READ_DEADLINE: Duration = Duration::from_secs(30);

fn image_bytes(index: usize, size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    bytes[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
    let marker = index.to_le_bytes();
    bytes[PNG_SIGNATURE.len()..PNG_SIGNATURE.len() + marker.len()].copy_from_slice(&marker);
    bytes
}

fn new_store() -> Mutex<SnapshotStore> {
    Mutex::new(SnapshotStore::new())
}

#[test]
fn next_process_recovers_abandoned_snapshot_files_and_preserves_live_snapshots() {
    let root = tempfile::tempdir().expect("temporary root");
    std::fs::set_permissions(root.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .expect("private root");
    let live = SnapshotDirectory::new_in(root.path()).expect("live snapshot directory");
    let abandoned = tempfile::Builder::new()
        .prefix(SNAPSHOT_DIR_PREFIX)
        .tempdir_in(root.path())
        .expect("abandoned snapshot directory");
    std::fs::write(abandoned.path().join(SNAPSHOT_OWNER_LOCK_FILE), b"")
        .expect("unheld owner lock");
    let stale_file = abandoned.path().join(format!("{SNAPSHOT_FILE_PREFIX}stale"));
    std::fs::write(&stale_file, PNG_SIGNATURE).expect("abandoned snapshot file");
    assert!(stale_file.is_file());
    std::mem::forget(abandoned);
    let recovered = SnapshotDirectory::new_in(root.path()).expect("recovered snapshot directory");
    assert!(!stale_file.exists());
    assert!(live.directory.path().is_dir());
    assert!(recovered.directory.path().is_dir());
}

#[test]
fn full_pinned_batch_keeps_locator_count_bounded_and_issues_every_oid() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let store = new_store();
    let mut batch = SnapshotBatch::new(&store);
    let retained = MAX_IMAGE_SNAPSHOT_ENTRIES;
    let image_count = retained + MAX_IMAGE_SNAPSHOT_LOCATORS + EXTRA_IMAGE_COUNT;
    let mut issued = 0;
    for index in 0..image_count {
        let oid = batch
            .snapshot_working_image(
                &repo,
                &format!("image-{index}.png"),
                &image_bytes(index, SMALL_IMAGE_BYTES),
            )
            .expect("snapshot outcome");
        assert!(!oid.is_empty());
        issued += 1;
        let guard = store.lock().expect("store");
        assert!(guard.entries.len() <= MAX_IMAGE_SNAPSHOT_ENTRIES);
        assert!(guard.total_bytes <= MAX_IMAGE_SNAPSHOT_BYTES);
        assert!(guard.locator_paths.len() <= MAX_IMAGE_SNAPSHOT_LOCATORS);
    }
    assert!(issued >= SNAPSHOT_POPULATION_FLOOR);
    assert_eq!(issued, image_count);
    {
        let guard = store.lock().expect("store");
        assert_eq!(guard.entries.len(), retained);
        assert_eq!(guard.locator_paths.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
        assert_eq!(guard.locator_order.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
        assert_eq!(guard.pinned.len(), retained + MAX_IMAGE_SNAPSHOT_LOCATORS);
    }
    batch.release().expect("release batch");
    assert!(store.lock().expect("store").pinned.is_empty());
}

#[test]
fn stale_locator_returns_typed_unavailable_state() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let store = new_store();
    let mut batch = SnapshotBatch::new(&store);
    for index in 0..MAX_IMAGE_SNAPSHOT_ENTRIES {
        batch
            .snapshot_working_image(
                &repo,
                &format!("retained-{index}.png"),
                &image_bytes(index, SMALL_IMAGE_BYTES),
            )
            .expect("retained snapshot");
    }
    let image = directory.path().join("located.png");
    let original = image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES, SMALL_IMAGE_BYTES);
    std::fs::write(&image, &original).expect("located image");
    let oid =
        batch.snapshot_working_image(&repo, "located.png", &original).expect("located snapshot");
    {
        let guard = store.lock().expect("store");
        assert!(guard.entries.len() >= SNAPSHOT_POPULATION_FLOOR);
        assert_eq!(guard.entries.len(), MAX_IMAGE_SNAPSHOT_ENTRIES);
        assert_eq!(guard.locator_paths.len(), 1);
    }
    batch.release().expect("release batch");
    std::fs::write(&image, image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES + 1, SMALL_IMAGE_BYTES))
        .expect("changed image");
    assert!(matches!(
        read_image_blob_in(&store, path, &oid).expect("preview state"),
        ImageBlobRead::Unavailable
    ));
}

#[test]
fn image_read_completes_while_a_batch_is_still_attaching() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let store = new_store();
    let mut batch = SnapshotBatch::new(&store);
    let first = image_bytes(0, SMALL_IMAGE_BYTES);
    let oid = batch.snapshot_working_image(&repo, "first.png", &first).expect("first snapshot");
    let (sender, receiver) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            sender.send(read_image_blob_in(&store, path, &oid)).expect("deliver read");
        });
        let read = receiver.recv_timeout(CONCURRENT_READ_DEADLINE);
        let second =
            batch.snapshot_working_image(&repo, "second.png", &image_bytes(1, SMALL_IMAGE_BYTES));
        batch.release().expect("release batch");
        second.expect("second snapshot while a read is served");
        let read =
            read.expect("read completes without waiting for the batch").expect("snapshot preview");
        assert!(matches!(read, ImageBlobRead::Ready { bytes, .. } if bytes == first));
    });
}

#[test]
fn snapshot_read_survives_concurrent_eviction_after_open() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let store = new_store();
    let mut batch = SnapshotBatch::new(&store);
    let expected = image_bytes(0, SMALL_IMAGE_BYTES);
    let oid = batch.snapshot_working_image(&repo, "image.png", &expected).expect("snapshot");
    batch.release().expect("release batch");
    let key = (repository_key(&repo).expect("repository key"), Oid::from_str(&oid).expect("oid"));
    let source = store.lock().expect("store").source(&key).expect("open snapshot");
    let removed_path = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut guard = store.lock().expect("store");
                let removed =
                    guard.evict_oldest_unpinned().expect("eviction").expect("retained snapshot");
                let path = removed.path.to_path_buf();
                drop(removed);
                path
            })
            .join()
            .expect("eviction thread")
    });
    assert!(!removed_path.exists());
    assert!(
        matches!(source.read().expect("snapshot read"), SnapshotRead::Bytes(bytes) if bytes == expected)
    );
}

#[test]
fn concurrent_batch_cannot_evict_entries_pinned_by_another_batch() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let store = new_store();
    let mut holder = SnapshotBatch::new(&store);
    let mut oids = Vec::new();
    for index in 0..MAX_IMAGE_SNAPSHOT_ENTRIES {
        oids.push(
            holder
                .snapshot_working_image(
                    &repo,
                    &format!("held-{index}.png"),
                    &image_bytes(index, SMALL_IMAGE_BYTES),
                )
                .expect("held snapshot"),
        );
    }
    let mut contender = SnapshotBatch::new(&store);
    contender
        .snapshot_working_image(
            &repo,
            "contender.png",
            &image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES, SMALL_IMAGE_BYTES),
        )
        .expect("contender snapshot");
    {
        let guard = store.lock().expect("store");
        assert!(oids.len() >= SNAPSHOT_POPULATION_FLOOR);
        assert_eq!(guard.entries.len(), MAX_IMAGE_SNAPSHOT_ENTRIES);
        assert_eq!(guard.locator_paths.len(), 1);
    }
    for oid in &oids {
        assert!(matches!(
            read_image_blob_in(&store, path, oid).expect("held preview"),
            ImageBlobRead::Ready { .. }
        ));
    }
    holder.release().expect("release holder");
    contender
        .snapshot_working_image(
            &repo,
            "after-release.png",
            &image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES + 1, SMALL_IMAGE_BYTES),
        )
        .expect("snapshot after release");
    assert_eq!(store.lock().expect("store").entries.len(), MAX_IMAGE_SNAPSHOT_ENTRIES);
    contender.release().expect("release contender");
    assert!(store.lock().expect("store").pinned.is_empty());
}
