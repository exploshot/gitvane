use git_engine::staged_directory_removal::{
    SnapshotEntry, SnapshotKind, remove_snapshot_directory,
};

#[test]
fn snapshot_removal_deletes_recorded_entries_when_checkout_is_unchanged() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let nested = staged.join("nested");
    std::fs::create_dir_all(&nested).expect("nested checkout");
    std::fs::write(nested.join("tracked"), b"tracked").expect("tracked file");
    let entries = [
        SnapshotEntry { relative: "nested".into(), kind: SnapshotKind::Directory },
        SnapshotEntry { relative: "nested/tracked".into(), kind: SnapshotKind::File },
    ];

    remove_snapshot_directory(&staged, &entries).expect("remove recorded checkout");

    assert!(!staged.exists());
}

#[test]
fn snapshot_removal_preserves_file_added_after_validation() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(staged.join("tracked"), b"tracked").expect("tracked file");
    let entries = [SnapshotEntry { relative: "tracked".into(), kind: SnapshotKind::File }];
    std::fs::write(staged.join(".DS_Store"), b"finder").expect("late file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty));
    assert_eq!(std::fs::read(staged.join(".DS_Store")).expect("late file retained"), b"finder");
}

#[test]
fn snapshot_removal_preserves_file_added_to_nested_directory() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let nested = staged.join("nested");
    std::fs::create_dir_all(&nested).expect("nested checkout");
    std::fs::write(nested.join("tracked"), b"tracked").expect("tracked file");
    let entries = [
        SnapshotEntry { relative: "nested".into(), kind: SnapshotKind::Directory },
        SnapshotEntry { relative: "nested/tracked".into(), kind: SnapshotKind::File },
    ];
    std::fs::write(nested.join("late"), b"late").expect("late file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty));
    assert_eq!(std::fs::read(nested.join("late")).expect("late file retained"), b"late");
}

#[test]
fn snapshot_removal_refuses_path_outside_checkout() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(root.path().join("outside"), b"keep").expect("outside file");
    let entries = [SnapshotEntry { relative: "../outside".into(), kind: SnapshotKind::File }];

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidInput));
    assert_eq!(std::fs::read(root.path().join("outside")).expect("outside retained"), b"keep");
}

#[cfg(unix)]
#[test]
fn snapshot_removal_unlinks_recorded_symlink_without_following_target() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(root.path().join("target"), b"keep").expect("target file");
    std::os::unix::fs::symlink(root.path().join("target"), staged.join("link"))
        .expect("checkout symlink");
    let entries = [SnapshotEntry { relative: "link".into(), kind: SnapshotKind::Symlink }];

    remove_snapshot_directory(&staged, &entries).expect("remove recorded symlink");

    assert!(!staged.exists());
    assert_eq!(std::fs::read(root.path().join("target")).expect("target retained"), b"keep");
}

#[cfg(unix)]
#[test]
fn snapshot_removal_refuses_replaced_parent_symlink() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let nested = staged.join("nested");
    let displaced = root.path().join("displaced");
    let victim = root.path().join("victim");
    std::fs::create_dir_all(&nested).expect("nested checkout");
    std::fs::create_dir(&victim).expect("victim directory");
    std::fs::write(nested.join("tracked"), b"tracked").expect("tracked file");
    std::fs::write(victim.join("tracked"), b"keep").expect("victim file");
    let entries = [
        SnapshotEntry { relative: "nested".into(), kind: SnapshotKind::Directory },
        SnapshotEntry { relative: "nested/tracked".into(), kind: SnapshotKind::File },
    ];
    std::fs::rename(&nested, &displaced).expect("displace nested directory");
    std::os::unix::fs::symlink(&victim, &nested).expect("replace nested directory");

    assert!(remove_snapshot_directory(&staged, &entries).is_err());

    assert_eq!(std::fs::read(victim.join("tracked")).expect("victim retained"), b"keep");
    assert_eq!(std::fs::read(displaced.join("tracked")).expect("tracked retained"), b"tracked");
}
