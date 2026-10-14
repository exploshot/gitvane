use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};
use store::guest_layer_cache::{BaseViewInstall, GuestLayerCache, InstalledGuestLayer};

const LAYER_BYTES: &[u8] = b"cached guest layer";
const STAGED_NAME: &str = "layer.squashfs";

#[test]
fn staged_digest_mismatch_discards_partial() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let (mut file, offset) =
        staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("writer");
    assert_eq!(offset, 0);
    file.write_all(&vec![b'x'; LAYER_BYTES.len()]).expect("write");
    drop(file);
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 1);
    assert!(
        !staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("reject")
    );
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 0);
}

#[test]
fn staged_truncated_download_discards_partial() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let (mut file, offset) =
        staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("writer");
    assert_eq!(offset, 0);
    file.write_all(b"short").expect("write");
    drop(file);
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 1);
    assert!(
        !staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("reject")
    );
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 0);
}

#[test]
fn staged_symlinked_partial_refuses_without_touching_target() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let target = outside.path().join("target");
    fs::write(&target, LAYER_BYTES).expect("target");
    symlink(&target, staging.path().join("layer.part")).expect("symlink");
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 1);
    assert!(staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).is_err());
    assert_eq!(fs::read(target).expect("target"), LAYER_BYTES);
}

#[test]
fn staged_corrupt_completed_download_restarts() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    fs::write(staging.path().join(STAGED_NAME), vec![b'x'; LAYER_BYTES.len()]).expect("corrupt");
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 1);
    assert!(!staging.completed(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("retry"));
    let (mut file, offset) =
        staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("writer");
    assert_eq!(offset, 0);
    file.write_all(LAYER_BYTES).expect("write");
    drop(file);
    assert!(
        staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("complete")
    );
    assert!(staging.completed(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("verified"));
}

#[test]
fn staged_corrupt_full_partial_restarts_at_zero() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    fs::write(staging.path().join("layer.part"), vec![b'x'; LAYER_BYTES.len()]).expect("corrupt");
    let (file, offset) = staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("full");
    assert_eq!(offset, LAYER_BYTES.len() as u64);
    drop(file);
    assert!(
        !staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("retry")
    );
    let (_, offset) = staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("restart");
    assert_eq!(offset, 0);
}

#[test]
fn staged_oversized_partial_restarts_once() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    fs::write(staging.path().join("layer.part"), vec![b'x'; LAYER_BYTES.len() + 1])
        .expect("oversized");
    assert_eq!(fs::read_dir(staging.path()).expect("entries").count(), 1);
    let (mut file, offset) =
        staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("restart");
    assert_eq!(offset, 0);
    file.write_all(LAYER_BYTES).expect("write");
    drop(file);
    assert!(
        staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("complete")
    );
    assert_eq!(fs::read(staging.path().join(STAGED_NAME)).expect("download"), LAYER_BYTES);
}

#[test]
fn staging_directory_swap_does_not_write_outside_cache() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let (mut file, offset) =
        staging.open_partial(STAGED_NAME, LAYER_BYTES.len() as u64).expect("writer");
    assert_eq!(offset, 0);
    let moved = staging.path().with_extension("moved");
    fs::rename(staging.path(), &moved).expect("move staging");
    symlink(outside.path(), staging.path()).expect("substitute staging");
    fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
    file.write_all(LAYER_BYTES).expect("write opened file");
    drop(file);
    assert!(
        staging.complete_partial(STAGED_NAME, &digest, LAYER_BYTES.len() as u64).expect("finalize")
    );
    assert_eq!(fs::read(moved.join(STAGED_NAME)).expect("detached payload"), LAYER_BYTES);
    assert_eq!(fs::read_dir(outside.path()).expect("outside entries").count(), 1);
    assert_eq!(fs::read(outside.path().join("sentinel")).expect("sentinel"), LAYER_BYTES);
}

