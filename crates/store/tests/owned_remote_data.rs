#![cfg(unix)]

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use rustix::fs::{FileType, fstat};
use rustix::io::FdFlags;
use shared_errors::Error;
use store::{OWNED_REMOTE_DATA_DIRECTORY, OWNED_REMOTE_DATA_LOCK_FILE, OwnedRemoteData};

const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const SHARED_DIRECTORY_MODE: u32 = 0o755;
const LAUNCH_PENDING_FILE: &str = ".launch-pending";
const FAILED_SENTINEL: &str = "failed-launch-sentinel";
const NESTED_DIRECTORY: &str = "microvm-runtime";
const NESTED_FILE: &str = "rootfs.img";
const LINK_NAME: &str = "outside-link";
const STAGED_GUEST: &str = "guest-image";
const STAGED_MANIFEST: &str = "manifest.json";
const STAGED_RESOURCE: &str = ".resource-0123456789abcdef";
const OUTSIDE_FILE: &str = "outside-target";
const RUNTIME_CHILD_PROGRAM: &str = "sleep";
const RUNTIME_CHILD_SECONDS: &str = "30";

static SPAWN_GATE: RwLock<()> = RwLock::new(());

struct Sandbox {
    _directory: tempfile::TempDir,
    _shared: Option<RwLockReadGuard<'static, ()>>,
    _exclusive: Option<RwLockWriteGuard<'static, ()>>,
}

fn sandbox(
    shared: Option<RwLockReadGuard<'static, ()>>,
    exclusive: Option<RwLockWriteGuard<'static, ()>>,
) -> (Sandbox, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path().canonicalize().unwrap();
    fs::set_permissions(&base, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
    (Sandbox { _directory: directory, _shared: shared, _exclusive: exclusive }, base)
}

fn private_base() -> (Sandbox, PathBuf) {
    sandbox(Some(SPAWN_GATE.read().unwrap_or_else(PoisonError::into_inner)), None)
}

fn private_base_spawning_children() -> (Sandbox, PathBuf) {
    sandbox(None, Some(SPAWN_GATE.write().unwrap_or_else(PoisonError::into_inner)))
}

fn names(directory: &Path) -> BTreeSet<String> {
    fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != OWNED_REMOTE_DATA_LOCK_FILE)
        .collect()
}

fn plant_failed_launch(base: &Path) -> PathBuf {
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    fs::write(data.join(FAILED_SENTINEL), b"residue").unwrap();
    fs::create_dir(data.join(NESTED_DIRECTORY)).unwrap();
    fs::write(data.join(NESTED_DIRECTORY).join(NESTED_FILE), b"vm disk").unwrap();
    fs::write(base.join(OUTSIDE_FILE), b"outside").unwrap();
    symlink(base.join(OUTSIDE_FILE), data.join(LINK_NAME)).unwrap();
    fs::create_dir(data.join(STAGED_GUEST)).unwrap();
    fs::write(data.join(STAGED_GUEST).join(STAGED_MANIFEST), b"staged").unwrap();
    fs::write(data.join(STAGED_RESOURCE), b"staging").unwrap();
    data
}

#[test]
fn live_holder_refuses_a_second_claim_with_the_typed_busy_error() {
    let (_temporary, base) = private_base();
    let held = OwnedRemoteData::claim(&base).unwrap();
    let refused = OwnedRemoteData::claim(&base);
    assert!(matches!(refused, Err(Error::OwnedRemoteDataBusy)));
    let Err(error) = refused else { unreachable!() };
    assert_eq!(error.code(), "owned_remote_data_busy");
    drop(held);
    let reclaimed = OwnedRemoteData::claim(&base).unwrap();
    reclaimed.release().unwrap();
}

#[test]
fn unpublished_launch_residue_is_reclaimed_by_the_next_claim() {
    let (_temporary, base) = private_base();
    let failed = OwnedRemoteData::claim(&base).unwrap();
    let data = plant_failed_launch(&base);
    let planted = names(&data);
    assert_eq!(planted.len(), 6);
    assert!(planted.contains(LAUNCH_PENDING_FILE));
    drop(failed);
    let next = OwnedRemoteData::claim(&base).unwrap();
    let reclaimed = names(&data);
    let expected: BTreeSet<String> = [LAUNCH_PENDING_FILE, STAGED_GUEST, STAGED_RESOURCE]
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(reclaimed.len(), expected.len());
    assert_eq!(reclaimed, expected);
    assert_eq!(fs::read(data.join(STAGED_GUEST).join(STAGED_MANIFEST)).unwrap(), b"staged");
    assert_eq!(fs::read(base.join(OUTSIDE_FILE)).unwrap(), b"outside");
    next.release().unwrap();
}

#[test]
fn published_launch_data_survives_the_next_claim() {
    let (_temporary, base) = private_base();
    let mut published = OwnedRemoteData::claim(&base).unwrap();
    let data = plant_failed_launch(&base);
    published.publish().unwrap();
    drop(published);
    let durable = names(&data);
    assert_eq!(durable.len(), 5);
    assert!(!durable.contains(LAUNCH_PENDING_FILE));
    let resumed = OwnedRemoteData::claim(&base).unwrap();
    assert_eq!(names(&data), durable);
    resumed.release().unwrap();
    assert_eq!(names(&data), durable);
}

#[test]
fn release_before_publication_removes_the_directory_it_created() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    let created = OwnedRemoteData::claim(&base).unwrap();
    fs::write(data.join(FAILED_SENTINEL), b"residue").unwrap();
    assert_eq!(names(&data).len(), 2);
    created.release().unwrap();
    assert!(!data.exists());
    assert!(base.is_dir());
}

