use super::require_owned_empty_single_link_file;
use crate::managed_review::{Error, Rejection};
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