#[test]
fn absent_layer_is_not_attached() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let names = ["codex", "claude-code", "rust-toolchain"];
    let absent: Vec<_> = names
        .into_iter()
        .filter(|name| {
            cache.verified_layer(name, &digest, LAYER_BYTES.len() as u64).expect("status").is_none()
        })
        .collect();
    assert!(!absent.is_empty());
    assert_eq!(absent.len(), names.len());
}

#[test]
fn prune_removes_only_unreferenced_objects() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, LAYER_BYTES).expect("source");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("install");
    let orphan_bytes = b"orphan layer";
    let orphan_digest = format!("{:x}", Sha256::digest(orphan_bytes));
    let orphan = cache.object_path(&orphan_digest).expect("orphan path");
    fs::write(&orphan, orphan_bytes).expect("orphan");
    let candidates =
        fs::read_dir(orphan.parent().expect("object directory")).expect("objects").count();
    assert_eq!(candidates, 2);
    assert_eq!(cache.prune().expect("prune"), 1);
    assert!(
        cache.verified_layer("codex", &digest, LAYER_BYTES.len() as u64).expect("status").is_some()
    );
    assert!(!orphan.exists());
}

#[test]
fn prune_preserves_leased_orphan_until_release() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, LAYER_BYTES).expect("source");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let object = cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("install");
    let lease = cache.lease_object(&digest).expect("lease");
    let replacement = b"replacement layer";
    fs::write(&source, replacement).expect("replacement source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: format!("{:x}", Sha256::digest(replacement)),
                bytes: replacement.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("replacement install");
    let candidates =
        fs::read_dir(object.parent().expect("object directory")).expect("objects").count();
    assert_eq!(candidates, 2);
    assert_eq!(cache.prune().expect("prune leased"), 0);
    assert!(object.exists());
    drop(lease);
    assert_eq!(cache.prune().expect("prune released"), 1);
    assert!(!object.exists());
}

#[test]
fn stale_base_view_is_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let staging_digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staged = cache.staging(&staging_digest).expect("staging").path().to_path_buf();
    let files = ["manifest.json", "kernel", "rootfs.squashfs"];
    let first = [b"old manifest".as_slice(), b"old kernel".as_slice(), b"old disk".as_slice()];
    let second = [b"new manifest".as_slice(), b"new kernel".as_slice(), b"new disk".as_slice()];
    assert_eq!(files.len(), first.len());
    assert_eq!(files.len(), second.len());
    for values in [first, second] {
        for (name, bytes) in files.iter().zip(values) {
            fs::write(staged.join(name), bytes).expect("staged file");
        }
        let digests: Vec<_> =
            values.iter().map(|bytes| format!("{:x}", Sha256::digest(bytes))).collect();
        assert_eq!(digests.len(), files.len());
        cache
            .install_base_view(BaseViewInstall {
                data_dir: root.path(),
                staged: &staged,
                manifest_digest: &digests[0],
                manifest_bytes: values[0].len() as u64,
                kernel_digest: &digests[1],
                kernel_bytes: values[1].len() as u64,
                disk_digest: &digests[2],
                disk_bytes: values[2].len() as u64,
            })
            .expect("base view");
    }
    let view = root.path().join("guest-image");
    assert_eq!(fs::read(view.join(files[0])).expect("manifest"), second[0]);
    assert_eq!(fs::read(view.join(files[1])).expect("kernel"), second[1]);
    assert_eq!(fs::read(view.join(files[2])).expect("disk"), second[2]);
}

