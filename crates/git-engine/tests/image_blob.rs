use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{DiffTarget, ImageBlobRead};

use crate::common::commit_all;

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const SNAPSHOT_COUNT: usize = 21;
const RETAINED_SNAPSHOT_COUNT: usize = 17;
const SNAPSHOT_FLOOR: usize = 2;
const PREVIEW_OVERFLOW_COUNT: usize = 513;
const DESCRIPTOR_OVERFLOW_COUNT: usize = 1025;
const LOCATOR_OVERFLOW_COUNT: usize = 2049;
const DESCRIPTOR_BOUND: usize = 8;
const DESCRIPTOR_TEST_CHILD: &str = "GITVANE_IMAGE_DESCRIPTOR_TEST_CHILD";
const DESCRIPTOR_TEST_NAME: &str =
    "image_blob::worktree_wip_diff_holds_no_descriptor_per_snapshot_entry";
static SNAPSHOT_TEST_LOCK: Mutex<()> = Mutex::new(());

fn isolate_snapshots() -> MutexGuard<'static, ()> {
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
fn missing_blob_does_not_search_untracked_or_ignored_images() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    std::fs::write(directory.path().join(".gitignore"), b"ignored.png\n").expect("ignore rule");
    let samples = [
        ("untracked.png", b"\x89PNG\r\n\x1a\none".as_slice()),
        ("ignored.png", b"\x89PNG\r\n\x1a\ntwo".as_slice()),
    ];
    let path = directory.path().to_str().expect("repository path");
    let mut unavailable = 0;
    for (name, bytes) in samples {
        std::fs::write(directory.path().join(name), bytes).expect("working image");
        let oid = Oid::hash_object(ObjectType::Blob, bytes).expect("content hash");
        assert!(!repo.odb().expect("object database").exists(oid));
        assert!(matches!(
            git_engine::read_image_blob(path, &oid.to_string()).expect("preview state"),
            ImageBlobRead::Unavailable
        ));
        unavailable += 1;
    }
    let discovered = std::fs::read_dir(directory.path())
        .expect("fixture directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".png"))
        .count();
    assert!(discovered >= SNAPSHOT_FLOOR);
    assert_eq!(discovered, samples.len());
    assert!(unavailable >= SNAPSHOT_FLOOR);
    assert_eq!(unavailable, samples.len());
}

#[test]
fn working_image_snapshots_remain_readable_across_many_diffs() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    for index in 0..SNAPSHOT_COUNT {
        let name = format!("image-{index}.png");
        std::fs::write(directory.path().join(&name), PNG_SIGNATURE).expect("initial image");
        let mut git_index = repo.index().expect("index");
        git_index.add_path(std::path::Path::new(&name)).expect("stage image");
        git_index.write().expect("write index");
    }
    commit_all(&repo, "initial", None);
    let path = directory.path().to_str().expect("repository path");
    let mut expected = Vec::new();
    for index in 0..RETAINED_SNAPSHOT_COUNT {
        let name = format!("image-{index}.png");
        let mut bytes = vec![index as u8; git_engine::MAX_IMAGE_BLOB_BYTES - 1];
        bytes[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
        std::fs::write(directory.path().join(&name), &bytes).expect("changed image");
        let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, &name)
            .expect("image diff");
        let oid = file.new_blob.expect("new blob").oid.expect("snapshot oid");
        expected.push((oid, bytes));
    }
    let discovered = std::fs::read_dir(directory.path())
        .expect("fixture directory")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".png"))
        .count();
    assert!(discovered >= SNAPSHOT_FLOOR);
    assert_eq!(discovered, SNAPSHOT_COUNT);
    assert_eq!(expected.len(), RETAINED_SNAPSHOT_COUNT);
    std::fs::write(directory.path().join("image-0.png"), PNG_SIGNATURE).expect("later edit");
    for (oid, bytes) in &expected {
        let parsed = Oid::from_str(oid).expect("object id");
        assert!(!repo.odb().expect("object database").exists(parsed));
        assert!(matches!(git_engine::read_image_blob(path, oid).expect("snapshot preview"),
            ImageBlobRead::Ready { bytes: actual, .. } if actual.as_slice() == bytes.as_slice()));
    }
    for index in RETAINED_SNAPSHOT_COUNT..SNAPSHOT_COUNT {
        let name = format!("image-{index}.png");
        let mut bytes = vec![index as u8; git_engine::MAX_IMAGE_BLOB_BYTES - 1];
        bytes[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
        std::fs::write(directory.path().join(&name), &bytes).expect("changed image");
        let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, &name)
            .expect("image diff");
        let oid = file.new_blob.expect("new blob").oid.expect("snapshot oid");
        assert!(matches!(git_engine::read_image_blob(path, &oid).expect("recent preview"),
            ImageBlobRead::Ready { bytes: actual, .. } if actual == bytes));
    }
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

