use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::symlink;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffTarget, ImageBlobRead};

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
    assert!(results.len() >= 2);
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
    assert!(results.len() >= 2);
    assert!(matches!(&results[0], Err(Error::Validation { .. })));
    assert!(matches!(&results[1], Err(Error::Validation { .. })));
}

#[test]
fn workdir_image_reads_by_path_and_hash_without_publishing_a_blob() {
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
    let identity = file.new_path.expect("working path");
    let hash = file.new_blob.expect("new blob").oid.expect("working hash");
    let parsed = Oid::from_str(&hash).expect("hash object id");
    assert_eq!(parsed, Oid::hash_object(ObjectType::Blob, &changed).expect("content hash"));
    assert!(
        matches!(repo.find_blob(parsed), Err(error) if error.code() == git2::ErrorCode::NotFound)
    );
    assert!(matches!(git_engine::read_workdir_image(path, &identity, &hash).expect("preview"),
        ImageBlobRead::Ready { bytes, size, .. } if bytes == changed && size == changed.len() as u64));
}

#[test]
fn workdir_image_read_reports_stale_after_diff_content_changes() {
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
    std::fs::write(&image, &changed).expect("diff image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("image diff");
    let identity = file.new_path.expect("working path");
    let hash = file.new_blob.expect("new blob").oid.expect("working hash");
    changed.push(2);
    std::fs::write(&image, changed).expect("edit after diff");
    assert!(matches!(
        git_engine::read_workdir_image(path, &identity, &hash).expect("preview"),
        ImageBlobRead::Stale
    ));
}

#[test]
fn workdir_image_read_refuses_unsafe_file_types_and_paths() {
    let directory = tempfile::tempdir().expect("repository directory");
    let outside = tempfile::tempdir().expect("outside directory");
    Repository::init(directory.path()).expect("repository");
    let target = outside.path().join("target.png");
    std::fs::write(&target, PNG_SIGNATURE).expect("outside image");
    symlink(&target, directory.path().join("linked.png")).expect("linked image");
    symlink(outside.path(), directory.path().join("linked_dir")).expect("linked ancestor");
    let fifo = directory.path().join("pipe.png");
    let fifo_name = CString::new(fifo.as_os_str().as_bytes()).expect("fifo name");
    assert_eq!(unsafe { libc::mkfifo(fifo_name.as_ptr(), 0o600) }, 0);
    std::fs::write(
        directory.path().join("large.png"),
        vec![0; git_engine::MAX_IMAGE_BLOB_BYTES + 1],
    )
    .expect("large image");
    let path = directory.path().to_str().expect("repository path");
    let hash =
        Oid::hash_object(ObjectType::Blob, PNG_SIGNATURE).expect("expected hash").to_string();
    let cases = ["linked.png", "linked_dir/target.png", "pipe.png", "large.png"];
    let population =
        cases.iter().filter(|case| directory.path().join(case).symlink_metadata().is_ok()).count();
    assert!(population >= 4);
    let results = cases.map(|case| git_engine::read_workdir_image(path, case, &hash));
    assert_eq!(results.len(), population);
    assert!(matches!(&results[0], Err(Error::WorkdirFileReplaced { .. })));
    assert!(matches!(&results[1], Err(Error::WorkdirFileReplaced { .. })));
    assert!(matches!(&results[2], Err(Error::NonRegularFileAccessRefused { .. })));
    assert!(matches!(&results[3], Ok(ImageBlobRead::TooLarge { size })
        if *size == (git_engine::MAX_IMAGE_BLOB_BYTES + 1) as u64));
}

#[test]
fn workdir_image_read_rejects_traversal() {
    let directory = tempfile::tempdir().expect("temporary directory");
    Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let hash =
        Oid::hash_object(ObjectType::Blob, PNG_SIGNATURE).expect("expected hash").to_string();
    let attempts = ["../outside.png", "/tmp/outside.png", ".git/config"];
    assert!(attempts.len() >= 3);
    for attempt in attempts {
        assert!(git_engine::read_workdir_image(path, attempt, &hash).is_err());
    }
}

#[test]
fn non_utf8_image_path_reads_from_the_workdir() {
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
    assert!(matches!(git_engine::read_workdir_image(path, identity, hash).expect("preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed));
}

#[test]
fn image_blob_accepts_svg_with_xml_preamble() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let path = directory.path().to_str().expect("repository path");
    let samples = [
        b"<!-- preview -->\n<svg xmlns=\"http://www.w3.org/2000/svg\"/>".as_slice(),
        b"<?xml version=\"1.0\"?><!-- preview --><!DOCTYPE svg [<!ENTITY label \"x>y\">]><svg/>"
            .as_slice(),
    ];
    let mut ready = 0;
    for sample in samples {
        let oid = repo.blob(sample).expect("svg blob");
        if matches!(git_engine::read_image_blob(path, &oid.to_string()).expect("svg preview"),
            ImageBlobRead::Ready { mime_type, .. } if mime_type == "image/svg+xml")
        {
            ready += 1;
        }
    }
    assert!(samples.len() >= 2);
    assert_eq!(ready, samples.len());
}
