use git2::Repository;

use super::{
    MAX_IMAGE_BLOB_BYTES, MAX_IMAGE_SNAPSHOT_BYTES, MAX_IMAGE_SNAPSHOT_ENTRIES,
    MAX_IMAGE_SNAPSHOT_LOCATORS, begin_snapshot_batch,
};

const SNAPSHOT_POPULATION_FLOOR: usize = 2;
const EXTRA_IMAGE_COUNT: usize = 1;
const SMALL_IMAGE_BYTES: usize = 64;

fn image_bytes(index: usize, size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    let marker = index.to_le_bytes();
    bytes[..marker.len()].copy_from_slice(&marker);
    bytes
}

#[test]
fn full_protected_batch_keeps_locator_count_bounded() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut batch = begin_snapshot_batch().expect("snapshot batch");
    let retained = MAX_IMAGE_SNAPSHOT_BYTES / MAX_IMAGE_BLOB_BYTES;
    let image_count = retained + MAX_IMAGE_SNAPSHOT_LOCATORS + EXTRA_IMAGE_COUNT;
    let mut previewable = 0;
    let mut unavailable = 0;
    for index in 0..image_count {
        let size = if index < retained { MAX_IMAGE_BLOB_BYTES } else { SMALL_IMAGE_BYTES };
        let oid = batch
            .snapshot_working_image(&repo, &format!("image-{index}.png"), &image_bytes(index, size))
            .expect("snapshot outcome");
        if oid.is_some() {
            previewable += 1;
        } else {
            unavailable += 1;
        }
        assert!(batch.store.entries.len() <= MAX_IMAGE_SNAPSHOT_ENTRIES);
        assert!(batch.store.total_bytes <= MAX_IMAGE_SNAPSHOT_BYTES);
        assert!(batch.store.locator_paths.len() <= MAX_IMAGE_SNAPSHOT_LOCATORS);
    }
    assert!(previewable >= SNAPSHOT_POPULATION_FLOOR);
    assert_eq!(previewable, retained + MAX_IMAGE_SNAPSHOT_LOCATORS);
    assert_eq!(unavailable, EXTRA_IMAGE_COUNT);
    assert_eq!(batch.store.entries.len(), retained);
    assert_eq!(batch.store.locator_paths.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
    assert_eq!(batch.store.locator_order.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
    assert_eq!(batch.protected.len(), previewable);
}