fn commit_changed_images(directory: &Path, count: usize) -> HashMap<String, Vec<u8>> {
    let repo = Repository::init(directory).expect("repository");
    let mut git_index = repo.index().expect("index");
    for index in 0..count {
        let name = format!("image-{index}.png");
        std::fs::write(directory.join(&name), PNG_SIGNATURE).expect("initial image");
        git_index.add_path(Path::new(&name)).expect("stage image");
    }
    git_index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut changed = HashMap::new();
    for index in 0..count {
        let name = format!("image-{index}.png");
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&index.to_le_bytes());
        std::fs::write(directory.join(&name), &bytes).expect("changed image");
        changed.insert(name, bytes);
    }
    changed
}

fn read_all_previews(
    path: &str,
    files: Vec<shared_types::DiffFile>,
    changed: &HashMap<String, Vec<u8>>,
) -> (usize, usize, HashSet<String>) {
    let mut oids = HashSet::new();
    let mut ready = 0;
    let mut unavailable = 0;
    for file in files {
        let name = file.new_path.expect("image path");
        let bytes = changed.get(&name).expect("changed image bytes");
        let blob = file.new_blob.expect("new blob");
        assert_eq!(blob.bytes, bytes.len() as u64);
        let oid = blob.oid.expect("working image object id");
        oids.insert(oid.clone());
        match git_engine::read_image_blob(path, &oid).expect("image preview") {
            ImageBlobRead::Ready { bytes: actual, .. } => {
                assert_eq!(actual.as_slice(), bytes.as_slice());
                ready += 1;
            }
            ImageBlobRead::Unavailable => unavailable += 1,
            other => panic!("unexpected preview state: {other:?}"),
        }
    }
    (ready, unavailable, oids)
}

fn open_descriptors() -> usize {
    std::fs::read_dir("/dev/fd").expect("descriptor directory").count()
}

#[test]
fn worktree_wip_diff_previews_every_image_beyond_former_snapshot_bound() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let changed = commit_changed_images(directory.path(), PREVIEW_OVERFLOW_COUNT);
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("WIP diff");
    assert!(files.len() >= SNAPSHOT_FLOOR);
    assert_eq!(files.len(), PREVIEW_OVERFLOW_COUNT);
    assert_eq!(changed.len(), PREVIEW_OVERFLOW_COUNT);
    let (ready, unavailable, oids) = read_all_previews(path, files, &changed);
    assert!(oids.len() >= SNAPSHOT_FLOOR);
    assert_eq!(oids.len(), PREVIEW_OVERFLOW_COUNT);
    assert_eq!(ready, PREVIEW_OVERFLOW_COUNT);
    assert_eq!(unavailable, 0);
}

