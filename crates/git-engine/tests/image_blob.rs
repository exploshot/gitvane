use std::collections::HashSet;
use std::os::unix::ffi::OsStrExt;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::DiffTarget;
use shared_types::ImageBlobRead;

use crate::common::commit_all;

#[path = "../src/image_snapshot_store.rs"]
mod image_snapshot_store;

use image_snapshot_store::ImageSnapshots;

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

#[test]
fn non_utf8_image_path_publishes_a_workdir_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let relative = std::path::Path::new(std::ffi::OsStr::from_bytes(b"image-\xff.png"));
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
    let selected = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, identity)
        .expect("selected image");
    let oid = selected.new_blob.expect("new blob").oid.expect("snapshot id");
    assert!(matches!(git_engine::read_image_blob(path, &oid).expect("image preview"),
        ImageBlobRead::Ready { bytes, mime_type, .. }
            if bytes == changed && mime_type == "image/png"));
}

#[test]
fn commit_diff_preserves_open_workdir_image_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let image = directory.path().join("image.png");
    std::fs::write(&image, PNG_SIGNATURE).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("image.png")).expect("stage image");
    index.write().expect("write index");
    let commit = commit_all(&repo, "initial", None);
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.push(1);
    std::fs::write(&image, &changed).expect("changed image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("workdir diff");
    let oid = file.new_blob.expect("workdir image").oid.expect("snapshot id");
    assert!(git_engine::image_snapshot_count(path).expect("snapshot count") > 0);
    let history = git_engine::diff_tree_to_tree(path, &commit.to_string(), &commit.to_string())
        .expect("history diff");
    assert_eq!(history.len(), 0);
    assert!(matches!(git_engine::read_image_blob(path, &oid).expect("open preview"),
        ImageBlobRead::Ready { bytes, .. } if bytes == changed));
}

#[test]
fn empty_wip_diff_preserves_an_open_workdir_image_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let image = directory.path().join("image.png");
    std::fs::write(&image, PNG_SIGNATURE).expect("initial image");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new("image.png")).expect("stage initial image");
    index.write().expect("write initial index");
    let initial = commit_all(&repo, "initial", None);
    let mut changed = PNG_SIGNATURE.to_vec();
    changed.push(1);
    std::fs::write(&image, &changed).expect("changed image");
    let path = directory.path().to_str().expect("repository path");
    let file = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "image.png")
        .expect("workdir image diff");
    let oid = file.new_blob.expect("workdir image").oid.expect("snapshot oid");
    let population = git_engine::image_snapshot_count(path).expect("snapshot population");
    assert!(population > 0);
    index.add_path(std::path::Path::new("image.png")).expect("stage changed image");
    index.write().expect("write changed index");
    commit_all(&repo, "changed", Some(initial));
    let wip = git_engine::get_worktree_wip_diff(path, "HEAD").expect("empty WIP diff");
    assert!(wip.is_empty());
    assert_eq!(
        git_engine::image_snapshot_count(path).expect("retained snapshot count"),
        population
    );
    assert!(matches!(git_engine::read_image_blob(path, &oid).expect("open preview"),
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
            ImageBlobRead::Ready { mime_type, bytes, .. }
                if mime_type == "image/svg+xml" && bytes.as_slice() == sample)
        {
            ready += 1;
        }
    }
    assert!(ready > 1);
    assert_eq!(ready, samples.len());
    let fake = repo.blob(b"<!-- <svg/> --><html/>").expect("non-svg blob");
    assert!(matches!(
        git_engine::read_image_blob(path, &fake.to_string()).expect("non-svg preview"),
        ImageBlobRead::Unsupported { .. }
    ));
}

