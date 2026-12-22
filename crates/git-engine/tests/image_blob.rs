use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use git2::{ObjectType, Oid, Repository};
use shared_types::{DiffTarget, ImageBlobRead};

use crate::common::commit_all;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const SNAPSHOT_COUNT: usize = 21;
const SNAPSHOT_FLOOR: usize = 2;
static SNAPSHOT_TEST_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn isolate_snapshots() -> MutexGuard<'static, ()> {
    SNAPSHOT_TEST_LOCK.lock().expect("snapshot test lock")
}

#[test]
fn image_blob_read_enforces_size_cap_before_loading_content() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let small = repo.blob(PNG_SIGNATURE).expect("small blob");
    let large = repo.blob(&vec![0; git_engine::MAX_IMAGE_BLOB_BYTES + 1]).expect("large blob");
    let path = directory.path().to_str().expect("repository path");
    let small_read = git_engine::read_image_blob(path, &small.to_string()).expect("small preview");
    let large_read = git_engine::read_image_blob(path, &large.to_string()).expect("large preview");
    assert!(matches!(small_read, ImageBlobRead::Ready { mime_type, bytes, size }
        if mime_type == "image/png" && bytes.as_slice() == PNG_SIGNATURE && size == PNG_SIGNATURE.len() as u64));
    assert!(matches!(large_read, ImageBlobRead::TooLarge { size }
        if size == (git_engine::MAX_IMAGE_BLOB_BYTES + 1) as u64));
}

#[test]
fn edited_working_image_keeps_immutable_object_id_without_writing_an_object() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let image = directory.path().join("image.png");
    std::fs::write(&image, PNG_SIGNATURE).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("image.png")).expect("stage image");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.push(1);
    std::fs::write(&image, &changed).expect("changed image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("image diff");
    let hash = file.new_blob.expect("new blob").oid.expect("working hash");
    let parsed = Oid::from_str(&hash).expect("hash object id");
    assert_eq!(parsed, Oid::hash_object(ObjectType::Blob, &changed).expect("content hash"));
    assert!(!repo.odb().expect("object database").exists(parsed));
    assert!(matches!(git_engine::read_image_blob(path, &hash).expect("preview"),
        ImageBlobRead::Ready { bytes, size, .. } if bytes == changed && size == changed.len() as u64));
    std::fs::write(&image, PNG_SIGNATURE).expect("subsequent edit");
    assert!(matches!(git_engine::read_image_blob(path, &hash).expect("original preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed));
    assert!(!repo.odb().expect("object database").exists(parsed));
    let other_directory = tempfile::tempdir().expect("other directory");
    Repository::init(other_directory.path()).expect("other repository");
    let other_path = other_directory.path().to_str().expect("other repository path");
    assert!(matches!(
        git_engine::read_image_blob(other_path, &hash),
        Ok(ImageBlobRead::Unavailable)
    ));
}

#[test]
fn worktree_wip_diff_previews_all_images_beyond_snapshot_budget() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut git_index = repo.index().expect("index");
    for index in 0..SNAPSHOT_COUNT {
        let name = format!("image-{index}.png");
        std::fs::write(directory.path().join(&name), PNG_SIGNATURE).expect("initial image");
        git_index.add_path(std::path::Path::new(&name)).expect("stage image");
    }
    git_index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut changed = HashMap::new();
    for index in 0..SNAPSHOT_COUNT {
        let name = format!("image-{index}.png");
        let mut bytes = vec![index as u8; git_engine::MAX_IMAGE_BLOB_BYTES];
        bytes[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
        std::fs::write(directory.path().join(&name), &bytes).expect("changed image");
        changed.insert(name, bytes);
    }
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("WIP diff");
    assert!(files.len() >= SNAPSHOT_FLOOR);
    assert_eq!(files.len(), SNAPSHOT_COUNT);
    assert_eq!(changed.len(), SNAPSHOT_COUNT);
    for name in changed.keys() {
        std::fs::write(directory.path().join(name), PNG_SIGNATURE).expect("subsequent edit");
    }
    let mut previewed = 0;
    for file in files {
        let name = file.new_path.expect("image path");
        let bytes = changed.get(&name).expect("changed image bytes");
        let blob = file.new_blob.expect("new blob");
        assert_eq!(blob.bytes, bytes.len() as u64);
        let oid = blob.oid.expect("working image object id");
        previewed += 1;
        assert!(matches!(git_engine::read_image_blob(path, &oid).expect("snapshot preview"),
            ImageBlobRead::Ready { bytes: actual, .. } if actual.as_slice() == bytes.as_slice()));
    }
    assert!(previewed >= SNAPSHOT_FLOOR);
    assert_eq!(previewed, SNAPSHOT_COUNT);
}

#[test]
fn changed_excalidraw_file_keeps_its_text_diff_and_reads_as_a_drawing() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let drawing = directory.path().join("flow.excalidraw");
    std::fs::write(&drawing, r#"{"type":"excalidraw","elements":[]}"#).expect("drawing");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("flow.excalidraw")).expect("stage drawing");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    std::fs::write(&drawing, r#"{"type":"excalidraw","elements":[1]}"#).expect("changed drawing");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "flow.excalidraw")
        .expect("drawing diff");
    assert!(!file.binary && !file.hunks.is_empty());
    for blob in [file.old_blob, file.new_blob] {
        let oid = blob.expect("blob").oid.expect("object id");
        let read = git_engine::read_image_blob(path, &oid).expect("preview");
        assert!(matches!(read, ImageBlobRead::Ready { mime_type, .. }
            if mime_type == git_engine::EXCALIDRAW_MIME));
    }
    assert!(git_engine::is_drawing_path(b"docs/Flow.excalidraw.json"));
    assert!(!git_engine::is_image_path(b"docs/flow.json"));
}
