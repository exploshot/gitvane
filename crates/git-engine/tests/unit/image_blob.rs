use git2::Repository;
use shared_types::ImageBlobRead;

use super::{
    MAX_IMAGE_SNAPSHOT_BYTES, MAX_IMAGE_SNAPSHOT_ENTRIES, MAX_IMAGE_SNAPSHOT_LOCATORS,
    begin_snapshot_batch,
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
fn full_protected_batch_keeps_locator_count_bounded_and_issues_every_oid() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut batch = begin_snapshot_batch().expect("snapshot batch");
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
        assert!(batch.store.entries.len() <= MAX_IMAGE_SNAPSHOT_ENTRIES);
        assert!(batch.store.total_bytes <= MAX_IMAGE_SNAPSHOT_BYTES);
        assert!(batch.store.locator_paths.len() <= MAX_IMAGE_SNAPSHOT_LOCATORS);
    }
    assert!(issued >= SNAPSHOT_POPULATION_FLOOR);
    assert_eq!(issued, image_count);
    assert_eq!(batch.store.entries.len(), retained);
    assert_eq!(batch.store.locator_paths.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
    assert_eq!(batch.store.locator_order.len(), MAX_IMAGE_SNAPSHOT_LOCATORS);
    assert_eq!(batch.protected.len(), retained + MAX_IMAGE_SNAPSHOT_LOCATORS);
}

#[test]
fn stale_locator_returns_typed_unavailable_state() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let mut batch = begin_snapshot_batch().expect("snapshot batch");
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
    assert!(batch.store.entries.len() >= SNAPSHOT_POPULATION_FLOOR);
    assert_eq!(batch.store.entries.len(), MAX_IMAGE_SNAPSHOT_ENTRIES);
    assert_eq!(batch.store.locator_paths.len(), 1);
    drop(batch);
    std::fs::write(&image, image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES + 1, SMALL_IMAGE_BYTES))
        .expect("changed image");
    assert!(matches!(
        super::read_image_blob(path, &oid).expect("preview state"),
        ImageBlobRead::Unavailable
    ));
}
