use git_engine::staged_directory_removal::{
    SnapshotEntry, SnapshotKind, remove_snapshot_directory,
};
#[cfg(unix)]
use git_engine::staged_directory_removal::{
    record_staged_checkout_snapshot, remove_snapshot_directory_bound,
    remove_snapshot_directory_with,
};

const CHANGED_MTIME_OFFSET: std::time::Duration = std::time::Duration::from_secs(60);

fn record_entries(root: &std::path::Path, entries: &mut [SnapshotEntry]) {
    for entry in entries {
        entry.record(root).expect("record verified snapshot entry");
    }
}

#[test]
fn snapshot_removal_deletes_recorded_entries_when_checkout_is_unchanged() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let nested = staged.join("nested");
    std::fs::create_dir_all(&nested).expect("nested checkout");
    std::fs::write(nested.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [
        SnapshotEntry::new("nested".into(), SnapshotKind::Directory),
        SnapshotEntry::new("nested/tracked".into(), SnapshotKind::File),
    ];
    record_entries(&staged, &mut entries);

    remove_snapshot_directory(&staged, &entries).expect("remove recorded checkout");

    assert!(!staged.exists());
}

#[test]
fn snapshot_removal_preserves_file_added_after_validation() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(staged.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&staged, &mut entries);
    std::fs::write(staged.join(".DS_Store"), b"finder").expect("late file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty));
    assert_eq!(std::fs::read(staged.join(".DS_Store")).expect("late file retained"), b"finder");
}

#[test]
fn snapshot_removal_refuses_recorded_file_rewritten_after_validation() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    let tracked = staged.join("tracked");
    std::fs::write(&tracked, b"tracked").expect("tracked file");
    let stable = staged.join("stable");
    std::fs::write(&stable, b"stable").expect("stable file");
    let mut entries = [
        SnapshotEntry::new("tracked".into(), SnapshotKind::File),
        SnapshotEntry::new("stable".into(), SnapshotKind::File),
    ];
    record_entries(&staged, &mut entries);
    std::fs::write(&tracked, b"new content").expect("rewrite recorded file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(std::fs::read(&tracked).expect("rewritten file retained"), b"new content");
    assert_eq!(std::fs::read(&stable).expect("stable file retained"), b"stable");
    assert!(staged.is_dir());
}

#[cfg(unix)]
#[test]
fn snapshot_removal_refuses_same_size_replacement_after_validation() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    let tracked = staged.join("tracked");
    std::fs::write(&tracked, b"original").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&staged, &mut entries);
    let replacement = staged.join("replacement");
    std::fs::write(&replacement, b"replaced").expect("replacement file");
    std::fs::rename(&replacement, &tracked).expect("replace recorded file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(std::fs::read(&tracked).expect("replacement retained"), b"replaced");
    assert!(staged.is_dir());
}

#[test]
fn snapshot_removal_refuses_recorded_file_with_new_mtime() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    let tracked = staged.join("tracked");
    std::fs::write(&tracked, b"tracked").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&staged, &mut entries);
    let file = std::fs::OpenOptions::new().write(true).open(&tracked).expect("tracked file open");
    let original_mtime = file.metadata().expect("file metadata").modified().expect("file mtime");
    file.set_modified(original_mtime + CHANGED_MTIME_OFFSET).expect("change file mtime");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(std::fs::read(&tracked).expect("tracked file retained"), b"tracked");
    assert!(staged.is_dir());
}

#[test]
fn snapshot_removal_preserves_file_added_to_nested_directory() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let nested = staged.join("nested");
    std::fs::create_dir_all(&nested).expect("nested checkout");
    std::fs::write(nested.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [
        SnapshotEntry::new("nested".into(), SnapshotKind::Directory),
        SnapshotEntry::new("nested/tracked".into(), SnapshotKind::File),
    ];
    record_entries(&staged, &mut entries);
    std::fs::write(nested.join("late"), b"late").expect("late file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(
        matches!(result, Err(error) if matches!(error.kind(), std::io::ErrorKind::InvalidData | std::io::ErrorKind::DirectoryNotEmpty))
    );
    assert_eq!(std::fs::read(nested.join("late")).expect("late file retained"), b"late");
}

#[test]
fn snapshot_removal_refuses_path_outside_checkout() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(root.path().join("outside"), b"keep").expect("outside file");
    let entries = [SnapshotEntry::new("../outside".into(), SnapshotKind::File)];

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
    let mut entries = [SnapshotEntry::new("link".into(), SnapshotKind::Symlink)];
    record_entries(&staged, &mut entries);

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
    let mut entries = [
        SnapshotEntry::new("nested".into(), SnapshotKind::Directory),
        SnapshotEntry::new("nested/tracked".into(), SnapshotKind::File),
    ];
    record_entries(&staged, &mut entries);
    std::fs::rename(&nested, &displaced).expect("displace nested directory");
    std::os::unix::fs::symlink(&victim, &nested).expect("replace nested directory");

    assert!(remove_snapshot_directory(&staged, &entries).is_err());

    assert_eq!(std::fs::read(victim.join("tracked")).expect("victim retained"), b"keep");
    assert_eq!(std::fs::read(displaced.join("tracked")).expect("tracked retained"), b"tracked");
}

