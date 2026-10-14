#![cfg(unix)]

use std::path::Path;

use shared_types::{RepositoryIdentity, RepositoryIdentityError};

const MINIMUM_DISTINCT_DIRECTORY_PAIRS: usize = 1;

#[test]
fn symlink_and_trailing_slash_variants_share_identity() {
    let root = tempfile::tempdir().unwrap();
    let real_dir = root.path().join("real");
    std::fs::create_dir(&real_dir).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real_dir, &link).unwrap();

    let via_real = RepositoryIdentity::from_directory(&real_dir).unwrap();
    let via_symlink = RepositoryIdentity::from_directory(&link).unwrap();
    let mut trailing_slash = real_dir.into_os_string();
    trailing_slash.push("/");
    let via_trailing_slash =
        RepositoryIdentity::from_directory(Path::new(&trailing_slash)).unwrap();

    assert_eq!(via_real.as_str(), via_symlink.as_str());
    assert_eq!(via_real.as_str(), via_trailing_slash.as_str());
}

#[test]
fn distinct_directories_yield_distinct_identities() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();

    let pairs = vec![(first, second)];
    assert!(pairs.len() >= MINIMUM_DISTINCT_DIRECTORY_PAIRS);
    for (left, right) in pairs {
        let left_identity = RepositoryIdentity::from_directory(&left).unwrap();
        let right_identity = RepositoryIdentity::from_directory(&right).unwrap();
        assert_ne!(left_identity.as_str(), right_identity.as_str());
    }
}

#[test]
fn missing_path_errors_rather_than_falling_back() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("does-not-exist");

    let result = RepositoryIdentity::from_directory(&missing);

    match result {
        Err(RepositoryIdentityError::Metadata { path, .. }) => assert_eq!(path, missing),
        other => panic!("expected a metadata error for a missing path, got {other:?}"),
    }
}

#[cfg(target_os = "macos")]
#[test]
fn volume_identity_is_typed_and_legacy_identity_stays_distinct() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().unwrap();
    let inode = root.path().metadata().unwrap().ino();
    let current = RepositoryIdentity::from_directory(root.path()).unwrap();
    assert!(current.as_str().starts_with("volume:"));
    assert_eq!(RepositoryIdentity::parse_recorded(current.as_str()).unwrap(), current);
    let recorded =
        RepositoryIdentity::parse_recorded(&format!("directory:{}:{inode}", u64::MAX)).unwrap();
    assert_ne!(recorded, current);
    assert!(recorded.is_legacy_identity_for(&current));
    let other =
        RepositoryIdentity::parse_recorded(&format!("directory:{}:{}", u64::MAX, inode + 1))
            .unwrap();
    assert!(!other.is_legacy_identity_for(&current));
    assert!(!current.is_legacy_identity_for(&recorded));
    assert_eq!(RepositoryIdentity::parse_recorded(recorded.as_str()).unwrap(), recorded);
}