#[test]
fn worktree_wip_diff_holds_no_descriptor_per_snapshot_entry() {
    if std::env::var_os(DESCRIPTOR_TEST_CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .arg("--exact")
            .arg(DESCRIPTOR_TEST_NAME)
            .env(DESCRIPTOR_TEST_CHILD, "1")
            .output()
            .expect("isolated descriptor test");
        assert!(
            output.status.success(),
            "isolated descriptor test failed: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"));
        return;
    }
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let changed = commit_changed_images(directory.path(), DESCRIPTOR_OVERFLOW_COUNT);
    let path = directory.path().to_str().expect("repository path");
    let _known_image =
        std::fs::File::open(directory.path().join("image-0.png")).expect("known image descriptor");
    let baseline_descriptors = open_descriptors();
    assert!(baseline_descriptors >= SNAPSHOT_FLOOR);
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("WIP diff");
    assert!(files.len() >= SNAPSHOT_FLOOR);
    assert_eq!(files.len(), DESCRIPTOR_OVERFLOW_COUNT);
    let snapshotted = files
        .iter()
        .filter(|file| file.new_blob.as_ref().is_some_and(|blob| blob.oid.is_some()))
        .count();
    assert_eq!(snapshotted, DESCRIPTOR_OVERFLOW_COUNT);
    let snapshotted_descriptors = open_descriptors();
    assert!(snapshotted_descriptors >= SNAPSHOT_FLOOR);
    assert!(snapshotted_descriptors <= baseline_descriptors + DESCRIPTOR_BOUND);
    let (ready, unavailable, _) = read_all_previews(path, files, &changed);
    assert_eq!(ready + unavailable, DESCRIPTOR_OVERFLOW_COUNT);
    assert_eq!(ready, DESCRIPTOR_OVERFLOW_COUNT);
    let previewed_descriptors = open_descriptors();
    assert!(previewed_descriptors >= SNAPSHOT_FLOOR);
    assert!(previewed_descriptors <= baseline_descriptors + DESCRIPTOR_BOUND);
}

#[test]
fn worktree_wip_diff_returns_typed_unavailable_beyond_locator_budget() {
    let _snapshot_test = isolate_snapshots();
    let directory = tempfile::tempdir().expect("temporary directory");
    let changed = commit_changed_images(directory.path(), LOCATOR_OVERFLOW_COUNT);
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("WIP diff");
    assert!(files.len() >= SNAPSHOT_FLOOR);
    assert_eq!(files.len(), LOCATOR_OVERFLOW_COUNT);
    assert_eq!(changed.len(), LOCATOR_OVERFLOW_COUNT);
    let (ready, unavailable, oids) = read_all_previews(path, files, &changed);
    assert!(oids.len() >= SNAPSHOT_FLOOR);
    assert_eq!(oids.len(), LOCATOR_OVERFLOW_COUNT);
    assert!(ready >= SNAPSHOT_FLOOR);
    assert_eq!(ready + unavailable, LOCATOR_OVERFLOW_COUNT);
    assert_eq!(unavailable, 1);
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
    let _snapshot_test = isolate_snapshots();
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
    let prefixed = b"<s:svg xmlns:s=\"http://www.w3.org/2000/svg\"/>";
    let single_quoted =
        b"<?xml version=\"1.0\"?><icon:svg id='sample' xmlns:icon = 'http://www.w3.org/2000/svg'/>";
    assert_svg_preview(&repo, path, comment);
    assert_svg_preview(&repo, path, doctype);
    assert_svg_preview(&repo, path, prefixed);
    assert_svg_preview(&repo, path, single_quoted);
    let wrong_namespace = repo.blob(b"<s:svg xmlns:s=\"http://example.com/svg\"/>").expect("blob");
    assert!(matches!(
        git_engine::read_image_blob(path, &wrong_namespace.to_string()).expect("preview"),
        ImageBlobRead::Unsupported { .. }
    ));
}

fn assert_svg_preview(repo: &Repository, path: &str, sample: &[u8]) {
    let oid = repo.blob(sample).expect("svg blob");
    assert!(matches!(git_engine::read_image_blob(path, &oid.to_string()).expect("svg preview"),
        ImageBlobRead::Ready { mime_type, .. } if mime_type == "image/svg+xml"));
}