#[test]
fn fetched_base_view_disk_has_one_link() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let staging_digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staged = cache.staging(&staging_digest).expect("staging").path().to_path_buf();
    let files = [
        ("manifest.json", b"manifest".as_slice()),
        ("kernel", b"kernel".as_slice()),
        ("rootfs.squashfs", LAYER_BYTES),
    ];
    for (name, bytes) in files {
        fs::write(staged.join(name), bytes).expect("staged artifact");
    }
    assert_eq!(files.len(), 3);
    let manifest = format!("{:x}", Sha256::digest(files[0].1));
    let kernel = format!("{:x}", Sha256::digest(files[1].1));
    let disk = format!("{:x}", Sha256::digest(files[2].1));
    cache
        .install_base_view(BaseViewInstall {
            data_dir: root.path(),
            staged: &staged,
            manifest_digest: &manifest,
            manifest_bytes: files[0].1.len() as u64,
            kernel_digest: &kernel,
            kernel_bytes: files[1].1.len() as u64,
            disk_digest: &disk,
            disk_bytes: LAYER_BYTES.len() as u64,
        })
        .expect("fetched base view");
    let view = root.path().join("guest-image/rootfs.squashfs");
    let object = cache.object_path(&disk).expect("object");
    assert_eq!(fs::metadata(&view).expect("view").nlink(), 1);
    assert_eq!(fs::metadata(&object).expect("object").nlink(), 1);
    assert_ne!(
        fs::metadata(&view).expect("view").ino(),
        fs::metadata(&object).expect("object").ino()
    );
}

#[test]
fn mutated_verified_staging_does_not_replace_base_view() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let staged = staging.path();
    let files = [
        ("manifest.json", b"manifest".as_slice()),
        ("kernel", b"kernel".as_slice()),
        ("rootfs.squashfs", LAYER_BYTES),
    ];
    for (name, bytes) in files {
        fs::write(staged.join(name), bytes).expect("staged artifact");
    }
    let staged_files = fs::read_dir(staged).expect("staged files").count();
    assert!(staged_files > 0);
    assert_eq!(staged_files, files.len());
    let manifest = format!("{:x}", Sha256::digest(files[0].1));
    let kernel = format!("{:x}", Sha256::digest(files[1].1));
    cache
        .install_base_view(BaseViewInstall {
            data_dir: root.path(),
            staged,
            manifest_digest: &manifest,
            manifest_bytes: files[0].1.len() as u64,
            kernel_digest: &kernel,
            kernel_bytes: files[1].1.len() as u64,
            disk_digest: &digest,
            disk_bytes: LAYER_BYTES.len() as u64,
        })
        .expect("initial base view");
    assert!(
        staging.completed("manifest.json", &manifest, files[0].1.len() as u64).expect("verified")
    );
    fs::write(staged.join("manifest.json"), b"mutated!").expect("mutate verified staging");
    assert!(
        cache
            .install_base_view(BaseViewInstall {
                data_dir: root.path(),
                staged,
                manifest_digest: &manifest,
                manifest_bytes: files[0].1.len() as u64,
                kernel_digest: &kernel,
                kernel_bytes: files[1].1.len() as u64,
                disk_digest: &digest,
                disk_bytes: LAYER_BYTES.len() as u64,
            })
            .is_err()
    );
    let view = root.path().join("guest-image");
    for (name, bytes) in files {
        assert_eq!(fs::read(view.join(name)).expect("base view"), bytes);
    }
}

