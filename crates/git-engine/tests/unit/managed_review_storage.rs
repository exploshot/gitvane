use super::{activity_lease, eviction_lease, require_owned_empty_single_link_file};
use crate::managed_review::{Error, Rejection, DIRECTORY_FLAGS};
use rustix::fs::Mode;
use std::{fs::File, os::fd::OwnedFd};

#[test]
fn owned_empty_single_link_file_check_rejects_content_links_and_directories() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("lease");
    File::create(&path).expect("empty file");
    let fd: OwnedFd = File::open(&path).expect("open empty file").into();
    require_owned_empty_single_link_file(&fd).expect("safe empty file");

    std::fs::write(&path, b"occupied").expect("write file");
    assert!(matches!(
        require_owned_empty_single_link_file(&fd),
        Err(Error::ReviewRepository { reason: Rejection::UnsafeDirectory })
    ));

    std::fs::write(&path, b"").expect("empty file");
    std::fs::hard_link(&path, directory.path().join("other")).expect("hard link");
    assert!(matches!(
        require_owned_empty_single_link_file(&fd),
        Err(Error::ReviewRepository { reason: Rejection::UnsafeDirectory })
    ));

    let directory_fd: OwnedFd = File::open(directory.path()).expect("open directory").into();
    assert!(matches!(
        require_owned_empty_single_link_file(&directory_fd),
        Err(Error::ReviewRepository { reason: Rejection::UnsafeDirectory })
    ));
}

#[test]
fn released_activity_lease_admits_eviction_while_a_forked_descriptor_survives() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let directory =
        rustix::fs::open(temp.path(), DIRECTORY_FLAGS, Mode::empty()).expect("open directory");
    let activity = activity_lease(&directory).expect("activity lease");
    let inherited = activity.descriptor().try_clone().expect("duplicate descriptor");
    assert!(eviction_lease(&directory).expect("eviction probe").is_none());
    drop(activity);
    assert!(eviction_lease(&directory).expect("eviction probe").is_some());
    drop(inherited);
}