#[test]
fn worktree_wip_diff_keeps_every_image_snapshot_readable() {
    const IMAGE_COUNT: usize = 257;
    const PRIOR_ENTRY_LIMIT: usize = 256;
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut index = repo.index().expect("index");
    for number in 0..IMAGE_COUNT {
        let name = format!("image-{number}.png");
        let mut initial = PNG_SIGNATURE.to_vec();
        initial.extend_from_slice(&number.to_le_bytes());
        std::fs::write(directory.path().join(&name), initial).expect("initial image");
        index.add_path(std::path::Path::new(&name)).expect("stage image");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    for number in 0..IMAGE_COUNT {
        let mut changed = PNG_SIGNATURE.to_vec();
        changed.extend_from_slice(&number.to_le_bytes());
        changed.push(1);
        std::fs::write(directory.path().join(format!("image-{number}.png")), changed)
            .expect("changed image");
    }
    let expected_count = std::fs::read_dir(directory.path())
        .expect("repository entries")
        .map(|entry| entry.expect("repository entry"))
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "png"))
        .count();
    assert!(expected_count > PRIOR_ENTRY_LIMIT);
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("worktree WIP diff");
    assert_eq!(files.len(), expected_count);
    let unique_oids = files
        .iter()
        .filter_map(|file| file.new_blob.as_ref().and_then(|blob| blob.oid.as_deref()))
        .collect::<std::collections::HashSet<_>>();
    assert!(unique_oids.len() > PRIOR_ENTRY_LIMIT);
    assert_eq!(unique_oids.len(), expected_count);
    let expected = files
        .iter()
        .map(|file| {
            let name = file.new_path.as_deref().expect("image path");
            std::fs::read(directory.path().join(name)).expect("snapshot bytes")
        })
        .collect::<Vec<_>>();
    let first_path = files[0].new_path.as_deref().expect("first image path");
    std::fs::write(directory.path().join(first_path), b"changed after diff")
        .expect("replace worktree image");
    for (file, bytes) in files.iter().zip(expected) {
        let oid = file.new_blob.as_ref().and_then(|blob| blob.oid.as_deref()).expect("snapshot id");
        assert!(matches!(git_engine::read_image_blob(path, oid).expect("preview"),
            ImageBlobRead::Ready { bytes: snapshot, size, .. }
                if snapshot == bytes && size == bytes.len() as u64));
    }
    assert_eq!(git_engine::image_snapshot_count(path).expect("snapshot count"), expected_count);
    for number in 0..IMAGE_COUNT {
        let mut initial = PNG_SIGNATURE.to_vec();
        initial.extend_from_slice(&number.to_le_bytes());
        std::fs::write(directory.path().join(format!("image-{number}.png")), initial)
            .expect("restore image");
    }
    let cleared = git_engine::get_worktree_wip_diff(path, "HEAD").expect("cleared WIP diff");
    assert_eq!(cleared.len(), 0);
    assert_eq!(git_engine::image_snapshot_count(path).expect("cleared snapshot count"), 0);
}

#[test]
fn worktree_wip_diff_keeps_near_cap_images_until_the_next_diff() {
    const IMAGE_COUNT: usize = 65;
    const PRIOR_TOTAL_BYTE_LIMIT: usize = 256 * 1024 * 1024;
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut index = repo.index().expect("index");
    for number in 0..IMAGE_COUNT {
        let name = format!("image-{number}.png");
        let mut initial = PNG_SIGNATURE.to_vec();
        initial.push(number as u8);
        std::fs::write(directory.path().join(&name), initial).expect("initial image");
        index.add_path(std::path::Path::new(&name)).expect("stage image");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    let mut bytes = vec![0; git_engine::MAX_IMAGE_BLOB_BYTES];
    bytes[..PNG_SIGNATURE.len()].copy_from_slice(PNG_SIGNATURE);
    for number in 0..IMAGE_COUNT {
        bytes[PNG_SIGNATURE.len()] = number as u8;
        std::fs::write(directory.path().join(format!("image-{number}.png")), &bytes)
            .expect("changed image");
    }
    let path = directory.path().to_str().expect("repository path");
    let files = git_engine::get_worktree_wip_diff(path, "HEAD").expect("worktree WIP diff");
    let expected_count = std::fs::read_dir(directory.path())
        .expect("repository entries")
        .map(|entry| entry.expect("repository entry"))
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "png"))
        .count();
    assert!(expected_count > PRIOR_TOTAL_BYTE_LIMIT / bytes.len());
    assert_eq!(files.len(), expected_count);
    assert!(expected_count * bytes.len() > PRIOR_TOTAL_BYTE_LIMIT);
    let mut readable = 0;
    for file in &files {
        let name = file.new_path.as_deref().expect("image path");
        let oid = file.new_blob.as_ref().and_then(|blob| blob.oid.as_deref()).expect("snapshot id");
        let expected = std::fs::read(directory.path().join(name)).expect("image bytes");
        assert!(matches!(git_engine::read_image_blob(path, oid).expect("preview"),
            ImageBlobRead::Ready { bytes: snapshot, size, .. }
                if snapshot == expected && size == expected.len() as u64));
        readable += 1;
    }
    assert_eq!(readable, expected_count);
    assert_eq!(git_engine::image_snapshot_count(path).expect("snapshot count"), expected_count);
    for number in 0..IMAGE_COUNT {
        let mut initial = PNG_SIGNATURE.to_vec();
        initial.push(number as u8);
        std::fs::write(directory.path().join(format!("image-{number}.png")), initial)
            .expect("restore image");
    }
    let cleared = git_engine::get_worktree_wip_diff(path, "HEAD").expect("cleared WIP diff");
    assert_eq!(cleared.len(), 0);
    assert_eq!(git_engine::image_snapshot_count(path).expect("cleared snapshot count"), 0);
}

