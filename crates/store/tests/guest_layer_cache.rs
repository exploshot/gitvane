use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;
use store::antigravity::{
    AntigravityAccountDisk, antigravity_sign_in_subject, antigravity_signed_in,
};
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, InstalledGuestLayer,
};

const LAYER_BYTES: &[u8] = b"cached guest layer";
const STAGED_NAME: &str = "layer.squashfs";
const ACCOUNT_DISK_BYTES: u64 = 4096;
const CONCURRENT_OPERATION_TIMEOUT: Duration = Duration::from_secs(5);

#[test]
fn an_account_disk_belongs_to_one_account_and_one_session() {
    let root = tempfile::tempdir().expect("root");
    let [first, second] = ["first", "second"].map(|account| root.path().join(account));
    fs::create_dir(&first).expect("first profile");
    fs::create_dir(&second).expect("second profile");
    let disk = AntigravityAccountDisk::lease(&first, ACCOUNT_DISK_BYTES).expect("first disk");
    disk.record_sign_in("101").expect("signed in");
    assert!(matches!(
        AntigravityAccountDisk::lease(&first, ACCOUNT_DISK_BYTES),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::AccountDiskInUse, .. })
    ));
    let other = AntigravityAccountDisk::lease(&second, ACCOUNT_DISK_BYTES).expect("second disk");
    assert_ne!(disk.path(), other.path());
    assert!(antigravity_signed_in(&first).expect("first state"));
    let subject = antigravity_sign_in_subject(&first).expect("subject");
    assert_eq!(subject.as_deref(), Some("101"));
    fs::write(first.join("antigravity-signed-in"), []).expect("older marker");
    assert!(!antigravity_signed_in(&first).expect("sign in again"));
    fs::write(first.join("antigravity-signed-in"), "101").expect("marker with account");
    assert!(!antigravity_signed_in(&second).expect("second state"));
    let removed = disk.path().to_path_buf();
    disk.delete().expect("sign out");
    assert!(!removed.exists() && other.path().exists());
    assert!(!antigravity_signed_in(&first).expect("signed out"));
}

#[test]
fn a_reconnect_replaces_the_present_sign_in_only_once_it_is_recorded() {
    let root = tempfile::tempdir().expect("root");
    let disk = AntigravityAccountDisk::lease(root.path(), ACCOUNT_DISK_BYTES).expect("disk");
    let account = disk.path().to_path_buf();
    fs::write(&account, vec![b'a'; ACCOUNT_DISK_BYTES as usize]).expect("old sign-in");
    disk.record_sign_in("101").expect("signed in");
    drop(disk);
    let kept = |expected: u8| fs::read(&account).expect("account disk").first() == Some(&expected);

    for (written, record, expected) in [(b'b', false, b'a'), (b'c', true, b'c')] {
        let attempt = AntigravityAccountDisk::lease_sign_in(root.path(), ACCOUNT_DISK_BYTES)
            .expect("attempt");
        let staged = attempt.path().to_path_buf();
        assert_ne!(staged, account);
        fs::write(&staged, vec![written; ACCOUNT_DISK_BYTES as usize]).expect("new sign-in");
        if record {
            attempt.record_sign_in("101").expect("replaced");
        }
        attempt.discard_attempt().expect("attempt ended");
        assert!(!staged.exists() && kept(expected));
        assert!(antigravity_signed_in(root.path()).expect("still signed in"));
    }
}

#[test]
fn user_layer_removal_respects_run_lease_and_guest_remove_all_preserves_user_layers() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("user-source");
    fs::write(&source, LAYER_BYTES).expect("source");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    cache
        .install_and_activate_user(
            "tools",
            InstalledGuestLayer {
                name: "user:tools".to_owned(),
                sha256: digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("install user");
    let lease = cache.lease_object(&digest).expect("run lease");
    assert!(matches!(
        cache.remove_user("tools"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. })
    ));
    assert_eq!(cache.remove_all().expect("remove guest layers"), 0);
    assert_eq!(cache.installed_user().expect("installed user").len(), 1);
    assert_eq!(
        cache.active_user_layer().expect("active user").map(|layer| layer.name).as_deref(),
        Some("user:tools")
    );
    drop(lease);
    cache.remove_user("tools").expect("remove after run");
    assert!(cache.installed_user().expect("remaining user").is_empty());
    assert!(cache.active_user_layer().expect("selection").is_none());
    assert!(!cache.object_exists(&digest).expect("removed object"));
}