#[cfg(unix)]
#[test]
fn snapshot_removal_refuses_replaced_recovery_directory() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    std::fs::create_dir(&staged).expect("staged checkout");
    std::fs::write(staged.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&staged, &mut entries);
    let displaced = root.path().join("displaced");
    std::fs::rename(&staged, &displaced).expect("displace recovery directory");
    std::fs::create_dir(&staged).expect("replacement recovery directory");
    std::fs::write(staged.join("tracked"), b"tracked").expect("replacement file");

    let result = remove_snapshot_directory(&staged, &entries);

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(std::fs::read(staged.join("tracked")).expect("replacement retained"), b"tracked");
    assert_eq!(std::fs::read(displaced.join("tracked")).expect("displaced retained"), b"tracked");
}

#[cfg(unix)]
#[test]
fn snapshot_removal_restores_replacement_swapped_after_identity_check() {
    let root = tempfile::tempdir().expect("fixture root");
    let staged = root.path().join("recovery");
    let displaced = root.path().join("displaced");
    std::fs::create_dir(&staged).expect("staged checkout");
    let tracked = staged.join("tracked");
    std::fs::write(&tracked, b"original").expect("original file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&staged, &mut entries);
    let mut swapped = false;

    let result = remove_snapshot_directory_with(&staged, &entries, |path| {
        if !swapped {
            std::fs::rename(path, &displaced)?;
            std::fs::write(path, b"replacement")?;
            swapped = true;
        }
        Ok(())
    });

    assert!(swapped);
    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(std::fs::read(&tracked).expect("replacement retained"), b"replacement");
    assert_eq!(std::fs::read(&displaced).expect("original retained"), b"original");
}

#[cfg(unix)]
#[test]
fn staged_checkout_snapshot_refuses_replaced_staging_directory() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("fixture root");
    let staging = root.path().join("staging");
    let checkout = staging.join("checkout");
    let displaced = root.path().join("displaced");
    std::fs::create_dir_all(&checkout).expect("staged checkout");
    std::fs::write(checkout.join("tracked"), b"original").expect("original file");
    let staging_metadata = std::fs::symlink_metadata(&staging).expect("staging metadata");
    let checkout_metadata = std::fs::symlink_metadata(&checkout).expect("checkout metadata");
    let staging_identity = (staging_metadata.dev(), staging_metadata.ino());
    let checkout_identity = (checkout_metadata.dev(), checkout_metadata.ino());
    let entries =
        record_staged_checkout_snapshot(&staging, "checkout", staging_identity, checkout_identity)
            .expect("validated snapshot");
    assert!(!entries.is_empty());
    std::fs::rename(&staging, &displaced).expect("displace staging");
    std::fs::create_dir_all(&checkout).expect("replacement staging");
    std::fs::write(checkout.join("tracked"), b"replacement").expect("replacement file");

    let result = remove_snapshot_directory_bound(
        &checkout,
        &entries,
        staging_identity,
        checkout_identity,
        "tracked",
    );

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidData));
    assert_eq!(
        std::fs::read(checkout.join("tracked")).expect("replacement retained"),
        b"replacement"
    );
    assert_eq!(
        std::fs::read(displaced.join("checkout/tracked")).expect("original retained"),
        b"original"
    );
}

#[cfg(unix)]
#[test]
fn staged_checkout_snapshot_preserves_file_added_after_recording() {
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("fixture root");
    let staging = root.path().join("staging");
    let checkout = staging.join("checkout");
    std::fs::create_dir_all(&checkout).expect("staged checkout");
    std::fs::write(checkout.join("tracked"), b"original").expect("original file");
    let staging_metadata = std::fs::symlink_metadata(&staging).expect("staging metadata");
    let checkout_metadata = std::fs::symlink_metadata(&checkout).expect("checkout metadata");
    let staging_identity = (staging_metadata.dev(), staging_metadata.ino());
    let checkout_identity = (checkout_metadata.dev(), checkout_metadata.ino());
    let entries =
        record_staged_checkout_snapshot(&staging, "checkout", staging_identity, checkout_identity)
            .expect("validated snapshot");
    assert_eq!(entries.len(), 1);
    std::fs::write(checkout.join("late"), b"keep").expect("late file");

    let result = remove_snapshot_directory_bound(
        &checkout,
        &entries,
        staging_identity,
        checkout_identity,
        "tracked",
    );

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty));
    assert_eq!(std::fs::read(checkout.join("late")).expect("late file retained"), b"keep");
    assert_eq!(
        std::fs::read(checkout.join("tracked")).expect("protected file retained"),
        b"original"
    );
    std::fs::remove_file(checkout.join("late")).expect("remove unexpected file");
    let retry_entries =
        record_staged_checkout_snapshot(&staging, "checkout", staging_identity, checkout_identity)
            .expect("retry snapshot");
    remove_snapshot_directory_bound(
        &checkout,
        &retry_entries,
        staging_identity,
        checkout_identity,
        "tracked",
    )
    .expect("retry removal");
    assert!(!checkout.exists());
}