#[test]
fn workdir_snapshot_store_reclaims_superseded_edits() {
    const SNAPSHOT_BYTES: usize = 1024;
    const EDIT_COUNT: usize = 12;
    const MIN_EDIT_POPULATION: usize = 10;
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut snapshots = ImageSnapshots::default();
    let mut previous = None;
    let mut edits = 0;
    for number in 0..EDIT_COUNT {
        let mut bytes = vec![0; SNAPSHOT_BYTES];
        bytes[0] = number as u8;
        let oid = Oid::hash_object(ObjectType::Blob, &bytes).expect("snapshot oid");
        snapshots
            .insert(directory.path(), directory.path(), b"edited.png", oid, &bytes)
            .expect("snapshot edit");
        let current = snapshots.read(directory.path(), oid).expect("current snapshot");
        if current.is_some() {
            edits += 1;
        }
        assert_eq!(current, Some(bytes));
        if let Some(previous_oid) = previous {
            assert!(
                snapshots.read(directory.path(), previous_oid).expect("prior snapshot").is_none()
            );
        }
        previous = Some(oid);
    }
    assert!(edits >= MIN_EDIT_POPULATION);
}

#[test]
fn workdir_snapshot_store_bounds_temp_bytes_and_reads_remaining_files_on_demand() {
    const IMAGE_COUNT: usize = 17;
    const IMAGE_BYTES: usize = 1024 * 1024;
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut snapshots = ImageSnapshots::default();
    let mut oids = Vec::new();
    for number in 0..IMAGE_COUNT {
        let name = format!("image-{number}.png");
        let mut bytes = vec![0; IMAGE_BYTES];
        bytes[0] = number as u8;
        std::fs::write(directory.path().join(&name), &bytes).expect("worktree image");
        let oid = Oid::hash_object(ObjectType::Blob, &bytes).expect("snapshot oid");
        snapshots
            .insert(directory.path(), directory.path(), name.as_bytes(), oid, &bytes)
            .expect("register image");
        oids.push(oid);
    }
    let population = std::fs::read_dir(directory.path()).expect("image directory").count();
    assert!(population > 16);
    assert_eq!(snapshots.path_count(directory.path()), population);
    assert!(snapshots.read(directory.path(), oids[IMAGE_COUNT - 1]).expect("lazy read").is_some());
    std::fs::write(directory.path().join("image-0.png"), b"later").expect("replace cached image");
    std::fs::write(directory.path().join("image-16.png"), b"later").expect("replace lazy image");
    assert!(snapshots.read(directory.path(), oids[0]).expect("cached read").is_some());
    assert!(
        snapshots
            .read(directory.path(), oids[IMAGE_COUNT - 1])
            .expect("changed lazy read")
            .is_none()
    );
}