#[test]
fn grown_verified_base_files_do_not_replace_view() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let staged = staging.path();
    let files = [
        ("manifest.json", b"manifest".as_slice()),
        ("kernel", b"kernel".as_slice()),
        ("rootfs.squashfs", LAYER_BYTES),
    ];
    for (name, bytes) in files {
        fs::write(staged.join(name), bytes).expect("staged artifact");
    }
    let manifest = format!("{:x}", Sha256::digest(files[0].1));
    let kernel = format!("{:x}", Sha256::digest(files[1].1));
    cache
        .install_base_view(BaseViewInstall {
            data_dir: root.path(),
            staged,
            manifest_digest: &manifest,
            manifest_bytes: files[0].1.len() as u64,
            kernel_digest: &kernel,
            kernel_bytes: files[1].1.len() as u64,
            disk_digest: &digest,
            disk_bytes: LAYER_BYTES.len() as u64,
        })
        .expect("initial view");
    let mut checked = 0;
    for (name, bytes, expected) in
        [(files[0].0, files[0].1, &manifest), (files[1].0, files[1].1, &kernel)]
    {
        assert!(staging.completed(name, expected, bytes.len() as u64).expect("verified"));
        fs::OpenOptions::new()
            .append(true)
            .open(staged.join(name))
            .expect("opened")
            .write_all(b"extra")
            .expect("grown");
        assert!(matches!(
            cache.install_base_view(BaseViewInstall {
                data_dir: root.path(),
                staged,
                manifest_digest: &manifest,
                manifest_bytes: files[0].1.len() as u64,
                kernel_digest: &kernel,
                kernel_bytes: files[1].1.len() as u64,
                disk_digest: &digest,
                disk_bytes: LAYER_BYTES.len() as u64,
            }),
            Err(shared_errors::Error::MicroVmRefused {
                reason: shared_errors::MicroVmRefusal::InvalidGuestDigest,
                ..
            })
        ));
        fs::write(staged.join(name), bytes).expect("restore");
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked + 1, files.len());
    let view = root.path().join("guest-image");
    for (name, bytes) in files {
        assert_eq!(fs::read(view.join(name)).expect("view"), bytes);
    }
}

#[test]
fn prune_refuses_symlinked_object_directory() {
    let root = tempfile::tempdir().expect("temporary directory");
    let outside = tempfile::tempdir().expect("outside directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let outside_file = outside.path().join(&digest);
    fs::write(&outside_file, LAYER_BYTES).expect("outside object");
    let object_directory = cache.object_path(&digest).expect("object path");
    fs::create_dir_all(
        object_directory.parent().expect("object directory").parent().expect("cache root"),
    )
    .expect("cache root");
    fs::remove_dir(object_directory.parent().expect("object directory"))
        .expect("remove object directory");
    symlink(outside.path(), object_directory.parent().expect("object directory"))
        .expect("symlinked object directory");
    assert!(cache.prune().is_err());
    assert_eq!(fs::read(&outside_file).expect("outside file"), LAYER_BYTES);
}

#[test]
fn corrupt_indexed_object_is_replaced() {
    let root = tempfile::tempdir().expect("temporary directory");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    fs::write(&source, LAYER_BYTES).expect("source");
    let layer = InstalledGuestLayer {
        name: "codex".to_owned(),
        sha256: format!("{:x}", Sha256::digest(LAYER_BYTES)),
        bytes: LAYER_BYTES.len() as u64,
        nixpkgs_revision: None,
    };
    let object = cache.install(layer.clone(), &source).expect("install");
    fs::write(&object, vec![b'x'; LAYER_BYTES.len()]).expect("corrupt object");
    assert!(
        cache
            .verified_layer(&layer.name, &layer.sha256, layer.bytes)
            .expect("corrupt status")
            .is_none()
    );
    assert_eq!(cache.prune().expect("indexed object retained"), 0);
    cache.install(layer.clone(), &source).expect("repair");
    assert_eq!(fs::read(&object).expect("repaired object"), LAYER_BYTES);
    assert!(
        cache
            .verified_layer(&layer.name, &layer.sha256, layer.bytes)
            .expect("repaired status")
            .is_some()
    );
}

fn assert_outside_unchanged(outside: &Path) {
    assert_eq!(fs::read(outside.join("sentinel")).expect("outside sentinel"), LAYER_BYTES);
}

fn cache_root(cache: &GuestLayerCache, digest: &str) -> PathBuf {
    let staging = cache.staging(digest).expect("staging");
    staging.path().parent().and_then(Path::parent).expect("cache root").to_path_buf()
}

fn fixture_layer(cache: &GuestLayerCache, root: &Path) {
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let source = root.join("source");
    fs::write(&source, LAYER_BYTES).expect("source");
    cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("fixture install");
}

#[test]
fn staging_rejects_symlinks_at_every_level() {
    let cases = ["cache", "locks", "partial", "digest", "lock"];
    let mut attempted = 0;
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
        let base = cache_root(&cache, &digest);
        let path = match case {
            "cache" => base,
            "locks" => base.join(".locks"),
            "partial" => base.join(".partial"),
            "digest" => base.join(".partial").join(&digest),
            "lock" => base.join(".locks").join(&digest),
            _ => unreachable!(),
        };
        fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
        if path.is_dir() {
            fs::remove_dir_all(&path).expect("remove directory");
        } else if path.exists() {
            fs::remove_file(&path).expect("remove file");
        }
        let target = if case == "lock" {
            outside.path().join("sentinel")
        } else {
            outside.path().to_path_buf()
        };
        symlink(target, path).expect("planted symlink");
        assert!(cache.staging(&digest).is_err(), "{case}");
        assert_outside_unchanged(outside.path());
        attempted += 1;
    }
    assert!(attempted > 0);
    assert_eq!(attempted, cases.len());
}

