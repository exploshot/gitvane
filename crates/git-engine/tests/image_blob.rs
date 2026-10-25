use git2::Repository;
use shared_errors::Error;
use shared_types::DiffTarget;
use shared_types::ImageBlobRead;

use crate::common::commit_all;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[test]
fn image_blob_read_enforces_size_cap_before_loading_content() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let small = repo.blob(PNG_SIGNATURE).expect("small blob");
    let large = repo.blob(&vec![0; git_engine::MAX_IMAGE_BLOB_BYTES + 1]).expect("large blob");
    let path = directory.path().to_str().expect("repository path");
    let results = [
        git_engine::read_image_blob(path, &small.to_string()).expect("small preview"),
        git_engine::read_image_blob(path, &large.to_string()).expect("large preview"),
    ];
    assert!(matches!(&results[0], ImageBlobRead::Ready { mime_type, bytes, size }
        if mime_type == "image/png" && bytes.as_slice() == PNG_SIGNATURE && *size == PNG_SIGNATURE.len() as u64));
    assert!(matches!(&results[1], ImageBlobRead::TooLarge { size }
        if *size == (git_engine::MAX_IMAGE_BLOB_BYTES + 1) as u64));
}

#[test]
fn image_blob_read_rejects_invalid_and_non_blob_object_ids() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let tree = repo.treebuilder(None).expect("tree builder").write().expect("tree");
    let path = directory.path().to_str().expect("repository path");
    let results = [
        git_engine::read_image_blob(path, "../image.png"),
        git_engine::read_image_blob(path, &tree.to_string()),
    ];
    assert!(matches!(&results[0], Err(Error::Validation { .. })));
    assert!(matches!(&results[1], Err(Error::Validation { .. })));
}

#[test]
fn workdir_image_diff_publishes_a_bounded_blob_id() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let image = directory.path().join("image.png");
    let mut initial = PNG_SIGNATURE.to_vec();
    initial.extend_from_slice(b"\0before");
    std::fs::write(&image, initial).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("image.png")).expect("stage image");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.extend_from_slice(b"\0after");
    std::fs::write(&image, &changed).expect("changed image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("image diff");
    let sides = [file.old_blob.as_ref(), file.new_blob.as_ref()];
    assert!(sides.iter().flatten().count() >= 2);
    let oid = file.new_blob.expect("new blob").oid.expect("snapshot oid");
    let parsed = git2::Oid::from_str(&oid).expect("snapshot object id");
    assert!(
        matches!(repo.find_blob(parsed), Err(error) if error.code() == git2::ErrorCode::NotFound)
    );
    assert!(matches!(git_engine::read_image_blob(path, &oid).expect("preview"),
        ImageBlobRead::Ready { bytes, size, .. } if bytes == changed && size == changed.len() as u64));
}
