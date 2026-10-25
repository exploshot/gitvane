use sha2::{Digest, Sha256};
use shared_errors::{Error, MicroVmRefusal};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;
use store::guest_layer_cache::{
    BaseViewInstall, GUEST_DISK_FILE_MODE, GuestLayerCache, InstalledGuestLayer,
};

const LAYER_BYTES: &[u8] = b"cached guest layer";
const LEGACY_GUEST_DISK_FILE_MODE: u32 = 0o600;
const UNWRITABLE_OBJECT_DIRECTORY_MODE: u32 = 0o500;
const PRIVATE_OBJECT_DIRECTORY_MODE: u32 = 0o700;
const STAGED_NAME: &str = "layer.squashfs";
const CONCURRENT_OPERATION_TIMEOUT: Duration = Duration::from_secs(5);
const LOCK_CONTENTION_OBSERVATION: Duration = Duration::from_millis(100);
const MINIMUM_TEST_FUNCTION_POPULATION: usize = 5;
const MINIMUM_CONCURRENT_TEST_POPULATION: usize = 1;
const CONCURRENT_REMOVAL_TESTS: [&str; 2] = [
    "remove_all_waits_for_active_fetch_and_frees_installed_object",
    "remove_one_waits_for_active_fetch_and_unindexes_the_fetched_object",
];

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
    assert_eq!(cache.active_user_name().expect("active user").as_deref(), Some("tools"));
    drop(lease);
    cache.remove_user("tools").expect("remove after run");
    assert!(cache.installed_user().expect("remaining user").is_empty());
    assert!(cache.active_user_name().expect("selection").is_none());
    assert!(!cache.object_exists(&digest).expect("removed object"));
}

fn assert_concurrent_removal_test_population(matching: &[String]) {
    assert!(matching.len() >= MINIMUM_CONCURRENT_TEST_POPULATION);
    assert_eq!(matching.len(), CONCURRENT_REMOVAL_TESTS.len());
}

#[test]
fn concurrent_removal_test_population_rejects_empty_sets() {
    assert!(std::panic::catch_unwind(|| assert_concurrent_removal_test_population(&[])).is_err());
}

#[test]
fn concurrent_removal_tests_bound_waits_without_scoped_workers() {
    let source = include_str!("guest_layer_cache.rs");
    let file = syn::parse_file(source).expect("test source");
    let function_population =
        file.items.iter().filter(|item| matches!(item, syn::Item::Fn(_))).count();
    assert!(function_population >= MINIMUM_TEST_FUNCTION_POPULATION);
    let matching: Vec<_> = file
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Fn(function)
                if CONCURRENT_REMOVAL_TESTS.contains(&function.sig.ident.to_string().as_str()) =>
            {
                Some(function.sig.ident.to_string())
            }
            _ => None,
        })
        .collect();
    assert_concurrent_removal_test_population(&matching);
    for name in matching {
        let start = source.find(&format!("fn {name}(")).expect("test start");
        let tail = &source[start..];
        let end = tail.find("\n#[test]").expect("following test");
        let body = &tail[..end];
        assert!(body.contains("std::thread::spawn(move ||"), "{name}");
        assert!(!body.contains("std::thread::scope"), "{name}");
        assert!(!body.contains(".recv()"), "{name}");
        assert!(body.contains("recv_timeout(CONCURRENT_OPERATION_TIMEOUT)"), "{name}");
        assert!(body.contains("attempted_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT)"), "{name}");
        assert!(body.contains("removed_rx.try_recv()"), "{name}");
        assert!(body.contains("with_operation_lock_probe"), "{name}");
    }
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
fn busy_object_lease_refuses_without_waiting() {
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
    let locked = fs::File::open(object).expect("object");
    rustix::fs::flock(&locked, rustix::fs::FlockOperation::LockExclusive).expect("lock");
    assert!(matches!(
        cache.lease_object(&digest),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. })
    ));
    drop(locked);
    assert!(cache.lease_object(&digest).is_ok());
}