#[test]
fn selected_workdir_read_releases_only_its_stale_snapshot() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let mut index = repo.index().expect("index");
    for name in ["first.png", "second.png"] {
        std::fs::write(directory.path().join(name), PNG_SIGNATURE).expect("initial image");
        index.add_path(std::path::Path::new(name)).expect("stage initial image");
    }
    index.write().expect("write index");
    commit_all(&repo, "initial", None);
    for name in ["first.png", "second.png"] {
        let mut changed = PNG_SIGNATURE.to_vec();
        changed.extend_from_slice(name.as_bytes());
        std::fs::write(directory.path().join(name), changed).expect("changed image");
    }
    let path = directory.path().to_str().expect("repository path");
    git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "first.png").expect("first diff");
    let second = git_engine::get_diff_file(path, &DiffTarget::WorkdirToIndex, "second.png")
        .expect("second diff");
    let second_oid = second.new_blob.expect("second blob").oid.expect("second snapshot");
    let population = git_engine::image_snapshot_count(path).expect("populated snapshot count");
    assert!(population > 1);
    index.add_path(std::path::Path::new("first.png")).expect("stage first image");
    index.write().expect("write first image");
    let selected = git_engine::get_diff_path_with_checkpoint(
        path,
        &DiffTarget::WorkdirToIndex,
        "first.png",
        &|| Ok(()),
    )
    .expect("staged path diff");
    assert!(selected.is_empty());
    assert_eq!(git_engine::image_snapshot_count(path).expect("remaining snapshot count"), 1);
    assert!(matches!(
        git_engine::read_image_blob(path, &second_oid).expect("remaining preview"),
        ImageBlobRead::Ready { .. }
    ));
    std::fs::remove_file(directory.path().join("second.png")).expect("remove second image");
    let full = git_engine::get_diff(path, &DiffTarget::WorkdirToIndex).expect("deleted image diff");
    assert!(!full.is_empty());
    assert_eq!(full.len(), 1);
    assert_eq!(full[0].status, shared_types::DiffFileStatus::Deleted);
    assert_eq!(git_engine::image_snapshot_count(path).expect("cleared snapshot count"), 0);
}

#[test]
fn empty_diff_keeps_current_image_snapshots_and_releases_superseded_ones() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let repo = Repository::init(directory.path()).expect("repository");
    let current = b"current image";
    let replaced = b"replaced image";
    let changed = b"changed image";
    std::fs::write(directory.path().join("current.png"), current).expect("current image");
    std::fs::write(directory.path().join("replaced.png"), changed).expect("replaced image");
    let current_oid = Oid::hash_object(ObjectType::Blob, current).expect("current oid");
    let replaced_oid = Oid::hash_object(ObjectType::Blob, replaced).expect("replaced oid");
    let mut snapshots = ImageSnapshots::default();
    snapshots
        .insert(repo.path(), directory.path(), b"current.png", current_oid, current)
        .expect("current snapshot");
    snapshots
        .insert(repo.path(), directory.path(), b"replaced.png", replaced_oid, replaced)
        .expect("old snapshot");
    let population = snapshots.path_count(repo.path());
    assert!(population > 1);
    snapshots.retain_paths_or_current(&repo, &HashSet::new()).expect("empty diff cleanup");
    assert_eq!(snapshots.path_count(repo.path()), 1);
    assert_eq!(
        snapshots.read(repo.path(), current_oid).expect("current read"),
        Some(current.to_vec())
    );
    assert!(snapshots.read(repo.path(), replaced_oid).expect("replaced read").is_none());
    std::fs::write(directory.path().join("current.png"), changed).expect("replace current image");
    snapshots.retain_paths_or_current(&repo, &HashSet::new()).expect("second empty diff cleanup");
    assert_eq!(snapshots.path_count(repo.path()), 0);
}