#[test]
fn remove_updates_the_index_and_prune_frees_only_unreferenced_objects() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let first = root.path().join("first");
    let second = root.path().join("second");
    let second_bytes = b"second guest layer";
    fs::write(&first, LAYER_BYTES).expect("first source");
    fs::write(&second, second_bytes).expect("second source");
    let first_digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let second_digest = format!("{:x}", Sha256::digest(second_bytes));
    for (name, digest, bytes, source) in [
        ("codex", first_digest.as_str(), LAYER_BYTES.len() as u64, first.as_path()),
        ("claude-code", second_digest.as_str(), second_bytes.len() as u64, second.as_path()),
    ] {
        cache
            .install(
                InstalledGuestLayer {
                    name: name.to_owned(),
                    sha256: digest.to_owned(),
                    bytes,
                    nixpkgs_revision: None,
                },
                source,
            )
            .expect("install");
    }
    let initial = cache.installed().expect("installed");
    assert!(initial.len() >= 2);
    assert_eq!(initial.len(), 2);
    assert_eq!(cache.remove("codex").expect("remove"), 1);
    let retained = cache.installed().expect("retained");
    assert!(!retained.is_empty());
    assert_eq!(retained.len(), 1);
    assert_eq!(cache.prune().expect("prune"), 1);
    assert!(cache.object_exists(&second_digest).expect("second object"));
    assert_eq!(cache.remove_all().expect("remove all"), 1);
    assert_eq!(cache.prune().expect("prune all"), 0);
    assert!(cache.installed().expect("empty").is_empty());
    assert!(cache.remove("../codex").is_err());
}

#[test]
fn remove_one_refuses_leased_layer_before_changing_index() {
    let root = tempfile::tempdir().expect("root");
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
    let indexed = cache.installed().expect("index before removal");
    assert!(!indexed.is_empty());
    let lease = cache.lease_object(&digest).expect("lease");
    let refusal = cache.remove_and_prune("codex").expect_err("leased removal");
    assert!(matches!(
        &refusal,
        Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. }
    ));
    assert_eq!(refusal.code(), "microvm_guest_layer_in_use");
    assert_eq!(cache.installed().expect("index after refusal"), indexed);
    assert_eq!(fs::read(&object).expect("leased bytes"), LAYER_BYTES);
    drop(lease);
    assert_eq!(cache.remove_and_prune("codex").expect("remove after release"), 1);
    assert!(cache.installed().expect("empty index").is_empty());
    assert!(!object.exists());
}

#[test]
fn remove_one_waits_for_active_fetch_and_unindexes_the_fetched_object() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("fetched-source");
    fs::write(&source, LAYER_BYTES).expect("source");
    let (attempted_tx, attempted_rx) = mpsc::channel();
    let (removed_tx, removed_rx) = mpsc::channel();
    let worker_cache = GuestLayerCache::new(root.path()).expect("worker cache");
    let operation = cache.fetch_operation().expect("fetch operation");
    let worker = std::thread::spawn(move || {
        attempted_tx.send(()).expect("worker started");
        removed_tx.send(worker_cache.remove("codex")).expect("removed");
    });
    attempted_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT).expect("operation lock attempt");
    let removed_while_fetching = removed_rx.recv_timeout(Duration::from_millis(100));
    let object = cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: format!("{:x}", Sha256::digest(LAYER_BYTES)),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("fetch install");
    drop(operation);
    assert!(matches!(removed_while_fetching, Err(mpsc::RecvTimeoutError::Timeout)));
    assert_eq!(
        removed_rx
            .recv_timeout(CONCURRENT_OPERATION_TIMEOUT)
            .expect("removal result")
            .expect("remove"),
        1
    );
    worker.join().expect("removal worker");
    assert_eq!(cache.prune().expect("prune"), 1);
    assert!(!object.exists());
    assert!(cache.installed().expect("remaining").is_empty());
}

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
    fs::set_permissions(&object, fs::Permissions::from_mode(0o600)).expect("writable object");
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

#[test]
fn writable_installed_object_is_replaced_with_read_only_copy() {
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
    fs::set_permissions(&object, fs::Permissions::from_mode(0o600)).expect("old mode");
    assert!(
        cache
            .verified_layer(&layer.name, &layer.sha256, layer.bytes)
            .expect("writable layer status")
            .is_none()
    );
    cache.install(layer.clone(), &source).expect("reinstall");
    assert_eq!(
        fs::metadata(&object).expect("reinstalled mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
    assert!(
        cache
            .verified_layer(&layer.name, &layer.sha256, layer.bytes)
            .expect("read-only layer status")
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