#[test]
fn base_view_reader_waits_for_install_writer() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.path().join("guest-layers/.guest-base-view.lock"))
        .expect("base view lock");
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).expect("writer lock");
    let (attempted_tx, attempted_rx) = mpsc::channel();
    let (leased_tx, leased_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        attempted_tx.send(()).expect("lease attempt");
        leased_tx.send(cache.lease_base_view().is_ok()).expect("lease result");
    });
    attempted_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT).expect("lease attempt");
    assert!(matches!(
        leased_rx.recv_timeout(LOCK_CONTENTION_OBSERVATION),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(lock);
    assert!(leased_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT).expect("reader lease"));
    worker.join().expect("reader worker");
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
fn remove_all_frees_unleased_layers_and_refuses_leased_layers() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let source = root.path().join("source");
    let unleased_bytes = b"unleased guest layer";
    let leased_digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let unleased_digest = format!("{:x}", Sha256::digest(unleased_bytes));
    fs::write(&source, LAYER_BYTES).expect("leased source");
    let leased_object = cache
        .install(
            InstalledGuestLayer {
                name: "codex".to_owned(),
                sha256: leased_digest.clone(),
                bytes: LAYER_BYTES.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("leased install");
    let indexed_while_leased = cache.installed().expect("leased index");
    assert!(!indexed_while_leased.is_empty());
    let lease = cache.lease_object(&leased_digest).expect("lease");
    let refusal = cache.remove_all().expect_err("leased removal");
    assert!(matches!(
        &refusal,
        Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. }
    ));
    assert_eq!(refusal.code(), "microvm_guest_layer_in_use");
    assert_eq!(cache.installed().expect("index after refusal"), indexed_while_leased);
    assert_eq!(fs::read(&leased_object).expect("leased bytes"), LAYER_BYTES);
    fs::write(&source, unleased_bytes).expect("unleased source");
    let unleased_object = cache
        .install(
            InstalledGuestLayer {
                name: "claude-code".to_owned(),
                sha256: unleased_digest,
                bytes: unleased_bytes.len() as u64,
                nixpkgs_revision: None,
            },
            &source,
        )
        .expect("unleased install");
    let installed = cache.installed().expect("index before removal");
    assert!(!installed.is_empty());
    assert_eq!(installed.len(), 2);
    let refusal = cache.remove_all().expect_err("leased removal");
    assert!(matches!(
        &refusal,
        Error::MicroVmRefused { reason: MicroVmRefusal::GuestLayerInUse, .. }
    ));
    assert_eq!(refusal.code(), "microvm_guest_layer_in_use");
    let retained = cache.installed().expect("index after refusal");
    assert!(!retained.is_empty());
    assert_eq!(retained, vec![installed[0].clone()]);
    assert_eq!(fs::read(&leased_object).expect("leased bytes"), LAYER_BYTES);
    assert!(!unleased_object.exists());
    drop(lease);
    assert_eq!(cache.remove_all().expect("remove after release"), 1);
    assert!(cache.installed().expect("empty index").is_empty());
    assert!(!leased_object.exists());
}

#[test]
fn remove_all_clears_interrupted_staging_bytes() {
    let root = tempfile::tempdir().expect("root");
    let cache = GuestLayerCache::new(root.path()).expect("cache");
    let digest = format!("{:x}", Sha256::digest(LAYER_BYTES));
    let staging = cache.staging(&digest).expect("staging");
    let staged = staging.path().to_path_buf();
    fs::write(staged.join(STAGED_NAME), LAYER_BYTES).expect("staged bytes");
    drop(staging);
    assert_eq!(fs::read(staged.join(STAGED_NAME)).expect("staged bytes"), LAYER_BYTES);
    assert_eq!(cache.remove_all().expect("remove all"), 0);
    assert!(!staged.exists());
}

#[test]
fn remove_all_waits_for_active_fetch_and_frees_installed_object() {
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
    assert!(!cache.installed().expect("initial index").is_empty());
    let second_bytes = b"second fetched layer";
    let second_source = root.path().join("second-source");
    fs::write(&second_source, second_bytes).expect("second source");
    let (attempted_tx, attempted_rx) = mpsc::channel();
    let (removed_tx, removed_rx) = mpsc::channel();
    let worker_cache = GuestLayerCache::with_operation_lock_probe(
        root.path(),
        std::sync::Arc::new(move || attempted_tx.send(()).expect("lock attempt")),
    )
    .expect("worker cache");
    let operation = cache.fetch_operation().expect("fetch operation");
    let _worker = std::thread::spawn(move || {
        removed_tx.send(worker_cache.remove_all()).expect("removed");
    });
    attempted_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT).expect("operation lock attempt");
    let removed_while_fetching = removed_rx.try_recv();
    let second_object = cache
        .install(
            InstalledGuestLayer {
                name: "claude-code".to_owned(),
                sha256: format!("{:x}", Sha256::digest(second_bytes)),
                bytes: second_bytes.len() as u64,
                nixpkgs_revision: None,
            },
            &second_source,
        )
        .expect("concurrent install");
    let installed_before_removal = cache.installed().expect("before removal").len();
    drop(operation);
    assert!(matches!(removed_while_fetching, Err(mpsc::TryRecvError::Empty)));
    assert!(installed_before_removal >= 2);
    assert_eq!(
        removed_rx
            .recv_timeout(CONCURRENT_OPERATION_TIMEOUT)
            .expect("removal result")
            .expect("remove all"),
        2
    );
    assert!(!second_object.exists());
    let remaining = cache.installed().expect("remaining");
    assert!(remaining.is_empty());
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
    let worker_cache = GuestLayerCache::with_operation_lock_probe(
        root.path(),
        std::sync::Arc::new(move || attempted_tx.send(()).expect("lock attempt")),
    )
    .expect("worker cache");
    let operation = cache.fetch_operation().expect("fetch operation");
    let _worker = std::thread::spawn(move || {
        removed_tx.send(worker_cache.remove("codex")).expect("removed");
    });
    attempted_rx.recv_timeout(CONCURRENT_OPERATION_TIMEOUT).expect("operation lock attempt");
    let removed_while_fetching = removed_rx.try_recv();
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
    assert!(matches!(removed_while_fetching, Err(mpsc::TryRecvError::Empty)));
    assert_eq!(
        removed_rx
            .recv_timeout(CONCURRENT_OPERATION_TIMEOUT)
            .expect("removal result")
            .expect("remove"),
        1
    );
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
    assert_eq!(
        fs::metadata(view.join(files[2])).expect("disk mode").mode() & 0o777,
        GUEST_DISK_FILE_MODE
    );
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

#[test]
fn failed_repair_preserves_indexed_object() {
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
    fs::set_permissions(&object, fs::Permissions::from_mode(LEGACY_GUEST_DISK_FILE_MODE))
        .expect("legacy mode");
    let directory = object.parent().expect("object directory");
    fs::set_permissions(directory, fs::Permissions::from_mode(UNWRITABLE_OBJECT_DIRECTORY_MODE))
        .expect("unwritable directory");
    let repair = cache.install(layer.clone(), &source);
    fs::set_permissions(directory, fs::Permissions::from_mode(PRIVATE_OBJECT_DIRECTORY_MODE))
        .expect("restore directory");
    assert!(repair.is_err());
    assert_eq!(cache.installed().expect("installed index"), vec![layer.clone()]);
    assert!(cache.object_exists(&layer.sha256).expect("indexed object"));
    assert_eq!(fs::read(&object).expect("original object"), LAYER_BYTES);
    assert_eq!(
        fs::metadata(&object).expect("original mode").mode() & 0o777,
        LEGACY_GUEST_DISK_FILE_MODE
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
