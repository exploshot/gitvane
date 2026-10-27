use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffTarget, ImageBlobRead};

use crate::common::commit_all;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const READ_ONLY_DIRECTORY_MODE: u32 = 0o555;
const MANY_WORKING_IMAGES: usize = 17;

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
fn image_blob_read_rejects_invalid_and_non_blob_object_ids() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let tree = repo.treebuilder(None).expect("tree builder").write().expect("tree");
    let path = directory.path().to_str().expect("repository path");
    assert!(matches!(
        git_engine::read_image_blob(path, "../image.png"),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        git_engine::read_image_blob(path, &tree.to_string()),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn working_image_is_previewed_without_writing_an_object() {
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
    let objects = repo.path().join("objects");
    let original_permissions = std::fs::metadata(&objects).expect("objects metadata").permissions();
    std::fs::set_permissions(&objects, std::fs::Permissions::from_mode(READ_ONLY_DIRECTORY_MODE))
        .expect("read-only objects");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("image diff");
    let hash = file.new_blob.expect("new blob").oid.expect("working hash");
    let parsed = Oid::from_str(&hash).expect("hash object id");
    assert_eq!(parsed, Oid::hash_object(ObjectType::Blob, &changed).expect("content hash"));
    assert!(!repo.odb().expect("object database").exists(parsed));
    std::fs::write(&image, PNG_SIGNATURE).expect("subsequent edit");
    assert!(matches!(git_engine::read_image_blob(path, &hash).expect("preview"),
        ImageBlobRead::Ready { bytes, size, .. } if bytes == changed && size == changed.len() as u64));
    assert!(!repo.odb().expect("object database").exists(parsed));
    let mut newer = changed.clone();
    newer.push(2);
    std::fs::write(&image, &newer).expect("later edit");
    let later = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("later image diff");
    let later_hash = later.new_blob.expect("later blob").oid.expect("later hash");
    let later_oid = Oid::from_str(&later_hash).expect("later object id");
    assert!(!repo.odb().expect("object database").exists(later_oid));
    assert!(matches!(git_engine::read_image_blob(path, &later_hash).expect("later preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == newer));
    assert!(matches!(git_engine::read_image_blob(path, &hash).expect("retained preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed));
    let other_directory = tempfile::tempdir().expect("other temporary directory");
    Repository::init(other_directory.path()).expect("other repository");
    let other_path = other_directory.path().to_str().expect("other repository path");
    assert!(git_engine::read_image_blob(other_path, &hash).is_err());
    std::fs::set_permissions(&objects, original_permissions).expect("restore object permissions");
}

#[test]
fn working_image_previews_remain_available_after_large_diff_assembly() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut index = repo.index().expect("index");
    for number in 0..MANY_WORKING_IMAGES {
        let name = format!("image-{number}.png");
        std::fs::write(directory.path().join(&name), PNG_SIGNATURE).expect("initial image");
        index.add_path(std::path::Path::new(&name)).expect("stage image");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    for number in 0..MANY_WORKING_IMAGES {
        let mut image = vec![0; git_engine::MAX_IMAGE_BLOB_BYTES - 1];
        image[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
        let last = image.len() - 1;
        image[last] = number as u8;
        std::fs::write(directory.path().join(format!("image-{number}.png")), image)
            .expect("changed image");
    }
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_diff(path, &DiffTarget::WorkdirToIndex).expect("workdir diff");
    assert!(!files.is_empty());
    assert_eq!(files.len(), MANY_WORKING_IMAGES);
    std::fs::write(directory.path().join("image-0.png"), PNG_SIGNATURE).expect("subsequent edit");
    let odb = repo.odb().expect("object database");
    let mut seen = std::collections::HashSet::new();
    for file in files {
        let oid = file.new_blob.expect("working blob").oid.expect("working hash");
        let parsed = Oid::from_str(&oid).expect("object id");
        assert!(seen.insert(parsed));
        assert!(!odb.exists(parsed));
        assert!(matches!(git_engine::read_image_blob(path, &oid).expect("preview"),
            ImageBlobRead::Ready { bytes, size, .. }
                if bytes.len() == git_engine::MAX_IMAGE_BLOB_BYTES - 1
                    && size == bytes.len() as u64
                    && bytes.starts_with(PNG_SIGNATURE)));
    }
    assert_eq!(seen.len(), MANY_WORKING_IMAGES);
}

#[test]
fn oversized_working_image_has_no_preview_object_id() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let image = directory.path().join("image.png");
    std::fs::write(&image, PNG_SIGNATURE).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("image.png")).expect("stage image");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    std::fs::write(&image, vec![0; git_engine::MAX_IMAGE_BLOB_BYTES + 1]).expect("large image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("image diff");
    let blob = file.new_blob.expect("new blob");
    assert_eq!(blob.bytes, (git_engine::MAX_IMAGE_BLOB_BYTES + 1) as u64);
    assert!(blob.oid.is_none());
}

#[test]
fn non_utf8_working_image_is_previewed_by_object_id() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let relative = std::path::Path::new(OsStr::from_bytes(b"image-\xff.png"));
    std::fs::write(directory.path().join(relative), PNG_SIGNATURE).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(relative).expect("stage image");
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.push(1);
    std::fs::write(directory.path().join(relative), &changed).expect("changed image");
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_diff(path, &DiffTarget::WorkdirToIndex).expect("workdir diff");
    assert!(!files.is_empty());
    assert_eq!(files.len(), 1);
    let identity = files[0].new_path.as_deref().expect("image identity");
    assert!(identity.starts_with("git-raw-path:"));
    let hash =
        files[0].new_blob.as_ref().and_then(|blob| blob.oid.as_deref()).expect("working hash");
    assert!(matches!(git_engine::read_image_blob(path, hash).expect("preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed));
}

#[test]
fn image_blob_accepts_svg_with_xml_preamble() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let comment = b"<!-- preview -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    let doctype =
        b"<?xml version=\"1.0\"?><!-- preview --><!DOCTYPE svg [<!ENTITY label \"x>y\">]><svg/>";
    assert_svg_preview(&repo, path, comment);
    assert_svg_preview(&repo, path, doctype);
}

fn assert_svg_preview(repo: &Repository, path: &str, sample: &[u8]) {
    let oid = repo.blob(sample).expect("svg blob");
    assert!(matches!(git_engine::read_image_blob(path, &oid.to_string()).expect("svg preview"),
        ImageBlobRead::Ready { mime_type, .. } if mime_type == "image/svg+xml"));
}