#[test]
fn workdir_snapshot_store_releases_stale_paths_without_crossing_repositories() {
    let first = tempfile::tempdir().expect("first repository");
    let second = tempfile::tempdir().expect("second repository");
    let mut snapshots = ImageSnapshots::default();
    let shared_bytes = b"shared image";
    let stale_bytes = b"stale image";
    let shared_oid = Oid::hash_object(ObjectType::Blob, shared_bytes).expect("shared oid");
    let stale_oid = Oid::hash_object(ObjectType::Blob, stale_bytes).expect("stale oid");
    for path in [b"current.png".as_slice(), b"stale-shared.png", b"other.png"] {
        let (oid, bytes) = if path == b"other.png" {
            (stale_oid, stale_bytes.as_slice())
        } else {
            (shared_oid, shared_bytes.as_slice())
        };
        snapshots
            .insert(first.path(), first.path(), path, oid, bytes)
            .expect("first repository snapshot");
    }
    snapshots
        .insert(second.path(), second.path(), b"other-repository.png", shared_oid, shared_bytes)
        .expect("second repository snapshot");
    let initial_count = snapshots.path_count(first.path());
    assert!(initial_count > 1);
    assert_eq!(initial_count, 3);
    assert_eq!(snapshots.path_count(second.path()), 1);

    snapshots
        .retain_scope(
            first.path(),
            std::path::Path::new("stale-shared.png"),
            false,
            &HashSet::new(),
        )
        .expect("release selected path");
    assert_eq!(snapshots.path_count(first.path()), initial_count - 1);
    assert_eq!(snapshots.path_count(second.path()), 1);

    let current = HashSet::from([b"current.png".to_vec()]);
    snapshots.retain_paths(first.path(), &current).expect("retain current path");
    assert_eq!(snapshots.path_count(first.path()), current.len());
    assert_eq!(
        snapshots.read(first.path(), shared_oid).expect("current image"),
        Some(shared_bytes.to_vec())
    );
    assert!(snapshots.read(first.path(), stale_oid).expect("stale image").is_none());
    assert_eq!(snapshots.path_count(second.path()), 1);
    assert_eq!(
        snapshots.read(second.path(), shared_oid).expect("other repository image"),
        Some(shared_bytes.to_vec())
    );

    snapshots.retain_paths(first.path(), &HashSet::new()).expect("release current path");
    assert_eq!(snapshots.path_count(first.path()), 0);
    assert!(snapshots.read(first.path(), shared_oid).expect("released image").is_none());
    assert_eq!(snapshots.path_count(second.path()), 1);
}

#[test]
fn workdir_snapshot_store_retains_images_above_prior_total_byte_limit() {
    const IMAGE_COUNT: usize = 17;
    const PRIOR_TOTAL_BYTE_LIMIT: usize = 64 * 1024 * 1024;
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut snapshots = ImageSnapshots::default();
    let mut bytes = vec![0; git_engine::MAX_IMAGE_BLOB_BYTES];
    let mut oids = Vec::new();
    for number in 0..IMAGE_COUNT {
        bytes[0] = number as u8;
        let name = format!("image-{number}.png");
        std::fs::write(directory.path().join(&name), &bytes).expect("worktree image");
        let oid = Oid::hash_object(ObjectType::Blob, &bytes).expect("snapshot oid");
        snapshots
            .insert(directory.path(), directory.path(), name.as_bytes(), oid, &bytes)
            .expect("snapshot insert");
        oids.push(oid);
    }
    let population = std::fs::read_dir(directory.path()).expect("image directory").count();
    assert!(population > 16);
    assert_eq!(oids.len(), population);
    let total_bytes = bytes.len().checked_mul(oids.len()).expect("snapshot population size");
    assert!(total_bytes > PRIOR_TOTAL_BYTE_LIMIT);
    let mut retained = 0;
    for (number, oid) in oids.iter().enumerate() {
        let snapshot = snapshots.read(directory.path(), *oid).expect("image snapshot");
        assert!(
            snapshot
                .as_ref()
                .is_some_and(|value| { value.len() == bytes.len() && value[0] == number as u8 })
        );
        retained += usize::from(snapshot.is_some());
    }
    assert!(retained > 16);
    assert_eq!(retained, population);
}
