use git_engine::staged_directory_removal::{SnapshotEntry, SnapshotKind};
#[cfg(unix)]
use git_engine::staged_directory_removal::{
    record_staged_checkout_snapshot, remove_snapshot_directory, remove_snapshot_directory_bound,
    remove_snapshot_directory_with,
};

#[cfg(not(unix))]
fn remove_snapshot_directory(
    root: &std::path::Path,
    entries: &[SnapshotEntry],
    _record_quarantine: impl FnMut(
        &std::path::Path,
        git_engine::staged_directory_removal::StagedQuarantineIdentity,
    ) -> std::io::Result<()>,
) -> std::io::Result<()> {
    git_engine::staged_directory_removal::remove_snapshot_directory(root, entries)
}

const CHANGED_MTIME_OFFSET: std::time::Duration = std::time::Duration::from_secs(60);
#[cfg(unix)]
const TEST_QUARANTINE_RECORD: &str = "snapshot-quarantine-record";

#[cfg(unix)]
fn record_test_quarantine(
    path: &std::path::Path,
    identity: git_engine::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let bytes = serde_json::to_vec(&serde_json::json!({
        "path": path,
        "staged": identity.staged,
        "quarantine": identity.quarantine,
    }))
    .map_err(std::io::Error::other)?;
    std::fs::write(directory.join(TEST_QUARANTINE_RECORD), bytes)?;
    std::fs::File::open(directory.join(TEST_QUARANTINE_RECORD))?.sync_all()?;
    std::fs::File::open(directory)?.sync_all()
}

#[cfg(not(unix))]
fn record_test_quarantine(
    _path: &std::path::Path,
    _identity: git_engine::staged_directory_removal::StagedQuarantineIdentity,
) -> std::io::Result<()> {
    Ok(())
}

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

    remove_snapshot_directory(&staged, &entries, record_test_quarantine)
        .expect("remove recorded checkout");

    assert!(!staged.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_records_quarantine_before_snapshot_renames() {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;
    use std::os::unix::fs::MetadataExt;

    let root = tempfile::tempdir().expect("fixture root");
    let staging = root.path().join("staging");
    let recovery = staging.join("recovery");
    std::fs::create_dir_all(&recovery).expect("recovery checkout");
    std::fs::write(recovery.join("tracked"), b"tracked").expect("tracked file");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let recovery_metadata = std::fs::metadata(&recovery).expect("recovery metadata");
    let record = staging.join(git_engine::MERGE_CLEANUP_QUARANTINE_RECORD);
    let mut phases = Vec::new();

    git_engine::remove_merge_cleanup_snapshot_with(&recovery, &entries, |phase, path| {
        let bytes = std::fs::read(&record)?;
        let saved: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(std::io::Error::other)?;
        let quarantine = match phase {
            SnapshotRemovalPhase::Recorded => path,
            SnapshotRemovalPhase::RootMoved => {
                path.parent().ok_or(std::io::ErrorKind::InvalidData)?
            }
        };
        assert_eq!(saved["path"].as_str(), quarantine.to_str());
        assert_eq!(
            saved["staged"],
            serde_json::json!([recovery_metadata.dev(), recovery_metadata.ino()])
        );
        let quarantine_metadata = std::fs::metadata(quarantine)?;
        assert_eq!(
            saved["quarantine"],
            serde_json::json!([quarantine_metadata.dev(), quarantine_metadata.ino()])
        );
        match phase {
            SnapshotRemovalPhase::Recorded => {
                assert!(recovery.join("tracked").is_file());
            }
            SnapshotRemovalPhase::RootMoved => {
                assert!(!recovery.exists());
                assert!(path.is_dir());
            }
        }
        phases.push(phase);
        Ok(())
    })
    .expect("recorded merge cleanup snapshot removal");

    assert!(matches!(
        phases.as_slice(),
        [SnapshotRemovalPhase::Recorded, SnapshotRemovalPhase::RootMoved]
    ));
    assert!(!record.exists());
    assert!(!recovery.exists());
}

#[cfg(unix)]
fn replay_merge_cleanup_after_phase(
    interrupted_phase: git_engine::staged_directory_removal::SnapshotRemovalPhase,
) {
    use git_engine::staged_directory_removal::SnapshotRemovalPhase;

    let root = tempfile::tempdir().expect("fixture root");
    let repo_path = root.path().join("repo");
    git2::Repository::init(&repo_path).expect("repository");
    let checkout = root.path().join("checkout");
    std::fs::create_dir(&checkout).expect("checkout");
    std::fs::write(checkout.join("tracked"), b"tracked").expect("tracked file");
    let staging = tempfile::Builder::new()
        .prefix("gitvane-merge-cleanup-")
        .tempdir_in(root.path())
        .expect("staging")
        .keep();
    let recovery = staging.join("recovery");
    std::fs::rename(&checkout, &recovery).expect("stage checkout");
    let mut entries = [SnapshotEntry::new("tracked".into(), SnapshotKind::File)];
    record_entries(&recovery, &mut entries);
    let record = staging.join(git_engine::MERGE_CLEANUP_QUARANTINE_RECORD);
    let mut quarantine = None;

    let result =
        git_engine::remove_merge_cleanup_snapshot_with(&recovery, &entries, |phase, path| {
            if matches!(phase, SnapshotRemovalPhase::Recorded) {
                quarantine = Some(path.to_path_buf());
            }
            if std::mem::discriminant(&phase) == std::mem::discriminant(&interrupted_phase) {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });

    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::Interrupted));
    let quarantine = quarantine.expect("recorded quarantine");
    assert!(record.is_file());
    assert!(quarantine.is_dir());
    match interrupted_phase {
        SnapshotRemovalPhase::Recorded => assert!(recovery.is_dir()),
        SnapshotRemovalPhase::RootMoved => assert!(quarantine.join("root").is_dir()),
    }

    git_engine::prune_worktrees(repo_path.to_str().expect("repository path"))
        .expect("restart replays merge cleanup");

    assert!(!checkout.exists());
    assert!(!recovery.exists());
    assert!(!quarantine.exists());
    assert!(!record.exists());
    assert!(!staging.exists());
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_record_written_before_first_rename() {
    replay_merge_cleanup_after_phase(
        git_engine::staged_directory_removal::SnapshotRemovalPhase::Recorded,
    );
}

#[cfg(unix)]
#[test]
fn merge_cleanup_replays_record_after_root_rename() {
    replay_merge_cleanup_after_phase(
        git_engine::staged_directory_removal::SnapshotRemovalPhase::RootMoved,
    );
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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    remove_snapshot_directory(&staged, &entries, record_test_quarantine)
        .expect("remove recorded symlink");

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

    assert!(remove_snapshot_directory(&staged, &entries, record_test_quarantine).is_err());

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

    let result = remove_snapshot_directory(&staged, &entries, record_test_quarantine);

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

    let result = remove_snapshot_directory_with(
        &staged,
        &entries,
        |path| {
            if !swapped {
                std::fs::rename(path, &displaced)?;
                std::fs::write(path, b"replacement")?;
                swapped = true;
            }
            Ok(())
        },
        record_test_quarantine,
    );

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
        record_test_quarantine,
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
        record_test_quarantine,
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
        record_test_quarantine,
    )
    .expect("retry removal");
    assert!(!checkout.exists());
}