#[test]
fn release_before_publication_keeps_staged_content_in_an_existing_directory() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    fs::create_dir(&data).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
    fs::create_dir(data.join(STAGED_GUEST)).unwrap();
    fs::write(data.join(STAGED_GUEST).join(STAGED_MANIFEST), b"staged").unwrap();
    let claimed = OwnedRemoteData::claim(&base).unwrap();
    fs::write(data.join(FAILED_SENTINEL), b"residue").unwrap();
    assert_eq!(names(&data).len(), 3);
    claimed.release().unwrap();
    let remaining = names(&data);
    assert_eq!(remaining.len(), 1);
    assert!(remaining.contains(STAGED_GUEST));
}

#[test]
fn shared_or_foreign_mode_directory_is_refused() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    fs::create_dir(&data).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(SHARED_DIRECTORY_MODE)).unwrap();
    assert!(matches!(OwnedRemoteData::claim(&base), Err(Error::Store { .. })));
    fs::remove_dir(&data).unwrap();
    symlink(&base, &data).unwrap();
    assert!(matches!(OwnedRemoteData::claim(&base), Err(Error::Store { .. })));
}

#[test]
fn live_runtime_child_holding_the_inherited_lock_refuses_reclaim_and_deletes_nothing() {
    let (_temporary, base) = private_base_spawning_children();
    let crashed = OwnedRemoteData::claim(&base).unwrap();
    let data = plant_failed_launch(&base);
    let planted = names(&data);
    assert_eq!(planted.len(), 6);
    let lock = crashed.runtime_child_lock().unwrap();
    assert_eq!(FileType::from_raw_mode(fstat(&lock).unwrap().st_mode), FileType::RegularFile);
    let descriptor = lock.as_raw_fd();
    let mut command = std::process::Command::new(RUNTIME_CHILD_PROGRAM);
    command.arg(RUNTIME_CHILD_SECONDS);
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(BorrowedFd::borrow_raw(descriptor), FdFlags::empty())
                .map_err(std::io::Error::from)
        });
    }
    let mut child = command.spawn().unwrap();
    drop(lock);
    drop(crashed);
    let refused = OwnedRemoteData::claim(&base);
    assert!(matches!(refused, Err(Error::OwnedRemoteDataBusy)));
    assert_eq!(names(&data), planted);
    assert_eq!(fs::read(data.join(NESTED_DIRECTORY).join(NESTED_FILE)).unwrap(), b"vm disk");
    child.kill().unwrap();
    assert!(!child.wait().unwrap().success());
    let next = OwnedRemoteData::claim(&base).unwrap();
    let reclaimed = names(&data);
    assert_eq!(reclaimed.len(), 3);
    assert!(!reclaimed.contains(NESTED_DIRECTORY));
    next.release().unwrap();
}

#[test]
fn claim_creates_the_lock_file_on_a_profile_that_predates_it() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    fs::create_dir(&data).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
    fs::write(data.join(STAGED_RESOURCE), b"staging").unwrap();
    assert!(!data.join(OWNED_REMOTE_DATA_LOCK_FILE).exists());
    let claimed = OwnedRemoteData::claim(&base).unwrap();
    assert!(fs::symlink_metadata(data.join(OWNED_REMOTE_DATA_LOCK_FILE)).unwrap().is_file());
    claimed.release().unwrap();
    assert!(data.join(OWNED_REMOTE_DATA_LOCK_FILE).is_file());
    assert_eq!(names(&data).len(), 1);
}

#[test]
fn a_symlinked_lock_file_is_refused() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    fs::create_dir(&data).unwrap();
    fs::set_permissions(&data, fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE)).unwrap();
    fs::write(base.join(OUTSIDE_FILE), b"outside").unwrap();
    symlink(base.join(OUTSIDE_FILE), data.join(OWNED_REMOTE_DATA_LOCK_FILE)).unwrap();
    assert!(matches!(OwnedRemoteData::claim(&base), Err(Error::Store { .. })));
    assert_eq!(fs::read(base.join(OUTSIDE_FILE)).unwrap(), b"outside");
}

#[test]
fn a_claim_whose_directory_is_removed_between_create_and_open_retries_once() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    let windows = Cell::new(0_usize);
    let removed = Cell::new(0_usize);
    let claimed = OwnedRemoteData::claim_with_race_window(&base, || {
        windows.set(windows.get() + 1);
        if windows.get() == 1 {
            fs::remove_dir(&data).unwrap();
            removed.set(removed.get() + 1);
        }
    })
    .unwrap();
    assert_eq!(removed.get(), 1);
    assert_eq!(windows.get(), removed.get() + 1);
    assert!(data.is_dir());
    claimed.release().unwrap();
    assert!(!data.exists());
}

#[test]
fn a_claim_whose_directory_keeps_vanishing_is_the_retryable_busy_error() {
    let (_temporary, base) = private_base();
    let data = base.join(OWNED_REMOTE_DATA_DIRECTORY);
    let windows = Cell::new(0_usize);
    let removed = Cell::new(0_usize);
    let refused = OwnedRemoteData::claim_with_race_window(&base, || {
        windows.set(windows.get() + 1);
        fs::remove_dir(&data).unwrap();
        removed.set(removed.get() + 1);
    });
    assert!(matches!(refused, Err(Error::OwnedRemoteDataBusy)));
    assert!(removed.get() > 0);
    assert_eq!(windows.get(), removed.get());
    assert!(!data.exists());
}