#[test]
fn install_rejects_symlinks_at_every_level() {
    let cases = ["cache", "objects", "object", "index", "lock"];
    let mut attempted = 0;
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        let source = root.path().join("source");
        fs::write(&source, LAYER_BYTES).expect("source");
        let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
        let base = cache_root(&cache, &digest);
        let path = match case {
            "cache" => base,
            "objects" => base.join("sha256"),
            "object" => base.join("sha256").join(&digest),
            "index" => base.join("installed-v2.json"),
            "lock" => base.join(".guest-layers.lock"),
            _ => unreachable!(),
        };
        fs::create_dir_all(path.parent().expect("parent")).expect("parent directory");
        if path.is_dir() {
            fs::remove_dir_all(&path).expect("remove directory");
        }
        let target = if matches!(case, "cache" | "objects") {
            outside.path().to_path_buf()
        } else {
            outside.path().join("sentinel")
        };
        symlink(target, path).expect("planted symlink");
        assert!(
            cache
                .install(
                    InstalledGuestLayer {
                        name: "codex".to_owned(),
                        sha256: digest,
                        bytes: LAYER_BYTES.len() as u64,
                        nixpkgs_revision: None,
                    },
                    &source
                )
                .is_err(),
            "{case}"
        );
        assert_outside_unchanged(outside.path());
        attempted += 1;
    }
    assert!(attempted > 0);
    assert_eq!(attempted, cases.len());
}

#[test]
fn view_rejects_symlinks_at_every_level() {
    let cases = ["cache", "partial", "digest", "manifest", "kernel", "disk", "view"];
    let mut attempted = 0;
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
        let staged = cache.staging(&digest).expect("staging").path().to_path_buf();
        let cache_root = cache_root(&cache, &digest);
        let files = ["manifest.json", "kernel", "rootfs.squashfs"];
        for name in files {
            fs::write(staged.join(name), LAYER_BYTES).expect("staged file");
        }
        let path = match case {
            "cache" => cache_root.clone(),
            "partial" => cache_root.join(".partial"),
            "digest" => staged.clone(),
            "manifest" => staged.join(files[0]),
            "kernel" => staged.join(files[1]),
            "disk" => staged.join(files[2]),
            "view" => root.path().join("guest-image"),
            _ => unreachable!(),
        };
        if path.is_dir() {
            fs::remove_dir_all(&path).expect("remove directory");
        } else if path.exists() {
            fs::remove_file(&path).expect("remove file");
        }
        let target = if matches!(case, "cache" | "partial" | "digest" | "view") {
            outside.path().to_path_buf()
        } else {
            outside.path().join("sentinel")
        };
        symlink(target, path).expect("planted symlink");
        assert!(
            cache
                .install_base_view(BaseViewInstall {
                    data_dir: root.path(),
                    staged: &staged,
                    manifest_digest: &digest,
                    manifest_bytes: LAYER_BYTES.len() as u64,
                    kernel_digest: &digest,
                    kernel_bytes: LAYER_BYTES.len() as u64,
                    disk_digest: &digest,
                    disk_bytes: LAYER_BYTES.len() as u64,
                })
                .is_err(),
            "{case}"
        );
        assert_outside_unchanged(outside.path());
        attempted += 1;
    }
    assert!(attempted > 0);
    assert_eq!(attempted, cases.len());
}

