use std::sync::Mutex;

use shared_types::ImageBlobRead;

use super::{
    MAX_IMAGE_BLOB_BYTES, MAX_IMAGE_SNAPSHOT_ENTRIES, SNAPSHOT_DIR_PREFIX, SNAPSHOT_FILE_PREFIX,
    SNAPSHOT_OWNER_LOCK_FILE, SnapshotBatch, SnapshotDirectory, SnapshotStore, read_image_blob_in,
};

const SNAPSHOT_POPULATION_FLOOR: usize = 2;
const SMALL_IMAGE_BYTES: usize = 64;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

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
fn stale_locator_returns_typed_unavailable_state() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().expect("repository path");
    let store = new_store();
    let mut batch = SnapshotBatch::new(&store);
    for index in 0..MAX_IMAGE_SNAPSHOT_ENTRIES {
        batch
            .snapshot_working_blob(
                &repo,
                &format!("retained-{index}.png"),
                &image_bytes(index, SMALL_IMAGE_BYTES),
                MAX_IMAGE_BLOB_BYTES,
            )
            .expect("retained snapshot");
    }
    let image = directory.path().join("located.png");
    let original = image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES, SMALL_IMAGE_BYTES);
    std::fs::write(&image, &original).expect("located image");
    let oid = batch
        .snapshot_working_blob(&repo, "located.png", &original, MAX_IMAGE_BLOB_BYTES)
        .expect("located snapshot");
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
fn concurrent_batch_cannot_evict_entries_pinned_by_another_batch() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().expect("repository path");
    let store = new_store();
    let mut holder = SnapshotBatch::new(&store);
    let mut oids = Vec::new();
    for index in 0..MAX_IMAGE_SNAPSHOT_ENTRIES {
        oids.push(
            holder
                .snapshot_working_blob(
                    &repo,
                    &format!("held-{index}.png"),
                    &image_bytes(index, SMALL_IMAGE_BYTES),
                    MAX_IMAGE_BLOB_BYTES,
                )
                .expect("held snapshot"),
        );
    }
    let mut contender = SnapshotBatch::new(&store);
    contender
        .snapshot_working_blob(
            &repo,
            "contender.png",
            &image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES, SMALL_IMAGE_BYTES),
            MAX_IMAGE_BLOB_BYTES,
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
        .snapshot_working_blob(
            &repo,
            "after-release.png",
            &image_bytes(MAX_IMAGE_SNAPSHOT_ENTRIES + 1, SMALL_IMAGE_BYTES),
            MAX_IMAGE_BLOB_BYTES,
        )
        .expect("snapshot after release");
    assert_eq!(store.lock().expect("store").entries.len(), MAX_IMAGE_SNAPSHOT_ENTRIES);
    contender.release().expect("release contender");
    assert!(store.lock().expect("store").pinned.is_empty());
}

#[test]
fn listing_unstaged_uassets_writes_no_snapshots() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().unwrap();
    let asset = directory.path().join("asset.uasset");
    std::fs::write(&asset, b"\0before").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("asset.uasset")).unwrap();
    index.write().unwrap();
    std::fs::write(&asset, b"\0after").unwrap();
    let key = super::repository_key(&repo).unwrap();
    let assert_no_snapshots = || {
        let guard = super::snapshots().lock().unwrap();
        assert_eq!(guard.entries.keys().filter(|(root, _)| root == &key).count(), 0);
        assert_eq!(guard.locator_paths.keys().filter(|(root, _)| root == &key).count(), 0);
    };
    assert_no_snapshots();
    let files = crate::get_diff(path, &shared_types::DiffTarget::WorkdirToIndex).unwrap();
    assert_eq!(files.len(), 1);
    assert!(files[0].binary);
    assert_eq!(files[0].new_blob.as_ref().unwrap().working.as_ref().unwrap().path, "asset.uasset");
    assert_no_snapshots();
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn write_lfs_object(repo: &git2::Repository, content: &[u8]) -> String {
    let oid = sha256_hex(content);
    let object_path = repo.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
    std::fs::create_dir_all(object_path.parent().expect("lfs object parent"))
        .expect("lfs object directories");
    std::fs::write(&object_path, content).expect("lfs object bytes");
    oid
}

fn commit_pointer(repo: &git2::Repository, oid_hex: &str, size: u64) -> git2::Oid {
    let text =
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid_hex}\nsize {size}\n");
    repo.blob(text.as_bytes()).expect("pointer blob")
}

#[test]
fn commit_with_pointer_to_small_png_in_the_local_store_shows_the_picture() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().expect("repository path");
    let content = image_bytes(0, SMALL_IMAGE_BYTES);
    let oid_hex = write_lfs_object(&repo, &content);
    let pointer_oid = commit_pointer(&repo, &oid_hex, content.len() as u64);
    let store = new_store();
    match read_image_blob_in(&store, path, &pointer_oid.to_string()).expect("image read") {
        ImageBlobRead::Ready { mime_type, bytes, size } => {
            assert_eq!(mime_type, "image/png");
            assert_eq!(bytes, content);
            assert_eq!(size, content.len() as u64);
        }
        _ => panic!("pointer to a present LFS object must show the picture"),
    }
}

#[test]
fn empty_lfs_store_gives_the_not_downloaded_notice() {
    let (directory, repo) = test_support::repository();
    let path = directory.path().to_str().expect("repository path");
    let content = image_bytes(0, SMALL_IMAGE_BYTES);
    let missing_oid = sha256_hex(&content);
    let pointer_oid = commit_pointer(&repo, &missing_oid, content.len() as u64);
    let store = new_store();
    assert!(matches!(
        read_image_blob_in(&store, path, &pointer_oid.to_string()).expect("image read"),
        ImageBlobRead::LfsNotDownloaded { size } if size == content.len() as u64
    ));
}