#[test]
fn prune_rejects_symlinks_at_every_level() {
    let cases = ["cache", "objects", "object", "index", "lock"];
    let mut attempted = 0;
    for case in cases {
        let root = tempfile::tempdir().expect("root");
        let outside = tempfile::tempdir().expect("outside");
        fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
        let cache = GuestLayerCache::new(root.path()).expect("cache");
        fixture_layer(&cache, root.path());
        let orphan_digest = format!("{:x}", Sha256::digest(b"orphan"));
        let base = cache_root(&cache, &orphan_digest);
        let path = match case {
            "cache" => base,
            "objects" => base.join("sha256"),
            "object" => base.join("sha256").join(orphan_digest),
            "index" => base.join("installed-v2.json"),
            "lock" => base.join(".guest-layers.lock"),
            _ => unreachable!(),
        };
        if path.is_dir() {
            fs::remove_dir_all(&path).expect("remove directory");
        } else if path.exists() {
            fs::remove_file(&path).expect("remove file");
        }
        let target = if matches!(case, "cache" | "objects") {
            outside.path().to_path_buf()
        } else {
            outside.path().join("sentinel")
        };
        symlink(target, path).expect("planted symlink");
        assert!(cache.prune().is_err(), "{case}");
        assert_outside_unchanged(outside.path());
        attempted += 1;
    }
    assert!(attempted > 0);
    assert_eq!(attempted, cases.len());
}

#[test]
fn symlink_entry_point_population() {
    let entry_points: [(&str, fn()); 4] = [
        ("staging", staging_rejects_symlinks_at_every_level),
        ("install", install_rejects_symlinks_at_every_level),
        ("view", view_rejects_symlinks_at_every_level),
        ("prune", prune_rejects_symlinks_at_every_level),
    ];
    let mut covered = HashSet::new();
    for (name, exercise) in entry_points {
        exercise();
        covered.insert(name);
    }
    assert!(!covered.is_empty());
    assert_eq!(covered.len(), entry_points.len());
}

#[test]
fn cache_data_root_symlink_is_refused() {
    let parent = tempfile::tempdir().expect("parent");
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
    let data = parent.path().join("data");
    symlink(outside.path(), &data).expect("data symlink");
    assert!(GuestLayerCache::new(&data).is_err());
    let parent_link = parent.path().join("outside-parent");
    symlink(outside.path(), &parent_link).expect("parent symlink");
    assert!(GuestLayerCache::new(&parent_link.join("data")).is_err());
    assert_outside_unchanged(outside.path());
}

#[test]
fn installed_status_rejects_symlinked_index() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let index = cache_root(&cache, &digest).join("installed-v2.json");
    symlink(outside.path().join("sentinel"), index).expect("index symlink");
    assert!(cache.installed().is_err());
    assert_outside_unchanged(outside.path());
}

#[test]
fn clear_staging_refuses_symlinked_payload() {
    let root = tempfile::tempdir().expect("root");
    let outside = tempfile::tempdir().expect("outside");
    fs::write(outside.path().join("sentinel"), LAYER_BYTES).expect("sentinel");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staged = cache.staging(&digest).expect("staging").path().to_path_buf();
    symlink(outside.path().join("sentinel"), staged.join("payload")).expect("staged symlink");
    assert!(cache.clear_staging(&digest).is_err());
    assert_outside_unchanged(outside.path());
}
